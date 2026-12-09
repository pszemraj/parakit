//! Transcribe one WAV file through parakit's real CrispASR engine.
//!
//! This maintainer tool is registered as a Cargo example target so it is easy
//! to run during validation without being installed as an end-user binary.
//! It prints raw inference output only; daemon text-cleaning rules are not run.

use anyhow::{Context, Result};
use clap::Parser;
use parakit::audio_file::prepare_wav_for_model;
use parakit::cohere::{CohereOptions, TranscriptMode};
use parakit::fetch;
use parakit::gguf;
use parakit::inference::{default_thread_count, DeviceMode, Engine, InferenceOptions};
use parakit::model::{resolve_model_selection, BackendFamily, ModelPreset, ModelSelection};
use parakit::qwen::{normalize_qwen_language, QwenOptions};
use parakit::warmup;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Parser, Debug)]
#[command(
    name = "transcribe-file",
    about = "Transcribe a WAV file through parakit's CrispASR engine."
)]
struct Cli {
    /// Path to a GGUF model file. Overrides the cached Q8_0 model.
    #[arg(short = 'm', long, conflicts_with = "model_preset")]
    model: Option<PathBuf>,

    /// Hosted Q8_0 preset; defaults to parakeet-ultra. Qwen is experimental and Redux is for testing only.
    #[arg(long, value_enum)]
    model_preset: Option<ModelPreset>,

    /// Preset precision: q8_0 (default) or q6_k. Cohere downloads Q6_K directly; other presets use crispasr-quantize.
    #[arg(long, value_enum, conflicts_with = "model")]
    quantize: Option<parakit::model::ModelQuantization>,

    /// Qwen source language code/name, or auto (default).
    #[arg(long)]
    qwen_language: Option<String>,

    /// Qwen generation budget per chunk (1 to 4096; default 512).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=4096))]
    qwen_max_new_tokens: Option<u32>,

    /// Cohere source language code, or auto (default).
    #[arg(long)]
    cohere_language: Option<String>,

    /// Cohere's native transcript style (default: clean).
    #[arg(long, value_enum)]
    cohere_transcript_mode: Option<TranscriptMode>,

    /// WAV input; repeat --audio to transcribe a sequence on one loaded engine.
    #[arg(short = 'a', long, required = true)]
    audio: Vec<PathBuf>,

    /// CPU inference threads. Defaults to half the logical CPUs, at least 2 (1 on a single-CPU machine).
    #[arg(long, value_name = "N")]
    threads: Option<NonZeroUsize>,

    /// Runtime compute device. `auto` uses the best GPU when available and CPU otherwise.
    #[arg(long, value_enum, default_value = "auto")]
    device: DeviceMode,

    /// Repeat inference on the same loaded model for timing comparisons.
    #[arg(long, default_value = "1")]
    repeat: NonZeroUsize,

    /// Run the same model-aware readiness probe as daemon startup/reload.
    #[arg(long, conflicts_with = "warmup_seconds")]
    warmup: bool,

    /// Run one synthetic warmup pass before timing the real clip. Repeat for multiple passes.
    #[arg(long, value_name = "SECONDS")]
    warmup_seconds: Vec<usize>,
}

fn main() -> Result<()> {
    // Apply environment defaults before starting threads or opening a model.
    unsafe { parakit::inference::initialize_crispasr_runtime_defaults() };
    let cli = Cli::parse();
    let qwen = QwenOptions {
        language: cli
            .qwen_language
            .as_deref()
            .map(normalize_qwen_language)
            .transpose()
            .map_err(anyhow::Error::msg)?
            .flatten(),
        max_new_tokens: cli.qwen_max_new_tokens.unwrap_or(512) as usize,
    };
    qwen.validate().map_err(anyhow::Error::msg)?;
    let cohere = CohereOptions {
        language: cli.cohere_language.clone(),
        transcript_mode: cli.cohere_transcript_mode.unwrap_or_default(),
    };
    cohere.validate().map_err(anyhow::Error::msg)?;
    let controls = [
        (
            cli.qwen_language.is_some() || cli.qwen_max_new_tokens.is_some(),
            BackendFamily::Qwen3,
            "Qwen controls require a Qwen3-ASR model",
        ),
        (
            cli.cohere_language.is_some() || cli.cohere_transcript_mode.is_some(),
            BackendFamily::CohereV2,
            "Cohere controls require a Cohere Transcribe 2 model",
        ),
    ];
    let selection = resolve_model_selection(cli.model.as_deref(), cli.model_preset, None, None)?;
    if let ModelSelection::Preset(preset) = &selection {
        for (explicit, family, error) in controls {
            if explicit && preset.backend() != family {
                anyhow::bail!("{error}");
            }
        }
    }

    let wavs = cli
        .audio
        .iter()
        .map(|path| prepare_wav_for_model(path))
        .collect::<Result<Vec<_>>>()?;

    let model_path = match selection {
        ModelSelection::Local(path) => path,
        ModelSelection::Preset(preset) => fetch::ensure_preset_model_with_verbosity(
            preset,
            cli.quantize.unwrap_or_default(),
            false,
            false,
        )?,
    };
    if controls.iter().any(|(explicit, _, _)| *explicit) {
        parakit::model::validate_model_file(&model_path)?;
        let model_str = model_path
            .to_str()
            .context("model path is not valid UTF-8")?;
        let backend = crispasr::Session::detect_backend(model_str).map_err(anyhow::Error::msg)?;
        for (explicit, family, error) in controls {
            if explicit && BackendFamily::from_crispasr_str(&backend) != Some(family) {
                anyhow::bail!("{error} (detected {backend})");
            }
        }
    }
    let threads = cli
        .threads
        .map(NonZeroUsize::get)
        .unwrap_or_else(default_thread_count);
    let options = InferenceOptions { qwen, cohere };
    let engine = Engine::open_with_options(&model_path, threads, cli.device, &options)
        .with_context(|| format!("could not open model {}", model_path.display()))?;
    let dtype = gguf::dtype_label(&model_path);
    if engine
        .backend_family()
        .is_some_and(BackendFamily::needs_readiness_probe)
        && !cli.warmup_seconds.is_empty()
    {
        anyhow::bail!("--warmup-seconds is synthetic Parakeet warmup; use --warmup for Qwen");
    }

    println!("model:   {}", model_path.display());
    println!("dtype:   {dtype}");
    println!("backend: {}", engine.backend());
    println!("threads: {}", engine.threads());
    println!("device:  {}", engine.device_mode().as_str());

    if cli.warmup {
        #[cfg(feature = "bundled")]
        let has_gpu = parakit::gpu::has_gpu_device();
        #[cfg(not(feature = "bundled"))]
        let has_gpu = false;
        let started = Instant::now();
        warmup::run(&engine, warmup::engine_warmup_seconds(cli.device, has_gpu))?;
        println!("warmup: {:.0}ms", started.elapsed().as_secs_f32() * 1000.0);
    }

    for seconds in &cli.warmup_seconds {
        let warmup_pcm = warmup::synthetic_pcm(*seconds);
        let started = Instant::now();
        engine.transcribe(&warmup_pcm)?;
        let elapsed = started.elapsed();
        println!("warmup_audio: {seconds}s");
        println!("warmup: {:.0}ms", elapsed.as_secs_f32() * 1000.0);
    }

    for (path, wav) in cli.audio.iter().zip(&wavs) {
        let audio_secs = wav.audio_secs();
        println!("input:   {}", path.display());
        println!("audio:   {:.2}s", audio_secs);
        println!("source:  {} Hz", wav.source_rate);
        let mut timings = Vec::with_capacity(cli.repeat.get());
        for idx in 1..=cli.repeat.get() {
            let started = Instant::now();
            let raw = engine.transcribe(&wav.samples)?;
            let infer = started.elapsed();
            timings.push(infer);

            if cli.repeat.get() > 1 {
                println!("run:     {idx}/{}", cli.repeat);
            }
            println!("infer:   {:.0}ms", infer.as_secs_f32() * 1000.0);
            println!("rtf:     {:.2}x", real_time_factor(audio_secs, infer));
            println!(
                "speed:   {:.2}x realtime",
                realtime_speed(audio_secs, infer)
            );
            println!("Raw:     {}", raw);
        }

        if timings.len() > 1 {
            let avg_ms = timings.iter().map(Duration::as_secs_f32).sum::<f32>() * 1000.0
                / timings.len() as f32;
            println!("avg:     {avg_ms:.0}ms");
        }
    }

    Ok(())
}

fn real_time_factor(audio_secs: f32, infer: Duration) -> f32 {
    if audio_secs <= 0.0 {
        return f32::INFINITY;
    }
    infer.as_secs_f32() / audio_secs
}

fn realtime_speed(audio_secs: f32, infer: Duration) -> f32 {
    if infer.is_zero() {
        return f32::INFINITY;
    }
    audio_secs / infer.as_secs_f32()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_audio_uses_one_invocation_and_warmup_modes_are_exclusive() {
        let cli = Cli::try_parse_from([
            "transcribe-file",
            "--audio",
            "short.wav",
            "--audio",
            "long.wav",
            "--audio",
            "short.wav",
            "--warmup",
        ])
        .unwrap();
        assert_eq!(
            cli.audio,
            [
                PathBuf::from("short.wav"),
                PathBuf::from("long.wav"),
                PathBuf::from("short.wav")
            ]
        );
        assert!(Cli::try_parse_from([
            "transcribe-file",
            "--audio",
            "short.wav",
            "--warmup",
            "--warmup-seconds",
            "1"
        ])
        .is_err());
    }

    #[test]
    fn rtf_is_inference_time_over_audio_duration() {
        let cases = [
            (10.0, Duration::from_millis(2_000), 0.2, 5.0),
            (0.0, Duration::from_millis(2_000), f32::INFINITY, 0.0),
            (10.0, Duration::ZERO, 0.0, f32::INFINITY),
        ];

        for (audio_secs, infer, expected_rtf, expected_speed) in cases {
            assert_metric_eq(real_time_factor(audio_secs, infer), expected_rtf);
            assert_metric_eq(realtime_speed(audio_secs, infer), expected_speed);
        }
    }

    fn assert_metric_eq(actual: f32, expected: f32) {
        if expected.is_infinite() {
            assert_eq!(actual, expected);
        } else {
            assert!((actual - expected).abs() < f32::EPSILON);
        }
    }
}
