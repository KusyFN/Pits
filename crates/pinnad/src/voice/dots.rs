//! The Brain's side of ChatGPT Dots calls (ADR 0050): which wake word and which press is
//! for a call, the ring and the tones while one runs, and keeping the other voice paths
//! out of its way. The connection task (`crate::dots::task`) does the call itself.
//!
//! The ring uses the phases the owner already knows: Thinking while the call opens,
//! Listening while the Dot listens, Speaking while it speaks, Muted and Error as always.
//! A call that opens plays the call-connected tone, a call that ends the call-ended tone,
//! as calls between satellites do (ADR 0037).

use std::sync::Arc;

use pinna_audio::{Pcm, Speaker, tone};
use pinna_dots::{Phase as DotsPhase, TriggerSource};
use pinna_hal::anim::Effect;

use super::{Brain, Phase};
use crate::dots::{Command, Note};

impl Brain {
    /// Takes the wake word `id` when it is ChatGPT Dots's, or when a call is running.
    /// Returns false to leave it to the usual path, which also stops a ringing alarm.
    pub(super) fn dots_takes_wake(&mut self, id: &str) -> bool {
        let dots = Arc::clone(&self.shared.dots);
        if dots.in_call() {
            // The Dot hears the owner through the open call: a wake word means nothing.
            tracing::info!("wake word {id:?} ignored during a ChatGPT Dots call");
            return true;
        }
        if !dots.routes_wake_word(id) || self.ringing.is_some() || self.calibration.is_some() {
            return false;
        }
        if self.muted() || self.phase != Phase::Idle || self.call.is_busy() || !self.wake_armed() {
            tracing::info!("wake word {id:?} for ChatGPT Dots ignored: the satellite is busy");
            return true;
        }
        tracing::info!("wake word {id:?}: starting a ChatGPT Dots call");
        crate::timeline::event(crate::timeline::EventKind::Wake, "ChatGPT Dots");
        if !dots.send(Command::Start(TriggerSource::WakeWord)) {
            self.error_feedback("ChatGPT Dots didn't take the call");
        }
        true
    }

    /// An Action press during a call ends it.
    pub(super) fn dots_press(&mut self) -> bool {
        if !self.shared.dots.in_call() {
            return false;
        }
        tracing::info!("ChatGPT Dots call ended by Action");
        self.shared.dots.send(Command::Stop);
        true
    }

    /// A press with nothing else to do starts a call, when the owner chose that.
    pub(super) fn dots_free_press(&mut self) -> bool {
        let dots = Arc::clone(&self.shared.dots);
        if !dots.takes_action_press() || self.muted() || self.call.is_busy() {
            return false;
        }
        tracing::info!("Action: starting a ChatGPT Dots call");
        if !dots.send(Command::Start(TriggerSource::Button)) {
            self.error_feedback("ChatGPT Dots didn't take the call");
        }
        true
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
            Note::Failed(kind) => {
                tracing::warn!("ChatGPT Dots: {kind:?}");
                if !self.muted() {
                    self.error_feedback("ChatGPT Dots failed");
                }
            }
        }
    }

    /// The ring's base effect during a call; `None` outside one.
    pub(super) fn dots_base(&self) -> Option<Effect> {
        match self.shared.dots.status().phase {
            DotsPhase::Idle => None,
            DotsPhase::Connecting => Some(Effect::Thinking),
            DotsPhase::Listening => Some(Effect::Listening),
            DotsPhase::Speaking => Some(Effect::Speaking),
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
