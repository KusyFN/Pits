//! The other side of a call, played here (ADR 0037): this satellite pulls
//! the member's `CallAudio` stream and plays it on the live lane, with the
//! call's short buffer. It tells the Brain when audio and speech arrive, for
//! the call's limits.

use std::sync::Arc;
use std::time::{Duration, Instant};

use pinna_api::peer_call_audio_message::Event as AudioEvent;
use pinna_audio::live::{LiveBuffer, LiveHandle};
use pinna_vad::Vad;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{CallId, Calls, Event, MediaNote, Member};
use crate::voice::Input;

/// How long to wait before pulling the member's audio again, after a stream
/// broke or the member couldn't be reached.
const RETRY: Duration = Duration::from_millis(250);
/// The most often the Brain hears of audio or speech from the other side:
/// its limits count seconds, so more would only be noise.
const NOTE_EVERY: Duration = Duration::from_secs(1);

/// The lane the call's audio plays on: the speaker's live lane, or a test's
/// record of what reaches it.
pub trait CallLane: Send + Sync {
    fn open(&self, buffer: LiveBuffer);
    fn push(&self, samples: Vec<i16>);
    fn close(&self);
}

impl CallLane for LiveHandle {
    fn open(&self, buffer: LiveBuffer) {
        self.open_with(buffer);
    }

    fn push(&self, samples: Vec<i16>) {
        LiveHandle::push(self, samples);
    }

    fn close(&self) {
        LiveHandle::close(self);
    }
}

/// The call's audio from the other side, while it lasts. Dropping it stops
/// pulling and closes the live lane.
pub struct Media {
    id: CallId,
    lane: Option<Arc<dyn CallLane>>,
    task: JoinHandle<()>,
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
        let lane = live.map(|live| Arc::new(live) as Arc<dyn CallLane>);
        Self::with_lane(calls, peer, id, lane, brain)
    }

    /// [`start`](Self::start) on any lane, which a test can record.
    pub fn with_lane(
        calls: Arc<Calls>,
        peer: Member,
        id: CallId,
        lane: Option<Arc<dyn CallLane>>,
        brain: mpsc::Sender<Input>,
    ) -> Media {
        let task = tokio::spawn(pull(calls, peer, id, lane.clone(), brain));
        Media { id, lane, task }
    }

    pub fn id(&self) -> CallId {
        self.id
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(lane) = &self.lane {
            lane.close();
        }
    }
}

/// The task behind [`Media`]: it pulls the stream, plays it and says what it
/// hears, until the member ends the call or [`Media`] is dropped. It never
/// reconnects after `ended`: the call is over then.
async fn pull(
    calls: Arc<Calls>,
    peer: Member,
    id: CallId,
    lane: Option<Arc<dyn CallLane>>,
    brain: mpsc::Sender<Input>,
) {
    if let Some(lane) = &lane {
        lane.open(LiveBuffer::CALL);
    }
    let mut vad = Vad::new();
    let mut audio_said: Option<Instant> = None;
    let mut speech_said: Option<Instant> = None;
    loop {
        let Some((group, joined, address)) = calls.member(&peer.mac) else {
            tokio::time::sleep(RETRY).await;
            continue;
        };
        let deadline = group.limits().call;
        let mut stream = match group
            .call_audio(&address, &joined, &peer.mac, id, deadline)
            .await
        {
            Ok(stream) => stream,
            Err(failed) => {
                tracing::debug!("call: pulling {}'s audio failed: {failed}", peer.name);
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        loop {
            match stream.next().await {
                Ok(Some(message)) => match message.event {
                    Some(AudioEvent::Audio(bytes)) => {
                        let samples: Vec<i16> = bytes
                            .chunks_exact(2)
                            .map(|b| i16::from_le_bytes([b[0], b[1]]))
                            .collect();
                        let speech = vad.process(&samples);
                        if let Some(lane) = &lane {
                            lane.push(samples);
                        }
                        if due(&mut audio_said) {
                            note(&brain, id, MediaNote::AudioThere);
                        }
                        if speech && due(&mut speech_said) {
                            note(&brain, id, MediaNote::SpeechThere);
                        }
                    }
                    // The member skipped ahead: the audio after it is the newest.
                    Some(AudioEvent::Gap(chunks)) => calls.dropped_receiving(u64::from(chunks)),
                    Some(AudioEvent::Ended(_)) => return,
                    None => {}
                },
                Ok(None) => break,
                Err(broke) => {
                    tracing::info!(
                        "call: the audio from {} broke: {}",
                        peer.name,
                        broke.reason()
                    );
                    break;
                }
            }
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Whether a note is due: none was sent yet, or the last one is a second
/// old. Records the time when it is.
fn due(last: &mut Option<Instant>) -> bool {
    if last.is_none_or(|at| at.elapsed() >= NOTE_EVERY) {
        *last = Some(Instant::now());
        true
    } else {
        false
    }
}

fn note(brain: &mpsc::Sender<Input>, id: CallId, note: MediaNote) {
    let _ = brain.try_send(Input::Call(Event::Media { id, note }));
}
