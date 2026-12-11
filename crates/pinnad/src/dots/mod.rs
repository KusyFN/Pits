//! ChatGPT Dots calls through a dotdot bridge (ADR 0050).
//!
//! The pieces, in the order a call goes through them:
//!
//! - [`Dots`], in `Shared`: the microphone tap the capture loop feeds, the settings from
//!   `dots.toml`, the state the dashboard reads, and the command queue.
//! - The Brain decides when a press or a wake word is for ChatGPT Dots
//!   (`voice/dots.rs`) and sends a [`Command`]. It never touches the socket.
//! - [`task::run`] owns the link: the socket, the call's rules (`pinna_dots::Session`),
//!   the microphone subscription and the live lane. It tells the Brain what changed with
//!   `Input::Dots` so that the ring and the tones follow.
//! - [`api`] serves `DotsService` to the dashboard.
//!
//! None of it runs while ChatGPT Dots is off, and nothing here touches Home Assistant mode
//! or standalone mode: a wake word or a press that isn't routed here goes where it always
//! went.

pub mod api;
pub mod config;
pub mod link;
pub mod task;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use pinna_dots::{Phase, TriggerSource};
use tokio::sync::{mpsc, oneshot, watch};

use crate::call::tap::CallTap;
use crate::store::Store;
use config::{DotsFile, Edit, FILE_MODE, FILE_NAME, Refusal};

/// Commands waiting for the task. A full queue drops the command: the owner presses again.
const COMMAND_QUEUE: usize = 16;

#[derive(Debug)]
pub enum Command {
    /// Start a call (wake word, Action, dashboard).
    Start(TriggerSource),
    /// End the call in progress.
    Stop,
    /// The microphones were turned off or on.
    Mute(bool),
    /// Check the link and measure a round trip.
    Test(oneshot::Sender<TestResult>),
}

/// What the task tells the Brain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    Phase(Phase),
    /// A call ended; `failed` when the owner should hear the error tone.
    Ended {
        reason: String,
        failed: bool,
    },
    /// Something failed outside a call, for example a start that never connected.
    Failed(ErrorKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Off,
    Connecting,
    Connected,
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    LoginNeeded,
    Unreachable,
    TokenRejected,
    Bridge,
    Settings,
}

impl From<pinna_dots::FailureKind> for ErrorKind {
    fn from(k: pinna_dots::FailureKind) -> Self {
        match k {
            pinna_dots::FailureKind::LoginNeeded => Self::LoginNeeded,
            pinna_dots::FailureKind::Unreachable => Self::Unreachable,
            pinna_dots::FailureKind::TokenRejected => Self::TokenRejected,
            pinna_dots::FailureKind::Bridge => Self::Bridge,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastError {
    pub kind: ErrorKind,
    pub code: String,
    pub message: String,
    pub at: SystemTime,
}

/// What the dashboard shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub link: Link,
    pub phase: Phase,
    pub backend: String,
    pub last_connected: Option<SystemTime>,
    pub retry_at: Option<Instant>,
    pub call_since: Option<SystemTime>,
    pub last_error: Option<LastError>,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            link: Link::Off,
            phase: Phase::Idle,
            backend: String::new(),
            last_connected: None,
            retry_at: None,
            call_since: None,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestResult {
    Ok { backend: String, round_trip_ms: u32 },
    Failed(LastError),
}

pub struct Dots {
    /// The microphone after the echo canceller, before the AGC, at the board's fixed gain:
    /// the tap a call between satellites uses (ADR 0037), a separate one so the two never
    /// take each other's subscriber.
    pub tap: CallTap,
    settings: watch::Sender<DotsFile>,
    store: Store<DotsFile>,
    /// Serializes edits: read, check, save, publish.
    edits: Mutex<()>,
    status: watch::Sender<Status>,
    commands: mpsc::Sender<Command>,
    receiver: Mutex<Option<mpsc::Receiver<Command>>>,
    /// The microphones are off; the task reads it when it starts.
    muted: AtomicBool,
}

impl Dots {
    /// Loads `dots.toml` beside `settings_file`. `gain_db` is the board's fixed
    /// microphone gain for calls.
    pub fn open(settings_file: &Path, gain_db: f32) -> Dots {
        let path = settings_file.with_file_name(FILE_NAME);
        let (store, file, _) = Store::load(&path, FILE_MODE, DotsFile::default());
        Self::with_store(store, file, gain_db)
    }

    fn with_store(store: Store<DotsFile>, file: DotsFile, gain_db: f32) -> Dots {
        let (commands, receiver) = mpsc::channel(COMMAND_QUEUE);
        Dots {
            tap: CallTap::new(gain_db),
            settings: watch::Sender::new(file),
            store,
            edits: Mutex::new(()),
            status: watch::Sender::new(Status::default()),
            commands,
            receiver: Mutex::new(Some(receiver)),
            muted: AtomicBool::new(false),
        }
    }

    pub fn settings(&self) -> DotsFile {
        self.settings.borrow().clone()
    }

    pub fn subscribe_settings(&self) -> watch::Receiver<DotsFile> {
        self.settings.subscribe()
    }

    /// Checks, saves and applies an edit. The file is written before the change applies:
    /// a failed save changes nothing.
    pub fn edit(&self, edit: Edit) -> Result<DotsFile, EditError> {
        let _one_at_a_time = self.edits.lock().unwrap_or_else(PoisonError::into_inner);
        let next = self
            .settings
            .borrow()
            .apply(edit)
            .map_err(EditError::Refused)?;
        self.store.try_save(&next).map_err(EditError::NotSaved)?;
        tracing::info!(
            enabled = next.enabled,
            wake_word = %next.wake_word,
            action_button = next.action_button,
            "dots: settings saved"
        );
        self.settings.send_replace(next.clone());
        Ok(next)
    }

    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }

    pub(crate) fn publish(&self, status: Status) {
        self.status.send_if_modified(|s| {
            let changed = *s != status;
            *s = status;
            changed
        });
    }

    /// Queues a command for the task. Returns false when the queue is full or the task
    /// isn't running.
    pub fn send(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }

    pub fn set_muted(&self, muted: bool) {
        if self.muted.swap(muted, Ordering::SeqCst) != muted {
            self.send(Command::Mute(muted));
        }
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }

    /// A call is in progress or being opened.
    pub fn in_call(&self) -> bool {
        self.status.borrow().phase.in_call()
    }

    /// Whether the wake word `id` is ChatGPT Dots's.
    pub fn routes_wake_word(&self, id: &str) -> bool {
        self.settings.borrow().routes_wake_word(id)
    }

    /// Whether a free press of Action starts a call.
    pub fn takes_action_press(&self) -> bool {
        let s = self.settings.borrow();
        s.enabled && s.action_button
    }

    pub(crate) fn take_receiver(&self) -> Option<mpsc::Receiver<Command>> {
        self.receiver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Default for Dots {
    /// Off, with nowhere to save: for `Shared::default()` in tests and on a computer
    /// without a settings directory.
    fn default() -> Self {
        let store = Store::new(Path::new("/nonexistent/dots.toml"), FILE_MODE);
        Self::with_store(store, DotsFile::default(), 0.0)
    }
}

#[derive(Debug)]
pub enum EditError {
    Refused(Refusal),
    NotSaved(std::io::Error),
}

pub fn unix_ms(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
