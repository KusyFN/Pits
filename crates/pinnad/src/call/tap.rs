//! A call's tap on the microphone (ADR 0037): the frames before the AGC, at a
//! fixed gain per board, 20 ms at a time, handed to the one call that
//! subscribes.
//!
//! `capture_loop` calls `frame` for every frame and `muted_frame` for each
//! frame that mute drops. There is no pre-roll: a call hears only what arrives
//! after it subscribes, so nothing from before the answer is sent. The
//! subscriber has a queue of 200 ms. A call that falls behind loses its oldest
//! frames, and is told how many with `Item::Gap`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// Samples per frame: 20 ms at 16 kHz.
const FRAME_SAMPLES: usize = 320;
/// The subscriber's queue: ten frames, 200 ms (ADR 0037).
const QUEUE_FRAMES: usize = 10;

#[derive(Debug, PartialEq, Eq)]
pub enum Item {
    /// One frame: 320 samples, 16 kHz mono.
    Audio(Vec<i16>),
    /// Frames dropped since the last item, because the call fell behind.
    Gap(u32),
}

/// The subscriber's queue, shared with the tap.
struct Queue {
    state: Mutex<QueueState>,
    ready: Notify,
}

#[derive(Default)]
struct QueueState {
    frames: VecDeque<Vec<i16>>,
    /// Frames dropped from the front since the last gap was reported.
    dropped: u32,
    /// The tap has replaced this subscriber: `recv` returns `None`.
    closed: bool,
}

/// The one subscriber, and whether there is one. `frame` reads the flag before
/// it takes the lock, so a tap with nobody subscribed costs one load.
#[derive(Default)]
struct Slot {
    subscribed: AtomicBool,
    queue: Mutex<Option<Arc<Queue>>>,
}

pub struct CallTap {
    /// The fixed gain, linear: the board's `monitor_gain_db` (ADR 0046).
    gain: f32,
    slot: Arc<Slot>,
}

impl CallTap {
    pub fn new(gain_db: f32) -> CallTap {
        CallTap {
            gain: 10f32.powf(gain_db / 20.0),
            slot: Arc::default(),
        }
    }

    /// A frame before the gain, as `capture_loop` gets it.
    pub fn frame(&self, before_gain: &[i16]) {
        if !self.slot.subscribed.load(Ordering::Relaxed) {
            return;
        }
        let queue = self.slot.queue.lock().unwrap();
        // Checked under the lock: an unsubscribe may have run since the load.
        let Some(q) = queue.as_ref() else {
            return;
        };
        let frame: Vec<i16> = before_gain.iter().map(|&s| gained(s, self.gain)).collect();
        offer(&mut q.state.lock().unwrap(), frame);
        q.ready.notify_one();
    }

    /// A frame that mute dropped. Nothing from before the mute may come out
    /// after it, so the subscriber's queue is cleared.
    pub fn muted_frame(&self) {
        if !self.slot.subscribed.load(Ordering::Relaxed) {
            return;
        }
        let queue = self.slot.queue.lock().unwrap();
        if let Some(q) = queue.as_ref() {
            let mut qs = q.state.lock().unwrap();
            qs.frames.clear();
            qs.dropped = 0;
        }
    }

    /// Subscribe to the frames that arrive from now on. A subscriber already
    /// there is ended: its `recv` returns `None`.
    pub fn subscribe(&self) -> CallSubscriber {
        let queue = Arc::new(Queue {
            state: Mutex::new(QueueState::default()),
            ready: Notify::new(),
        });
        let mut slot = self.slot.queue.lock().unwrap();
        if let Some(old) = slot.replace(queue.clone()) {
            old.state.lock().unwrap().closed = true;
            old.ready.notify_one();
        }
        self.slot.subscribed.store(true, Ordering::Relaxed);
        CallSubscriber {
            queue,
            slot: self.slot.clone(),
        }
    }
}

impl Default for CallTap {
    /// A computer has no board, so no gain.
    fn default() -> CallTap {
        CallTap::new(0.0)
    }
}

/// Queue a frame. A full queue drops its oldest frame: the call should hear
/// the room as it is now, and the gap says what it missed.
fn offer(qs: &mut QueueState, frame: Vec<i16>) {
    if qs.frames.len() == QUEUE_FRAMES {
        qs.frames.pop_front();
        qs.dropped += 1;
    }
    qs.frames.push_back(frame);
}

/// The fixed gain, saturating, as `apply_gain` in pinnad's main does for the
/// AGC's gain.
fn gained(sample: i16, gain: f32) -> i16 {
    (f32::from(sample) * gain).round().clamp(-32768.0, 32767.0) as i16
}

/// The call's end of the tap. Dropping it unsubscribes.
pub struct CallSubscriber {
    queue: Arc<Queue>,
    slot: Arc<Slot>,
}

impl CallSubscriber {
    /// The next frame, or the gap before it. `None` once another subscriber
    /// has replaced this one.
    pub async fn recv(&mut self) -> Option<Item> {
        loop {
            {
                let mut qs = self.queue.state.lock().unwrap();
                if qs.closed {
                    return None;
                }
                if qs.dropped > 0 {
                    return Some(Item::Gap(std::mem::take(&mut qs.dropped)));
                }
                if let Some(frame) = qs.frames.pop_front() {
                    return Some(Item::Audio(frame));
                }
            }
            // A notify with no waiter is kept, so one sent between the check
            // above and this wait is not lost.
            self.queue.ready.notified().await;
        }
    }
}

impl Drop for CallSubscriber {
    fn drop(&mut self) {
        let mut queue = self.slot.queue.lock().unwrap();
        // A subscriber that was replaced leaves the one that replaced it.
        if queue.as_ref().is_some_and(|q| Arc::ptr_eq(q, &self.queue)) {
            *queue = None;
            self.slot.subscribed.store(false, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_millis(50);
    const LOUD: i16 = 2000;

    /// A frame of one value, 20 ms.
    fn frame(v: i16) -> [i16; FRAME_SAMPLES] {
        [v; FRAME_SAMPLES]
    }

    /// The next item, or a failure if nothing comes within `WAIT`.
    async fn next(sub: &mut CallSubscriber) -> Item {
        tokio::time::timeout(WAIT, sub.recv())
            .await
            .expect("an item")
            .expect("not closed")
    }

    #[tokio::test]
    async fn nothing_before_subscribe_is_sent() {
        let tap = CallTap::new(0.0);
        tap.frame(&frame(10));
        tap.frame(&frame(10));
        let mut sub = tap.subscribe();
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
        tap.frame(&frame(20));
        assert_eq!(next(&mut sub).await, Item::Audio(vec![20; FRAME_SAMPLES]));
    }

    #[tokio::test]
    async fn the_gain_is_applied_and_saturates() {
        let tap = CallTap::new(20.0);
        let mut sub = tap.subscribe();
        let mut f = [0i16; FRAME_SAMPLES];
        f[0] = 10;
        f[1] = 4000;
        f[2] = -4000;
        tap.frame(&f);
        let Item::Audio(c) = next(&mut sub).await else {
            panic!("audio first");
        };
        assert_eq!(c[0], 100);
        assert_eq!(c[1], 32767);
        assert_eq!(c[2], -32768);
    }

    #[tokio::test]
    async fn overflow_drops_the_oldest_and_reports_a_gap() {
        let tap = CallTap::new(0.0);
        let mut sub = tap.subscribe();
        // Frames 0 to 11: the queue holds ten, so frames 0 and 1 are dropped.
        for v in 0..12i16 {
            tap.frame(&frame(v));
        }
        assert_eq!(next(&mut sub).await, Item::Gap(2));
        for v in 2..12i16 {
            assert_eq!(next(&mut sub).await, Item::Audio(vec![v; FRAME_SAMPLES]));
        }
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
    }

    #[tokio::test]
    async fn mute_clears_the_queue() {
        let tap = CallTap::new(0.0);
        let mut sub = tap.subscribe();
        tap.frame(&frame(7));
        tap.frame(&frame(7));
        tap.muted_frame();
        tap.frame(&frame(9));
        // Nothing from before the mute, and no gap for it either.
        assert_eq!(next(&mut sub).await, Item::Audio(vec![9; FRAME_SAMPLES]));
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
    }

    #[tokio::test]
    async fn a_second_subscribe_ends_the_first() {
        let tap = CallTap::new(0.0);
        let mut a = tap.subscribe();
        let mut b = tap.subscribe();
        let ended = tokio::time::timeout(WAIT, a.recv())
            .await
            .expect("a ends at once");
        assert!(ended.is_none());
        tap.frame(&frame(1));
        assert_eq!(next(&mut b).await, Item::Audio(vec![1; FRAME_SAMPLES]));
        // Dropping the ended one leaves the one that replaced it.
        drop(a);
        tap.frame(&frame(2));
        assert_eq!(next(&mut b).await, Item::Audio(vec![2; FRAME_SAMPLES]));
    }

    #[tokio::test]
    async fn dropping_the_subscriber_unsubscribes() {
        let tap = CallTap::new(0.0);
        let sub = tap.subscribe();
        assert!(tap.slot.subscribed.load(Ordering::Relaxed));
        drop(sub);
        assert!(!tap.slot.subscribed.load(Ordering::Relaxed));
        assert!(tap.slot.queue.lock().unwrap().is_none());
    }

    #[test]
    fn with_no_subscriber_a_frame_is_a_no_op() {
        let tap = CallTap::new(6.0);
        tap.frame(&frame(LOUD));
        tap.muted_frame();
        assert!(tap.slot.queue.lock().unwrap().is_none());
    }
}
