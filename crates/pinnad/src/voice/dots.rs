//! The Brain's side of ChatGPT Dots calls (ADR 0050): whether a call may start, the ring
//! and the tones while one runs, and keeping the other voice paths out of its way. The
//! connection task (`crate::dots::task`) does the call itself.
//!
//! Every start goes through [`Brain::dots_start`]: the wake word, a press of Action and the
//! dashboard alike, so they refuse for the same reasons. From the moment a start is asked
//! for until the task reports the call's end, the call is *busy* ([`Brain::dots_busy`]):
//! requests, calls between satellites, calibration and enrollment wait, and a wake word
//! does nothing. The claim covers the gap before the task's first report, when the
//! dashboard's status doesn't show the call yet.
//!
//! The ring uses the phases the owner already knows: Thinking while the call opens,
//! Listening while the Dot listens, Speaking while it speaks, Muted and Error as always.
//! A call that opens plays the call-connected tone, a call that ends the call-ended tone,
//! as calls between satellites do (ADR 0037).

use std::sync::Arc;
use std::time::{Duration, Instant};

use pinna_audio::{Pcm, Speaker, tone};
use pinna_dots::{Phase as DotsPhase, TriggerSource};
use pinna_hal::anim::Effect;

use super::{Brain, Phase};
use crate::dots::{Note, StartError};

/// How long a start holds the satellite without word from the task. The task answers a
/// start within the session's start timeout (20 s) with a phase, an end or a drop; past
/// this, a lost task can't keep the satellite busy.
const START_CLAIM: Duration = Duration::from_secs(30);

// The task drops a start older than START_REQUEST_TTL, so no call opens after the claim
// lapsed: a start it takes in time shows as a call in its status before the claim ends.
const _: () = assert!(START_CLAIM.as_secs() > crate::dots::START_REQUEST_TTL.as_secs());

/// Why a call can't start now. Each says what to do, for the dashboard and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DotsRefusal {
    Off,
    Muted,
    InCall,
    Alarm,
    Request,
    SatelliteCall,
    /// Calibration, enrollment, a recording or the baby monitor holds the microphones.
    MicrophonesInUse,
    TaskBusy,
}

impl DotsRefusal {
    pub(crate) fn sentence(self) -> &'static str {
        match self {
            Self::Off => "Turn ChatGPT Dots on and enter the bridge's address and token first.",
            Self::Muted => "The microphones are off. Turn them on to start a call.",
            Self::InCall => "A ChatGPT Dots call is already open.",
            Self::Alarm => "An alarm is ringing. Stop it first.",
            Self::Request => "The satellite is answering a request. Try again when it's done.",
            Self::SatelliteCall => "A call with another satellite is open. End it first.",
            Self::MicrophonesInUse => {
                "The microphones are in use by calibration, an enrollment, a recording or the \
                 baby monitor. Try again when it's done."
            }
            Self::TaskBusy => "The satellite is busy. Try again in a moment.",
        }
    }
}

impl Brain {
    /// A ChatGPT Dots call is open, opening, or was asked for and not answered yet.
    pub(crate) fn dots_busy(&self) -> bool {
        self.shared.dots.in_call()
            || self
                .dots_claim
                .is_some_and(|since| since.elapsed() < START_CLAIM)
    }

    /// Why a call can't start now, in the order the owner should fix them.
    fn dots_refusal(&self) -> Option<DotsRefusal> {
        if self.shared.dots.settings().link().is_none() {
            Some(DotsRefusal::Off)
        } else if self.muted() {
            Some(DotsRefusal::Muted)
        } else if self.dots_busy() {
            Some(DotsRefusal::InCall)
        } else if self.ringing.is_some() {
            Some(DotsRefusal::Alarm)
        } else if self.phase != Phase::Idle || self.pending.is_some() || self.local.run.is_some() {
            Some(DotsRefusal::Request)
        } else if self.call.is_busy() {
            Some(DotsRefusal::SatelliteCall)
        } else if self.calibration.is_some()
            || self.recording.is_some()
            || self.presence.is_some()
            || self.baby_monitor_busy()
        {
            Some(DotsRefusal::MicrophonesInUse)
        } else {
            None
        }
    }

    /// Starts a call, for any trigger, or says why not. The one place a call starts.
    pub(crate) fn dots_start(&mut self, source: TriggerSource) -> Result<(), DotsRefusal> {
        if let Some(why) = self.dots_refusal() {
            tracing::info!(?source, "ChatGPT Dots: no call: {}", why.sentence());
            return Err(why);
        }
        match self.shared.dots.start(source) {
            Ok(()) => {
                tracing::info!(?source, "ChatGPT Dots: starting a call");
                self.dots_claim = Some(Instant::now());
                self.refresh();
                Ok(())
            }
            Err(e @ (StartError::QueueFull | StartError::Stopped)) => {
                tracing::warn!(?source, "ChatGPT Dots: the start wasn't queued: {e:?}");
                Err(DotsRefusal::TaskBusy)
            }
        }
    }

    /// Ends the call, or cancels a start that hasn't opened yet. Never lost: the task acts
    /// on it however full its queue is.
    pub(crate) fn dots_stop(&mut self, why: &str) {
        if !self.dots_busy() {
            return;
        }
        tracing::info!("ChatGPT Dots call ended: {why}");
        self.shared.dots.stop();
        // A start still in the queue is cancelled and gets no end report: release now.
        self.dots_claim = None;
        self.refresh();
    }

    /// Takes the wake word `id` when it is ChatGPT Dots's, or when a call is busy.
    /// Returns false to leave it to the usual path, which also stops a ringing alarm.
    pub(super) fn dots_takes_wake(&mut self, id: &str) -> bool {
        let dots = Arc::clone(&self.shared.dots);
        if self.dots_busy() {
            // The Dot hears the owner through the open call: a wake word means nothing.
            tracing::info!("wake word {id:?} ignored during a ChatGPT Dots call");
            return true;
        }
        if !dots.routes_wake_word(id) || self.ringing.is_some() || self.calibration.is_some() {
            return false;
        }
        if !self.wake_armed() {
            tracing::info!("wake word {id:?} for ChatGPT Dots ignored: the satellite is busy");
            return true;
        }
        crate::timeline::event(crate::timeline::EventKind::Wake, "ChatGPT Dots");
        if let Err(why) = self.dots_start(TriggerSource::WakeWord) {
            // While muted no wake word fires; any other refusal is worth the error tone.
            if why != DotsRefusal::Muted {
                self.error_feedback(why.sentence());
            }
        }
        true
    }

    /// An Action press while a call is busy ends it, whatever the Action switch says.
    pub(super) fn dots_press(&mut self) -> bool {
        if !self.dots_busy() {
            return false;
        }
        self.dots_stop("Action");
        true
    }

    /// A press with nothing else to do starts a call, when the owner chose that. A refusal
    /// for the microphones being off leaves the press to the usual path (the red flash).
    pub(super) fn dots_free_press(&mut self) -> bool {
        if !self.shared.dots.takes_action_press() {
            return false;
        }
        match self.dots_start(TriggerSource::Button) {
            Ok(()) => true,
            Err(DotsRefusal::Muted) => false,
            Err(why) => {
                self.error_feedback(why.sentence());
                true
            }
        }
    }

    pub(super) fn dots_note(&mut self, note: Note) {
        match note {
            Note::Phase(DotsPhase::Connecting) => {
                // The live lane plays at the reply volume, as a call between satellites.
                if let Some(s) = &self.speaker {
                    s.live().set_gain(self.dots_live_gain(s));
                }
            }
            Note::Phase(DotsPhase::Listening) if !self.dots_connected_tone_played => {
                self.dots_connected_tone_played = true;
                self.dots_clip(tone::call_connected());
            }
            Note::Phase(_) => {}
            Note::Ended { reason, failed } => {
                self.dots_claim = None;
                crate::timeline::event(crate::timeline::EventKind::Interrupted, &reason);
                if let Some(s) = &self.speaker {
                    s.live().set_gain(1.0);
                }
                let opened = std::mem::take(&mut self.dots_connected_tone_played);
                if failed {
                    self.error_feedback("ChatGPT Dots call failed");
                } else if opened {
                    self.dots_clip(tone::call_ended());
                }
            }
            Note::StartDropped => {
                tracing::info!("ChatGPT Dots: the task dropped the start");
                self.dots_claim = None;
            }
            Note::Failed(kind) => {
                tracing::warn!("ChatGPT Dots: {kind:?}");
                if !self.muted() {
                    self.error_feedback("ChatGPT Dots failed");
                }
            }
        }
    }

    /// The ring's base effect during a call; `None` outside one. A start that the task
    /// hasn't reported yet already shows Thinking.
    pub(super) fn dots_base(&self) -> Option<Effect> {
        match self.shared.dots.status().phase {
            DotsPhase::Connecting => Some(Effect::Thinking),
            DotsPhase::Listening => Some(Effect::Listening),
            DotsPhase::Speaking => Some(Effect::Speaking),
            DotsPhase::Idle if self.dots_busy() => Some(Effect::Thinking),
            DotsPhase::Idle => None,
        }
    }

    fn dots_live_gain(&self, s: &Speaker) -> f32 {
        let master = s.volume_gain(self.settings.volume);
        let reply = s.volume_gain(self.settings.reply_volume());
        if master > 0.0 { reply / master } else { 0.0 }
    }

    fn dots_clip(&self, clip: Pcm) {
        let Some(speaker) = self.speaker.clone() else {
            return;
        };
        tokio::spawn(async move {
            if let Err(e) = speaker.play_pcm(clip).await {
                tracing::warn!("dots: the tone didn't play: {e}");
            }
        });
    }
}
