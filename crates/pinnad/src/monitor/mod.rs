//! The baby monitor (ADR 0046): this satellite's room, which members of the
//! group play, and the room of another member that this satellite plays.
//!
//! [`tap`] takes the microphone before the AGC, at a fixed gain, and hands
//! 100 ms chunks to the listeners. [`noise`] decides, per chunk, whether the
//! room is noisy, which the `OnNoise` listeners follow. [`BabyMonitor`] holds
//! both sides' state in memory only: a restart turns the room off, and the
//! state is published for `Status`, the ring and Home Assistant.

#![allow(dead_code)]

pub mod listener;
pub mod noise;
pub mod phrases;
pub mod play;
pub mod tap;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use tokio::sync::watch;

pub use tap::Mode;

/// The link to the room this satellite plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not yet accepted, or reconnecting before the alarm.
    Connecting,
    /// The stream runs and the room's microphones deliver.
    Connected,
    /// The stream runs and the room's microphones are off.
    Muted,
    /// No working stream for long enough to raise the alarm.
    Lost,
}

/// The room this satellite plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playing {
    pub mac: String,
    /// The member's name as the group lists it.
    pub name: String,
    pub mode: Mode,
    pub link: Link,
    /// When `link` last changed.
    pub link_since: SystemTime,
}

/// One member that plays this satellite's room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    /// Tells two streams from the same member apart.
    id: u64,
    pub name: String,
}

/// Both sides of the baby monitor, as `Status` shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// This satellite's baby monitor is on, since then.
    pub on_since: Option<SystemTime>,
    /// The members that play this satellite's room, in the order they
    /// started.
    pub played_by: Vec<Listener>,
    /// Audio leaves this satellite's room now.
    pub sending: bool,
    /// The room this satellite plays.
    pub playing: Option<Playing>,
}

/// The baby monitor of this satellite. One per pinnad.
pub struct BabyMonitor {
    pub tap: tap::Tap,
    state: watch::Sender<Snapshot>,
    /// Turning on and off, one at a time, so `on_since` and the tap agree.
    switch: Mutex<()>,
    next_listener: AtomicU64,
    /// Set once pinnad stops (`stopping`), for every stream that plays the room.
    stop: watch::Sender<bool>,
}

impl BabyMonitor {
    /// `gain_db` is the board's fixed microphone gain (ADR 0046).
    pub fn new(gain_db: f32) -> Self {
        Self {
            tap: tap::Tap::new(gain_db),
            state: watch::Sender::new(Snapshot::default()),
            switch: Mutex::new(()),
            next_listener: AtomicU64::new(0),
            stop: watch::Sender::new(false),
        }
    }

    /// A frame before the gain, as `capture_loop` gets it. Updates whether
    /// audio leaves the room.
    pub fn frame(&self, before_gain: &[i16]) {
        self.tap.frame(before_gain);
        self.set_sending(self.tap.sending());
    }

    /// A frame that mute dropped. No audio leaves the room while muted.
    pub fn muted_frame(&self) {
        self.tap.muted_frame();
        self.set_sending(false);
    }

    /// pinnad is stopping: every stream that plays this room ends as
    /// restarting, while it still can (ADR 0046).
    pub fn stopping(&self) {
        self.stop.send_replace(true);
    }

    /// Fires once `stopping` has run, or at once if it ran before.
    pub fn stopping_watch(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    /// Whether this satellite's baby monitor is on.
    pub fn is_on(&self) -> bool {
        self.tap.armed()
    }

    /// Turn this satellite's baby monitor on. Only the Action long press at
    /// the satellite calls this (ADR 0046). False when it was on already.
    pub fn turn_on(&self) -> bool {
        let _switch = self.switch.lock().unwrap();
        if self.tap.armed() {
            return false;
        }
        self.tap.arm();
        self.state
            .send_modify(|s| s.on_since = Some(SystemTime::now()));
        true
    }

    /// Turn this satellite's baby monitor off: every stream that plays the
    /// room ends as turned off. False when it was off already.
    pub fn turn_off(&self) -> bool {
        let _switch = self.switch.lock().unwrap();
        if !self.tap.armed() {
            return false;
        }
        self.tap.disarm();
        self.state.send_modify(|s| {
            s.on_since = None;
            s.sending = false;
        });
        true
    }

    /// The state now.
    pub fn snapshot(&self) -> Snapshot {
        self.state.borrow().clone()
    }

    /// The state, as it changes.
    pub fn watch(&self) -> watch::Receiver<Snapshot> {
        self.state.subscribe()
    }

    /// Record that the member `name` plays this satellite's room, until the
    /// returned guard is dropped.
    pub fn played_by(self: &Arc<Self>, name: String) -> PlayedBy {
        let id = self.next_listener.fetch_add(1, Ordering::Relaxed);
        self.state
            .send_modify(|s| s.played_by.push(Listener { id, name }));
        PlayedBy {
            monitor: self.clone(),
            id,
        }
    }

    /// Whether audio leaves the room now. Never while the room is off: a
    /// frame that was read before `turn_off` may land after it.
    pub fn set_sending(&self, sending: bool) {
        let sending = sending && self.tap.armed();
        self.state.send_if_modified(|s| {
            let changed = s.sending != sending;
            s.sending = sending;
            changed
        });
    }

    /// The room this satellite plays, or none.
    pub fn set_playing(&self, playing: Option<Playing>) {
        self.state.send_if_modified(|s| {
            let changed = s.playing != playing;
            s.playing = playing;
            changed
        });
    }
}

impl Default for BabyMonitor {
    /// A computer has no board, so no gain.
    fn default() -> Self {
        Self::new(0.0)
    }
}

/// A member that plays this satellite's room. Dropping it removes the member
/// from `Snapshot::played_by`.
pub struct PlayedBy {
    monitor: Arc<BabyMonitor>,
    id: u64,
}

impl Drop for PlayedBy {
    fn drop(&mut self) {
        let id = self.id;
        self.monitor.state.send_if_modified(|s| {
            let before = s.played_by.len();
            s.played_by.retain(|l| l.id != id);
            s.played_by.len() != before
        });
    }
}

/// The state as `Status.baby_monitor` carries it.
pub fn render(s: &Snapshot) -> pinna_api::BabyMonitor {
    use buffa::MessageField;
    use pinna_api::{BabyMonitorLink, BabyMonitorMode, BabyMonitorPlaying};
    let unix_ms = |t: SystemTime| {
        t.duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    };
    pinna_api::BabyMonitor {
        on: s.on_since.is_some(),
        on_since_unix_ms: s.on_since.map_or(0, unix_ms),
        played_by: s.played_by.iter().map(|l| l.name.clone()).collect(),
        sending: s.sending,
        playing: s.playing.as_ref().map_or_else(MessageField::none, |p| {
            MessageField::some(BabyMonitorPlaying {
                mac: p.mac.clone(),
                name: p.name.clone(),
                mode: match p.mode {
                    Mode::OnNoise => BabyMonitorMode::BABY_MONITOR_MODE_ON_NOISE,
                    Mode::Always => BabyMonitorMode::BABY_MONITOR_MODE_ALWAYS,
                }
                .into(),
                link: match p.link {
                    Link::Connecting => BabyMonitorLink::BABY_MONITOR_LINK_CONNECTING,
                    Link::Connected => BabyMonitorLink::BABY_MONITOR_LINK_CONNECTED,
                    Link::Muted => BabyMonitorLink::BABY_MONITOR_LINK_MUTED,
                    Link::Lost => BabyMonitorLink::BABY_MONITOR_LINK_LOST,
                }
                .into(),
                link_since_unix_ms: unix_ms(p.link_since),
                ..Default::default()
            })
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn on_and_off_follow_the_tap_and_say_whether_they_changed_it() {
        let m = BabyMonitor::default();
        assert!(!m.is_on());
        assert!(m.turn_on());
        assert!(!m.turn_on());
        assert!(m.is_on() && m.snapshot().on_since.is_some());
        m.set_sending(true);
        assert!(m.turn_off());
        assert!(!m.turn_off());
        let s = m.snapshot();
        assert!(!m.is_on() && s.on_since.is_none() && !s.sending);
    }

    #[test]
    fn audio_leaves_the_room_only_while_a_listener_takes_it() {
        let m = BabyMonitor::default();
        m.turn_on();
        // No listener: nothing leaves, however loud.
        for _ in 0..5 {
            m.frame(&[2000; 320]);
        }
        assert!(!m.snapshot().sending);
        let _always = m.tap.subscribe(Mode::Always).unwrap();
        for _ in 0..5 {
            m.frame(&[QUIET_FRAME; 320]);
        }
        assert!(m.snapshot().sending);
        // Mute: nothing leaves, and the heartbeat says so.
        m.muted_frame();
        assert!(!m.snapshot().sending);
        assert!(m.tap.muted(Instant::now()));
        // A room that is off sends nothing.
        m.turn_off();
        assert!(!m.snapshot().sending);
        m.set_sending(true);
        assert!(!m.snapshot().sending);
    }

    #[tokio::test]
    async fn stopping_is_seen_by_a_watcher_that_starts_later() {
        let m = BabyMonitor::default();
        let mut watch = m.stopping_watch();
        m.stopping();
        watch.changed().await.unwrap();
        assert!(*watch.borrow());
        assert!(*m.stopping_watch().borrow());
    }

    /// Quiet, below the noise floor's minimum.
    const QUIET_FRAME: i16 = 10;

    #[test]
    fn a_member_plays_the_room_until_its_guard_drops() {
        let m = Arc::new(BabyMonitor::default());
        let a = m.played_by("Kitchen".into());
        let b = m.played_by("Kitchen".into());
        assert_eq!(m.snapshot().played_by.len(), 2);
        drop(a);
        let left = m.snapshot().played_by;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, b.id);
        drop(b);
        assert!(m.snapshot().played_by.is_empty());
    }

    #[test]
    fn render_names_the_listeners_and_the_link() {
        let since = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        let s = Snapshot {
            on_since: Some(since),
            played_by: vec![Listener {
                id: 0,
                name: "Kitchen".into(),
            }],
            sending: true,
            playing: Some(Playing {
                mac: "02:00:00:00:00:02".into(),
                name: "Nursery".into(),
                mode: Mode::Always,
                link: Link::Lost,
                link_since: since,
            }),
        };
        let r = render(&s);
        assert!(r.on && r.sending);
        assert_eq!(r.on_since_unix_ms, 10_000);
        assert_eq!(r.played_by, vec!["Kitchen".to_owned()]);
        let p = r.playing.as_option().unwrap();
        assert_eq!(p.name, "Nursery");
        assert_eq!(
            p.link.as_known(),
            Some(pinna_api::BabyMonitorLink::BABY_MONITOR_LINK_LOST)
        );
        assert_eq!(p.link_since_unix_ms, 10_000);
    }
}
