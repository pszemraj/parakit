//! Native stderr suppression for noisy C/C++ calls with structured Rust output.

use parakit::models::BackendFamily;
use std::io::{self, BufRead, BufReader, Read, Write};

const STDERR_FD: libc::c_int = 2;

/// Run a closure while temporarily suppressing native stderr.
///
/// # Arguments
///
/// * `f` - Closure to execute while stderr is redirected.
///
/// # Returns
///
/// The closure return value. If stderr cannot be redirected, the closure still
/// runs normally.
pub(crate) fn with_stderr_suppressed<T>(f: impl FnOnce() -> T) -> T {
    with_stderr_redirected(false, f)
}

/// Remove known informational loader lines while retaining diagnostics.
///
/// # Arguments
///
/// * `f` - Model open operation, which may run beside capture and IPC.
///
/// # Returns
///
/// The closure return value. If stderr cannot be redirected, the closure still
/// runs normally. Other stderr, including warnings and errors, is forwarded.
pub(crate) fn with_loader_info_suppressed<T>(f: impl FnOnce() -> T) -> T {
    with_stderr_redirected(true, f)
}

fn with_stderr_redirected<T>(keep_diagnostics: bool, f: impl FnOnce() -> T) -> T {
    struct RestoreStderr {
        saved: libc::c_int,
        drain: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for RestoreStderr {
        fn drop(&mut self) {
            unsafe {
                libc::dup2(self.saved, STDERR_FD);
            }
            if let Some(drain) = self.drain.take() {
                let _ = drain.join();
            }
            // The drain writes through this descriptor, so close it after EOF.
            unsafe {
                libc::close(self.saved);
            }
        }
    }

    #[cfg(unix)]
    let (read_fd, write_fd, saved) = {
        use std::os::fd::{AsFd, IntoRawFd};
        // Neither the drain nor its saved destination belongs to a child process.
        let Ok((read, write)) = io::pipe() else {
            return f();
        };
        let Ok(saved) = io::stderr().as_fd().try_clone_to_owned() else {
            return f();
        };
        (read.into_raw_fd(), write.into_raw_fd(), saved.into_raw_fd())
    };
    #[cfg(windows)]
    let (read_fd, write_fd, saved) = {
        let mut fds = [0; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr(), 8192, libc::O_BINARY | libc::O_NOINHERIT) } != 0 {
            return f();
        }
        (fds[0], fds[1], unsafe { libc::dup(STDERR_FD) })
    };
    if saved < 0 {
        unsafe {
            libc::close(read_fd);
            libc::close(write_fd);
        }
        return f();
    }
    // POSIX dup2 returns the destination fd; Windows _dup2 returns zero.
    if unsafe { libc::dup2(write_fd, STDERR_FD) } < 0 {
        unsafe {
            libc::close(saved);
            libc::close(read_fd);
            libc::close(write_fd);
        }
        return f();
    }
    unsafe {
        libc::close(write_fd);
    }

    let drain = std::thread::spawn(move || {
        let mut reader = BufReader::new(PipeReader(read_fd));
        if keep_diagnostics {
            // Do not acquire Rust's stderr lock: a concurrent producer can hold
            // it while filling the pipe. Write to the saved descriptor directly.
            let _ = forward_diagnostics(&mut reader, &mut StderrWriter(saved));
            // A closed terminal can reject forwarded diagnostics. Continue
            // draining so native writers do not get EPIPE or fill the pipe.
            let _ = io::copy(&mut reader, &mut io::sink());
        } else {
            let _ = io::copy(&mut reader, &mut io::sink());
        }
    });
    let _restore = RestoreStderr {
        saved,
        drain: Some(drain),
    };
    f()
}

struct PipeReader(libc::c_int);

impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = unsafe { libc::read(self.0, buf.as_mut_ptr().cast(), buf.len() as _) };
        if count < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(count as usize)
        }
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

struct StderrWriter(libc::c_int);

impl Write for StderrWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let count = unsafe { libc::write(self.0, buf.as_ptr().cast(), buf.len() as _) };
        if count < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(count as usize)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Return the complete native fprintf formats a family prints while loading.
///
/// Matching whole formats, not their prefixes, keeps a warning that includes a
/// model field or layer count visible.
///
/// # Arguments
///
/// * `family` - Backend family whose loader lines to describe.
///
/// # Returns
///
/// The family prefix followed by its alternation of routine lines, or `None`
/// if the family prints nothing worth filtering.
fn loader_info_pattern(family: BackendFamily) -> Option<&'static str> {
    match family {
        BackendFamily::Parakeet => Some(concat!(
            r"parakeet: (?:vocab=[0-9]+  d_model=[0-9]+  n_layers=[0-9]+  n_heads=[0-9]+  ff=[0-9]+  pred=[0-9]+  joint=[0-9]+|",
            r"BN folded into conv_dw weights for [0-9]+ layers)"
        )),
        BackendFamily::Qwen3 => Some(concat!(
            r"qwen3_asr: (?:loaded [^\r\n]+  \(audio [0-9]+ layers, llm [0-9]+ layers, vocab [0-9]+\)|",
            r"layer offload: gpu=\[0,[0-9]+\), cpu=\[[0-9]+,[0-9]+\) \(CRISPASR_N_GPU_LAYERS=[0-9]+\)|",
            r"fused QKV for [0-9]+ LLM layers \([0-9]+\+[0-9]+\+[0-9]+→[0-9]+, type=[a-zA-Z0-9_]+\)|",
            r"kv cache [0-9]+ MiB \(head_dim=[0-9]+ max_ctx=[0-9]+ n_kv=[0-9]+ n_layers=[0-9]+\))"
        )),
        BackendFamily::CohereV2 => Some(concat!(
            r"cohere_v2: (?:encoder [0-9]+ x d=[0-9]+, decoder [0-9]+ x d=[0-9]+ \([0-9]+/[0-9]+ heads\), vocab [0-9]+, [0-9]+ languages, backend \S+|",
            r"[0-9]+ matmul weights in the CPU repack buffer|",
            r"extra buffer type '[^'\r\n]+': [0-9]+ MiB \([0-9]+ tensors\) repacked, [0-9]+ MiB \([0-9]+ tensors\) default|",
            r"options: direct_conv=[01] gqa_broadcast=[01] batch=[0-9]+ batch_beam=[01] graph_cache=[01] flash=[01] cross_f16=[01]|",
            r"options: kstep=[0-9]+ kstep_pipe=[0-9]+ view_kv=[01] kstep_batch=[0-9]+ step_cache=[01] enc_flash=[01] ",
            r"fused_glu=[01] fused_qkv=[01] fused_gate_up=[01] metal_q8_0_nsg=\S* cpu_blas=[01])"
        )),
    }
}

fn forward_diagnostics(reader: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    use regex::bytes::Regex;
    use std::sync::OnceLock;

    static LOADER_INFO: OnceLock<Regex> = OnceLock::new();
    let info = LOADER_INFO.get_or_init(|| {
        let patterns: Vec<&str> = BackendFamily::ALL
            .into_iter()
            .filter_map(loader_info_pattern)
            .collect();
        Regex::new(&format!(r"\A(?:{})\r?\n\z", patterns.join("|")))
            .expect("native loader info regex must compile")
    });
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if !info.is_match(&line) {
            output.write_all(&line)?;
        }
        line.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_filter_regex_tracks_vendored_native_format_strings() {
        let cohere = include_str!("../../vendor/CrispASR/src/cohere_v2.cpp");
        let loader = include_str!("../../vendor/CrispASR/src/core/gguf_loader.cpp");
        let parakeet = include_str!("../../vendor/CrispASR/src/parakeet.cpp");
        let qwen = include_str!("../../vendor/CrispASR/src/qwen3_asr.cpp");
        for (source, fragment) in [
            (cohere, "%s: encoder %d x d=%d, decoder %d x d=%d (%d/%d heads), vocab %d, %zu languages, backend %s\\n"),
            (cohere, "%s: %d matmul weights in the CPU repack buffer\\n"),
            (cohere, "%s: options: direct_conv=%d gqa_broadcast=%d batch=%d batch_beam=%d graph_cache=%d flash=%d "),
            (cohere, "cross_f16=%d\\n"),
            (cohere, "%s: options: kstep=%d kstep_pipe=%d view_kv=%d kstep_batch=%d step_cache=%d enc_flash=%d fused_glu=%d "),
            (cohere, "fused_qkv=%d fused_gate_up=%d metal_q8_0_nsg=%s cpu_blas=%d\\n"),
            (loader, "%s: extra buffer type '%s': %zu MiB (%zu tensors) repacked, %zu MiB (%zu tensors) default\\n"),
            (parakeet, "parakeet: vocab=%u  d_model=%u  n_layers=%u  n_heads=%u  ff=%u  pred=%u  joint=%u\\n"),
            (parakeet, "parakeet: BN folded into conv_dw weights for %u layers\\n"),
            (qwen, "qwen3_asr: loaded %s  (audio %u layers, llm %u layers, vocab %u)\\n"),
            (qwen, "qwen3_asr: layer offload: gpu=[0,%d), cpu=[%d,%d) (CRISPASR_N_GPU_LAYERS=%d)\\n"),
            (qwen, "qwen3_asr: fused QKV for %zu LLM layers (%d+%d+%d\u{2192}%d, type=%s)\\n"),
            (qwen, "qwen3_asr: kv cache %d MiB (head_dim=%d max_ctx=%d n_kv=%d n_layers=%d)\\n"),
        ] {
            assert!(
                source.contains(fragment),
                "vendored native format changed; update the LOADER_INFO regex and this table: {fragment}"
            );
        }
    }

    #[test]
    fn cohere_loader_info_is_filtered_without_hiding_diagnostics() {
        let diagnostics = concat!(
            "cohere_v2: encoder graph alloc failed\n",
            "cohere_v2: decoder weight fusion skipped\n",
            "cohere_v2: failed to load 'model.gguf'\n",
            "cohere_v2: extra buffer type 'CPU_REPACK': 430 MiB (355 tensors) repacked, 50 MiB (358 tensors) default: warning\n",
            "cohere_v2: extra buffer type 'AMX': 430 MiB (355 tensors) repacked, 50 MiB (358 tensors) default: warning\n",
            "cohere_v2: 64 matmul weights in the CPU repack buffer: warning\n",
            "cohere_v2: 64 matmul weights in the CPU repack buffer",
        );
        let input = format!(
            "{}{diagnostics}",
            concat!(
                "cohere_v2: encoder 24 x d=768, decoder 4 x d=1024 (8/4 heads), vocab 16384, 14 languages, backend CPU\r\n",
                "cohere_v2: 64 matmul weights in the CPU repack buffer\n",
                "cohere_v2: extra buffer type 'CPU_REPACK': 430 MiB (355 tensors) repacked, 50 MiB (358 tensors) default\r\n",
                "cohere_v2: extra buffer type 'AMX': 430 MiB (355 tensors) repacked, 50 MiB (358 tensors) default\n",
                "cohere_v2: options: direct_conv=0 gqa_broadcast=0 batch=1 batch_beam=0 graph_cache=0 flash=0 cross_f16=0\n",
                "cohere_v2: options: kstep=1 kstep_pipe=0 view_kv=0 kstep_batch=1 step_cache=0 enc_flash=0 fused_glu=0 fused_qkv=0 fused_gate_up=0 metal_q8_0_nsg=default cpu_blas=0\n",
            )
        );
        let mut forwarded = Vec::new();
        forward_diagnostics(&mut input.as_bytes(), &mut forwarded).unwrap();
        assert_eq!(forwarded, diagnostics.as_bytes());
    }

    #[test]
    fn qwen_loader_info_is_filtered_without_hiding_decode_errors() {
        let input = concat!(
            "qwen3_asr: loaded model.gguf  (audio 18 layers, llm 28 layers, vocab 151936)\n",
            "qwen3_asr: layer offload: gpu=[0,10), cpu=[10,28) (CRISPASR_N_GPU_LAYERS=10)\n",
            "qwen3_asr: fused QKV for 28 LLM layers (1024+1024+1024→3072, type=q8_0)\n",
            "qwen3_asr: kv cache 448 MiB (head_dim=128 max_ctx=4096 n_kv=8 n_layers=28)\n",
            "qwen3_asr: loaded warning: missing tensor\n",
            "qwen3_asr: decoder stopped before EOS\n",
        );
        let mut output = Vec::new();
        forward_diagnostics(&mut io::Cursor::new(input), &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "qwen3_asr: loaded warning: missing tensor\nqwen3_asr: decoder stopped before EOS\n"
        );
    }

    #[test]
    fn filtering_preserves_warnings_errors_and_incomplete_or_non_utf8_output() {
        let input = concat!(
            "parakeet: vocab=8192  d_model=1024  n_layers=24  n_heads=8  ff=4096  pred=640  joint=640\n",
            "parakeet: BN folded into conv_dw weights for 24 layers\r\n",
            "parakeet: warning: model may be incompatible\n",
            "parakeet: BN folded into conv_dw weights for 24 layers: warning\n",
            "parakit: error: capture failed\n"
        );
        let mut bytes = input.as_bytes().to_vec();
        bytes.extend_from_slice(b"native error: \xff\npartial diagnostic");
        let mut forwarded = Vec::new();
        forward_diagnostics(&mut bytes.as_slice(), &mut forwarded).unwrap();
        assert_eq!(
            forwarded,
            b"parakeet: warning: model may be incompatible\nparakeet: BN folded into conv_dw weights for 24 layers: warning\nparakit: error: capture failed\nnative error: \xff\npartial diagnostic"
        );
    }

    #[test]
    fn reload_filter_preserves_concurrent_diagnostics_and_restores_stderr() {
        const CHILD: &str = "PARAKIT_STDERR_FILTER_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let closed_terminal = std::env::var(CHILD).unwrap() == "closed";
            #[cfg(target_os = "linux")]
            if closed_terminal {
                crate::test_support::disconnect_test_terminal();
            }
            with_stderr_suppressed(|| {
                StderrWriter(STDERR_FD)
                    .write_all(b"startup noise\n")
                    .unwrap();
            });
            with_loader_info_suppressed(|| {
                let mut native = StderrWriter(STDERR_FD);
                native
                    .write_all(b"parakeet: BN folded into conv_dw ")
                    .unwrap();
                native.write_all(b"weights for 24 layers\n").unwrap();
                std::thread::spawn(|| {
                    for _ in 0..512 {
                        eprintln!("parakit: warning: capture remains active during reload");
                    }
                })
                .join()
                .unwrap();
                native.write_all(b"native error: loader failed\n").unwrap();
            });
            if closed_terminal {
                assert_eq!(
                    StderrWriter(STDERR_FD)
                        .write_all(b"stderr restored\n")
                        .unwrap_err()
                        .raw_os_error(),
                    Some(libc::EIO)
                );
                std::process::exit(0);
            }
            eprintln!("stderr restored");
            return;
        }

        let output = crate::test_support::exact_test_command("daemon::stderr::tests::reload_filter_preserves_concurrent_diagnostics_and_restores_stderr")
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stderr.contains("parakeet:"));
        assert!(!stderr.contains("startup noise"));
        assert_eq!(
            stderr
                .matches("capture remains active during reload")
                .count(),
            512
        );
        assert!(stderr
            .lines()
            .any(|line| line == "native error: loader failed"));
        assert!(stderr.ends_with("stderr restored\n") || stderr.ends_with("stderr restored\r\n"));

        #[cfg(target_os = "linux")]
        {
            let status = crate::test_support::exact_test_command("daemon::stderr::tests::reload_filter_preserves_concurrent_diagnostics_and_restores_stderr")
                .env(CHILD, "closed")
                .output()
                .unwrap()
                .status;
            assert!(
                status.success(),
                "closed-terminal stderr filter exited: {status}"
            );
        }
    }
}
