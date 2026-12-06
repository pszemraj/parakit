//! Serialize stop and restart requests and relaunch from the daemon's original command line.

use super::{CommandOutcome, IpcResponse, RESTART_ENV};
use anyhow::{anyhow, bail, Context, Result};
use std::env;
use std::process::{Command, Stdio};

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
        Self {
            launch: replacement_command(),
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
                let child = self
                    .launch
                    .as_mut()
                    .map_err(|err| anyhow!("{err:#}"))?
                    .spawn()
                    .context("launch replacement daemon")?;
                format!("restarting (new daemon PID {})", child.id())
            }
        };
        self.pending = Some(request);
        Ok(CommandOutcome {
            response: IpcResponse::Ok { message },
            stop_after_response: true,
        })
    }
}

fn replacement_command() -> Result<Command> {
    // Resolve the path before an upgrade can replace the executable on disk.
    let exe = env::current_exe().context("locate the original daemon executable")?;
    let cwd = env::current_dir().context("read the original daemon working directory")?;
    let mut command = Command::new(exe);
    command
        .args(env::args_os().skip(1))
        .current_dir(cwd)
        .env_clear()
        .envs(
            crate::launch_environment()
                .iter()
                .map(|(key, value)| (key, value)),
        )
        .env(RESTART_ENV, "1")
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

    #[cfg(windows)]
    #[test]
    fn replacement_uses_the_original_environment() {
        const ROLE: &str = "PARAKIT_TEST_RESTART_ENVIRONMENT";
        match env::var(ROLE).as_deref() {
            Ok("replacement") => {
                assert_eq!(env::var("OMP_NUM_THREADS").as_deref(), Ok("2"));
                assert!(env::var_os("OMP_WAIT_POLICY").is_none());
                assert_eq!(env::var(RESTART_ENV).as_deref(), Ok("1"));
            }
            Ok("daemon") => {
                let _ = crate::launch_environment();
                env::set_var("OMP_NUM_THREADS", "8");
                env::set_var("OMP_WAIT_POLICY", "PASSIVE");
                let result = replacement_command()
                    .unwrap()
                    .env(ROLE, "replacement")
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
            }
            _ => {
                let result = crate::test_support::exact_test_command(
                    "daemon::ipc::restart::tests::replacement_uses_the_original_environment",
                )
                .env(ROLE, "daemon")
                .env("OMP_NUM_THREADS", "2")
                .env_remove("OMP_WAIT_POLICY")
                .output()
                .unwrap();
                assert!(result.status.success(), "{result:?}");
            }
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
