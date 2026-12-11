//! Local control socket for an already-running daemon.

#[cfg(any(unix, target_os = "windows"))]
use anyhow::Context;
use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
#[cfg(any(unix, target_os = "windows"))]
use std::cell::Cell;
use std::collections::VecDeque;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(any(unix, target_os = "windows"))]
use std::sync::Arc;
#[cfg(any(unix, target_os = "windows"))]
use std::thread;
#[cfg(any(unix, target_os = "windows"))]
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

#[cfg(any(unix, target_os = "windows"))]
use super::preflight;
#[cfg(any(unix, target_os = "windows"))]
use super::{
    inject::{FocusSource, PasteMode},
    logging::Logger,
    notifications::Notifier,
    worker::{insert_text, FocusCheck, InsertOutcome},
};

mod client;
mod history;
mod history_picker;
#[cfg(any(unix, target_os = "windows"))]
mod restart;
#[cfg(unix)]
mod unix_socket;
#[cfg(target_os = "windows")]
mod windows_pipe;

#[cfg(any(unix, target_os = "windows"))]
pub(crate) use client::daemon_responsive;
pub(crate) use client::run_client;
pub(crate) use client::run_history;
pub(crate) use restart::report_preflight;
/// Private marker that lets a replacement wait for the original daemon's lock.
pub(crate) const RESTART_ENV: &str = "PARAKIT_RESTART_WAIT_FOR_LOCK";
/// Marker value that requires a reply on the replacement's preflight pipe.
pub(crate) const RESTART_PREFLIGHT: &str = "preflight";
#[cfg(unix)]
use unix_socket::send_command;
#[cfg(unix)]
pub(crate) use unix_socket::spawn_server_impl as spawn_server;
#[cfg(target_os = "windows")]
use windows_pipe::send_command;
#[cfg(target_os = "windows")]
pub(crate) use windows_pipe::spawn_server_impl as spawn_server;

#[cfg(any(unix, target_os = "windows"))]
const IPC_TRANSPORT_TIMEOUT: Duration = Duration::from_millis(750);
/// Response budget for insertion-lock commands. A command can wait behind
/// one complete paste transaction before running its own.
#[cfg(any(unix, target_os = "windows"))]
const IPC_INSERT_RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time stop finalization waits for an in-flight paste transaction.
/// This covers one normal macOS transaction while preserving a forced-exit
/// path if platform insertion code wedges.
#[cfg(any(unix, target_os = "windows"))]
const STOP_INSERTION_WAIT: Duration = Duration::from_secs(5);
/// Maximum accepted local control-protocol message size.
#[cfg(any(unix, target_os = "windows"))]
const IPC_MAX_MESSAGE_SIZE: usize = 64 * 1024;
/// Largest transcript ring whose complete history response stays below the
/// control-protocol message limit, including worst-case JSON escaping.
pub(crate) const MAX_TRANSCRIPT_HISTORY: usize = 100;
const HISTORY_PREVIEW_MAX_CHARS: usize = 72;
#[cfg(any(unix, target_os = "windows"))]
const STOP_RESPONSE_GRACE: Duration = Duration::from_millis(50);
#[cfg(any(unix, target_os = "windows"))]
const STOP_LOCK_POLL: Duration = Duration::from_millis(10);

/// Marker used by both local IPC transports when no daemon endpoint exists.
///
/// Keeping this distinct from other transport failures lets the CLI render a
/// stable, platform-independent message without hiding permission errors,
/// timeouts, truncated responses, or other actionable diagnostics.
#[cfg(any(unix, target_os = "windows"))]
#[derive(Debug)]
struct DaemonNotRunning;

#[cfg(any(unix, target_os = "windows"))]
impl std::fmt::Display for DaemonNotRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("daemon is not running")
    }
}

#[cfg(any(unix, target_os = "windows"))]
impl std::error::Error for DaemonNotRunning {}

/// Default number of transcripts kept in daemon memory when
/// `daemon.transcript_history` is unset.
pub(crate) const DEFAULT_TRANSCRIPT_HISTORY: usize = 10;

/// Command sent by helper subcommands to the running daemon.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IpcCommand {
    /// Return current daemon state.
    Status,
    /// Stop the daemon process.
    Stop,
    /// Start a replacement process and stop the original daemon.
    Restart,
    /// Copy a transcript remembered in memory.
    ///
    /// `index` is 0-based on the wire (0 is the most recent). The CLI number
    /// is 1-based and is converted to this 0-based wire index at the CLI boundary.
    CopyLast { index: usize },
    /// List transcripts remembered in memory, newest first.
    History {
        /// Cap the number of entries returned. `None` returns all of them.
        limit: Option<usize>,
    },
    /// Read one transcript identified by its original daemon session and entry.
    HistoryText { reference: HistoryReference },
    /// Copy the selected transcript without resolving a changing ring index.
    CopyHistory { reference: HistoryReference },
    /// Run the insertion path with caller-supplied text, without microphone use.
    TestPaste { text: String },
}

#[cfg(any(unix, target_os = "windows"))]
impl IpcCommand {
    fn response_timeout(&self) -> Duration {
        match self {
            // Both commands acquire SharedState's process-wide insertion
            // lock. CopyLast itself is quick, but it can queue behind a
            // synchronous paste transaction (including macOS modifier and
            // acknowledgement waits), so it needs the same response budget.
            Self::CopyLast { .. } | Self::CopyHistory { .. } | Self::TestPaste { .. } => {
                IPC_INSERT_RESPONSE_TIMEOUT
            }
            // Replacement preflight plus process creation can outlast the usual
            // transport budget.
            Self::Restart => IPC_INSERT_RESPONSE_TIMEOUT,
            Self::Status | Self::Stop | Self::History { .. } | Self::HistoryText { .. } => {
                IPC_TRANSPORT_TIMEOUT
            }
        }
    }
}

/// Return whether one Windows pipe read can be appended without exceeding
/// the control protocol's message limit.
///
/// `complete == false` means the pipe reported `ERROR_MORE_DATA`, so reaching
/// the limit already proves that the complete message is oversized.
#[cfg(any(target_os = "windows", test))]
fn pipe_message_fits_limit(buffered: usize, chunk_len: usize, complete: bool) -> bool {
    buffered.checked_add(chunk_len).is_some_and(|total| {
        total < IPC_MAX_MESSAGE_SIZE || (complete && total == IPC_MAX_MESSAGE_SIZE)
    })
}

/// Deserialize one control-socket request line as [`IpcCommand`].
///
/// # Errors
///
/// Returns an error when `raw` is not a current command payload.
#[cfg(any(unix, target_os = "windows"))]
fn parse_command(raw: &str) -> Result<IpcCommand> {
    serde_json::from_str(raw).context("invalid control command")
}

/// Response sent by the daemon control socket.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IpcResponse {
    /// Command completed.
    Ok { message: String },
    /// Current daemon state.
    Status {
        phase: String,
        last_transcript_len: Option<usize>,
        /// Package version of the process serving this response; absent on older daemons.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parakit_version: Option<String>,
        /// Cleaner revision compiled into that daemon process.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cleaner_version: Option<u32>,
        /// Extended runtime detail for `status --verbose`. `None` covers the
        /// startup window before
        /// [`SharedState::set_info`] has run. Boxed because `StatusDetail` is
        /// much larger than the other `IpcResponse` variants, and `Status` is
        /// otherwise mostly `None` (serde transparently (de)serializes
        /// `Box<T>` as `T`, so the wire format is unaffected).
        detail: Option<Box<StatusDetail>>,
    },
    /// Transcript history listing, newest first.
    History { entries: Vec<HistoryEntry> },
    /// Complete text of one remembered transcript.
    HistoryText { text: String },
    /// Command failed.
    Err { message: String },
}

/// One remembered transcript, as reported by the `History` command.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct HistoryEntry {
    /// Stable reference for previewing and copying this particular transcript.
    pub(crate) reference: HistoryReference,
    /// Position counting back from the most recent, 1-based to match the
    /// number the user passes to `copy-last`.
    pub(crate) index: usize,
    /// Seconds since the transcript was remembered.
    pub(crate) age_secs: u64,
    /// Transcript length in characters.
    pub(crate) chars: usize,
    /// Single-line, whitespace-collapsed excerpt for display.
    pub(crate) preview: String,
}

/// Identity of one transcript within one daemon lifetime.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct HistoryReference {
    /// Daemon lifetime token; references from previous starts are rejected.
    session: String,
    /// Monotonically assigned entry number within that lifetime.
    entry: u64,
}

/// Extended daemon runtime detail returned by `Status` when
/// [`SharedState::set_info`] has run.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct StatusDetail {
    /// Linux transport preference, separate from the actual per-dictation route.
    pub(crate) insertion_backend: Option<String>,
    /// Live native input-method connection and selection state on Linux.
    pub(crate) ibus: Option<String>,
    /// Absent during startup until the worker publishes initial residency.
    pub(crate) model_status: Option<super::model_lifecycle::ModelStatus>,
    /// Daemon process id.
    pub(crate) pid: u32,
    /// Seconds since the daemon started serving IPC.
    pub(crate) uptime_secs: u64,
    /// Successful dictations completed this session.
    pub(crate) dictation_count: u64,
    /// Selected microphone summary.
    pub(crate) mic: String,
    /// Model file name.
    pub(crate) model: String,
    /// Explicit preset selection, absent for a local model path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) model_preset: Option<String>,
    /// Effective canonical Qwen language, including `auto`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) qwen_language: Option<String>,
    /// Effective per-chunk Qwen generation budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) qwen_max_new_tokens: Option<usize>,
    /// Effective Cohere language code, including `auto`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cohere_language: Option<String>,
    /// Effective Cohere transcript style, `clean` or `verbatim`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cohere_transcript_mode: Option<String>,
    /// Model dtype/size label.
    pub(crate) dtype: String,
    /// Resolved runtime compute device summary.
    pub(crate) device: String,
    /// CrispASR backend label.
    pub(crate) backend: String,
    /// Inference thread count.
    pub(crate) threads: usize,
    /// Paste mode label.
    pub(crate) paste_mode: String,
    /// Whether audio cues are enabled.
    pub(crate) sounds: bool,
    /// Cleaning pipeline state label.
    pub(crate) cleaning: String,
    /// Transcription logging target, when enabled.
    pub(crate) log: Option<String>,
    /// Linux hotkey backend label, when applicable.
    pub(crate) hotkey_backend: Option<String>,
    /// Transcript history depth summary (`"3 of 10"`) or `"disabled"` when
    /// `daemon.transcript_history = 0`.
    pub(crate) history: String,
}

/// Daemon runtime info captured once at startup and exposed through `Status`.
///
/// Set once via [`SharedState::set_info`] after the model, microphone, and
/// insertion backend are all ready. Kept separate from [`StatusDetail`]
/// because it holds process-lifetime values (backend labels, thread counts)
/// as-computed at startup, while `StatusDetail` also carries values that
/// change per query (uptime, dictation count).
#[derive(Debug, Clone)]
pub(crate) struct DaemonInfo {
    /// Daemon process id.
    pub(crate) pid: u32,
    /// Model file name.
    pub(crate) model_name: String,
    /// Explicit preset selection, absent for a local model path.
    pub(crate) model_preset: Option<String>,
    /// Effective canonical Qwen language, including `auto`.
    pub(crate) qwen_language: Option<String>,
    /// Effective per-chunk Qwen generation budget.
    pub(crate) qwen_max_new_tokens: Option<usize>,
    /// Effective Cohere language code, including `auto`.
    pub(crate) cohere_language: Option<String>,
    /// Effective Cohere transcript style, `clean` or `verbatim`.
    pub(crate) cohere_transcript_mode: Option<&'static str>,
    /// Model dtype/size label.
    pub(crate) dtype: String,
    /// Selected microphone summary.
    pub(crate) mic_summary: String,
    /// CrispASR backend label.
    pub(crate) backend: String,
    /// Resolved runtime compute device summary.
    pub(crate) device: String,
    /// Inference thread count.
    pub(crate) threads: usize,
    /// Paste mode label.
    pub(crate) paste_mode: &'static str,
    /// Cleaning pipeline state label (e.g. `"on (12 rules)"` or `"off"`).
    pub(crate) cleaning_summary: String,
    /// Whether audio cues are enabled.
    pub(crate) sounds_on: bool,
    /// Transcription logging target, when enabled.
    pub(crate) log_summary: Option<String>,
    /// Linux hotkey backend label, when applicable.
    pub(crate) hotkey_backend_label: Option<&'static str>,
}

/// Shared in-memory daemon state used by the worker and IPC server.
pub(crate) struct SharedState {
    history_session: String,
    /// Focus provider shared by capture and explicit insertion commands.
    pub(crate) focus_source: parking_lot::RwLock<FocusSource>,
    /// Admission gate shared by capture, queued work, and all insertion paths.
    pub(crate) activity: Arc<super::model_lifecycle::ActivityGate>,
    /// Session lifetime handshake shared by startup, worker, and IPC stop.
    pub(crate) shutdown: super::worker_shutdown::WorkerShutdown,
    #[cfg(any(unix, target_os = "windows"))]
    process: Mutex<restart::ProcessControl>,
    inner: Mutex<StateSnapshot>,
    insertion: Mutex<()>,
    /// Runtime info set once startup completes; `None` until then.
    info: Mutex<Option<DaemonInfo>>,
    /// Instant the daemon started serving IPC, used to compute uptime.
    started_at: Instant,
    /// Count of successful dictations (transcript produced) this session.
    dictation_count: AtomicU64,
    /// Maximum number of transcripts kept in `inner.history`. Immutable for
    /// the life of the daemon process: history depth is read once at
    /// startup from `daemon.transcript_history`.
    history_limit: usize,
}

/// Marks startup while the external model quantizer owns its output file.
#[cfg(any(unix, target_os = "windows"))]
pub(crate) struct StartupQuantization<'a>(&'a Mutex<restart::ProcessControl>);

#[cfg(any(unix, target_os = "windows"))]
impl Drop for StartupQuantization<'_> {
    fn drop(&mut self) {
        self.0.lock().finish_quantization();
    }
}

struct StateSnapshot {
    next_transcript: u64,
    model_status: Option<super::model_lifecycle::ModelStatus>,
    phase: String,
    /// Remembered transcripts, newest first. Never persisted to disk.
    history: VecDeque<TranscriptEntry>,
}

/// One transcript remembered in daemon memory.
struct TranscriptEntry {
    id: u64,
    text: String,
    chars: usize,
    preview: String,
    at: Instant,
    /// Wall-clock timestamp for displayed age and expiration across suspend.
    recorded_at: SystemTime,
}

impl TranscriptEntry {
    /// Age from whichever clock has advanced further, including system suspend.
    fn age_at(&self, monotonic_now: Instant, wall_now: SystemTime) -> Duration {
        monotonic_now.saturating_duration_since(self.at).max(
            wall_now
                .duration_since(self.recorded_at)
                .unwrap_or_default(),
        )
    }
}

impl SharedState {
    /// Create an idle state snapshot with the default transcript history
    /// depth.
    ///
    /// # Returns
    ///
    /// Shared state with no remembered transcripts.
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_history_limit(DEFAULT_TRANSCRIPT_HISTORY)
    }

    /// Create an idle state snapshot that remembers at most `limit`
    /// transcripts.
    ///
    /// # Arguments
    ///
    /// * `limit` - Maximum number of transcripts kept in memory. `0`
    ///   disables `copy-last`, `history`, and prior-dictation context.
    ///
    /// # Returns
    ///
    /// Shared state with no remembered transcripts.
    pub(crate) fn with_history_limit(limit: usize) -> Self {
        Self {
            history_session: history::session_token(),
            focus_source: parking_lot::RwLock::new(FocusSource::default()),
            activity: super::model_lifecycle::ActivityGate::new(),
            shutdown: super::worker_shutdown::WorkerShutdown::default(),
            #[cfg(any(unix, target_os = "windows"))]
            process: Mutex::new(restart::ProcessControl::new()),
            inner: Mutex::new(StateSnapshot {
                next_transcript: 0,
                model_status: None,
                phase: "starting".to_string(),
                history: VecDeque::new(),
            }),
            insertion: Mutex::new(()),
            info: Mutex::new(None),
            started_at: Instant::now(),
            dictation_count: AtomicU64::new(0),
            history_limit: limit,
        }
    }

    /// Update the visible daemon phase.
    pub(crate) fn set_phase(&self, phase: impl Into<String>) {
        self.inner.lock().phase = phase.into();
    }

    /// Exclude a daemon restart until the external model quantizer finishes.
    ///
    /// # Returns
    ///
    /// A guard that makes restart available again when dropped.
    ///
    /// # Errors
    ///
    /// Returns an error if the daemon has already accepted shutdown.
    #[cfg(any(unix, target_os = "windows"))]
    pub(crate) fn begin_quantization(&self) -> Result<StartupQuantization<'_>> {
        self.process.lock().begin_quantization()?;
        Ok(StartupQuantization(&self.process))
    }

    /// Check whether an IPC thread owns process teardown during startup.
    ///
    /// # Returns
    ///
    /// True after accepting a stop or restart request.
    #[cfg(any(unix, target_os = "windows"))]
    pub(crate) fn shutdown_accepted(&self) -> bool {
        self.process.lock().shutdown_accepted()
    }

    /// Publish session residency without changing history or daemon phase.
    pub(crate) fn set_model_status(&self, status: super::model_lifecycle::ModelStatus) {
        self.inner.lock().model_status = Some(status);
    }

    /// Read residency without extending the idle interval or loading the model.
    ///
    /// # Returns
    ///
    /// The most recent worker snapshot, or none before worker startup.
    pub(crate) fn model_status(&self) -> Option<super::model_lifecycle::ModelStatus> {
        self.inner.lock().model_status.clone()
    }

    /// Refresh device details after a reload (auto mode may select a new device).
    ///
    /// # Arguments
    ///
    /// * `backend` - Model backend reported by the new session.
    /// * `device` - Device summary computed during reload.
    pub(crate) fn update_engine_info(&self, backend: &str, device: String) {
        if let Some(info) = self.info.lock().as_mut() {
            info.backend = backend.to_string();
            info.device = device;
        }
    }

    /// Remember a transcript in memory, evicting the oldest entry once
    /// `history_limit` is exceeded. No-op when `history_limit` is 0.
    pub(crate) fn remember_transcript(&self, text: String) {
        if self.history_limit == 0 {
            return;
        }
        let chars = text.chars().count();
        let preview = preview_text(&text);
        let mut inner = self.inner.lock();
        let id = inner.next_transcript;
        inner.next_transcript += 1;
        inner.history.push_front(TranscriptEntry {
            id,
            text,
            chars,
            preview,
            at: Instant::now(),
            recorded_at: SystemTime::now(),
        });
        inner.history.truncate(self.history_limit);
    }

    /// Store daemon runtime info, making it visible to subsequent `Status`
    /// queries. Called once, after startup finishes resolving the model,
    /// microphone, and insertion backend.
    pub(crate) fn set_info(&self, info: DaemonInfo) {
        *self.info.lock() = Some(info);
    }

    /// Record one successful dictation (a non-empty transcript was
    /// produced). Called once per transcription success, not once per
    /// insertion attempt.
    pub(crate) fn record_dictation(&self) {
        self.dictation_count.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(any(unix, target_os = "windows", test))]
    fn status(&self) -> IpcResponse {
        let inner = self.inner.lock();
        let detail = self
            .info
            .lock()
            .as_ref()
            .map(|info| StatusDetail {
                insertion_backend: {
                    #[cfg(target_os = "linux")]
                    {
                        Some(self.focus_source.read().backend.label().to_owned())
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        None
                    }
                },
                ibus: {
                    #[cfg(target_os = "linux")]
                    {
                        self.focus_source.read().client.as_ref().map(|client| {
                            let status = client.status();
                            format!(
                                "{}; connected={}, helper={}, ready={}",
                                status.detail,
                                status.connected,
                                status.helper_connected,
                                status.ready
                            )
                        })
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        None
                    }
                },
                model_status: inner.model_status.clone(),
                pid: info.pid,
                uptime_secs: self.started_at.elapsed().as_secs(),
                dictation_count: self.dictation_count.load(Ordering::Relaxed),
                mic: info.mic_summary.clone(),
                model: info.model_name.clone(),
                model_preset: info.model_preset.clone(),
                qwen_language: info.qwen_language.clone(),
                qwen_max_new_tokens: info.qwen_max_new_tokens,
                cohere_language: info.cohere_language.clone(),
                cohere_transcript_mode: info.cohere_transcript_mode.map(str::to_owned),
                dtype: info.dtype.clone(),
                device: info.device.clone(),
                backend: info.backend.clone(),
                threads: info.threads,
                paste_mode: info.paste_mode.to_string(),
                sounds: info.sounds_on,
                cleaning: info.cleaning_summary.clone(),
                log: info.log_summary.clone(),
                hotkey_backend: info.hotkey_backend_label.map(str::to_string),
                history: self.history_label(inner.history.len()),
            })
            .map(Box::new);
        IpcResponse::Status {
            phase: inner.phase.clone(),
            last_transcript_len: inner.history.front().map(|entry| entry.text.len()),
            parakit_version: Some(parakit::build_info::PACKAGE_VERSION.to_owned()),
            cleaner_version: Some(parakit::rules::CLEANER_VERSION),
            detail,
        }
    }

    /// Summarize remembered transcript count against `history_limit` for
    /// `StatusDetail::history`.
    ///
    /// # Returns
    ///
    /// `"disabled"` when `history_limit` is 0, otherwise `"{len} of
    /// {history_limit}"`.
    #[cfg(any(unix, target_os = "windows", test))]
    fn history_label(&self, history_len: usize) -> String {
        if self.history_limit == 0 {
            "disabled".to_string()
        } else {
            format!("{history_len} of {}", self.history_limit)
        }
    }

    /// Fail when transcript history is turned off, so `history` reports the
    /// same reason as `copy-last` instead of looking like an empty session.
    ///
    /// # Errors
    ///
    /// Returns an error when `history_limit` is 0.
    #[cfg(any(unix, target_os = "windows"))]
    fn ensure_history_enabled(&self) -> Result<()> {
        if self.history_limit == 0 {
            bail!("transcript history is disabled (daemon.transcript_history = 0)");
        }
        Ok(())
    }

    /// Resolve a transcript by 0-based wire index, honoring the
    /// history-disabled / empty / out-of-range errors in that priority
    /// order.
    ///
    /// # Returns
    ///
    /// A copy of the selected transcript.
    ///
    /// # Panics
    ///
    /// Does not panic: the index is checked while holding the history lock.
    ///
    /// # Errors
    ///
    /// Returns an error when `history_limit` is 0, no transcript has been
    /// remembered yet, or `index` is past the end of what is remembered.
    #[cfg(any(unix, target_os = "windows"))]
    pub(crate) fn resolve_transcript(&self, index: usize) -> Result<String> {
        self.ensure_history_enabled()?;
        let inner = self.inner.lock();
        let count = inner.history.len();
        if count == 0 {
            bail!("no transcript has been captured in this daemon session");
        }
        if index >= count {
            let noun = if count == 1 {
                "transcript"
            } else {
                "transcripts"
            };
            bail!("only {count} {noun} remembered in this daemon session");
        }
        Ok(inner.history[index].text.clone())
    }

    /// Snapshot remembered transcripts, newest first, for the `History`
    /// command.
    ///
    /// # Arguments
    ///
    /// * `limit` - Cap on the number of entries returned. `None` returns
    ///   every remembered transcript.
    ///
    /// # Returns
    ///
    /// Entries with 1-based `index` counting back from the most recent.
    #[cfg(any(unix, target_os = "windows", test))]
    fn history_snapshot(&self, limit: Option<usize>) -> Vec<HistoryEntry> {
        self.history_snapshot_at(limit, Instant::now(), SystemTime::now())
    }

    /// Snapshot history using supplied clocks for deterministic age calculations.
    #[cfg(any(unix, target_os = "windows", test))]
    fn history_snapshot_at(
        &self,
        limit: Option<usize>,
        monotonic_now: Instant,
        wall_now: SystemTime,
    ) -> Vec<HistoryEntry> {
        let inner = self.inner.lock();
        inner
            .history
            .iter()
            .enumerate()
            .take(limit.unwrap_or(usize::MAX))
            .map(|(position, entry)| HistoryEntry {
                reference: HistoryReference {
                    session: self.history_session.clone(),
                    entry: entry.id,
                },
                index: position + 1,
                age_secs: entry.age_at(monotonic_now, wall_now).as_secs(),
                chars: entry.chars,
                preview: entry.preview.clone(),
            })
            .collect()
    }

    /// Run a clipboard/insertion transaction while excluding worker and IPC
    /// paste/copy paths.
    ///
    /// Clipboard staging plus a synthetic paste chord must be serialized
    /// process-wide. Otherwise `copy-last` or `test-paste` can race the
    /// worker clipboard transaction and paste or copy the wrong text.
    ///
    /// # Returns
    ///
    /// The closure result.
    pub(crate) fn with_insertion_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        let _activity = self.activity.begin();
        let _guard = self.insertion.lock();
        f()
    }
}

/// Running control socket server.
#[cfg(any(unix, target_os = "windows"))]
pub(crate) struct IpcServer {
    #[cfg(unix)]
    path: PathBuf,
    _thread: JoinHandle<()>,
}

#[cfg(unix)]
impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Format the stable second status line, distinguishing disabled history from
/// an enabled history that simply has no transcript yet.
fn last_transcript_summary(
    last_transcript_len: Option<usize>,
    detail: Option<&StatusDetail>,
) -> String {
    match last_transcript_len {
        Some(len) => format!("{len} bytes"),
        None if detail.is_some_and(|detail| detail.history == "disabled") => {
            "history disabled".to_string()
        }
        None => "none".to_string(),
    }
}

/// Collapse a transcript into a single-line preview for `history` output.
///
/// # Returns
///
/// The transcript with every run of whitespace (including newlines)
/// collapsed to a single space and trimmed, truncated on a char boundary
/// to 72 characters with a trailing `…` when truncation occurred.
fn preview_text(text: &str) -> String {
    let mut chars = text
        .split_whitespace()
        .flat_map(|word| std::iter::once(' ').chain(word.chars()))
        .skip(1);
    let mut preview: String = chars.by_ref().take(HISTORY_PREVIEW_MAX_CHARS).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

#[cfg(any(unix, target_os = "windows"))]
struct CommandOutcome {
    response: IpcResponse,
    stop_after_response: bool,
}

/// Human-readable reference to a 0-based wire history index, used in
/// `copy-last` success messages.
///
/// # Returns
///
/// `"last transcript"` for index 0 (byte-identical to the pre-history
/// wording), otherwise `"transcript {index + 1}"` (1-based, matching the
/// CLI's `N` argument).
#[cfg(any(unix, target_os = "windows"))]
fn history_ref_label(index: usize) -> String {
    if index == 0 {
        "last transcript".to_string()
    } else {
        format!("transcript {}", index + 1)
    }
}

#[cfg(any(unix, target_os = "windows"))]
fn handle_command(
    command: IpcCommand,
    state: Arc<SharedState>,
    paste_mode: PasteMode,
    keep_transcript_clipboard: bool,
    log: &Logger,
    notifier: &Notifier,
) -> Result<CommandOutcome> {
    let response = match command {
        IpcCommand::Status => state.status(),
        IpcCommand::Stop | IpcCommand::Restart => {
            let request = match command {
                IpcCommand::Stop => restart::ShutdownRequest::Stop,
                _ => restart::ShutdownRequest::Restart,
            };
            // A concurrent restart may be waiting on the replacement's checks.
            // Respond before the stop client's normal transport timeout.
            return state
                .process
                .try_lock()
                .context("another shutdown request is in progress; try again")?
                .request(request);
        }
        IpcCommand::CopyLast { index } => {
            state.with_insertion_lock(|| {
                let text = state.resolve_transcript(index)?;
                copy_text(&text)
            })?;
            IpcResponse::Ok {
                message: format!("copied {}", history_ref_label(index)),
            }
        }
        IpcCommand::History { limit } => {
            state.ensure_history_enabled()?;
            IpcResponse::History {
                entries: state.history_snapshot(limit),
            }
        }
        IpcCommand::HistoryText { reference } => history::text_response(&state, &reference)?,
        IpcCommand::CopyHistory { reference } => {
            history::copy_selected(&state, &reference, copy_text)?;
            IpcResponse::Ok {
                message: "copied selected transcript".to_string(),
            }
        }
        IpcCommand::TestPaste { text } => {
            let result = state.with_insertion_lock(|| {
                paste_text(
                    &text,
                    paste_mode,
                    keep_transcript_clipboard,
                    &state.focus_source.read(),
                    log,
                    notifier,
                )
            })?;
            IpcResponse::Ok {
                message: match result {
                    #[cfg(target_os = "linux")]
                    InsertOutcome::Submitted => "native submission sent",
                    #[cfg(target_os = "linux")]
                    InsertOutcome::Uncertain => "native delivery uncertain",
                    InsertOutcome::Pasted => "test paste sent",
                    InsertOutcome::PastedUnverified => "test paste sent (insertion unconfirmed)",
                    InsertOutcome::CopiedOnly => "test text copied",
                    InsertOutcome::Blocked => "test paste blocked",
                    InsertOutcome::Skipped => "test paste skipped",
                }
                .to_string(),
            }
        }
    };
    Ok(CommandOutcome {
        response,
        stop_after_response: false,
    })
}

#[cfg(any(unix, target_os = "windows"))]
fn client_command_outcome(
    command: Result<IpcCommand>,
    state: &Arc<SharedState>,
    paste_mode: PasteMode,
    keep_transcript_clipboard: bool,
    log: &Logger,
    notifier: &Notifier,
) -> CommandOutcome {
    match command.and_then(|command| {
        handle_command(
            command,
            Arc::clone(state),
            paste_mode,
            keep_transcript_clipboard,
            log,
            notifier,
        )
    }) {
        Ok(outcome) => outcome,
        Err(err) => CommandOutcome {
            response: IpcResponse::Err {
                message: format!("{err:#}"),
            },
            stop_after_response: false,
        },
    }
}

#[cfg(any(unix, target_os = "windows"))]
fn finish_stop_after_response<R>(
    state: &SharedState,
    cleanup_path: Option<std::path::PathBuf>,
    terminate: impl FnOnce(bool) -> R,
) -> R {
    finish_stop_after_response_with_wait(state, cleanup_path, STOP_INSERTION_WAIT, terminate)
}

#[cfg(any(unix, target_os = "windows"))]
fn finish_stop_after_response_with_wait<R>(
    state: &SharedState,
    cleanup_path: Option<std::path::PathBuf>,
    insertion_wait: Duration,
    terminate: impl FnOnce(bool) -> R,
) -> R {
    // A response has already been written, so waiting here does not consume
    // the client's transport timeout. Holding the lock through termination
    // lets an in-flight paste release every synthetic modifier and prevents a
    // new paste from starting during the response grace period. A wedged
    // insertion must not prevent the stop command from terminating the daemon.
    // Wait before taking insertion: the worker may need that lock to finish.
    // In particular, Metal's static device teardown requires all live session
    // buffers to be released, which process::exit alone cannot do on a worker.
    let started = Instant::now();
    let worker_finished = state
        .shutdown
        .request_and_wait(&state.activity, insertion_wait);
    let insertion_guard = state
        .insertion
        .try_lock_for(insertion_wait.saturating_sub(started.elapsed()));
    if insertion_guard.is_some() {
        thread::sleep(STOP_RESPONSE_GRACE);
    }
    if let Some(path) = cleanup_path {
        let _ = std::fs::remove_file(path);
    }
    terminate(worker_finished && insertion_guard.is_some())
}

#[cfg(any(unix, target_os = "windows"))]
fn terminate_daemon(graceful: bool) -> ! {
    super::worker_shutdown::terminate_process(0, graceful)
}

#[cfg(any(unix, target_os = "windows"))]
fn paste_text(
    text: &str,
    paste_mode: PasteMode,
    keep_transcript_clipboard: bool,
    focus_source: &FocusSource,
    log: &Logger,
    notifier: &Notifier,
) -> Result<InsertOutcome> {
    let focus = focus_source.capture().ok();
    let mut injector = None;
    let focus_verification = Cell::new("not_applicable");
    let focus_check = FocusCheck {
        snapshot: focus.as_ref(),
        verification: &focus_verification,
    };
    insert_text(
        &mut injector,
        text,
        paste_mode,
        keep_transcript_clipboard,
        focus_check,
        (log, notifier),
    )
    .map(|report| report.outcome)
    .context("could not send paste command")
}

#[cfg(any(unix, target_os = "windows"))]
fn copy_text(text: &str) -> Result<()> {
    let mut injector = super::inject::Injector::new().context("could not initialize clipboard")?;
    injector.copy_text(text)
}

#[cfg(test)]
#[path = "ipc_tests.rs"]
mod tests;
