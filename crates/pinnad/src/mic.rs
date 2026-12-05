//! Microphone routing for Home Assistant and standalone runs (ADR 0017). The
//! frames of each request also go to the speaker tap (ADR 0038).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use bytes::Bytes;
use pinna_assist::audio::MicGain;
use pinna_vad::{Endpoint, EndpointConfig, Endpointer};
use tokio::sync::mpsc;

use crate::people::tap::Tap;

pub const MIC_QUEUE: usize = 64;
const PREROLL_FRAMES: usize = 10;
/// Home Assistant checks the wake word with the audio from this many frames
/// (1.5 s) before the detection, as ESPHome keeps it (ADR 0049).
const WAKE_AUDIO_FRAMES: usize = 75;
/// Frames after the detection that the request may wait before it streams
/// (1 s). Home Assistant accepts a word after 2 s, and an older detection is
/// no longer sent for checking.
const WAKE_AUDIO_HEADROOM: usize = 50;

/// The pre-roll of the last detection, while Home Assistant may still take it
/// (ADR 0049). `bytes` is the audio before the detection that Home Assistant
/// cuts off the front; `since` counts the frames pushed after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WakeMark {
    frames: usize,
    bytes: usize,
    since: usize,
}

/// The Brain's microphone route. Opening or replacing it changes the generation,
/// so the capture loop starts each route with the current pre-roll.
#[derive(Default)]
pub struct MicTap {
    gen_: AtomicU64,
    slot: Mutex<Option<mpsc::Sender<Bytes>>>,
    /// The shadow endpointer on the current Home Assistant stream, shared so the
    /// Brain can log it beside Home Assistant's own end of speech. The audio
    /// count moves every frame, so it is an atomic; the decision comes once.
    shadow_ms: AtomicU64,
    shadow_end: Mutex<Option<(Endpoint, u64)>>,
    /// The pre-roll keeps every frame while a wake word's window runs, so the
    /// request starts with the audio from the wake word on (ADR 0026).
    hold: AtomicBool,
    /// Home Assistant checks the wake word (ADR 0049), so the pre-roll is longer.
    wake_audio: AtomicBool,
    /// The pre-roll of the last detection, while Home Assistant may take it.
    mark: Mutex<Option<WakeMark>>,
    /// The Brain announced the wake audio: the pre-roll stays whole until the
    /// stream starts.
    keep: AtomicBool,
    /// The capture gain on the frames routed now, which the endpointers take
    /// out again to compare levels before the gain (ADR 0017).
    gain: MicGain,
    /// The level of the wake word that started the current Home Assistant
    /// request, before the gain, for the shadow endpointer's measurement.
    talker: Mutex<Option<f32>>,
}

/// How far the shadow endpointer got on the current Home Assistant stream.
/// Times count audio, not wall clock: milliseconds of microphone audio sent to
/// Home Assistant since the stream began, the pre-roll included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowReport {
    pub streamed_ms: u64,
    /// The shadow's decision, and how much audio it had seen when it made it.
    pub end: Option<(Endpoint, u64)>,
}

impl MicTap {
    pub fn open(&self, tx: mpsc::Sender<Bytes>) {
        let mut slot = self.slot.lock().unwrap();
        *slot = Some(tx);
        self.gen_.fetch_add(1, Ordering::SeqCst);
    }

    /// Keep the pre-roll whole until the window of a wake word ends.
    pub fn set_hold(&self, on: bool) {
        self.hold.store(on, Ordering::SeqCst);
    }

    fn holding(&self) -> bool {
        self.hold.load(Ordering::SeqCst)
    }

    /// The capture loop's gain on the frames it routes from now on.
    pub fn set_gain_db(&self, gain_db: f32) {
        self.gain.set_db(gain_db);
    }

    /// The gain, shared with a standalone run's listen.
    pub fn gain(&self) -> MicGain {
        self.gain.clone()
    }

    /// The wake word level the next Home Assistant streams are measured
    /// against: set when a request starts, kept for its follow-ups.
    pub fn set_talker_level(&self, dbfs: Option<f32>) {
        *self.talker.lock().unwrap() = dbfs;
    }

    /// Home Assistant checks the wake word, so each detection keeps its
    /// audio from before (ADR 0049).
    pub fn set_wake_audio(&self, on: bool) {
        self.wake_audio.store(on, Ordering::SeqCst);
    }

    pub fn wake_audio(&self) -> bool {
        self.wake_audio.load(Ordering::SeqCst)
    }

    /// The pre-roll of the last detection goes to Home Assistant, and it stays
    /// whole until the stream starts. Returns its length in bytes, or None
    /// when the detection is too old to send.
    pub fn take_wake_audio(&self) -> Option<u32> {
        let mark = (*self.mark.lock().unwrap())?;
        if mark.since > WAKE_AUDIO_HEADROOM {
            return None;
        }
        self.keep.store(true, Ordering::SeqCst);
        Some(mark.bytes as u32)
    }

    /// The request that took the wake audio ends before it streams.
    pub fn release_keep(&self) {
        self.keep.store(false, Ordering::SeqCst);
    }

    fn keeping(&self) -> bool {
        self.keep.load(Ordering::SeqCst)
    }

    /// The mark a stream start sends with, if the Brain kept its audio. The
    /// keep ends either way, and so does the mark.
    fn take_mark(&self) -> Option<WakeMark> {
        let kept = self.keep.swap(false, Ordering::SeqCst);
        let mark = self.mark.lock().unwrap().take();
        if kept { mark } else { None }
    }

    pub fn talker_level(&self) -> Option<f32> {
        *self.talker.lock().unwrap()
    }

    pub fn close(&self) {
        let mut slot = self.slot.lock().unwrap();
        slot.take();
        self.gen_.fetch_add(1, Ordering::SeqCst);
    }

    fn reset_shadow(&self) {
        self.shadow_ms.store(0, Ordering::Relaxed);
        *self.shadow_end.lock().unwrap() = None;
    }

    /// The shadow endpointer's progress on the current Home Assistant stream.
    /// It is only ever read for a log line.
    pub fn shadow_report(&self) -> ShadowReport {
        ShadowReport {
            streamed_ms: self.shadow_ms.load(Ordering::Relaxed),
            end: *self.shadow_end.lock().unwrap(),
        }
    }

    /// Refresh a capture loop's cached sender. Returns true only at a route edge.
    pub fn current(&self, seen: &mut u64, cached: &mut Option<mpsc::Sender<Bytes>>) -> bool {
        if self.gen_.load(Ordering::Acquire) == *seen {
            return false;
        }
        let slot = self.slot.lock().unwrap();
        let generation = self.gen_.load(Ordering::Acquire);
        if generation == *seen {
            return false;
        }
        *cached = slot.clone();
        *seen = generation;
        true
    }
}

/// The capture work for one frame. Home Assistant events are returned rather
/// than sent so routing stays synchronous and testable without a server.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Routed {
    pub home_assistant: Vec<Bytes>,
    pub end_home_assistant: bool,
    pub detect_wake: bool,
    pub reset_detector: bool,
}

/// Post-gain microphone routing and the shared pre-roll: 200 ms, or 1.5 s
/// when Home Assistant checks the wake word (ADR 0049).
#[derive(Default)]
pub struct MicRouter {
    preroll: VecDeque<Bytes>,
    generation: u64,
    local: Option<mpsc::Sender<Bytes>>,
    was_local: bool,
    was_streaming: bool,
    dropped: u64,
    /// A private endpointer run beside Home Assistant's own VAD (ADR 0017).
    /// Its decision is logged, never sent to Home Assistant.
    shadow: Option<Endpointer>,
    shadow_report: ShadowReport,
    /// Recognizes who speaks in each request, in both modes (ADR 0038).
    speaker: Option<Tap>,
}

impl MicRouter {
    pub fn with_speaker_tap(mut self, tap: Tap) -> Self {
        self.speaker = Some(tap);
        self
    }

    pub fn route(
        &mut self,
        frame: Bytes,
        streaming: bool,
        tap: &MicTap,
        noise_seed: Option<u64>,
    ) -> Routed {
        let route_changed = tap.current(&mut self.generation, &mut self.local);
        let local = !streaming && self.local.is_some();
        let new_local = local && (!self.was_local || route_changed);
        let mut routed = Routed {
            end_home_assistant: self.was_streaming && !streaming,
            reset_detector: (self.was_streaming && !streaming)
                || new_local
                || (self.was_local && !local),
            ..Routed::default()
        };

        if let Some(tap) = &mut self.speaker
            && ((self.was_streaming && !streaming) || (self.was_local && !local))
        {
            tap.end();
        }
        if self.was_streaming
            && !streaming
            && let Some(shadow) = self.shadow.take()
        {
            tracing::info!("listen, shadow endpointer: {}", shadow.summary());
        }

        // Home Assistant keeps priority if a stale local route overlaps its stream.
        if streaming {
            if !self.was_streaming {
                if let Some(tap) = &mut self.speaker {
                    tap.start();
                }
                self.shadow = Some(
                    Endpointer::new(EndpointConfig::REQUEST, noise_seed)
                        .with_talker_level(tap.talker_level()),
                );
                self.shadow_report = ShadowReport::default();
                tap.reset_shadow();
                // The Brain's kept audio, or the whole pre-roll of a held window, or
                // the usual 200 ms.
                let want = match tap.take_mark() {
                    Some(mark) => mark.frames + mark.since,
                    None if tap.holding() => usize::MAX,
                    None => PREROLL_FRAMES,
                };
                while self.preroll.len() > want {
                    self.preroll.pop_front();
                }
                let preroll: Vec<_> = self.preroll.drain(..).collect();
                for frame in preroll {
                    self.feed_shadow(&frame, tap);
                    self.feed_speaker(&frame);
                    routed.home_assistant.push(frame);
                }
            }
            self.feed_shadow(&frame, tap);
            self.feed_speaker(&frame);
            routed.home_assistant.push(frame);
        } else if local {
            if new_local {
                if let Some(tap) = &mut self.speaker {
                    tap.start();
                }
                // Only the longer wake word pre-roll is trimmed; a held window keeps all.
                if tap.wake_audio() {
                    while self.preroll.len() > PREROLL_FRAMES {
                        self.preroll.pop_front();
                    }
                }
                let preroll: Vec<_> = self.preroll.drain(..).collect();
                for frame in preroll {
                    self.feed_speaker(&frame);
                    self.send_local(frame);
                }
            }
            self.feed_speaker(&frame);
            self.send_local(frame);
        } else {
            if !tap.holding() && !tap.keeping() {
                let cap = if tap.wake_audio() {
                    WAKE_AUDIO_FRAMES + WAKE_AUDIO_HEADROOM
                } else {
                    PREROLL_FRAMES
                };
                while self.preroll.len() >= cap {
                    self.preroll.pop_front();
                }
            }
            self.preroll.push_back(frame);
            self.age_mark(tap);
            routed.detect_wake = true;
        }

        self.was_streaming = streaming;
        self.was_local = local;
        routed
    }

    /// Run the shadow endpointer over a frame that is going to Home Assistant.
    /// Its decision is stored on the tap; nothing here changes what Home
    /// Assistant receives.
    fn feed_shadow(&mut self, frame: &Bytes, tap: &MicTap) {
        let Some(shadow) = self.shadow.as_mut() else {
            return;
        };
        shadow.set_gain_db(tap.gain.db());
        let state = shadow.push_le(frame);
        // 16 kHz mono 16-bit: 32 bytes per millisecond.
        let report = &mut self.shadow_report;
        report.streamed_ms += frame.len() as u64 / 32;
        tap.shadow_ms.store(report.streamed_ms, Ordering::Relaxed);
        if state.is_terminal() && report.end.is_none() {
            report.end = Some((state, report.streamed_ms));
            *tap.shadow_end.lock().unwrap() = report.end;
        }
    }

    fn feed_speaker(&mut self, frame: &Bytes) {
        if let Some(tap) = &mut self.speaker {
            tap.frame(frame);
        }
    }

    /// The detection just routed: its pre-roll, up to 1.5 s, is kept for Home
    /// Assistant's check. Nothing is marked while a request keeps the audio of
    /// an earlier detection.
    pub fn mark_wake(&mut self, tap: &MicTap) {
        if !tap.wake_audio() || tap.keeping() {
            return;
        }
        while self.preroll.len() > WAKE_AUDIO_FRAMES {
            self.preroll.pop_front();
        }
        let bytes = self.preroll.iter().map(Bytes::len).sum();
        *tap.mark.lock().unwrap() = Some(WakeMark {
            frames: self.preroll.len(),
            bytes,
            since: 0,
        });
    }

    /// Count an idle frame against the mark. A mark that is too old is dropped,
    /// unless the Brain has taken it.
    fn age_mark(&self, tap: &MicTap) {
        let keep = tap.keeping();
        let mut mark = tap.mark.lock().unwrap();
        if let Some(m) = mark.as_mut() {
            m.since += 1;
            if m.since > WAKE_AUDIO_HEADROOM && !keep {
                *mark = None;
            }
        }
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn clear_preroll(&mut self) {
        self.preroll.clear();
    }

    fn send_local(&mut self, frame: Bytes) {
        let Some(tx) = &self.local else {
            return;
        };
        // A closed route means the run has stopped listening and the Brain
        // is about to close the tap; only a full queue drops a frame.
        if let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) = tx.try_send(frame) {
            self.dropped += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: u8) -> Bytes {
        Bytes::from(vec![value])
    }

    fn values(rx: &mut mpsc::Receiver<Bytes>) -> Vec<u8> {
        let mut values = Vec::new();
        while let Ok(frame) = rx.try_recv() {
            values.extend(frame);
        }
        values
    }

    #[test]
    fn a_new_local_route_flushes_preroll_without_home_assistant_audio() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        router.route(frame(1), false, &tap, None);
        router.route(frame(2), false, &tap, None);

        let (tx, mut rx) = mpsc::channel(MIC_QUEUE);
        tap.open(tx);
        let routed = router.route(frame(3), false, &tap, None);

        assert!(routed.home_assistant.is_empty());
        assert!(!routed.end_home_assistant);
        assert!(!routed.detect_wake);
        assert!(routed.reset_detector);
        assert_eq!(values(&mut rx), [1, 2, 3]);

        tap.close();
        let routed = router.route(frame(4), false, &tap, None);
        assert!(routed.home_assistant.is_empty());
        assert!(!routed.end_home_assistant);
        assert!(routed.detect_wake);
        assert!(routed.reset_detector);
    }

    #[test]
    fn a_held_preroll_keeps_the_audio_of_the_window() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        for i in 0..PREROLL_FRAMES as u8 {
            router.route(frame(i), false, &tap, None);
        }
        tap.set_hold(true);
        // Twice the normal pre-roll arrives during the window.
        for i in 100..120 {
            router.route(frame(i), false, &tap, None);
        }
        tap.set_hold(false);
        let (tx, mut rx) = mpsc::channel(MIC_QUEUE);
        tap.open(tx);
        router.route(frame(200), false, &tap, None);
        let heard = values(&mut rx);
        assert_eq!(heard.len(), PREROLL_FRAMES + 20 + 1);
        assert_eq!(heard[PREROLL_FRAMES], 100);
        assert_eq!(*heard.last().unwrap(), 200);
    }

    #[test]
    fn a_full_local_queue_drops_and_counts_the_frame() {
        let tap = MicTap::default();
        let (tx, mut rx) = mpsc::channel(1);
        tap.open(tx);
        let mut router = MicRouter::default();

        router.route(frame(1), false, &tap, None);
        router.route(frame(2), false, &tap, None);

        assert_eq!(router.dropped(), 1);
        assert_eq!(values(&mut rx), [1]);
    }

    #[test]
    fn a_new_generation_uses_preroll_gathered_since_the_last_route() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        let (first, mut first_rx) = mpsc::channel(MIC_QUEUE);
        tap.open(first);
        router.route(frame(1), false, &tap, None);
        assert_eq!(values(&mut first_rx), [1]);

        tap.close();
        router.route(frame(2), false, &tap, None);
        router.route(frame(3), false, &tap, None);
        let (second, mut second_rx) = mpsc::channel(MIC_QUEUE);
        tap.open(second);
        router.route(frame(4), false, &tap, None);

        assert_eq!(values(&mut second_rx), [2, 3, 4]);
    }

    #[test]
    fn home_assistant_routing_keeps_its_preroll_and_end_event() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        router.route(frame(1), false, &tap, None);
        router.route(frame(2), false, &tap, None);

        let routed = router.route(frame(3), true, &tap, None);
        assert_eq!(routed.home_assistant, [frame(1), frame(2), frame(3)]);
        assert!(!routed.end_home_assistant);
        assert!(!routed.detect_wake);

        let routed = router.route(frame(4), false, &tap, None);
        assert!(routed.home_assistant.is_empty());
        assert!(routed.end_home_assistant);
        assert!(routed.detect_wake);
        assert!(routed.reset_detector);
    }

    #[test]
    fn without_wake_audio_the_preroll_stays_at_200_ms() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        for i in 0..100 {
            router.route(frame(i), false, &tap, None);
        }
        router.route(frame(100), false, &tap, None);
        router.mark_wake(&tap);
        assert_eq!(tap.take_wake_audio(), None);

        let routed = router.route(frame(200), true, &tap, None);
        assert_eq!(routed.home_assistant.len(), PREROLL_FRAMES + 1);
    }

    /// Frames 0..=200 are idle, 200 being the detection; 201..=205 follow it,
    /// then the stream starts with 250.
    fn wake_router(tap: &MicTap) -> MicRouter {
        tap.set_wake_audio(true);
        let mut router = MicRouter::default();
        for i in 0..200 {
            router.route(frame(i), false, tap, None);
        }
        let routed = router.route(frame(200), false, tap, None);
        assert!(routed.detect_wake);
        router.mark_wake(tap);
        for i in 201..206 {
            router.route(frame(i), false, tap, None);
        }
        router
    }

    #[test]
    fn wake_audio_is_1_5_s_before_the_detection_and_comes_first() {
        let tap = MicTap::default();
        let mut router = wake_router(&tap);

        assert_eq!(tap.take_wake_audio(), Some(WAKE_AUDIO_FRAMES as u32));
        let heard = router.route(frame(250), true, &tap, None).home_assistant;
        // 75 frames before the detection (the detection included), 5 after it.
        assert_eq!(heard.len(), WAKE_AUDIO_FRAMES + 5 + 1);
        assert_eq!(heard[0], frame(126));
        assert_eq!(heard[74], frame(200));
        assert_eq!(heard[79], frame(205));
        assert_eq!(heard[80], frame(250));
    }

    #[test]
    fn a_stale_wake_mark_is_not_sent() {
        let tap = MicTap::default();
        let mut router = wake_router(&tap);
        for _ in 0..=WAKE_AUDIO_HEADROOM {
            router.route(frame(206), false, &tap, None);
        }

        assert_eq!(tap.take_wake_audio(), None);
        let heard = router.route(frame(250), true, &tap, None).home_assistant;
        assert_eq!(heard.len(), PREROLL_FRAMES + 1);
    }

    #[test]
    fn a_run_that_does_not_take_the_wake_audio_gets_200_ms() {
        let tap = MicTap::default();
        let mut router = wake_router(&tap);

        let heard = router.route(frame(250), true, &tap, None).home_assistant;
        assert_eq!(heard.len(), PREROLL_FRAMES + 1);
        assert_eq!(*heard.last().unwrap(), frame(250));
    }

    #[test]
    fn a_wake_audio_run_that_ends_before_streaming_gets_200_ms() {
        let tap = MicTap::default();
        let mut router = wake_router(&tap);
        assert_eq!(tap.take_wake_audio(), Some(WAKE_AUDIO_FRAMES as u32));
        tap.release_keep();

        let heard = router.route(frame(250), true, &tap, None).home_assistant;
        assert_eq!(heard.len(), PREROLL_FRAMES + 1);
    }

    #[test]
    fn a_held_window_keeps_everything_with_wake_audio_on() {
        let tap = MicTap::default();
        tap.set_wake_audio(true);
        tap.set_hold(true);
        let mut router = MicRouter::default();
        for i in 0..200 {
            router.route(frame(i), false, &tap, None);
        }
        let heard = router.route(frame(250), true, &tap, None).home_assistant;
        assert_eq!(heard.len(), 201);
    }

    /// One endpointer frame: 160 samples of 16-bit PCM, as the capture loop
    /// hands Home Assistant.
    fn pcm(amp: i16) -> Bytes {
        let mut out = Vec::with_capacity(320);
        for _ in 0..160 {
            out.extend_from_slice(&amp.to_le_bytes());
        }
        Bytes::from(out)
    }

    #[test]
    fn the_shadow_endpointer_runs_only_for_home_assistant_streams() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();

        // Idle frames feed the wake word, never the shadow endpointer.
        for _ in 0..600 {
            router.route(pcm(10), false, &tap, Some(256));
        }
        assert_eq!(tap.shadow_report(), ShadowReport::default());

        // A standalone route is not Home Assistant either.
        let (tx, _rx) = mpsc::channel(MIC_QUEUE);
        tap.open(tx);
        for _ in 0..100 {
            router.route(pcm(3000), false, &tap, Some(256));
        }
        assert_eq!(tap.shadow_report(), ShadowReport::default());
        tap.close();
    }

    #[test]
    fn the_shadow_endpointer_reports_the_end_of_speech_on_the_home_assistant_stream() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        for _ in 0..100 {
            router.route(pcm(3000), true, &tap, Some(256));
        }
        for _ in 0..120 {
            router.route(pcm(10), true, &tap, Some(256));
        }
        let report = tap.shadow_report();
        // 220 frames of 10 ms were streamed; speech stopped after 1000 ms.
        assert_eq!(report.streamed_ms, 2200);
        let (end, at) = report.end.unwrap();
        assert_eq!(end, Endpoint::Ended);
        assert!((1000..=2200).contains(&at), "ended after {at} ms");
    }

    #[test]
    fn the_shadow_endpointer_reports_no_speech_on_a_quiet_stream() {
        let tap = MicTap::default();
        let mut router = MicRouter::default();
        for _ in 0..520 {
            router.route(pcm(10), true, &tap, Some(256));
        }
        let (end, at) = tap.shadow_report().end.unwrap();
        assert_eq!(end, Endpoint::NoSpeech);
        // NoSpeech comes 5 s after the start, and the decision keeps its time.
        assert_eq!(at, 5000);
    }
}
