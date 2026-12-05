//! Calls between members of a satellite group (ADR 0037): one satellite's
//! microphone to another's live lane, 20 ms at a time.
//!
//! [`tap`] takes the microphone before the AGC, at a fixed gain, and hands
//! each 20 ms frame to the one call that subscribes. Nothing from before the
//! answer is sent.

#![allow(dead_code)]

pub mod tap;
