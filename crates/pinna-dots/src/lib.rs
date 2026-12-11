//! Calls to ChatGPT Dots through a dotdot bridge, without audio or sockets (ADR 0050).
//!
//! The bridge is dotdot's `dotdot bridge`, run unmodified on a computer in the home: it keeps
//! a browser signed in to the owner's ChatGPT account on the Dots page and routes the call's
//! audio between that browser and one satellite. This crate is the satellite's side of that
//! link: the wire format ([`protocol`]), the bridge address and where plain WebSocket may go
//! ([`endpoint`]), the call's rules ([`session`]) and the reconnect wait ([`backoff`]).
//! `pinnad` owns the socket, the microphone and the speaker; the speaker's live lane
//! buffers the Dot's voice as it does a call between satellites.
//!
//! Everything that depends on how ChatGPT Dots and dotdot work today is in this crate or on
//! the server, so that a change there is a change here, not in `pinnad`.
//!
//! ```ignore
//! let mut s = Session::new(cfg, muted, Instant::now());
//! s.on_connected(now);                    // after the WebSocket handshake
//! s.start_call(TriggerSource::WakeWord, now);
//! while let Some(t) = s.poll_transmit() { /* send Text or Binary */ }
//! while let Some(e) = s.poll_event() { /* ring, microphone, speaker */ }
//! // then: on_text / on_binary for each message, on_mic_frame per 20 ms, on_tick at next_wakeup()
//! ```

pub mod backoff;
pub mod endpoint;
pub mod protocol;
pub mod session;

pub use backoff::Backoff;
pub use endpoint::{Endpoint, EndpointError};
pub use protocol::{SessionState, TriggerSource};
pub use session::{
    EndReason, Event, Failure, FailureKind, Phase, Session, SessionConfig, Transmit,
};
