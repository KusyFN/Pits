//! Calls between members of a satellite group (ADR 0037): one member rings
//! another, the callee answers, and both send their microphones until one
//! side ends the call.
//!
//! [`machine`] holds the call's rules. [`tap`] takes the microphone before
//! the AGC, at a fixed gain, and hands each 20 ms frame to the one call that
//! subscribes; nothing from before the answer is sent.

// The rest of pinnad wires the module in step by step.
#![allow(dead_code)]

pub mod machine;
pub mod tap;
