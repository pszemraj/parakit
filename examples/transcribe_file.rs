//! Transcribe one WAV file through parakit's real CrispASR engine.
//!
//! This maintainer tool is registered as a Cargo example target so it is easy
//! to run during validation without being installed as an end-user binary.
//! It prints raw inference output only; daemon text-cleaning rules are not run.

use anyhow::{Context, Result};
use clap::Parser;
use parakit::audio_file::prepare_wav_for_model;
use parakit::fetch;
use parakit::inference::{default_thread_count, warmup, Engine, InferenceOptions};
use parakit::models::{gguf, resolve_model_selection, BackendFamily, ModelArgs, ModelSelection};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Parser, Debug)]
#[command(
    name = "transcribe-file",
    about = "Transcribe a WAV file through parakit's CrispASR engine."
)]
struct Cli {
    #[command(flatten)]
    model_args: ModelArgs,

    /// Use this model cache for presets.
    #[arg(long, value_name = "DIR")]
    models_dir: Option<PathBuf>,

    /// WAV input; repeat --audio to transcribe a sequence on one loaded engine.
    #[arg(short = 'a', long, required = true)]
    audio: Vec<PathBuf>,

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
    let cli = Cli::try_parse().unwrap_or_else(|error| ModelArgs::explain_error(error).exit());
    let args = &cli.model_args;
    let options = args.inference_options(InferenceOptions::default());
    let selection = resolve_model_selection(args.model.as_deref(), args.model_preset, None, None)?;
    let device = args.device.unwrap_or_default();

    let wavs = cli
        .audio
        .iter()
        .map(|path| prepare_wav_for_model(path))
        .collect::<Result<Vec<_>>>()?;

    let model_path = match selection {
        ModelSelection::Local(path) => path,
        ModelSelection::Preset(preset) => fetch::ensure_preset_model_with_verbosity(
            cli.models_dir.as_deref(),
            preset,
            args.quantize.unwrap_or_default(),
            false,
            false,
        )?,
    };
    let threads = args
        .threads
        .map(NonZeroUsize::get)
        .unwrap_or_else(default_thread_count);
    let engine = Engine::open_with_options(&model_path, threads, device, &options)
        .with_context(|| format!("could not open model {}", model_path.display()))?;
    args.warn_ignored(&options, engine.backend(), |message| {
        eprintln!("warning: {message}")
    });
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
        let has_gpu = parakit::inference::gpu::has_gpu_device();
        #[cfg(not(feature = "bundled"))]
        let has_gpu = false;
        let started = Instant::now();
        warmup::run(&engine, warmup::engine_warmup_seconds(device, has_gpu))?;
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
            let infer_secs = infer.as_secs_f32();
            println!("infer:   {:.0}ms", infer_secs * 1000.0);
            println!("rtf:     {:.2}x", ratio(infer_secs, audio_secs));
            println!("speed:   {:.2}x realtime", ratio(audio_secs, infer_secs));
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

fn ratio(numerator: f32, denominator: f32) -> f32 {
    if denominator <= 0.0 {
        return f32::INFINITY;
    }
    numerator / denominator
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_audio_uses_one_invocation_and_warmup_modes_are_exclusive() {
        let cli = Cli::try_parse_from([
            "transcribe-file",
            "--preset",
            "parakeet-ultra",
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
            cli.model_args.model_preset,
            Some(parakit::models::ModelPreset::ParakeetUltra)
        );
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
            let infer_secs = infer.as_secs_f32();
            assert_metric_eq(ratio(infer_secs, audio_secs), expected_rtf);
            assert_metric_eq(ratio(audio_secs, infer_secs), expected_speed);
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
