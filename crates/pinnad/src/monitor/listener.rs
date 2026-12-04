//! The link to a room this satellite plays (ADR 0046): what counts as
//! working, when to reconnect, when the alarm sounds and what is said.
//!
//! [`Machine`] does no I/O and reads no clock. The runner in [`super::play`]
//! feeds it what the stream does, with the time, and carries out what it
//! asks. So every rule is tested on a fake clock.

use std::time::{Duration, Instant};

use super::Link;
use super::phrases::Phrase;
use crate::group::client::IDLE;

/// The pauses before each reconnect after a break: 1, 2 and 4 seconds, then
/// every 5 (ADR 0046).
const RECONNECT: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(5),
];
/// Without a working stream for this long, the alarm sounds.
pub const ALARM_AFTER: Duration = Duration::from_secs(20);
/// While the link stays down, the alarm sounds again this often.
pub const ALARM_EVERY: Duration = Duration::from_secs(120);

/// How the room's stream ended, as its `ended` message says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Someone turned the room's baby monitor off: the one quiet end.
    TurnedOff,
    /// pinnad on the room stops, and says so while it can.
    Restarting,
    /// The listener was removed from the room's group.
    Removed,
    /// Satellite group is off on the room.
    GroupOff,
    /// The room left standalone mode.
    Mode,
    /// A reason this image doesn't know.
    Unspecified,
}

/// What the stream does, as the runner sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// The stream is open: its `started` message came.
    Started,
    /// A heartbeat, every second.
    Heartbeat { muted: bool, capture_ok: bool },
    /// Audio or a gap: a message that keeps the stream alive.
    Chunk,
    /// The stream ended with its reason.
    Ended(End),
    /// The stream broke, or no attempt to open it succeeded: refused,
    /// unreachable, silent for [`IDLE`], or out of order.
    Broke,
    /// The listener stops: the owner, or a change to this satellite's group.
    Stop,
    /// Time passed, with nothing from the stream.
    Tick,
}

/// What the runner does for the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open the stream again now.
    Connect,
    /// Say a sentence.
    Say(Phrase),
    /// Sound the alarm tone.
    Alarm,
    /// Stop: play nothing more, and forget the room.
    Stop,
}

/// How the listener begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin {
    /// The start's own attempt opened the stream: its `started` comes next.
    Fresh,
    /// The start replaces the room that played: the start says "Playing
    /// ... instead of ..." itself, so the stream says nothing.
    Replacing,
    /// pinnad restarted with a room saved: connect at once.
    Resume,
}

/// The stream that is open, as far as the machine knows.
#[derive(Clone, Copy, Debug)]
struct Open {
    /// When its last message came.
    last: Instant,
    /// Its last heartbeat's `(muted, capture_ok)`.
    heartbeat: Option<(bool, bool)>,
}

/// The link to one room.
#[derive(Debug)]
pub struct Machine {
    name: String,
    link: Link,
    link_since: Instant,
    /// The open stream, if any.
    stream: Option<Open>,
    /// When the link stopped working; `None` while it works.
    down_since: Option<Instant>,
    /// When the next alarm sounds: 20 s after the link stopped, then every
    /// [`ALARM_EVERY`] while it stays down.
    next_alarm: Option<Instant>,
    /// The alarm has sounded, and the link hasn't worked since.
    alarmed: bool,
    /// When the next attempt to open the stream is due.
    reconnect_at: Option<Instant>,
    /// Breaks since the last working stream: the reconnect pause's index.
    breaks: usize,
    /// How the last stream ended, when it wasn't turned off.
    last_end: Option<End>,
    /// The room's microphones are off, as last said.
    muted_said: bool,
    /// The first `started` says "Playing": a start, not a resume.
    say_playing: bool,
    /// A resume says "Playing again" once the stream works.
    resuming: bool,
    stopped: bool,
}

impl Machine {
    /// The listener of the room `name`, beginning at `now`. The link starts
    /// down, so the alarm clock runs from the start (ADR 0046).
    pub fn new(name: String, begin: Begin, now: Instant) -> Self {
        Self {
            name,
            link: Link::Connecting,
            link_since: now,
            stream: None,
            down_since: Some(now),
            next_alarm: Some(now + ALARM_AFTER),
            alarmed: false,
            reconnect_at: match begin {
                Begin::Fresh | Begin::Replacing => None,
                Begin::Resume => Some(now),
            },
            breaks: 0,
            last_end: None,
            muted_said: false,
            say_playing: begin == Begin::Fresh,
            resuming: begin == Begin::Resume,
            stopped: false,
        }
    }

    /// The room's name, as the phrases say it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The link now, and when it last changed.
    pub fn link(&self) -> (Link, Instant) {
        (self.link, self.link_since)
    }

    /// Whether the listener has stopped: it takes no more input.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// Feed one input at `now`, and get what the runner does for it.
    pub fn apply(&mut self, input: Input, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if self.stopped {
            return out;
        }
        match input {
            Input::Stop => {
                self.stopped = true;
                out.push(Action::Stop);
                return out;
            }
            Input::Started => {
                self.stream = Some(Open {
                    last: now,
                    heartbeat: None,
                });
                if std::mem::take(&mut self.say_playing) {
                    out.push(Action::Say(Phrase::Playing {
                        name: self.name.clone(),
                    }));
                }
            }
            Input::Heartbeat { muted, capture_ok } => {
                if let Some(open) = &mut self.stream {
                    open.last = now;
                    open.heartbeat = Some((muted, capture_ok));
                }
                if muted && !self.muted_said {
                    self.muted_said = true;
                    out.push(Action::Say(Phrase::MicsOff {
                        name: self.name.clone(),
                    }));
                } else if !muted && self.muted_said {
                    self.muted_said = false;
                    out.push(Action::Say(Phrase::MicsOn {
                        name: self.name.clone(),
                    }));
                }
            }
            Input::Chunk => {
                if let Some(open) = &mut self.stream {
                    open.last = now;
                }
            }
            Input::Ended(End::TurnedOff) => {
                out.push(Action::Say(Phrase::TurnedOff {
                    name: self.name.clone(),
                }));
                out.push(Action::Stop);
                self.stopped = true;
                return out;
            }
            Input::Ended(end) => {
                self.last_end = Some(end);
                self.broke(now);
            }
            Input::Broke => self.broke(now),
            Input::Tick => {}
        }
        self.settle(now, &mut out);
        out
    }

    /// A stream that is open and recently silent is broken: its messages
    /// stopped, and the reconnect is due.
    fn settle(&mut self, now: Instant, out: &mut Vec<Action>) {
        if let Some(open) = self.stream
            && now.saturating_duration_since(open.last) > IDLE
        {
            self.broke(now);
        }
        if self.working(now) {
            self.recovered(now, out);
        } else {
            self.lost(now, out);
        }
        if self.stream.is_none() && self.reconnect_at.is_some_and(|due| due <= now) {
            self.reconnect_at = None;
            out.push(Action::Connect);
        }
    }

    /// The stream is gone: the next attempt is due after the pause for this
    /// break. A second report of the same break changes nothing.
    fn broke(&mut self, now: Instant) {
        if self.stream.is_none() && self.reconnect_at.is_some() {
            return;
        }
        self.stream = None;
        let pause = RECONNECT[self.breaks.min(RECONNECT.len() - 1)];
        self.reconnect_at = Some(now + pause);
        self.breaks += 1;
    }

    /// Whether the link works now: a stream that started, had a message
    /// within [`IDLE`], and whose last heartbeat says its microphones
    /// deliver or are off on purpose.
    fn working(&self, now: Instant) -> bool {
        self.stream.is_some_and(|open| {
            now.saturating_duration_since(open.last) <= IDLE
                && open
                    .heartbeat
                    .is_some_and(|(muted, capture_ok)| muted || capture_ok)
        })
    }

    fn heartbeat(&self) -> Option<(bool, bool)> {
        self.stream.and_then(|open| open.heartbeat)
    }

    fn set_link(&mut self, link: Link, now: Instant) {
        if self.link != link {
            self.link = link;
            self.link_since = now;
        }
    }

    /// The link works: it comes back from a break, and says so after an
    /// alarm.
    fn recovered(&mut self, now: Instant, out: &mut Vec<Action>) {
        self.breaks = 0;
        if self.down_since.take().is_some() {
            self.next_alarm = None;
            self.last_end = None;
            if self.alarmed {
                out.push(Action::Say(Phrase::Connected {
                    name: self.name.clone(),
                }));
            } else if self.resuming {
                out.push(Action::Say(Phrase::PlayingAgain {
                    name: self.name.clone(),
                }));
            }
        }
        self.alarmed = false;
        self.resuming = false;
        let muted = self.heartbeat().is_some_and(|(muted, _)| muted);
        self.set_link(if muted { Link::Muted } else { Link::Connected }, now);
    }

    /// The link doesn't work: it is down until the alarm, and then lost
    /// until it works again.
    fn lost(&mut self, now: Instant, out: &mut Vec<Action>) {
        if self.down_since.is_none() {
            self.down_since = Some(now);
            self.next_alarm = Some(now + ALARM_AFTER);
        }
        match self.next_alarm {
            Some(due) if now >= due => {
                self.alarmed = true;
                self.next_alarm = Some(now + ALARM_EVERY);
                self.set_link(Link::Lost, now);
                out.push(Action::Alarm);
                let name = self.name.clone();
                out.push(Action::Say(if self.last_end == Some(End::Restarting) {
                    Phrase::LostRestarted { name }
                } else {
                    Phrase::Lost { name }
                }));
            }
            _ if !self.alarmed => self.set_link(Link::Connecting, now),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine and its clock: each call moves the clock to `secs` after
    /// the start, and feeds `input` there.
    struct Clock {
        start: Instant,
        machine: Machine,
    }

    impl Clock {
        fn fresh() -> Self {
            let start = Instant::now();
            Self {
                start,
                machine: Machine::new("Nursery".into(), Begin::Fresh, start),
            }
        }

        fn resumed() -> Self {
            let start = Instant::now();
            Self {
                start,
                machine: Machine::new("Nursery".into(), Begin::Resume, start),
            }
        }

        fn at(&mut self, secs: f64, input: Input) -> Vec<Action> {
            let now = self.start + Duration::from_secs_f64(secs);
            self.machine.apply(input, now)
        }

        fn tick(&mut self, secs: f64) -> Vec<Action> {
            self.at(secs, Input::Tick)
        }

        /// Ticks every half second from `from` to `to`, and says when each
        /// action came.
        fn ticks(&mut self, from: f64, to: f64) -> Vec<(f64, Action)> {
            let mut out = Vec::new();
            let mut t = from;
            while t <= to {
                for action in self.tick(t) {
                    out.push((t, action));
                }
                t += 0.5;
            }
            out
        }

        fn link(&self) -> Link {
            self.machine.link().0
        }
    }

    fn working(muted: bool) -> Input {
        Input::Heartbeat {
            muted,
            capture_ok: true,
        }
    }

    fn say(phrase: Phrase) -> Action {
        Action::Say(phrase)
    }

    fn nursery(phrase: fn(String) -> Phrase) -> Action {
        Action::Say(phrase("Nursery".into()))
    }

    #[test]
    fn a_started_stream_says_playing_and_is_connected_at_its_first_heartbeat() {
        let mut c = Clock::fresh();
        assert_eq!(
            c.at(0.0, Input::Started),
            vec![say(Phrase::Playing {
                name: "Nursery".into()
            })]
        );
        assert_eq!(c.link(), Link::Connecting);
        assert!(c.at(1.0, working(false)).is_empty());
        assert_eq!(c.link(), Link::Connected);
        assert_eq!(c.machine.link().1, c.start + Duration::from_secs(1));
    }

    #[test]
    fn a_stream_without_a_working_heartbeat_alarms_twenty_seconds_after_the_start() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        assert!(c.tick(19.5).is_empty());
        let actions = c.tick(20.0);
        assert_eq!(
            actions,
            vec![Action::Alarm, nursery(|name| Phrase::Lost { name })]
        );
        assert_eq!(c.link(), Link::Lost);
    }

    #[test]
    fn a_dead_microphone_keeps_the_stream_and_alarms_after_twenty_seconds() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        // capture_ok false: the stream is not dropped, and not reconnected.
        let dead = Input::Heartbeat {
            muted: false,
            capture_ok: false,
        };
        assert!(c.at(2.0, dead).is_empty());
        assert_eq!(c.link(), Link::Connecting);
        for t in 3..=10 {
            assert!(c.at(f64::from(t), dead).is_empty(), "no reconnect at {t}");
        }
        // Down since 2 s, so the alarm is due at 22 s, whatever the stream does.
        assert!(c.tick(21.5).is_empty());
        assert_eq!(
            c.tick(22.0),
            vec![Action::Alarm, nursery(|name| Phrase::Lost { name })]
        );
    }

    #[test]
    fn a_silent_stream_breaks_after_five_seconds_and_reconnects_after_one_more() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        for t in 1..=10 {
            c.at(f64::from(t), working(false));
        }
        assert!(c.tick(15.0).is_empty());
        assert_eq!(c.link(), Link::Connected);
        // Silent since 10 s and past the limit: broken at 15.5 s, and the
        // reconnect is due a second later.
        assert!(c.tick(15.5).is_empty());
        assert_eq!(c.link(), Link::Connecting);
        assert!(c.tick(16.0).is_empty());
        assert_eq!(c.tick(16.5), vec![Action::Connect]);
    }

    #[test]
    fn a_chunk_keeps_the_stream_from_going_idle() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        for t in 2..=30 {
            c.at(f64::from(t), Input::Chunk);
            c.at(f64::from(t), working(false));
        }
        assert_eq!(c.link(), Link::Connected);
        // Silent after 30 s: broken once 5 s have passed.
        assert!(c.ticks(30.0, 35.0).is_empty());
        assert_eq!(c.link(), Link::Connected);
        assert!(c.tick(35.5).is_empty());
        assert_eq!(c.link(), Link::Connecting);
    }

    #[test]
    fn reconnects_come_after_one_two_and_four_seconds_then_every_five() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        // Each attempt fails at once: the break's pause grows.
        let mut t = 2.0;
        let mut due = Vec::new();
        for _ in 0..5 {
            c.at(t, Input::Broke);
            let connects: Vec<f64> = c
                .ticks(t, t + 6.0)
                .into_iter()
                .filter(|(_, a)| *a == Action::Connect)
                .map(|(at, _)| at)
                .collect();
            let at = connects[0];
            due.push(at - t);
            t = at;
            // The attempt itself breaks again.
        }
        assert_eq!(due, [1.0, 2.0, 4.0, 5.0, 5.0]);
    }

    #[test]
    fn a_working_stream_resets_the_reconnect_pause() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        c.at(2.0, Input::Broke);
        c.at(3.0, Input::Broke);
        // The attempt at 3 s is due at 3 + 2 s and is the second break.
        c.at(5.0, Input::Started);
        c.at(5.0, working(false));
        // Working again: the next break waits one second, not four.
        c.at(6.0, Input::Broke);
        assert_eq!(c.ticks(6.0, 7.5).last(), Some(&(7.0, Action::Connect)));
    }

    #[test]
    fn the_alarm_repeats_every_two_minutes_while_the_link_is_down() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        c.at(2.0, Input::Broke);
        let alarms: Vec<f64> = c
            .ticks(2.0, 300.0)
            .into_iter()
            .filter(|(_, a)| *a == Action::Alarm)
            .map(|(t, _)| t)
            .collect();
        assert_eq!(alarms, [22.0, 142.0, 262.0]);
    }

    #[test]
    fn a_link_back_after_the_alarm_says_connected_again() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        c.at(2.0, Input::Broke);
        c.tick(22.0);
        c.at(23.0, Input::Started);
        let back = c.at(24.0, working(false));
        assert_eq!(back, vec![nursery(|name| Phrase::Connected { name })]);
        assert_eq!(c.link(), Link::Connected);
        // No second phrase, and no alarm while it works.
        for t in 25..=300 {
            assert!(c.at(f64::from(t), working(false)).is_empty(), "{t}");
        }
        assert_eq!(c.link(), Link::Connected);
    }

    #[test]
    fn a_link_back_before_the_alarm_says_nothing() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        c.at(2.0, Input::Broke);
        c.at(3.0, Input::Started);
        assert!(c.at(4.0, working(false)).is_empty());
        assert_eq!(c.link(), Link::Connected);
        for t in 5..=60 {
            assert!(c.at(f64::from(t), working(false)).is_empty(), "{t}");
        }
    }

    #[test]
    fn a_restart_at_the_room_alarms_with_its_own_sentence() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        assert!(c.at(2.0, Input::Ended(End::Restarting)).is_empty());
        // The reconnect at 3 s comes first; the alarm at 22 s says why.
        let actions: Vec<Action> = c
            .ticks(2.0, 22.0)
            .into_iter()
            .map(|(_, action)| action)
            .filter(|action| *action != Action::Connect)
            .collect();
        assert_eq!(
            actions,
            vec![
                Action::Alarm,
                nursery(|name| Phrase::LostRestarted { name })
            ]
        );
    }

    #[test]
    fn the_other_broken_ends_reconnect_and_never_stop_quietly() {
        for end in [End::Removed, End::GroupOff, End::Mode, End::Unspecified] {
            let mut c = Clock::fresh();
            c.at(0.0, Input::Started);
            c.at(1.0, working(false));
            let actions = c.at(2.0, Input::Ended(end));
            assert!(actions.is_empty(), "{end:?}: {actions:?}");
            assert!(!c.machine.stopped(), "{end:?}");
            assert_eq!(c.tick(3.0), vec![Action::Connect], "{end:?}");
        }
    }

    #[test]
    fn turned_off_says_once_and_stops_quietly() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        assert_eq!(
            c.at(2.0, Input::Ended(End::TurnedOff)),
            vec![nursery(|name| Phrase::TurnedOff { name }), Action::Stop]
        );
        assert!(c.machine.stopped());
        assert!(c.ticks(3.0, 60.0).is_empty());
        assert!(c.at(61.0, Input::Broke).is_empty());
    }

    #[test]
    fn the_listeners_own_stop_is_quiet() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        assert_eq!(c.at(1.0, Input::Stop), vec![Action::Stop]);
        assert!(c.tick(60.0).is_empty());
    }

    #[test]
    fn muted_is_not_an_alarm_and_is_said_once_each_way() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        assert_eq!(
            c.at(2.0, working(true)),
            vec![nursery(|name| Phrase::MicsOff { name })]
        );
        assert_eq!(c.link(), Link::Muted);
        // Muted for minutes: no alarm, and nothing more said.
        for t in 3..=300 {
            assert!(c.at(f64::from(t), working(true)).is_empty(), "{t}");
        }
        assert_eq!(c.link(), Link::Muted);
        assert_eq!(
            c.at(301.0, working(false)),
            vec![nursery(|name| Phrase::MicsOn { name })]
        );
        assert_eq!(c.link(), Link::Connected);
    }

    #[test]
    fn a_resume_connects_at_once_and_says_playing_again_when_it_works() {
        let mut c = Clock::resumed();
        assert_eq!(c.tick(0.0), vec![Action::Connect]);
        assert!(c.at(0.5, Input::Started).is_empty());
        assert_eq!(
            c.at(1.0, working(false)),
            vec![say(Phrase::PlayingAgain {
                name: "Nursery".into()
            })]
        );
        assert!(c.at(2.0, working(false)).is_empty());
    }

    #[test]
    fn a_resume_that_never_works_alarms_twenty_seconds_after_it_began() {
        let mut c = Clock::resumed();
        assert_eq!(c.tick(0.0), vec![Action::Connect]);
        assert!(c.tick(19.5).is_empty());
        assert_eq!(
            c.tick(20.0),
            vec![Action::Alarm, nursery(|name| Phrase::Lost { name })]
        );
        // Working after the alarm says it is back, not that it plays again.
        c.at(21.0, Input::Started);
        assert_eq!(
            c.at(22.0, working(false)),
            vec![nursery(|name| Phrase::Connected { name })]
        );
    }

    #[test]
    fn a_stream_that_never_starts_is_broken_by_the_next_attempt_failing() {
        let mut c = Clock::fresh();
        // The attempt that came with the start failed: nothing started.
        assert_eq!(c.at(0.0, Input::Broke), Vec::new());
        assert_eq!(c.tick(1.0), vec![Action::Connect]);
    }

    #[test]
    fn the_link_changes_its_time_only_when_it_changes() {
        let mut c = Clock::fresh();
        c.at(0.0, Input::Started);
        c.at(1.0, working(false));
        let since = c.machine.link().1;
        c.at(2.0, working(false));
        c.at(3.0, working(false));
        assert_eq!(c.machine.link().1, since);
    }
}
