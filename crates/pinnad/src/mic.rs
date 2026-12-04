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

/// Post-gain microphone routing and the shared 200 ms pre-roll.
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
                let preroll: Vec<_> = self.preroll.drain(..).collect();
                for frame in preroll {
                    self.feed_speaker(&frame);
                    self.send_local(frame);
                }
            }
            self.feed_speaker(&frame);
            self.send_local(frame);
        } else {
            if !tap.holding() {
                while self.preroll.len() >= PREROLL_FRAMES {
                    self.preroll.pop_front();
                }
            }
            self.preroll.push_back(frame);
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
