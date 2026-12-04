//! The baby monitor's tap (ADR 0046): the microphone frames before the AGC, at
//! a fixed gain per board, cut into 100 ms chunks and handed to up to three
//! listeners.
//!
//! `capture_loop` calls `frame` for every frame while the monitor is armed, and
//! `muted_frame` for each frame that mute drops. The tap keeps a 1 s pre-roll,
//! which mute clears, and a noise decision per chunk ([`super::noise`]). Each
//! listener has its own queue of 2 s: a listener that falls behind loses its
//! oldest chunks, and is told how many with `Item::Gap`. Nothing is recorded.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use super::noise::{NoiseDetector, Sensitivity};

/// Frames per chunk: five 20 ms frames, 100 ms.
const CHUNK_FRAMES: usize = 5;
/// Samples per chunk: 100 ms at 16 kHz.
const CHUNK_SAMPLES: usize = 1600;
/// The pre-roll: the last ten chunks, 1 s.
const PREROLL_CHUNKS: usize = 10;
/// A listener's queue: twenty chunks, 2 s.
const QUEUE_CHUNKS: usize = 20;
/// Listeners at once. A fourth is refused (ADR 0046).
pub const MAX_LISTENERS: usize = 3;
/// A frame this recent means the microphone is alive.
const ALIVE: Duration = Duration::from_secs(1);

/// What a listener gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Only while the room is noisy, with the pre-roll at its onset.
    OnNoise,
    /// Every chunk, for as long as the listener is connected.
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NotArmed,
    Full,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Item {
    /// One chunk: 1600 samples, 16 kHz mono.
    Audio(Vec<i16>),
    /// Chunks dropped since the last item, because the listener fell behind.
    Gap { chunks: u32 },
}

/// One listener's queue, shared with the tap.
struct Queue {
    mode: Mode,
    state: Mutex<QueueState>,
    ready: Notify,
}

#[derive(Default)]
struct QueueState {
    chunks: VecDeque<Vec<i16>>,
    /// Chunks dropped from the front since the last gap was reported.
    dropped: u32,
    /// `OnNoise`: the room was noisy with the last chunk, so the next one
    /// sends no pre-roll.
    live: bool,
    /// The tap is disarmed: `recv` returns `None`.
    closed: bool,
}

/// Queue a chunk. A full queue drops its oldest chunk: the listener should
/// hear the room as it is now, and the gap says what it missed.
fn offer(qs: &mut QueueState, chunk: Vec<i16>) {
    if qs.chunks.len() == QUEUE_CHUNKS {
        qs.chunks.pop_front();
        qs.dropped += 1;
    }
    qs.chunks.push_back(chunk);
}

/// The fixed gain, saturating, as `apply_gain` in pinnad's main does for the
/// AGC's gain.
fn gained(sample: i16, gain: f32) -> i16 {
    (f32::from(sample) * gain).round().clamp(-32768.0, 32767.0) as i16
}

/// Everything the tap knows about the room. Cleared by mute and disarm.
#[derive(Default)]
struct State {
    /// The chunk being collected, gained.
    partial: Vec<i16>,
    /// Frames in `partial`.
    frames: usize,
    /// The last `PREROLL_CHUNKS` chunks, oldest first.
    preroll: VecDeque<Vec<i16>>,
    detector: NoiseDetector,
    /// When the last frame arrived, muted or not.
    last_frame: Option<Instant>,
    /// Whether that frame was one mute dropped.
    last_muted: bool,
}

impl State {
    /// The room's audio and its noise. The last frame's time stays.
    fn clear(&mut self) {
        self.partial.clear();
        self.frames = 0;
        self.preroll.clear();
        self.detector.reset();
    }
}

pub struct Tap {
    /// The fixed gain, linear: the board's `monitor_gain_db` (ADR 0046).
    gain: f32,
    armed: AtomicBool,
    /// Audio left the room with the last chunk: an `Always` listener is
    /// queued, or an `OnNoise` one while the room is noisy. Set per chunk.
    sending: AtomicBool,
    state: Mutex<State>,
    /// Lock order: `state`, then `listeners`, then a queue's state.
    listeners: Arc<Mutex<Vec<Arc<Queue>>>>,
}

impl Tap {
    pub fn new(gain_db: f32) -> Tap {
        Tap {
            gain: 10f32.powf(gain_db / 20.0),
            armed: AtomicBool::new(false),
            sending: AtomicBool::new(false),
            state: Mutex::new(State::default()),
            listeners: Arc::default(),
        }
    }

    /// The Action long press arms the monitor in a later step (ADR 0046).
    pub fn arm(&self) {
        self.armed.store(true, Ordering::Relaxed);
    }

    /// Turn the monitor off: every listener's `recv` returns `None`.
    pub fn disarm(&self) {
        let mut st = self.state.lock().unwrap();
        self.armed.store(false, Ordering::Relaxed);
        self.sending.store(false, Ordering::Relaxed);
        // The owner's Sensitivity outlasts the room.
        st.clear();
        st.last_frame = None;
        st.last_muted = false;
        for q in self.listeners.lock().unwrap().drain(..) {
            let mut qs = q.state.lock().unwrap();
            qs.closed = true;
            q.ready.notify_one();
        }
    }

    /// One load while disarmed, which is most of the time.
    pub fn armed(&self) -> bool {
        self.armed.load(Ordering::Relaxed)
    }

    /// A frame before the gain, as `capture_loop` gets it.
    pub fn frame(&self, before_gain: &[i16]) {
        self.frame_at(before_gain, Instant::now());
    }

    /// A frame that mute dropped. Nothing from before the mute may come out
    /// after it, so the partial chunk, the pre-roll and the noise go.
    pub fn muted_frame(&self) {
        self.muted_frame_at(Instant::now());
    }

    /// Whether a frame, muted or not, arrived within the last second.
    pub fn capture_ok(&self, now: Instant) -> bool {
        self.state
            .lock()
            .unwrap()
            .last_frame
            .is_some_and(|t| now.saturating_duration_since(t) <= ALIVE)
    }

    /// Whether the last frame, within the last second, was one mute dropped.
    /// The heartbeat says so, so a listener can tell mute from a dead room.
    pub fn muted(&self, now: Instant) -> bool {
        let st = self.state.lock().unwrap();
        st.last_muted
            && st
                .last_frame
                .is_some_and(|t| now.saturating_duration_since(t) <= ALIVE)
    }

    /// Whether audio leaves the room now, as of the last chunk.
    pub fn sending(&self) -> bool {
        self.sending.load(Ordering::Relaxed)
    }

    /// Whether the room is noisy now.
    pub fn noisy(&self) -> bool {
        self.state.lock().unwrap().detector.noisy()
    }

    pub fn set_sensitivity(&self, sensitivity: Sensitivity) {
        self.state
            .lock()
            .unwrap()
            .detector
            .set_sensitivity(sensitivity);
    }

    pub fn subscribe(&self, mode: Mode) -> Result<Subscriber, Refused> {
        // Under the state lock, so a disarm can't interleave with it.
        let _st = self.state.lock().unwrap();
        if !self.armed() {
            return Err(Refused::NotArmed);
        }
        let mut listeners = self.listeners.lock().unwrap();
        if listeners.len() >= MAX_LISTENERS {
            return Err(Refused::Full);
        }
        let queue = Arc::new(Queue {
            mode,
            state: Mutex::new(QueueState::default()),
            ready: Notify::new(),
        });
        listeners.push(queue.clone());
        Ok(Subscriber {
            queue,
            listeners: self.listeners.clone(),
        })
    }

    fn frame_at(&self, before_gain: &[i16], now: Instant) {
        let mut st = self.state.lock().unwrap();
        // Checked under the lock: a disarm may have run since the caller looked.
        if !self.armed() {
            return;
        }
        st.last_frame = Some(now);
        st.last_muted = false;
        st.partial
            .extend(before_gain.iter().map(|&s| gained(s, self.gain)));
        st.frames += 1;
        if st.frames < CHUNK_FRAMES {
            return;
        }
        st.frames = 0;
        let chunk = std::mem::replace(&mut st.partial, Vec::with_capacity(CHUNK_SAMPLES));
        self.complete(&mut st, chunk);
    }

    fn muted_frame_at(&self, now: Instant) {
        let mut st = self.state.lock().unwrap();
        if !self.armed() {
            return;
        }
        st.last_frame = Some(now);
        st.last_muted = true;
        // Nothing from before the mute may leave the room, so not even the
        // chunk the listeners last got.
        self.sending.store(false, Ordering::Relaxed);
        st.clear();
    }

    /// A whole chunk: the noise decision, then the listeners, then the pre-roll
    /// takes it.
    fn complete(&self, st: &mut State, chunk: Vec<i16>) {
        let verdict = st.detector.push(pinna_audio::agc::mean_square(&chunk));
        let listeners = self.listeners.lock().unwrap();
        let mut sending = false;
        for q in listeners.iter() {
            let mut qs = q.state.lock().unwrap();
            match q.mode {
                Mode::Always => {
                    sending = true;
                    offer(&mut qs, chunk.clone());
                }
                Mode::OnNoise if verdict.noisy => {
                    sending = true;
                    if !qs.live {
                        for old in &st.preroll {
                            offer(&mut qs, old.clone());
                        }
                        qs.live = true;
                    }
                    offer(&mut qs, chunk.clone());
                }
                Mode::OnNoise => qs.live = false,
            }
            q.ready.notify_one();
        }
        drop(listeners);
        self.sending.store(sending, Ordering::Relaxed);
        st.preroll.push_back(chunk);
        if st.preroll.len() > PREROLL_CHUNKS {
            st.preroll.pop_front();
        }
    }
}

impl Default for Tap {
    /// A computer has no board, so no gain.
    fn default() -> Tap {
        Tap::new(0.0)
    }
}

/// One listener. Dropping it leaves the tap.
pub struct Subscriber {
    queue: Arc<Queue>,
    listeners: Arc<Mutex<Vec<Arc<Queue>>>>,
}

impl Subscriber {
    /// The next chunk, or the gap before it. `None` once the tap is disarmed.
    pub async fn recv(&mut self) -> Option<Item> {
        loop {
            {
                let mut qs = self.queue.state.lock().unwrap();
                if qs.closed {
                    return None;
                }
                if qs.dropped > 0 {
                    return Some(Item::Gap {
                        chunks: std::mem::take(&mut qs.dropped),
                    });
                }
                if let Some(chunk) = qs.chunks.pop_front() {
                    return Some(Item::Audio(chunk));
                }
            }
            // A notify with no waiter is kept, so one sent between the check
            // above and this wait is not lost.
            self.queue.ready.notified().await;
        }
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.listeners
            .lock()
            .unwrap()
            .retain(|q| !Arc::ptr_eq(q, &self.queue));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_millis(50);

    /// A frame of one value, 20 ms.
    fn frame(v: i16) -> [i16; 320] {
        [v; 320]
    }

    /// A tap that is armed, with the gain in dB.
    fn armed(gain_db: f32) -> Tap {
        let tap = Tap::new(gain_db);
        tap.arm();
        tap
    }

    /// Five frames of one value: one chunk.
    fn chunk(tap: &Tap, v: i16) {
        for _ in 0..CHUNK_FRAMES {
            tap.frame(&frame(v));
        }
    }

    /// Quiet room: 10 is below the minimum floor. Loud: 2000 is far above it.
    const QUIET: i16 = 10;
    const LOUD: i16 = 2000;

    /// The next item, or a failure if nothing comes within `WAIT`.
    async fn next(sub: &mut Subscriber) -> Item {
        tokio::time::timeout(WAIT, sub.recv())
            .await
            .expect("an item")
            .expect("not closed")
    }

    #[tokio::test]
    async fn the_gain_is_applied_and_saturates() {
        let tap = armed(20.0);
        let mut sub = tap.subscribe(Mode::Always).unwrap();
        tap.frame(&frame(10));
        tap.frame(&frame(4000));
        tap.frame(&frame(-4000));
        chunk(&tap, 0);
        chunk(&tap, 0);
        let Item::Audio(c) = next(&mut sub).await else {
            panic!("audio first");
        };
        assert_eq!(c[0], 100);
        assert_eq!(c[320], 32767);
        assert_eq!(c[640], -32768);
    }

    #[tokio::test]
    async fn five_frames_make_one_chunk() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::Always).unwrap();
        for _ in 0..4 {
            tap.frame(&frame(QUIET));
        }
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
        tap.frame(&frame(QUIET));
        let Item::Audio(c) = next(&mut sub).await else {
            panic!("audio");
        };
        assert_eq!(c.len(), CHUNK_SAMPLES);
    }

    #[tokio::test]
    async fn always_gets_every_chunk() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::Always).unwrap();
        for _ in 0..3 {
            chunk(&tap, QUIET);
        }
        for _ in 0..3 {
            assert!(matches!(next(&mut sub).await, Item::Audio(_)));
        }
    }

    #[tokio::test]
    async fn on_noise_is_silent_while_quiet() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::OnNoise).unwrap();
        for _ in 0..20 {
            chunk(&tap, QUIET);
        }
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
    }

    #[tokio::test]
    async fn on_noise_sends_the_pre_roll_at_onset_then_while_noise_lasts() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::OnNoise).unwrap();
        // Twelve quiet chunks fill the pre-roll with ten. Two loud chunks are
        // not yet noise, but they are in the pre-roll.
        for _ in 0..12 {
            chunk(&tap, QUIET);
        }
        chunk(&tap, LOUD);
        chunk(&tap, LOUD);
        chunk(&tap, LOUD);
        // Onset at the third loud chunk: the pre-roll is the ten before it,
        // then the chunk itself.
        let mut got = Vec::new();
        for _ in 0..11 {
            let Item::Audio(c) = next(&mut sub).await else {
                panic!("audio");
            };
            got.push(c[0]);
        }
        assert_eq!(got[..8], [QUIET; 8]);
        assert_eq!(got[8..], [LOUD, LOUD, LOUD]);
        // Noise lasts 5 s after the last loud chunk, and quiet chunks in that
        // time are sent too.
        chunk(&tap, QUIET);
        assert_eq!(
            next(&mut sub).await,
            Item::Audio(vec![QUIET; CHUNK_SAMPLES])
        );
    }

    #[tokio::test]
    async fn a_slow_listener_gets_a_gap_then_the_newest_audio() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::Always).unwrap();
        // Chunk k is all (k + 1) * 100.
        for k in 0..25i16 {
            chunk(&tap, (k + 1) * 100);
        }
        assert_eq!(next(&mut sub).await, Item::Gap { chunks: 5 });
        let Item::Audio(first) = next(&mut sub).await else {
            panic!("audio");
        };
        assert_eq!(first[0], 600);
        for _ in 1..QUEUE_CHUNKS {
            next(&mut sub).await;
        }
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
    }

    #[tokio::test]
    async fn a_fourth_listener_is_refused_until_one_leaves() {
        let tap = armed(0.0);
        let a = tap.subscribe(Mode::Always).unwrap();
        let _b = tap.subscribe(Mode::OnNoise).unwrap();
        let _c = tap.subscribe(Mode::Always).unwrap();
        assert_eq!(tap.subscribe(Mode::Always).err(), Some(Refused::Full));
        drop(a);
        assert!(tap.subscribe(Mode::Always).is_ok());
    }

    #[tokio::test]
    async fn a_listener_is_refused_while_disarmed() {
        let tap = Tap::new(0.0);
        assert_eq!(tap.subscribe(Mode::Always).err(), Some(Refused::NotArmed));
    }

    #[tokio::test]
    async fn disarm_ends_every_listener() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::Always).unwrap();
        chunk(&tap, QUIET);
        tap.disarm();
        assert!(sub.recv().await.is_none());
        assert!(!tap.armed());
    }

    #[test]
    fn disarm_keeps_the_sensitivity() {
        let tap = armed(0.0);
        tap.set_sensitivity(Sensitivity::High);
        tap.disarm();
        assert_eq!(
            tap.state.lock().unwrap().detector.sensitivity(),
            Sensitivity::High
        );
    }

    #[tokio::test]
    async fn muted_frames_clear_the_pre_roll_and_the_partial_chunk() {
        let tap = armed(0.0);
        let mut sub = tap.subscribe(Mode::Always).unwrap();
        chunk(&tap, QUIET);
        next(&mut sub).await;
        tap.frame(&frame(QUIET));
        tap.muted_frame();
        {
            let st = tap.state.lock().unwrap();
            assert!(st.preroll.is_empty());
            assert!(st.partial.is_empty());
            assert_eq!(st.frames, 0);
        }
        // Four frames after the mute are not a chunk: the partial one is gone.
        for _ in 0..4 {
            tap.frame(&frame(QUIET));
        }
        assert!(tokio::time::timeout(WAIT, sub.recv()).await.is_err());
    }

    #[test]
    fn capture_ok_follows_the_injected_times() {
        let tap = armed(0.0);
        let t0 = Instant::now();
        assert!(!tap.capture_ok(t0));
        tap.frame_at(&frame(QUIET), t0);
        assert!(tap.capture_ok(t0 + Duration::from_millis(500)));
        assert!(!tap.capture_ok(t0 + Duration::from_millis(1500)));
        let t1 = t0 + Duration::from_secs(2);
        tap.muted_frame_at(t1);
        assert!(tap.capture_ok(t1 + Duration::from_millis(500)));
        assert!(!tap.capture_ok(t1 + Duration::from_millis(1500)));
    }

    #[test]
    fn muted_follows_the_last_frame_for_a_second() {
        let tap = armed(0.0);
        let t0 = Instant::now();
        assert!(!tap.muted(t0));
        tap.muted_frame_at(t0);
        assert!(tap.muted(t0 + Duration::from_millis(500)));
        assert!(!tap.muted(t0 + Duration::from_millis(1500)));
        // A frame that isn't muted ends the mute at once.
        let t1 = t0 + Duration::from_secs(2);
        tap.muted_frame_at(t1);
        tap.frame_at(&frame(QUIET), t1 + Duration::from_millis(10));
        assert!(!tap.muted(t1 + Duration::from_millis(20)));
    }

    #[tokio::test]
    async fn sending_follows_the_listeners_and_the_noise() {
        let tap = armed(0.0);
        assert!(!tap.sending());
        // An `Always` listener: audio leaves with every chunk.
        let always = tap.subscribe(Mode::Always).unwrap();
        chunk(&tap, QUIET);
        assert!(tap.sending());
        drop(always);
        // The listener leaves: the next chunk says so.
        chunk(&tap, QUIET);
        assert!(!tap.sending());
        // An `OnNoise` listener sends only while the room is noisy.
        let _on_noise = tap.subscribe(Mode::OnNoise).unwrap();
        chunk(&tap, QUIET);
        assert!(!tap.sending());
        for _ in 0..3 {
            chunk(&tap, LOUD);
        }
        assert!(tap.sending());
        // Mute stops it at once, and disarm too.
        tap.muted_frame();
        assert!(!tap.sending());
        chunk(&tap, LOUD);
        assert!(!tap.sending());
        tap.disarm();
        assert!(!tap.sending());
    }

    #[test]
    fn a_disarmed_tap_does_nothing() {
        let tap = Tap::new(6.0);
        let t0 = Instant::now();
        for _ in 0..10 {
            tap.frame_at(&frame(LOUD), t0);
            tap.muted_frame_at(t0);
        }
        {
            let st = tap.state.lock().unwrap();
            assert!(st.partial.is_empty());
            assert!(st.preroll.is_empty());
            assert!(st.last_frame.is_none());
        }
        assert!(!tap.capture_ok(t0));
        assert!(!tap.noisy());
    }
}
