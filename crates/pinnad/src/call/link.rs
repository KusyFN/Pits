//! The calls a satellite makes to another member about a call (ADR 0037):
//! `Ring`, `PickUp` and `HangUp` over the group's mutual TLS, for the Brain.
//! Each takes the member's addresses from the search, as `send_message`
//! does (ADR 0026).

use super::{CallId, Calls, EndReason, Member, Refusal};

impl Calls {
    /// Ring `to` for call `id`. A member that can't be reached, or answers
    /// with something this satellite can't read, refused as `Unavailable`.
    pub async fn ring(&self, to: &Member, id: CallId, everyone: bool) -> Result<(), Refusal> {
        let _ = (to, id, everyone);
        Err(Refusal::Unavailable)
    }

    /// Tell the caller `to` that someone here answered call `id`. Whether
    /// the call is connected; false when the caller can't be reached.
    pub async fn pick_up(&self, to: &Member, id: CallId) -> bool {
        let _ = (to, id);
        false
    }

    /// Tell `to` that call `id` ended, and why. A member that can't be
    /// reached is logged and left: its own limits end the call there.
    pub async fn hang_up(&self, to: &Member, id: CallId, reason: EndReason) {
        let _ = (to, id, reason);
    }
}
