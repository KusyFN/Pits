//! The baby monitor's sound (ADR 0046): the microphone before the AGC, at a
//! fixed gain, in 100 ms chunks for the listeners that play the room.
//!
//! [`tap`] takes the frames and hands the chunks out. [`noise`] decides, per
//! chunk, whether the room is noisy, which the `OnNoise` listeners follow.
//! Nothing arms the monitor yet: the Action long press that turns it on is
//! the next step of ADR 0046, so until then nothing calls most of this.

#![allow(dead_code)]

pub mod noise;
pub mod tap;
