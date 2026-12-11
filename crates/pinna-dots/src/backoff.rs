//! The wait between attempts to reach the bridge (ADR 0050).
//!
//! Doubles from `initial` up to `max`, as dotdot's satellite does, and starts over once a
//! connection has stayed up for [`HEALTHY`]. The caller adds its own random jitter, so that
//! this stays deterministic for tests.

use std::time::Duration;

/// A connection that lasted this long counts as healthy: the next failure waits `initial`.
pub const HEALTHY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct Backoff {
    initial: Duration,
    max: Duration,
    next: Duration,
}

impl Backoff {
    /// `max` is raised to `initial` when it's smaller.
    pub fn new(initial: Duration, max: Duration) -> Self {
        let max = max.max(initial);
        Self {
            initial,
            max,
            next: initial,
        }
    }

    /// The wait before the next attempt; the one after it doubles.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(self.max);
        delay
    }

    /// A connection ended after `lasted`: a healthy one resets the wait.
    pub fn connection_ended(&mut self, lasted: Duration) {
        if lasted >= HEALTHY {
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        self.next = self.initial;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_up_to_the_maximum() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(5));
        let waits: Vec<u64> = (0..5).map(|_| b.next_delay().as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 5, 5]);
    }

    #[test]
    fn a_healthy_connection_resets_and_a_short_one_does_not() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(30));
        b.next_delay();
        b.next_delay();
        b.connection_ended(Duration::from_secs(3));
        assert_eq!(b.next_delay(), Duration::from_secs(4));
        b.connection_ended(HEALTHY);
        assert_eq!(b.next_delay(), Duration::from_secs(1));
    }
}
