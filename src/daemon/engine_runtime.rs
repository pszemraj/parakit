//! Shared startup/reload recipe; model resolution and downloads stay at startup.

use super::logging::Logger;
use anyhow::{Context, Result};
use parakit::inference::warmup::{self, engine_warmup_seconds};
use parakit::inference::{DeviceMode, Engine, InferenceOptions};
use parakit::models::BackendFamily;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Immutable session parameters resolved at daemon startup.
#[derive(Clone, Debug)]
pub(crate) struct EngineRecipe {
    /// Resolved model path, reused without fetching during recording.
    pub(crate) model_path: PathBuf,
    /// Preset chosen at startup; never inferred from a local filename.
    pub(crate) model_preset: Option<parakit::models::ModelPreset>,
    /// Requested CPU thread count.
    pub(crate) threads: usize,
    /// Requested device policy, revalidated on every reload.
    pub(crate) device_mode: DeviceMode,
    /// Known backend identified at startup, used to size GPU reload workspace.
    pub(crate) backend: Option<BackendFamily>,
    /// Inference options resolved at startup and reapplied after idle offload.
    pub(crate) inference: InferenceOptions,
    /// Whether native informational diagnostics should be emitted.
    pub(crate) verbose: bool,
}

/// Free and needed GPU memory when a reload fell back to CPU for lack of room.
///
/// Builds without the bundled ggml probe never construct it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(
    not(feature = "bundled"),
    allow(
        dead_code,
        reason = "only the bundled build probes GPU memory and builds a shortfall"
    )
)]
pub(crate) struct GpuShortfall {
    /// Free memory on the preferred GPU, in MiB.
    free_mib: u64,
    /// Weights plus reload workspace, in MiB.
    needed_mib: u64,
}

impl EngineRecipe {
    /// Open and warm the model for initial startup readiness.
    ///
    /// # Returns
    ///
    /// The ready session and its device summary.
    ///
    /// # Errors
    ///
    /// Reports missing devices, model errors, and failed readiness inference.
    pub(crate) fn open(&self, log: &Logger) -> Result<(Engine, String)> {
        let (engine, device, _) = self.open_with_policy(log, LoadPolicy::Startup)?;
        Ok((engine, device))
    }

    /// Reopen the resolved model and verify readiness with a short inference.
    ///
    /// # Returns
    ///
    /// The ready session, its device summary, and the memory shortfall when `auto` reloaded on CPU because the GPU lacked room.
    ///
    /// # Errors
    ///
    /// Reports missing devices, model errors, and failed readiness inference.
    pub(crate) fn reload(&self, log: &Logger) -> Result<(Engine, String, Option<GpuShortfall>)> {
        self.open_with_policy(log, LoadPolicy::Reload)
    }

    fn open_with_policy(
        &self,
        log: &Logger,
        policy: LoadPolicy,
    ) -> Result<(Engine, String, Option<GpuShortfall>)> {
        // Startup is preflighted before a missing default model can trigger a
        // download. Reload has no resolver boundary, so it validates here.
        let mut device_mode = self.device_mode;
        let mut shortfall = None;
        if policy.requires_device_preflight() {
            validate_device_request(self.device_mode, log)?;
            (device_mode, shortfall) = self.reload_device_mode(log)?;
        }
        let _progress = log.progress(format!(
            "parakit: {} model...",
            match policy {
                LoadPolicy::Startup => "loading",
                LoadPolicy::Reload => "reloading",
            }
        ));
        let started = Instant::now();
        let engine = open_engine(
            &self.model_path,
            self.threads,
            device_mode,
            &self.inference,
            self.verbose,
            policy,
        )
        .with_context(|| {
            let hint = if !self.verbose && matches!(policy, LoadPolicy::Startup) {
                "; rerun with --verbose for native loader diagnostics"
            } else {
                ""
            };
            format!("could not open model {}{hint}", self.model_path.display())
        })?;
        let (device_summary, has_gpu) = resolve_runtime_device(engine.device_mode());
        log.verbose(format!(
            "parakit: model opened in {:.0}ms with backend={} threads={} device={}",
            started.elapsed().as_secs_f32() * 1000.0,
            engine.backend(),
            engine.threads(),
            device_summary
        ));
        warm_up_engine(
            &engine,
            policy.warmup_seconds(engine.device_mode(), has_gpu),
            log,
        )?;
        Ok((engine, device_summary, shortfall))
    }

    /// Choose the reload device from the GPU memory free right now.
    ///
    /// Other programs may fill the GPU while the model is offloaded, and ggml
    /// aborts the process when a session cannot grow its GPU buffers. `auto`
    /// therefore reloads on CPU until the next idle offload when the GPU lacks room
    /// for the weights plus a typical dictation's workspace.
    ///
    /// # Returns
    ///
    /// The device mode to open this session with, and the shortfall when that mode is CPU only because the GPU lacked room.
    ///
    /// # Errors
    ///
    /// Reports an error when the device policy is `gpu` and the GPU lacks that room.
    fn reload_device_mode(&self, log: &Logger) -> Result<(DeviceMode, Option<GpuShortfall>)> {
        #[cfg(feature = "bundled")]
        {
            if self.device_mode == DeviceMode::Cpu {
                return Ok((DeviceMode::Cpu, None));
            }
            let devices = parakit::inference::gpu::devices();
            let gpu = parakit::inference::gpu::preferred_gpu_device_in(&devices);
            let free_bytes = gpu
                .filter(|device| device.total_bytes > 0)
                .map(|device| device.free_bytes as u64);
            let model_bytes =
                std::fs::metadata(&self.model_path).map_or(0, |metadata| metadata.len());
            let needed_bytes = BackendFamily::reload_gpu_required_bytes(
                self.backend,
                model_bytes,
                gpu.map(|device| device.name.as_str()),
            );
            let shortfall = GpuShortfall {
                free_mib: free_bytes.unwrap_or_default() / 1_048_576,
                needed_mib: needed_bytes / 1_048_576,
            };
            match reload_device_for_free_memory(self.device_mode, free_bytes, needed_bytes) {
                Some(mode) if mode != self.device_mode => {
                    log.warn(gpu_reload_cpu_fallback_message(shortfall));
                    Ok((mode, Some(shortfall)))
                }
                Some(mode) => Ok((mode, None)),
                None => anyhow::bail!(gpu_reload_lacks_memory_message(
                    shortfall.free_mib,
                    shortfall.needed_mib
                )),
            }
        }

        #[cfg(not(feature = "bundled"))]
        {
            let _ = (log, self.backend);
            Ok((self.device_mode, None))
        }
    }
}

/// Decide the reload device from free GPU memory.
///
/// # Arguments
///
/// * `requested` - Configured device policy.
/// * `free_bytes` - Free memory on the preferred GPU, when known.
/// * `needed_bytes` - Weights plus reload workspace.
///
/// # Returns
///
/// The device to reload on, or `None` when the `gpu` policy lacks room.
#[cfg(feature = "bundled")]
fn reload_device_for_free_memory(
    requested: DeviceMode,
    free_bytes: Option<u64>,
    needed_bytes: u64,
) -> Option<DeviceMode> {
    match (requested, free_bytes) {
        (DeviceMode::Cpu, _) | (_, None) => Some(requested),
        (_, Some(free)) if free >= needed_bytes => Some(requested),
        (DeviceMode::Auto, Some(_)) => Some(DeviceMode::Cpu),
        (DeviceMode::Gpu, Some(_)) => None,
    }
}

#[derive(Clone, Copy)]
enum LoadPolicy {
    Startup,
    Reload,
}

impl LoadPolicy {
    fn requires_device_preflight(self) -> bool {
        matches!(self, Self::Reload)
    }

    fn warmup_seconds(self, device: DeviceMode, has_gpu: bool) -> &'static [usize] {
        match self {
            Self::Startup => engine_warmup_seconds(device, has_gpu),
            Self::Reload => warmup::reload_warmup_seconds(),
        }
    }
}

fn open_engine(
    path: &Path,
    threads: usize,
    device_mode: DeviceMode,
    options: &InferenceOptions,
    verbose: bool,
    policy: LoadPolicy,
) -> Result<Engine> {
    if verbose {
        return Engine::open_with_options(path, threads, device_mode, options);
    }
    match policy {
        // Non-verbose startup suppresses process-wide stderr, including capture
        // and IPC diagnostics. The returned error points to --verbose for details.
        LoadPolicy::Startup => super::stderr::with_stderr_suppressed(|| {
            Engine::open_with_options(path, threads, device_mode, options)
        }),
        // Reload runs beside capture, cues, and IPC. Remove only the loader's
        // direct informational prints; native and concurrent errors must survive.
        LoadPolicy::Reload => super::stderr::with_loader_info_suppressed(|| {
            Engine::open_with_options(path, threads, device_mode, options)
        }),
    }
}

/// Validate the explicit GPU requirement before loading model weights.
///
/// # Arguments
///
/// * `device_mode` - Requested CPU/automatic/GPU policy.
/// * `log` - Logger for builds without device probing.
///
/// # Returns
///
/// Success when the request is supported or cannot be preflighted.
///
/// # Errors
///
/// Reports an unavailable explicitly requested GPU in bundled builds.
pub(crate) fn validate_device_request(device_mode: DeviceMode, log: &Logger) -> Result<()> {
    check_device_request(device_mode)?;
    #[cfg(not(feature = "bundled"))]
    if device_mode == DeviceMode::Gpu {
        log.warn(unprobed_gpu_warning());
    }

    let _ = log;
    Ok(())
}

/// Check whether an explicit GPU request can proceed before any model loads.
///
/// # Arguments
///
/// * `device_mode` - Requested CPU/automatic/GPU policy.
///
/// # Returns
///
/// Success if no GPU is required, a GPU is visible, or the build has no probe.
///
/// # Errors
///
/// Reports an unavailable GPU on bundled builds.
pub(crate) fn check_device_request(device_mode: DeviceMode) -> Result<()> {
    #[cfg(feature = "bundled")]
    if device_mode == DeviceMode::Gpu && !parakit::inference::gpu::has_gpu_device() {
        let message = no_gpu_device_message();
        #[cfg(target_os = "macos")]
        let message = match crate::daemon::macos::no_gpu_hint() {
            Some(hint) => format!("{message}; {hint}"),
            None => message,
        };
        anyhow::bail!(message);
    }

    let _ = device_mode;
    Ok(())
}

/// How GPU errors name the device request.
/// Startup only sees the merged value, which `--device` or `daemon.device` may have set, so the message names both instead of guessing.
const GPU_DEVICE_REQUEST: &str = r#"device "gpu" (from --device or daemon.device)"#;

/// Advice shared by every message about a reload that found too little free GPU memory.
pub(crate) const GPU_RELOAD_REMEDY: &str =
    "Free GPU memory, or set model_idle_minutes = 0 to keep the model resident";

#[cfg(any(feature = "bundled", test))]
fn gpu_reload_lacks_memory_message(free_mib: u64, needed_mib: u64) -> String {
    format!(
        "only {free_mib} MiB GPU memory free; {GPU_DEVICE_REQUEST} needs about {needed_mib} MiB to reload the model. {GPU_RELOAD_REMEDY}"
    )
}

#[cfg(any(feature = "bundled", test))]
fn gpu_reload_cpu_fallback_message(shortfall: GpuShortfall) -> String {
    let GpuShortfall {
        free_mib,
        needed_mib,
    } = shortfall;
    format!(
        "only {free_mib} MiB GPU memory free (about {needed_mib} MiB needed); reloading the model on CPU until the next idle offload. {GPU_RELOAD_REMEDY}"
    )
}

#[cfg(any(feature = "bundled", test))]
fn no_gpu_device_message() -> String {
    format!(
        "{GPU_DEVICE_REQUEST} requested, but ggml reports no GPU or iGPU devices; run `parakit doctor --verbose` for compute diagnostics"
    )
}

#[cfg(any(not(feature = "bundled"), test))]
fn unprobed_gpu_warning() -> String {
    format!(
        "{GPU_DEVICE_REQUEST} requested, but this build does not include the bundled ggml device probe; continuing without GPU preflight"
    )
}

fn resolve_runtime_device(device_mode: DeviceMode) -> (String, bool) {
    if device_mode == DeviceMode::Cpu {
        return (DeviceMode::Cpu.as_str().to_string(), false);
    }

    #[cfg(feature = "bundled")]
    {
        let devices = parakit::inference::gpu::devices();
        let preferred = parakit::inference::gpu::preferred_gpu_device_in(&devices);
        let summary = match preferred {
            Some(device) => format!(
                "{} (GPU inventory: {}; execution unconfirmed)",
                device_mode.as_str(),
                device.diagnostic_line()
            ),
            None if device_mode == DeviceMode::Auto => {
                "auto -> CPU fallback (no GPU/iGPU visible)".to_string()
            }
            None => "gpu -> unavailable (no GPU/iGPU visible)".to_string(),
        };
        (summary, preferred.is_some())
    }

    #[cfg(not(feature = "bundled"))]
    {
        (
            format!("{} (device probe unavailable)", device_mode.as_str()),
            false,
        )
    }
}

fn warm_up_engine(engine: &Engine, sequence: &[usize], log: &Logger) -> Result<()> {
    let started = Instant::now();
    let input = warmup::run(engine, sequence).context("engine warmup transcription failed")?;
    log.verbose(format!(
        "parakit: engine warmup took {:.0}ms ({input})",
        started.elapsed().as_secs_f32() * 1000.0,
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_model_error_points_to_suppressed_diagnostics() {
        const CHILD: &str = "PARAKIT_MODEL_OPEN_ERROR_CHILD";
        if let Ok(verbose) = std::env::var(CHILD) {
            let root = crate::test_support::fixture_root("model-open", "invalid-gguf");
            let path = root.join("invalid.gguf");
            std::fs::write(&path, b"not a GGUF model").unwrap();
            let verbose = verbose == "true";
            let recipe = EngineRecipe {
                model_path: path,
                model_preset: None,
                threads: 1,
                device_mode: DeviceMode::Cpu,
                backend: None,
                inference: InferenceOptions::default(),
                verbose,
            };
            let log = Logger::new(super::super::logging::LogLevel::Quiet);
            let error = match recipe.open(&log) {
                Ok(_) => panic!("invalid model unexpectedly opened"),
                Err(error) => format!("{error:#}"),
            };
            assert!(error.contains("could not open model"));
            assert_eq!(error.contains("rerun with --verbose"), !verbose);
            return;
        }
        // Native stderr suppression is process-wide, so isolate both cases
        // from other tests and inspect what reaches the actual descriptor.
        for verbose in [false, true] {
            let output = crate::test_support::exact_test_command("daemon::engine_runtime::tests::startup_model_error_points_to_suppressed_diagnostics")
                .env(CHILD, verbose.to_string())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            if !verbose {
                assert!(
                    output.stderr.is_empty(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn qwen_reload_requires_room_for_its_larger_workspace() {
        let model_bytes = 960 * 1_048_576;
        let free_bytes = model_bytes + (1 << 30);
        let qwen_needed =
            BackendFamily::reload_gpu_required_bytes(Some(BackendFamily::Qwen3), model_bytes, None);
        let parakeet_needed = BackendFamily::reload_gpu_required_bytes(
            Some(BackendFamily::Parakeet),
            model_bytes,
            None,
        );
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Auto, Some(free_bytes), qwen_needed),
            Some(DeviceMode::Cpu)
        );
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Gpu, Some(free_bytes), qwen_needed),
            None
        );
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Gpu, Some(qwen_needed), qwen_needed),
            Some(DeviceMode::Gpu)
        );
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Auto, Some(free_bytes), parakeet_needed),
            Some(DeviceMode::Auto)
        );
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn metal_qwen_reload_counts_both_registered_model_views() {
        let model_bytes = 2390 * 1_048_576;
        let free_bytes = 5 << 30;
        let metal_needed = BackendFamily::reload_gpu_required_bytes(
            Some(BackendFamily::Qwen3),
            model_bytes,
            Some("MTL0"),
        );
        let cuda_needed = BackendFamily::reload_gpu_required_bytes(
            Some(BackendFamily::Qwen3),
            model_bytes,
            Some("CUDA0"),
        );

        // Five GiB passed the old guard but is below measured 1.7B Q8 Metal
        // readiness allocation. Auto must fall back; explicit GPU must refuse.
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Auto, Some(free_bytes), metal_needed),
            Some(DeviceMode::Cpu)
        );
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Gpu, Some(free_bytes), metal_needed),
            None
        );
        assert_eq!(
            reload_device_for_free_memory(DeviceMode::Gpu, Some(metal_needed), metal_needed),
            Some(DeviceMode::Gpu)
        );
        for name in ["CUDA0", "Vulkan0"] {
            let needed = BackendFamily::reload_gpu_required_bytes(
                Some(BackendFamily::Qwen3),
                model_bytes,
                Some(name),
            );
            assert_eq!(needed, cuda_needed);
            assert_eq!(
                reload_device_for_free_memory(DeviceMode::Gpu, Some(free_bytes), needed),
                Some(DeviceMode::Gpu)
            );
        }
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn reload_falls_back_to_cpu_only_when_the_gpu_lacks_room() {
        const NEED: u64 = 2_000;
        for (requested, free, expected) in [
            (DeviceMode::Auto, Some(NEED), Some(DeviceMode::Auto)),
            (DeviceMode::Auto, Some(NEED - 1), Some(DeviceMode::Cpu)),
            (DeviceMode::Auto, None, Some(DeviceMode::Auto)),
            (DeviceMode::Gpu, Some(NEED), Some(DeviceMode::Gpu)),
            (DeviceMode::Gpu, Some(NEED - 1), None),
            (DeviceMode::Gpu, None, Some(DeviceMode::Gpu)),
            (DeviceMode::Cpu, Some(0), Some(DeviceMode::Cpu)),
        ] {
            assert_eq!(
                reload_device_for_free_memory(requested, free, NEED),
                expected,
                "{requested:?} with {free:?} free"
            );
        }
    }

    #[test]
    fn gpu_errors_name_both_sources_of_the_device_request() {
        for message in [
            gpu_reload_lacks_memory_message(512, 2048),
            no_gpu_device_message(),
            unprobed_gpu_warning(),
        ] {
            assert!(
                message.contains(r#"device "gpu" (from --device or daemon.device)"#),
                "{message}"
            );
            assert!(!message.contains("--device gpu"), "{message}");
        }
    }

    #[test]
    fn gpu_reload_shortfall_messages_share_one_remedy() {
        let shortfall = GpuShortfall {
            free_mib: 512,
            needed_mib: 2048,
        };
        let error = gpu_reload_lacks_memory_message(512, 2048);
        let warning = gpu_reload_cpu_fallback_message(shortfall);
        assert!(error.ends_with(GPU_RELOAD_REMEDY), "{error}");
        assert!(warning.ends_with(GPU_RELOAD_REMEDY), "{warning}");
        assert!(warning.contains("512 MiB"), "{warning}");
        assert!(warning.contains("2048 MiB"), "{warning}");
    }

    #[test]
    fn warmup_policy_uses_gpu_sequence_only_for_a_visible_gpu() {
        for mode in [DeviceMode::Cpu, DeviceMode::Auto, DeviceMode::Gpu] {
            for has_gpu in [false, true] {
                let startup: &[usize] = if mode != DeviceMode::Cpu && has_gpu {
                    &[5]
                } else {
                    &[1]
                };
                assert_eq!(LoadPolicy::Startup.warmup_seconds(mode, has_gpu), startup);
                assert_eq!(LoadPolicy::Reload.warmup_seconds(mode, has_gpu), &[1]);
            }
        }
    }

    #[test]
    fn only_reload_performs_device_preflight_at_open() {
        assert!(!LoadPolicy::Startup.requires_device_preflight());
        assert!(LoadPolicy::Reload.requires_device_preflight());
    }

    #[test]
    fn cpu_device_summary_is_plain() {
        let (summary, has_gpu) = resolve_runtime_device(DeviceMode::Cpu);
        assert_eq!(summary, "cpu");
        assert!(!has_gpu);
    }
}
