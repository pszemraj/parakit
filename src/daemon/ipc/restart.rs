//! Serialize stop and restart requests and relaunch from the daemon's original command line.

use super::{CommandOutcome, IpcResponse, IPC_MAX_MESSAGE_SIZE};
use crate::RESTART_PREFLIGHT;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::File;
use std::io::{self, BufRead, BufReader, PipeReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const STANDARD_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(5);
/// A macOS client can be talking to a Metal daemon even in a CPU-only build.
pub(super) const MAX_PREFLIGHT_TIMEOUT: Duration = if cfg!(target_os = "macos") {
    Duration::from_secs(20)
} else {
    STANDARD_PREFLIGHT_TIMEOUT
};
// Only a Metal daemon needs extra time for cold shader compilation.
const PREFLIGHT_TIMEOUT: Duration = if cfg!(feature = "metal") {
    MAX_PREFLIGHT_TIMEOUT
} else {
    STANDARD_PREFLIGHT_TIMEOUT
};
// Allow for JSON escaping when including the diagnostic in the IPC response.
const PREFLIGHT_ERROR_CHARS: usize = 4096;

#[derive(Serialize, Deserialize)]
enum PreflightReply {
    Ready,
    Failed(String),
}

/// Requests that end the current daemon process.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShutdownRequest {
    Stop,
    Restart,
}

/// The original launch and the shutdown request accepted for this process.
pub(super) struct ProcessControl {
    launch: Result<Command>,
    pending: Option<ShutdownRequest>,
    quantizing: bool,
}

impl ProcessControl {
    /// Capture the original command line for a future restart.
    ///
    /// # Returns
    ///
    /// Process control state with no pending shutdown.
    pub(super) fn new() -> Self {
        let (_, args) = crate::launch_args();
        Self {
            launch: replacement_command(std::iter::once(RESTART_PREFLIGHT.into()).chain(args)),
            pending: None,
            quantizing: false,
        }
    }

    /// Record that startup is about to invoke the external quantizer.
    ///
    /// # Returns
    ///
    /// Success once restart is excluded.
    ///
    /// # Errors
    ///
    /// Returns an error if the daemon has already accepted shutdown.
    pub(super) fn begin_quantization(&mut self) -> Result<()> {
        anyhow::ensure!(self.pending.is_none(), "daemon shutdown is already pending");
        self.quantizing = true;
        Ok(())
    }

    /// Record that the external quantizer and its output cleanup have finished.
    pub(super) fn finish_quantization(&mut self) {
        self.quantizing = false;
    }

    /// Return whether an IPC thread has accepted ownership of process teardown.
    ///
    /// # Returns
    ///
    /// True after accepting a stop or restart request.
    pub(super) fn shutdown_accepted(&self) -> bool {
        self.pending.is_some()
    }

    /// Accept one shutdown request and indicate whether to exit after replying.
    ///
    /// # Returns
    ///
    /// The response and whether this request owns shutdown.
    ///
    /// # Errors
    ///
    /// Returns an error if shutdown is in progress or restart is blocked by
    /// active quantization or a failed replacement launch.
    pub(super) fn request(&mut self, request: ShutdownRequest) -> Result<CommandOutcome> {
        match self.pending {
            Some(ShutdownRequest::Stop) if request == ShutdownRequest::Stop => {
                return Ok(CommandOutcome {
                    response: IpcResponse::Ok {
                        message: "stopping".to_string(),
                    },
                    stop_after_response: false,
                });
            }
            Some(ShutdownRequest::Stop) => bail!("daemon is already stopping"),
            Some(ShutdownRequest::Restart) => bail!("daemon is already restarting"),
            None => {}
        }

        let message = match request {
            ShutdownRequest::Stop => "stopping".to_string(),
            ShutdownRequest::Restart => {
                anyhow::ensure!(
                    !self.quantizing,
                    "model quantization is in progress. Retry `parakit restart` when it finishes"
                );
                let command = self.launch.as_mut().map_err(|err| anyhow!("{err:#}"))?;
                let pid = launch_checked(command)?;
                format!("restarting (new daemon PID {pid})")
            }
        };
        self.pending = Some(request);
        Ok(CommandOutcome {
            response: IpcResponse::Ok { message },
            stop_after_response: true,
        })
    }
}

fn launch_checked(command: &mut Command) -> Result<u32> {
    // Use the unused stdin slot for a write-only reply pipe so the replacement
    // can keep the daemon's stdout and stderr without additional OS handles.
    let (reader, writer) = io::pipe().context("create replacement preflight pipe")?;
    let child = command.stdin(Stdio::from(writer)).spawn();
    // Command retains its stdio configuration. Close this copy so a child
    // that exits without replying is observed immediately by the reader.
    command.stdin(Stdio::null());
    let mut child = child.context("launch replacement daemon")?;
    let checked = receive_preflight(reader).and_then(|()| {
        if let Some(status) = child
            .try_wait()
            .context("check replacement daemon process")?
        {
            bail!("replacement daemon exited after its startup checks ({status})");
        }
        Ok(())
    });
    if let Err(err) = checked {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }
    Ok(child.id())
}

fn receive_preflight(pipe: PipeReader) -> Result<()> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("restart-preflight".into())
        .spawn(move || {
            let _ = sender.send(read_preflight(pipe));
        })
        .context("start replacement preflight reader")?;
    match receiver
        .recv_timeout(PREFLIGHT_TIMEOUT)
        .context("replacement daemon did not finish its startup checks")??
    {
        PreflightReply::Ready => Ok(()),
        PreflightReply::Failed(error) => {
            bail!("replacement daemon failed its startup checks: {error}")
        }
    }
}

fn read_preflight(pipe: PipeReader) -> Result<PreflightReply> {
    let mut message = Vec::new();
    BufReader::new(pipe.take(IPC_MAX_MESSAGE_SIZE as u64))
        .read_until(b'\n', &mut message)
        .context("read replacement daemon preflight")?;
    anyhow::ensure!(
        message.ends_with(b"\n"),
        "replacement daemon did not confirm its startup checks"
    );
    serde_json::from_slice(&message).context("invalid replacement daemon preflight reply")
}

/// Report the replacement's configuration and model prerequisite checks.
///
/// # Arguments
///
/// * `error` - The reason the replacement cannot proceed, when present.
///
/// # Returns
///
/// Success once the complete reply has been written to the original daemon.
///
/// # Errors
///
/// Returns an error if the preflight pipe is unavailable or the reply cannot
/// be encoded or sent.
pub(crate) fn report_preflight(error: Option<&anyhow::Error>) -> Result<()> {
    #[cfg(unix)]
    let handle = {
        use std::os::fd::AsFd;
        io::stdin().as_fd().try_clone_to_owned()
    };
    #[cfg(windows)]
    let handle = {
        use std::os::windows::io::AsHandle;
        io::stdin().as_handle().try_clone_to_owned()
    };
    let mut reply_pipe = File::from(handle.context("open replacement daemon preflight pipe")?);
    let reply = match error {
        None => PreflightReply::Ready,
        Some(error) => PreflightReply::Failed(
            format!("{error:#}")
                .chars()
                .take(PREFLIGHT_ERROR_CHARS)
                .collect(),
        ),
    };
    let mut encoded = serde_json::to_vec(&reply).context("encode replacement daemon preflight")?;
    encoded.push(b'\n');
    reply_pipe
        .write_all(&encoded)
        .context("send replacement daemon preflight")
}

fn replacement_command(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Command> {
    // Resolve the path before an upgrade can replace the executable on disk.
    let exe = env::current_exe().context("locate the original daemon executable")?;
    let cwd = env::current_dir().context("read the original daemon working directory")?;
    // A restart can arrive while native model loading has redirected stderr.
    // Capture the launch destination before the IPC endpoint starts.
    #[cfg(unix)]
    let stderr = {
        use std::os::fd::AsFd;
        io::stderr().as_fd().try_clone_to_owned()
    };
    #[cfg(windows)]
    let stderr = {
        use std::os::windows::io::AsHandle;
        io::stderr().as_handle().try_clone_to_owned()
    };
    let mut command = Command::new(exe);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(
            crate::launch_environment()
                .iter()
                .map(|(key, value)| (key, value)),
        )
        .stderr(stderr.map(Stdio::from).unwrap_or_else(|_| Stdio::inherit()))
        .stdin(Stdio::null());

    // The new daemon keeps stdout and stderr but runs in its own process group.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP.0);
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(target_os = "macos", feature = "metal"))]
    #[test]
    fn preflight_accepts_a_reply_after_the_standard_timeout() {
        let (reader, mut writer) = io::pipe().unwrap();
        let reply = thread::spawn(move || {
            thread::sleep(Duration::from_secs(6));
            let mut encoded = serde_json::to_vec(&PreflightReply::Ready).unwrap();
            encoded.push(b'\n');
            writer.write_all(&encoded).unwrap();
        });
        let result = receive_preflight(reader);
        reply.join().unwrap();
        result.unwrap();
    }

    #[test]
    fn replacement_uses_the_original_launch_context() {
        const ROLE: &str = "PARAKIT_TEST_RESTART_LAUNCH";
        const DIRECTORY: &str = "PARAKIT_TEST_RESTART_WORKING_DIRECTORY";
        match env::var(ROLE).as_deref() {
            Ok("replacement") => {
                writeln!(io::stderr(), "replacement diagnostics").unwrap();
                assert_eq!(env::var("OMP_NUM_THREADS").as_deref(), Ok("2"));
                assert!(env::var_os("OMP_WAIT_POLICY").is_none());
                let expected = std::path::PathBuf::from(env::var_os(DIRECTORY).unwrap());
                assert_eq!(
                    env::current_dir().unwrap().canonicalize().unwrap(),
                    expected
                );
                assert!(env::args_os().any(|arg| arg == "--test-threads=1"));
            }
            Ok("daemon") => {
                let _ = crate::launch_environment();
                // Unix environment mutation is unsafe once the test harness
                // has started threads. On all platforms check that the
                // recorded environment is explicitly passed to the child.
                #[cfg(windows)]
                {
                    env::set_var("OMP_NUM_THREADS", "8");
                    env::set_var("OMP_WAIT_POLICY", "PASSIVE");
                }
                let launch = ProcessControl::new().launch.unwrap();
                let mut args = launch.get_args();
                assert_eq!(args.next().unwrap(), RESTART_PREFLIGHT);
                assert!(args.eq(env::args_os().skip(1)));
                // The test harness stands in for the daemon and accepts only its own arguments.
                let mut command = replacement_command(env::args_os().skip(1)).unwrap();
                assert!(command
                    .get_envs()
                    .any(|(key, value)| key == "OMP_NUM_THREADS"
                        && value.is_some_and(|value| value == "2")));
                let cwd = env::current_dir().unwrap();
                env::set_current_dir(cwd.parent().unwrap()).unwrap();
                let status = crate::daemon::stderr::with_stderr_suppressed(|| {
                    command.env(ROLE, "replacement").status().unwrap()
                });
                assert!(status.success(), "{status}");
            }
            _ => {
                let root = crate::test_support::fixture_root("ipc-restart", "launch-context")
                    .canonicalize()
                    .unwrap();
                let result = crate::test_support::exact_test_command(
                    "daemon::ipc::restart::tests::replacement_uses_the_original_launch_context",
                )
                .arg("--test-threads=1")
                .current_dir(&root)
                .env(ROLE, "daemon")
                .env(DIRECTORY, &root)
                .env("OMP_NUM_THREADS", "2")
                .env_remove("OMP_WAIT_POLICY")
                .output()
                .unwrap();
                assert!(result.status.success(), "{result:?}");
                assert!(String::from_utf8_lossy(&result.stderr).contains("replacement diagnostics"));
                std::fs::remove_dir(&root).unwrap();
            }
        }
    }

    #[test]
    fn failed_preflight_leaves_daemon_running_and_stoppable() {
        const REPLY: &str = "PARAKIT_TEST_RESTART_PREFLIGHT_REPLY";
        if let Some(reply) = env::var_os(REPLY) {
            if reply == "invalid" {
                let error = anyhow!("failed to parse replacement config file");
                report_preflight(Some(&error)).unwrap();
            }
            return;
        }

        for (reply, error) in [
            ("invalid", "failed to parse replacement config file"),
            ("none", "did not confirm its startup checks"),
        ] {
            let mut command = crate::test_support::exact_test_command(
                "daemon::ipc::restart::tests::failed_preflight_leaves_daemon_running_and_stoppable",
            );
            command.env(REPLY, reply).stdout(Stdio::null());
            let mut process = ProcessControl {
                launch: Ok(command),
                pending: None,
                quantizing: false,
            };
            let result = process.request(ShutdownRequest::Restart);
            assert!(result.err().unwrap().to_string().contains(error));
            assert!(process.pending.is_none());
            assert!(
                process
                    .request(ShutdownRequest::Stop)
                    .unwrap()
                    .stop_after_response
            );
        }
    }

    #[test]
    fn failed_relaunch_leaves_daemon_running_and_stoppable() {
        let root = crate::test_support::fixture_root("ipc-restart", "missing-exe");
        let mut process = ProcessControl {
            launch: Ok(Command::new(root.join("missing-parakit"))),
            pending: None,
            quantizing: false,
        };

        let restart = process.request(ShutdownRequest::Restart);
        assert_eq!(
            restart.err().unwrap().to_string(),
            "launch replacement daemon"
        );
        assert!(
            process
                .request(ShutdownRequest::Stop)
                .unwrap()
                .stop_after_response
        );
        assert!(
            !process
                .request(ShutdownRequest::Stop)
                .unwrap()
                .stop_after_response
        );
        assert!(process.request(ShutdownRequest::Restart).is_err());
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn quantization_and_restart_exclude_each_other() {
        let mut process = ProcessControl {
            launch: Err(anyhow!("launch would use the replacement path")),
            pending: None,
            quantizing: false,
        };

        process.begin_quantization().unwrap();
        assert!(process
            .request(ShutdownRequest::Restart)
            .err()
            .unwrap()
            .to_string()
            .contains("model quantization is in progress"));
        process.finish_quantization();
        assert_eq!(
            process
                .request(ShutdownRequest::Restart)
                .err()
                .unwrap()
                .to_string(),
            "launch would use the replacement path"
        );

        process.pending = Some(ShutdownRequest::Restart);
        assert!(process.begin_quantization().is_err());
    }
}
