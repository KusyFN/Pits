//! The decision of the wake word arbitration (ADR 0026, "One answer to the
//! wake word"): given this satellite's own detection and the claims it has
//! heard, whether it answers now, waits for the others, or stands down. Pure:
//! the caller tells the time, feeds the claims and runs the window's timer.
//!
//! A better claim for the same word that arrived up to [`LOOKBACK`] before
//! the detection, or during the window, makes this satellite stand down. A
//! member with no other member that could send a claim doesn't wait. A lost
//! claim fails open: the member answers as it would without a group.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::claim::{Claim, WINDOW, beats};

/// How long before its own detection a claim still counts (ADR 0026): the
/// satellites' clocks may not agree, so a claim is kept by its arrival.
pub const LOOKBACK: Duration = Duration::from_secs(1);

/// What the arbitration decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Answer now: no better claim was heard, or none can come.
    Answer,
    /// Hold the request until the window ends, for the others' claims.
    Wait,
    /// A better claim for the same word won: stand down. `by` is its MAC.
    StandDown { by: String },
}

/// One satellite's arbitration state.
#[derive(Debug)]
pub struct Arbiter {
    window: Duration,
    /// Claims heard within [`LOOKBACK`], oldest first, with their arrival.
    heard: VecDeque<(Instant, Claim)>,
    /// This satellite's own detection, while its window runs.
    waiting: Option<Claim>,
}

impl Arbiter {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            heard: VecDeque::new(),
            waiting: None,
        }
    }

    /// The window the caller runs its timer for.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// This satellite detected `own` at `now`. `claimers` says whether another
    /// member could send a claim. A better claim heard just before this
    /// detection stands it down, whether or not anyone else could claim.
    pub fn detect(&mut self, now: Instant, own: Claim, claimers: bool) -> Step {
        self.prune(now);
        if let Some((_, by)) = self
            .heard
            .iter()
            .find(|(_, c)| c.word == own.word && beats(c, &own))
        {
            return Step::StandDown { by: by.mac.clone() };
        }
        if !claimers {
            return Step::Answer;
        }
        self.waiting = Some(own);
        Step::Wait
    }

    /// A claim arrived at `now`. It stands down the waiting detection when it
    /// is for the same word and beats it; either way it is kept for
    /// [`LOOKBACK`].
    pub fn claim(&mut self, now: Instant, claim: Claim) -> Option<Step> {
        self.prune(now);
        let beat = self
            .waiting
            .as_ref()
            .is_some_and(|own| own.word == claim.word && beats(&claim, own));
        let by = claim.mac.clone();
        self.heard.push_back((now, claim));
        if beat {
            self.waiting = None;
            return Some(Step::StandDown { by });
        }
        None
    }

    /// The window ended with no better claim: answer. `None` when nothing
    /// waited (the claim that settled it already did).
    pub fn expire(&mut self) -> Option<Step> {
        self.waiting.take().map(|_| Step::Answer)
    }

    /// Drop the waiting detection, when the caller stops it another way.
    pub fn cancel(&mut self) {
        self.waiting = None;
    }

    fn prune(&mut self, now: Instant) {
        while let Some((at, _)) = self.heard.front() {
            if now.saturating_duration_since(*at) <= LOOKBACK {
                break;
            }
            self.heard.pop_front();
        }
    }
}

impl Default for Arbiter {
    fn default() -> Self {
        Self::new(WINDOW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(mac: &str, word: &str, level: f32) -> Claim {
        Claim {
            group_id: "00112233445566778899aabbccddeeff".into(),
            mac: mac.into(),
            word: word.into(),
            level,
            score: 0.8,
            busy: false,
            start: [0; 8],
            counter: 1,
        }
    }

    const WORD: &str = "alexa_v0.1";
    const OWN: &str = "aa:bb:cc:dd:ee:01";
    const OTHER: &str = "aa:bb:cc:dd:ee:09";

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn no_other_claimer_means_no_wait() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        assert_eq!(a.detect(base, claim(OWN, WORD, -30.0), false), Step::Answer);
        assert_eq!(a.expire(), None);
    }

    #[test]
    fn a_better_claim_in_the_window_stands_down() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        assert_eq!(a.detect(base, claim(OWN, WORD, -30.0), true), Step::Wait);
        let step = a.claim(at(base, 50), claim(OTHER, WORD, -20.0));
        assert_eq!(step, Some(Step::StandDown { by: OTHER.into() }));
        assert_eq!(a.expire(), None);
    }

    #[test]
    fn a_better_claim_up_to_a_second_before_stands_down() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        assert_eq!(
            a.claim(base, claim(OTHER, WORD, -20.0)),
            None,
            "no detection waits yet"
        );
        let detected = at(base, 900);
        assert_eq!(
            a.detect(detected, claim(OWN, WORD, -30.0), true),
            Step::StandDown { by: OTHER.into() }
        );
    }

    #[test]
    fn a_claim_older_than_a_second_does_not_stand_down() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        a.claim(base, claim(OTHER, WORD, -20.0));
        let detected = at(base, 1_001);
        assert_eq!(
            a.detect(detected, claim(OWN, WORD, -30.0), true),
            Step::Wait
        );
    }

    #[test]
    fn a_worse_claim_leaves_the_answer_to_this_satellite() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        a.detect(base, claim(OWN, WORD, -20.0), true);
        assert_eq!(a.claim(at(base, 40), claim(OTHER, WORD, -30.0)), None);
        assert_eq!(a.expire(), Some(Step::Answer));
    }

    #[test]
    fn no_claim_in_the_window_answers() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        a.detect(base, claim(OWN, WORD, -30.0), true);
        assert_eq!(a.expire(), Some(Step::Answer));
        assert_eq!(a.expire(), None);
    }

    #[test]
    fn claims_for_another_word_do_not_compete() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        a.detect(base, claim(OWN, WORD, -30.0), true);
        assert_eq!(a.claim(at(base, 10), claim(OTHER, "hey_x", -10.0)), None);
        assert_eq!(a.expire(), Some(Step::Answer));
    }

    #[test]
    fn cancel_drops_the_wait() {
        let base = Instant::now();
        let mut a = Arbiter::default();
        a.detect(base, claim(OWN, WORD, -30.0), true);
        a.cancel();
        assert_eq!(a.expire(), None);
    }
}
