//! Rate control for a queue fed by a sender's clock (ADR 0011, ADR 0046).
//!
//! A live source runs on its sender's clock, not the speaker's, so its queue
//! drifts. [`RateControl`] keeps the queue at its target depth by nudging the
//! resampling ratio, a PI controller on the smoothed depth. The media lane's
//! live streams and the speaker's live lane each run one, at their own target.

/// Frames per queued chunk (20 ms at 48 kHz), the unit of [`Fill::chunks`].
pub(crate) const CHUNK_FRAMES: usize = 960;

/// Rate control: ppm of ratio adjustment per frame of queue error, and per
/// frame of error per chunk (integral). Tuned in simulation for a damped
/// response: locks onto a sender 300 ppm off within ~2 min and one 900 ppm
/// off within ~4 min, without drops under 30 ms of jitter.
const RATE_KP: f64 = 1.2;
const RATE_KI: f64 = 0.0006;
/// Rate control: weight of each chunk in the smoothed queue depth (~1 s).
const RATE_SMOOTH: f64 = 0.02;
/// Rate control: the adjustment never exceeds this.
const RATE_MAX_PPM: f64 = 1000.0;

/// The queue as the reader saw it after a push.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fill {
    pub chunks: usize,
    pub playing: bool,
    /// Audio was dropped since the last push (an overflow, or a late start
    /// trimmed): the depth jumped.
    pub dropped: bool,
}

/// Keeps a queue at its target depth by a PI controller on the smoothed
/// depth. With the queue steady, the latency is steady and known (ADR 0011).
pub(crate) struct RateControl {
    /// The depth to hold, in frames.
    target: usize,
    /// Smoothed queue depth in frames.
    depth: Option<f64>,
    /// Integral term in ppm: what the sender's clock is off by, once locked.
    pub(crate) integral: f64,
}

impl RateControl {
    pub(crate) fn new(target: usize) -> RateControl {
        RateControl {
            target,
            depth: None,
            integral: 0.0,
        }
    }

    /// After each pushed chunk, with `partial` resampled frames still short
    /// of the next chunk: the ratio adjustment in ppm (positive: the queue
    /// is too full, consume the input faster). The partial frames give the
    /// depth a resolution finer than a chunk, which a steady sender needs:
    /// whole chunks alone leave a dead zone the controller never leaves.
    /// While the lane buffers, only the integral holds; an overflow restarts
    /// the smoothing.
    pub(crate) fn update(&mut self, fill: Fill, partial: usize) -> f64 {
        let d = (fill.chunks * CHUNK_FRAMES + partial) as f64;
        if fill.dropped {
            self.depth = None;
        }
        let s = self.depth.get_or_insert(d);
        *s += RATE_SMOOTH * (d - *s);
        if !fill.playing {
            return self.integral;
        }
        // The partial chunk averages half a chunk.
        let e = *s - (self.target + CHUNK_FRAMES / 2) as f64;
        self.integral = (self.integral + RATE_KI * e).clamp(-RATE_MAX_PPM, RATE_MAX_PPM);
        (RATE_KP * e + self.integral).clamp(-RATE_MAX_PPM, RATE_MAX_PPM)
    }
}
