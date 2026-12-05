//! What the Action button's gestures do (ADR 0048). A press that found
//! nothing on the ring to act on becomes a press, a double press or a hold,
//! and runs the action the owner chose for that gesture. Home Assistant's
//! button events don't depend on any of this.

use std::time::Instant;

use pinna_esphome::{DeviceEvent, MediaPlayerCommand, MediaPlayerStateKind};
use tokio::sync::oneshot;

use super::{Brain, DOUBLE_PRESS, Phase, PlaybackKind};
use crate::settings::{ButtonAction, Gesture, Mode};

/// A free press of Action that waits to learn which gesture it is: for its
/// release when Hold has an action, then for a second press when Double
/// press has one.
#[derive(Debug)]
pub(super) struct Pending {
    /// When the first press went down.
    since: Instant,
    released: bool,
}

impl Brain {
    /// A press of Action that found nothing on the ring to act on. `pending`
    /// is the gesture that waited before this press, if one did.
    pub(super) async fn action_free_press(&mut self, pending: Option<Pending>, now: Instant) {
        let double = self.gesture_action(Gesture::DoublePress) != ButtonAction::Nothing;
        // While the baby monitor is on, a hold turns it off (ADR 0046).
        let hold = self.gesture_action(Gesture::Hold) != ButtonAction::Nothing
            || self.shared.baby_monitor.is_on();
        if double
            && pending.is_some_and(|p| p.released && now.duration_since(p.since) < DOUBLE_PRESS)
        {
            // Its release and its hold do nothing more.
            return self.run_gesture(Gesture::DoublePress).await;
        }
        // Otherwise a waiting press lost its release or its second press came
        // too late: this one starts afresh.
        if double || hold {
            self.action_gesture = Some(Pending {
                since: now,
                released: false,
            });
        } else {
            self.run_gesture(Gesture::Press).await;
        }
    }

    /// Action went up. Without a Double press action, a waiting press acts
    /// now; with one, it waits for a second press until `DOUBLE_PRESS` after
    /// it began.
    pub(super) async fn action_released(&mut self, now: Instant) {
        let double = self.gesture_action(Gesture::DoublePress) != ButtonAction::Nothing;
        let Some(p) = self.action_gesture.as_mut().filter(|p| !p.released) else {
            return;
        };
        p.released = true;
        if !double || now.duration_since(p.since) >= DOUBLE_PRESS {
            self.action_gesture = None;
            self.run_gesture(Gesture::Press).await;
        }
    }

    /// Action has been down for 2 s. Without a Hold action the press still
    /// waits for its release. While the baby monitor is on, a hold turns it
    /// off whatever the Hold action is, so it can always be turned off where
    /// it was turned on (ADR 0046).
    pub(super) async fn action_held(&mut self) {
        let monitor_on = self.shared.baby_monitor.is_on();
        let action = if monitor_on {
            ButtonAction::BabyMonitor
        } else {
            self.gesture_action(Gesture::Hold)
        };
        if action == ButtonAction::Nothing {
            return;
        }
        if self.action_gesture.as_ref().is_some_and(|p| !p.released) {
            self.action_gesture = None;
            self.run_action(Gesture::Hold, action).await;
        }
    }

    /// What `gesture` does here: the owner's choice, or its default, which
    /// for Hold depends on the mode and the group (ADR 0046).
    pub(super) fn gesture_action(&self, gesture: Gesture) -> ButtonAction {
        self.settings.action(gesture, self.in_group())
    }

    /// When a released press stops waiting for a second one.
    pub(super) fn action_deadline(&self) -> Option<Instant> {
        self.action_gesture
            .as_ref()
            .filter(|p| p.released)
            .map(|p| p.since + DOUBLE_PRESS)
    }

    /// No second press came: the single press acts.
    pub(super) async fn action_timeout(&mut self, now: Instant) {
        if self.action_deadline().is_some_and(|due| now >= due) {
            self.action_gesture = None;
            self.run_gesture(Gesture::Press).await;
        }
    }

    /// Nothing that a press acts on has started since the gesture's first
    /// press: the same list, in the same order, as `button` checks. Mute is
    /// not on it: the actions say what they do while muted.
    fn action_free(&self) -> bool {
        self.presence.is_none()
            && !self.enrolling()
            && self.ringing.is_none()
            && self.calibration.is_none()
            && self.phase == Phase::Idle
            && self.reminders.speaking.is_none()
            && !self.announcing()
            && !self.press_says_missed()
            && !self.press_clears_notification()
    }

    /// The ring shows a notification, so a press clears it. While muted the
    /// red ring hides it, and a press doesn't clear what it hides.
    pub(super) fn press_clears_notification(&self) -> bool {
        !self.muted() && self.notification_shown()
    }

    /// An announcement, a spoken text or a message plays: a press stops it.
    pub(super) fn announcing(&self) -> bool {
        matches!(
            self.playback,
            Some((
                _,
                PlaybackKind::MediaAnnounce | PlaybackKind::Speak | PlaybackKind::Message,
                _
            ))
        )
    }

    async fn run_gesture(&mut self, gesture: Gesture) {
        let action = self.gesture_action(gesture);
        self.run_action(gesture, action).await;
    }

    async fn run_action(&mut self, gesture: Gesture, action: ButtonAction) {
        if !self.action_free() {
            tracing::info!("Action {}: the satellite got busy first", gesture.name());
            return;
        }
        tracing::info!("Action {}: {}", gesture.name(), action.label());
        match action {
            ButtonAction::Nothing => {}
            ButtonAction::Request if self.muted() => {
                self.refuse("The microphones are muted.");
            }
            ButtonAction::Request => self.start_run(None).await,
            ButtonAction::PlayPause => self.action_play_pause().await,
            ButtonAction::Mute => self.action_mute().await,
            ButtonAction::SwitchMode => self.action_switch_mode().await,
            ButtonAction::Prompt => self.action_prompt(gesture).await,
            ButtonAction::BabyMonitor => self.action_baby_monitor(),
        }
    }

    /// Hold only (ADR 0046): turns the baby monitor on, or off while it is
    /// on. Turning it on needs standalone mode, a satellite group and the
    /// microphones on.
    fn action_baby_monitor(&mut self) {
        if !self.shared.baby_monitor.is_on() {
            if self.mode() != Mode::Standalone {
                return self.refuse("The baby monitor works in standalone mode only.");
            }
            if !self.in_group() {
                return self.refuse(
                    "Add this satellite to a satellite group first: \
                     the baby monitor plays to another member.",
                );
            }
            if self.muted() {
                return self.refuse("The microphones are muted.");
            }
        }
        self.toggle_baby_monitor();
    }

    /// An action that can't run: the ring flashes red, and the log says why,
    /// so an owner who sees the flash can find the cause.
    fn refuse(&mut self, why: &str) {
        tracing::info!("Action button: {why}");
        self.error_feedback(why);
    }

    /// As the media player's Pause and Play do in Home Assistant.
    async fn action_play_pause(&mut self) {
        let command = match self.media_state {
            MediaPlayerStateKind::Playing => MediaPlayerCommand::Pause,
            MediaPlayerStateKind::Paused => MediaPlayerCommand::Play,
            _ => return self.refuse("Nothing is playing or paused."),
        };
        self.media(Some(command), None, None, false).await;
        self.update_media_state();
    }

    /// The software mute, as the dashboard's Microphones switch sets it. It
    /// can't lift the hardware switch's.
    async fn action_mute(&mut self) {
        if self.hw_muted {
            return self
                .refuse("The hardware switch has the microphones off. Pinna can't turn them on.");
        }
        self.sw_muted = !self.sw_muted;
        self.apply_mute().await;
    }

    /// Hold only. It refuses while a timer is set, so that a hold by accident
    /// deletes none, then says the new mode.
    async fn action_switch_mode(&mut self) {
        if !self.timers.is_empty() {
            return self.refuse(
                "A timer is set, and switching the mode would delete it. \
                 The mode stays as it is.",
            );
        }
        let new = match self.mode() {
            Mode::HomeAssistant => Mode::Standalone,
            Mode::Standalone => Mode::HomeAssistant,
        };
        if let Err(why) = self.set_mode(new).await {
            return self.refuse(&why);
        }
        if let Err(e) = self.store.try_save(&self.settings) {
            tracing::warn!("saving the settings: {e}");
        }
        let said = match new {
            Mode::HomeAssistant => "Home Assistant mode.",
            Mode::Standalone => "Standalone mode.",
        };
        let (reply, answer) = oneshot::channel();
        self.speak(said.into(), reply);
        tokio::spawn(async move {
            if let Ok(Err(why)) = answer.await {
                tracing::warn!("saying the new mode: {why}");
            }
        });
    }

    /// The gesture's question, typed. In Home Assistant mode it does nothing:
    /// the dashboard offers Prompt only in standalone mode.
    async fn action_prompt(&mut self, gesture: Gesture) {
        if self.mode() != Mode::Standalone {
            tracing::info!(
                "Action {}: Prompt works in standalone mode only",
                gesture.name()
            );
            return;
        }
        let question = self.settings.prompt(gesture).to_owned();
        if question.is_empty() {
            return self.refuse("No question is saved for this gesture.");
        }
        if let Err(why) = self.ask_text(question).await {
            self.refuse(&why);
        }
    }

    /// Set what `gesture` does; `prompt` replaces its question, `None` keeps
    /// it. The caller saves the settings.
    pub(super) async fn set_gesture(
        &mut self,
        gesture: Gesture,
        action: ButtonAction,
        prompt: Option<String>,
    ) {
        tracing::info!("Action {}: set to {}", gesture.name(), action.label());
        self.settings.set_gesture(gesture, action, prompt);
        self.send_gesture(gesture).await;
    }

    /// Why a change of gestures can't apply, if it can't: Prompt needs a
    /// question, given or kept.
    pub(super) fn refuse_gestures(
        &self,
        changes: &[(Gesture, ButtonAction, Option<String>)],
    ) -> Option<&'static str> {
        changes
            .iter()
            .any(|(gesture, action, prompt)| {
                *action == ButtonAction::Prompt
                    && prompt.is_none()
                    && self.settings.prompt(*gesture).is_empty()
            })
            .then_some("Type the question that the button asks.")
    }

    /// The "Action press", "Action double press" and "Action hold" selects.
    /// Prompt works from Home Assistant only once the dashboard saved a
    /// question for the gesture; a refusal sends the select back.
    pub(super) async fn gesture_from_ha(&mut self, gesture: Gesture, label: &str) {
        match ButtonAction::from_label(label).filter(|a| a.allowed(gesture)) {
            Some(ButtonAction::Prompt) if self.settings.prompt(gesture).is_empty() => {
                tracing::info!(
                    "Action {}: no question for Prompt yet; type one on the dashboard",
                    gesture.name()
                );
            }
            Some(action) => {
                self.set_gesture(gesture, action, None).await;
                if let Err(e) = self.store.try_save(&self.settings) {
                    tracing::warn!("saving the settings: {e}");
                }
                return;
            }
            None => {}
        }
        self.send_gesture(gesture).await;
    }

    pub(super) async fn send_gesture(&self, gesture: Gesture) {
        self.send(DeviceEvent::SelectState {
            object_id: gesture.object_id().into(),
            state: self.gesture_action(gesture).label().to_owned(),
        })
        .await;
    }

    pub(super) async fn send_gestures(&self) {
        for gesture in Gesture::ALL {
            self.send_gesture(gesture).await;
        }
    }
}
