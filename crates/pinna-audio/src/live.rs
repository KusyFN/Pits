//! Live lane: a room's audio as it arrives, beside the voice and media lanes
//! (ADR 0046).
//!
//! The listener sends 16 kHz mono chunks of about 100 ms. The lane duplicates
//! them to stereo, resamples them to the speaker's rate on the sender's clock
//! (see [`crate::rate`]) and queues them in 20 ms chunks. It sounds once
//! its [`LiveBuffer`]'s target is queued, fades out when it runs dry and
//! buffers again. It stays open between bursts, so the speaker session stays open,
//! and it never holds the voice queue. The speaker's feeder mixes it, and the
//! actor drives it through [`LiveHandle`].

use crate::decode::{OUT_RATE, VarResampler};
use crate::mix::{FADE, Ramp};
use crate::rate::{CHUNK_FRAMES, Fill, RateControl};
use crate::speaker::Cmd;
use std::collections::VecDeque;
use tokio::sync::mpsc;

/// The rate of the room's microphones, the lane's input.
const LIVE_RATE: u32 = 16_000;
/// Chunks queued before the lane starts sounding, and again after it runs
/// dry (200 ms). Placeholder: measured on Wi-Fi before release (ADR 0046).
const LIVE_TARGET_CHUNKS: usize = 10;
/// Beyond this many chunks (360 ms) the oldest audio is dropped back to
/// [`LIVE_TARGET_CHUNKS`], so a sender that runs ahead can't grow the delay.
/// Placeholder: measured on Wi-Fi before release (ADR 0046).
const LIVE_MAX_CHUNKS: usize = 18;

/// How much audio the lane queues before it sounds, and how much it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveBuffer {
    /// Chunks queued before the lane sounds, and again after it runs dry.
    pub target_chunks: usize,
    /// Beyond this many chunks the oldest audio is dropped back to
    /// `target_chunks`, so a sender that runs ahead can't grow the delay.
    pub max_chunks: usize,
}

impl LiveBuffer {
    /// A room the baby monitor plays (ADR 0046). Placeholder: measured on
    /// Wi-Fi before release.
    pub const ROOM: LiveBuffer = LiveBuffer {
        target_chunks: LIVE_TARGET_CHUNKS,
        max_chunks: LIVE_MAX_CHUNKS,
    };
    /// A call between members: delay matters most in a call, so the buffer is
    /// shorter. Placeholders: measured on Wi-Fi before release (ADR 0037).
    pub const CALL: LiveBuffer = LiveBuffer {
        target_chunks: 3,
        max_chunks: 10,
    };
}

/// What the actor does to the live lane, sent by a [`LiveHandle`].
pub(crate) enum LiveCmd {
    Open(LiveBuffer),
    /// 16 kHz mono samples of the room, any length.
    Push(Vec<i16>),
    Reset,
    Close,
    Gain(f32),
}

/// The live lane as the speaker's feeder mixes it. Owned by the actor.
pub(crate) struct LiveLane {
    open: bool,
    /// Interleaved 48 kHz stereo, [`CHUNK_FRAMES`] frames each.
    chunks: VecDeque<Vec<i16>>,
    /// Frames of the front chunk already played.
    read: usize,
    /// The queue has reached its target and has not run dry since.
    playing: bool,
    /// The buffer of the last open.
    buffer: LiveBuffer,
    /// Ramps up when the lane starts, down when it runs dry or is reset, so
    /// it never clicks.
    fade: Ramp,
    /// Linear gain the caller sets, inside the master gain.
    pub(crate) gain: f32,
    resampler: VarResampler,
    rate: RateControl,
    /// Resampled audio short of a whole chunk.
    out: Vec<i16>,
    /// The last frame played: what the fade-out ramps down from.
    last: (f32, f32),
}

impl LiveLane {
    pub(crate) fn new() -> LiveLane {
        LiveLane {
            open: false,
            chunks: VecDeque::new(),
            read: 0,
            playing: false,
            buffer: LiveBuffer::ROOM,
            fade: Ramp::new(0.0, FADE),
            gain: 1.0,
            resampler: VarResampler::new(LIVE_RATE, OUT_RATE),
            rate: RateControl::new(LiveBuffer::ROOM.target_chunks * CHUNK_FRAMES),
            out: Vec::with_capacity(CHUNK_FRAMES * 2),
            last: (0.0, 0.0),
        }
    }

    pub(crate) fn apply(&mut self, cmd: LiveCmd) {
        match cmd {
            LiveCmd::Open(buffer) => {
                self.open = true;
                self.set_buffer(buffer);
            }
            LiveCmd::Push(samples) => self.push(&samples),
            LiveCmd::Reset => self.reset(),
            LiveCmd::Close => {
                self.reset();
                self.open = false;
            }
            LiveCmd::Gain(gain) => self.gain = gain,
        }
    }

    /// The rate control holds the buffer's target depth, so it is rebuilt for a
    /// new one. Its integral is what the sender's clock is off by, which the
    /// buffer doesn't change, so it is kept.
    fn set_buffer(&mut self, buffer: LiveBuffer) {
        if buffer.target_chunks != self.buffer.target_chunks {
            let integral = self.rate.integral;
            self.rate = RateControl::new(buffer.target_chunks * CHUNK_FRAMES);
            self.rate.integral = integral;
        }
        self.buffer = buffer;
    }

    /// Whether the speaker session must stay open for this lane.
    pub(crate) fn wants_session(&self) -> bool {
        self.open
    }

    fn push(&mut self, samples: &[i16]) {
        // A chunk that arrives after the lane closed is late: drop it.
        if !self.open {
            return;
        }
        let stereo: Vec<i16> = samples.iter().flat_map(|&s| [s, s]).collect();
        self.resampler.push(&stereo, &mut self.out);
        while self.out.len() >= CHUNK_FRAMES * 2 {
            let rest = self.out.split_off(CHUNK_FRAMES * 2);
            self.chunks
                .push_back(std::mem::replace(&mut self.out, rest));
            let mut dropped = false;
            if self.chunks.len() > self.buffer.max_chunks {
                let n = self.chunks.len() - self.buffer.target_chunks;
                self.chunks.drain(..n);
                self.read = 0;
                dropped = true;
            }
            let fill = Fill {
                chunks: self.chunks.len(),
                playing: self.playing,
                dropped,
            };
            let ppm = self.rate.update(fill, self.out.len() / 2);
            self.resampler.set_adjust_ppm(ppm);
        }
    }

    /// Drop the queue and the resampler's state, after a gap or a reconnect.
    /// The lane fades out and buffers again. The rate control's integral is
    /// what the sender's clock is off by, which a gap doesn't change, so the
    /// new resampler keeps that ratio.
    fn reset(&mut self) {
        self.chunks.clear();
        self.read = 0;
        self.out.clear();
        self.resampler = VarResampler::new(LIVE_RATE, OUT_RATE);
        self.resampler.set_adjust_ppm(self.rate.integral);
        self.playing = false;
        self.fade.set(0.0);
    }

    /// The next 48 kHz stereo frame, or `None` while the lane is silent.
    pub(crate) fn pull(&mut self) -> Option<(f32, f32)> {
        if !self.playing && self.chunks.len() >= self.buffer.target_chunks {
            self.playing = true;
            self.fade.set(1.0);
        }
        if self.playing {
            match self.next_frame() {
                Some(frame) => self.last = frame,
                None => {
                    // Ran dry: the last frame fades out over FADE.
                    self.playing = false;
                    self.fade.set(0.0);
                }
            }
        }
        let g = self.fade.tick();
        (g > 0.0).then_some((self.last.0 * g, self.last.1 * g))
    }

    fn next_frame(&mut self) -> Option<(f32, f32)> {
        let chunk = self.chunks.front()?;
        let i = self.read * 2;
        let frame = (f32::from(chunk[i]), f32::from(chunk[i + 1]));
        self.read += 1;
        if self.read == CHUNK_FRAMES {
            self.chunks.pop_front();
            self.read = 0;
        }
        Some(frame)
    }
}

/// Control of the speaker's live lane. Cheap to clone.
#[derive(Clone)]
pub struct LiveHandle {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl LiveHandle {
    pub(crate) fn new(tx: mpsc::UnboundedSender<Cmd>) -> LiveHandle {
        LiveHandle { tx }
    }

    fn send(&self, cmd: LiveCmd) {
        let _ = self.tx.send(Cmd::Live(cmd));
    }

    /// Open the lane for a room. The speaker stays open until [`close`](Self::close).
    pub fn open(&self) {
        self.open_with(LiveBuffer::ROOM);
    }

    /// Open the lane with a buffer: [`LiveBuffer::CALL`] for a call.
    pub fn open_with(&self, buffer: LiveBuffer) {
        self.send(LiveCmd::Open(buffer));
    }

    /// Queue 16 kHz mono samples of the room, of any length. Ignored unless
    /// the lane is open.
    pub fn push(&self, samples: Vec<i16>) {
        self.send(LiveCmd::Push(samples));
    }

    /// Drop the queue, after a gap or a reconnect: the lane buffers again.
    pub fn reset(&self) {
        self.send(LiveCmd::Reset);
    }

    /// Fade out and drop the queue. The speaker may then close its session.
    pub fn close(&self) {
        self.send(LiveCmd::Close);
    }

    /// Linear gain of the lane (default 1.0), inside the master gain.
    pub fn set_gain(&self, gain: f32) {
        self.send(LiveCmd::Gain(gain));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fade-out's length in frames, to bound what plays after a run ends.
    const FADE_FRAMES: usize = 960;

    fn open_lane() -> LiveLane {
        let mut lane = LiveLane::new();
        lane.apply(LiveCmd::Open(LiveBuffer::ROOM));
        lane
    }

    /// 100 ms of the room at 16 kHz.
    fn push_100ms(lane: &mut LiveLane, level: i16) {
        lane.apply(LiveCmd::Push(vec![level; 1600]));
    }

    /// Frames the queue holds, counting the part of a chunk not yet cut.
    fn queued(lane: &LiveLane) -> usize {
        lane.chunks.len() * CHUNK_FRAMES + lane.out.len() / 2
    }

    /// Buffer until the lane is ready to start, checking it stays silent.
    fn fill_to_target(lane: &mut LiveLane) {
        while lane.chunks.len() < LIVE_TARGET_CHUNKS {
            push_100ms(lane, 1000);
            if lane.chunks.len() < LIVE_TARGET_CHUNKS {
                assert!(lane.pull().is_none());
            }
        }
    }

    #[test]
    fn sixteen_khz_mono_becomes_stereo_at_three_times_the_rate() {
        let mut lane = open_lane();
        for _ in 0..3 {
            push_100ms(&mut lane, 1000);
        }
        // 300 ms in is 14 400 frames out, less the resampler's latency.
        let frames = queued(&lane);
        assert!((13_000..=14_400).contains(&frames), "{frames}");
        for chunk in &lane.chunks {
            assert!(chunk.chunks_exact(2).all(|f| f[0] == f[1]));
        }
    }

    #[test]
    fn silent_until_the_target_is_queued_then_sounds() {
        let mut lane = open_lane();
        assert!(lane.pull().is_none());
        fill_to_target(&mut lane);
        assert!(lane.pull().is_some());
    }

    #[test]
    fn runs_dry_then_buffers_to_the_target_again() {
        let mut lane = open_lane();
        fill_to_target(&mut lane);
        let playable = lane.chunks.len() * CHUNK_FRAMES;
        assert!(lane.pull().is_some());
        // Every queued frame sounds, then the fade-out ends the run.
        let mut played = 1;
        while lane.pull().is_some() {
            played += 1;
        }
        assert!(
            (playable..=playable + FADE_FRAMES).contains(&played),
            "{played} of {playable}"
        );
        assert!(lane.pull().is_none());
        // Back to silence until the target again.
        fill_to_target(&mut lane);
        assert!(lane.pull().is_some());
    }

    #[test]
    fn above_the_max_drops_back_to_the_target() {
        let mut lane = open_lane();
        let mut dropped = false;
        for _ in 0..60 {
            let before = lane.chunks.len();
            push_100ms(&mut lane, 1000);
            assert!(lane.chunks.len() <= LIVE_MAX_CHUNKS);
            if lane.chunks.len() < before {
                dropped = true;
                // The rest of that push can add a few chunks after the drop.
                assert!(
                    (LIVE_TARGET_CHUNKS..=LIVE_TARGET_CHUNKS + 5).contains(&lane.chunks.len()),
                    "{}",
                    lane.chunks.len()
                );
            }
        }
        assert!(dropped);
    }

    #[test]
    fn reset_empties_the_queue_and_buffers_again() {
        let mut lane = open_lane();
        fill_to_target(&mut lane);
        assert!(lane.pull().is_some());
        lane.apply(LiveCmd::Reset);
        assert!(lane.chunks.is_empty());
        assert!(lane.out.is_empty());
        while lane.pull().is_some() {}
        push_100ms(&mut lane, 1000);
        assert!(lane.pull().is_none());
        fill_to_target(&mut lane);
        assert!(lane.pull().is_some());
    }

    /// 20 ms of the room at 16 kHz: about one chunk.
    fn push_20ms(lane: &mut LiveLane, level: i16) {
        lane.apply(LiveCmd::Push(vec![level; 320]));
    }

    #[test]
    fn a_call_sounds_after_its_short_target_and_drops_above_its_max() {
        let mut lane = LiveLane::new();
        lane.apply(LiveCmd::Open(LiveBuffer::CALL));
        // Silent until the call's three chunks are queued, then sounding.
        while lane.chunks.len() < LiveBuffer::CALL.target_chunks {
            push_20ms(&mut lane, 1000);
            if lane.chunks.len() < LiveBuffer::CALL.target_chunks {
                assert!(lane.pull().is_none());
            }
        }
        assert!(lane.pull().is_some());
        // The backlog is dropped back to the call's target, not the room's.
        let mut dropped = false;
        for _ in 0..120 {
            let before = lane.chunks.len();
            push_20ms(&mut lane, 1000);
            assert!(lane.chunks.len() <= LiveBuffer::CALL.max_chunks);
            if lane.chunks.len() < before {
                dropped = true;
                assert!(
                    (LiveBuffer::CALL.target_chunks..=LiveBuffer::CALL.target_chunks + 2)
                        .contains(&lane.chunks.len()),
                    "{}",
                    lane.chunks.len()
                );
            }
        }
        assert!(dropped);
    }

    #[test]
    fn a_room_opened_with_room_keeps_the_room_buffer() {
        let mut lane = LiveLane::new();
        lane.apply(LiveCmd::Open(LiveBuffer::ROOM));
        // Three chunks is the call's target, not the room's: still silent.
        while lane.chunks.len() < LiveBuffer::CALL.target_chunks {
            push_20ms(&mut lane, 1000);
        }
        assert!(lane.pull().is_none());
    }

    #[test]
    fn open_holds_the_session_until_close() {
        let mut lane = LiveLane::new();
        assert!(!lane.wants_session());
        lane.apply(LiveCmd::Open(LiveBuffer::ROOM));
        assert!(lane.wants_session());
        push_100ms(&mut lane, 1000);
        lane.apply(LiveCmd::Close);
        assert!(!lane.wants_session());
        assert!(lane.chunks.is_empty() && lane.out.is_empty());
        // A chunk that arrives after close is dropped.
        push_100ms(&mut lane, 1000);
        assert_eq!(queued(&lane), 0);
    }
}
