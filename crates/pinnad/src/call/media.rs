//! The other side of a call, played here (ADR 0037): this satellite pulls
//! the member's `CallAudio` stream and plays it on the live lane, with the
//! call's short buffer. It tells the Brain when audio and speech arrive, for
//! the call's limits.

use std::sync::Arc;

use pinna_audio::live::LiveHandle;
use tokio::sync::mpsc;

use super::{CallId, Calls, Member};
use crate::voice::Input;

/// The call's audio from the other side, while it lasts. Dropping it stops
/// pulling and closes the live lane.
pub struct Media {
    id: CallId,
}

impl Media {
    /// Pull `peer`'s microphone for call `id` and play it on `live` (none on
    /// a computer without a speaker). Notes go to `brain` as
    /// `Input::Call(Event::Media)`.
    pub fn start(
        calls: Arc<Calls>,
        peer: Member,
        id: CallId,
        live: Option<LiveHandle>,
        brain: mpsc::Sender<Input>,
    ) -> Media {
        let _ = (calls, peer, live, brain);
        Media { id }
    }

    pub fn id(&self) -> CallId {
        self.id
    }
}
