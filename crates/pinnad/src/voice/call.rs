//! The Brain's side of a call between members (ADR 0037): it runs the
//! call's rules (`call::machine`) and carries out what they ask.
//!
//! Not built yet: every call is refused as unavailable.

use super::Brain;
use crate::call::{Event, Refusal};

impl Brain {
    pub(super) async fn call_event(&mut self, event: Event) {
        match event {
            Event::Dial { reply, .. } => {
                let _ = reply.send(Err(Refusal::Unavailable));
            }
            Event::Ring { reply, .. } => {
                let _ = reply.send(Err(Refusal::Unavailable));
            }
            Event::PickUp { reply, .. } => {
                let _ = reply.send(false);
            }
            Event::HangUp { .. }
            | Event::RingResult { .. }
            | Event::PickUpResult { .. }
            | Event::Media { .. } => {}
        }
    }
}
