//! The production run spawner (ADR 0017 §"The pipeline": a standalone
//! request is its own task).
//!
//! The Brain hands over what a run needs; the spawner adds the system prompt,
//! the device tools and the metrics, and runs the request on its own task.
//! Every event goes back to the Brain as [`Input::Assist`] under the run's
//! id. A run that panics fails like any other, so the Brain never waits on a
//! task that is gone.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::SystemTime;

use futures::FutureExt;
use futures::future::BoxFuture;
use pinna_assist::config::primary_language;
use pinna_assist::error::{ProviderError, Reason, Slot};
use pinna_assist::observe::Observer;
use pinna_assist::presets::{Delegation, PresetId};
use pinna_assist::prompt::{self, Context, GroupMember, MemberMode};
use pinna_assist::run::{Personal, Personalize, RunEvent, RunEvents, RunKind, RunRequest};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::AssistLive;
use super::runlog::RunLog;
use crate::group::Group;
use crate::people::notes::{EVERYONE, Note, prompt as notes_prompt};
use crate::people::profile::{self, Heard as Recognition};
use crate::people::recognizer::State as RecognizerState;
use crate::people::{Decision, People, Speaker};
use crate::settings::Mode;
use crate::tools::notes::{RunNotes, switches as note_switches};
use crate::tools::{Caller, DeviceTools, Surface, ToolKit};
use crate::voice::{DeviceFacts, Input, LocalStart, RunId, RunSpawner, Snapshot};

/// Builds each standalone run from the live configuration and spawns it.
pub struct ProdSpawner {
    /// The Brain's input queue: run events and the run's device commands.
    inputs: mpsc::Sender<Input>,
    status: watch::Receiver<Snapshot>,
    observer: Arc<dyn Observer>,
    kit: ToolKit,
    people: Arc<People>,
    /// Who speaks in the current request, as recognition found out.
    speaker: Arc<Speaker>,
}

impl ProdSpawner {
    pub fn new(
        inputs: mpsc::Sender<Input>,
        status: watch::Receiver<Snapshot>,
        observer: Arc<dyn Observer>,
        kit: ToolKit,
        people: Arc<People>,
        speaker: Arc<Speaker>,
    ) -> Self {
        Self {
            inputs,
            status,
            observer,
            kit,
            people,
            speaker,
        }
    }

    fn request(&self, start: LocalStart, log: Arc<RunLog>) -> Result<RunRequest, ProviderError> {
        let LocalStart {
            run,
            kind,
            live,
            history,
            conversation_speaker,
            mic,
            reply,
            device,
        } = start;
        let Some(pipeline) = live.pipeline.clone() else {
            // The configuration changed between the Brain's readiness check
            // and the start.
            tracing::warn!("standalone run {} has no pipeline", run.0);
            return Err(ProviderError::new(
                Slot::Chat,
                PresetId::Custom,
                Reason::Internal,
            ));
        };
        // The note tools' view of this request (ADR 0042): a typed question's
        // words are known now; a spoken request's come after speech-to-text.
        let notes = Arc::new(RunNotes::default());
        if let RunKind::Typed(question) = &kind {
            notes.hear(None, question);
        }
        let tools = DeviceTools::new(
            &self.kit,
            self.inputs.clone(),
            self.status.clone(),
            live.clone(),
            Surface::Run,
            Caller::Run(run),
        )
        .with_notes(notes.clone());
        let group = group_context(self.kit.group().map(|g| g.as_ref()));
        // A typed question runs with the owner's settings, with no person and
        // no extra instructions (ADR 0038).
        let personalize = (!matches!(kind, RunKind::Typed(_))).then(|| {
            Arc::new(Profiled {
                run,
                people: self.people.clone(),
                speaker: self.speaker.clone(),
                inputs: self.inputs.clone(),
                log: log.clone(),
                counters: self.kit.counters().clone(),
                live: live.clone(),
                device: device.clone(),
                group: group.clone(),
                conversation_speaker,
                notes: notes.clone(),
            }) as Arc<dyn Personalize>
        });
        let everyone = self.people.notes_in(EVERYONE);
        let section = notes_section(&live, &device, None, &everyone);
        Ok(RunRequest {
            kind,
            pipeline,
            system: system_prompt(
                &live,
                &device,
                group,
                SystemTime::now(),
                None,
                None,
                section.as_deref(),
                crate::tools::calendar::context(&live, None),
            ),
            history,
            // Speech services take the primary subtag only (`en`, not
            // `en-US`); the prompt keeps the whole tag.
            language: live.language.as_deref().map(primary_language),
            // One per satellite; only a brain that asks for it (OpenClaw)
            // gets it.
            user: Some(stable_user(&device)),
            mic,
            reply,
            tools: Arc::new(tools),
            ack: live.ack.clone(),
            observer: log,
            personalize,
            web_search: live.web_search(),
        })
    }
}

impl RunSpawner for ProdSpawner {
    fn spawn(&self, start: LocalStart) -> JoinHandle<()> {
        let events = BrainEvents {
            run: start.run,
            inputs: self.inputs.clone(),
        };
        // The run's own observer: the metrics, and its line in the log.
        let log = RunLog::new(start.run, self.observer.clone());
        let request = self.request(start, log.clone());
        tokio::spawn(async move {
            let failure = match request {
                Ok(request) => {
                    let preset = request.pipeline.presets.chat;
                    let outcome = AssertUnwindSafe(pinna_assist::run::run(request, &events))
                        .catch_unwind()
                        .await;
                    if outcome.is_ok() {
                        log.finished();
                        return;
                    }
                    tracing::error!("standalone run {} panicked", events.run.0);
                    // Where it panicked is unknown: the brain stands for the request.
                    ProviderError::new(Slot::Chat, preset, Reason::Internal)
                }
                Err(failure) => failure,
            };
            // The run never got to report it.
            log.failed(&failure);
            log.finished();
            events.emit(RunEvent::Failed(failure)).await;
        })
    }
}

/// The system prompt: the owner's text or the voice rules, the profile's
/// extra instructions, the notes (ADR 0042), then the context, which names
/// the speaker when a person was recognized and the calendars the request
/// sees (ADR 0044).
#[allow(clippy::too_many_arguments)]
fn system_prompt(
    live: &AssistLive,
    device: &DeviceFacts,
    group: Vec<GroupMember>,
    now: SystemTime,
    extra: Option<&str>,
    speaker: Option<String>,
    notes: Option<&str>,
    calendars: Vec<String>,
) -> String {
    let (time, zone) = crate::clock::local_now(device.time_zone.as_deref(), now);
    prompt::system(
        live.prompt.as_deref(),
        extra,
        notes,
        &Context {
            time,
            zone,
            place: live.place.as_ref().map(|place| place.name.clone()),
            language: live.language.clone(),
            satellite: device.name.clone(),
            group,
            speaker,
            web_search: live.web_search(),
            calendars,
        },
    )
}

/// The notes section of the prompt (ADR 0042): a model brain gets it, with
/// the person's notes when one is recognized and the notes for everyone. An
/// agent keeps its own memory and gets none.
fn notes_section(
    live: &AssistLive,
    device: &DeviceFacts,
    person: Option<(&str, &[Note])>,
    everyone: &[Note],
) -> Option<String> {
    if live.behaviour().delegation != Delegation::ToolLoop {
        return None;
    }
    notes_prompt(
        person,
        everyone,
        note_switches(live),
        device.time_zone.as_deref(),
    )
}

/// The profile a spoken run takes once speech-to-text returned (ADR 0038):
/// what recognition has by then, the conversation's speaker and the owner's
/// setting decide.
struct Profiled {
    run: RunId,
    people: Arc<People>,
    speaker: Arc<Speaker>,
    inputs: mpsc::Sender<Input>,
    log: Arc<RunLog>,
    counters: crate::metrics::Counters,
    live: Arc<AssistLive>,
    device: DeviceFacts,
    group: Vec<GroupMember>,
    /// The id of the person the conversation belonged to when the run began.
    conversation_speaker: Option<String>,
    /// The run's note state: who the request is, and what was said (ADR 0042).
    notes: Arc<RunNotes>,
}

impl Personalize for Profiled {
    fn after_transcript<'a>(
        &'a self,
        kind: &'a RunKind,
        transcript: &'a str,
    ) -> BoxFuture<'a, Option<Personal>> {
        Box::pin(async move {
            // Takes what is there and marks the session decided, so a late
            // outcome doesn't change "Last speaker" afterwards.
            let settled = self.speaker.settle();
            let heard = match &settled.decision {
                Some(Decision::Person { id, .. }) => Recognition::Person(id),
                // The tap records "no model" only when the session ends, so
                // before that, nothing to wait for isn't "too late".
                None if self.people.recognizer().state() != RecognizerState::Ready => {
                    Recognition::Nobody("no model")
                }
                _ => Recognition::Nobody(settled.why),
            };
            let choice = profile::decide(
                heard,
                *kind == RunKind::FollowUp,
                self.conversation_speaker.as_deref(),
                self.live.keep_conversation_on_new_speaker,
                |id| self.people.person_now(id),
            );
            let name = choice.person.as_ref().map_or("Everyone else", |p| &p.name);
            let line = format!("{name} ({})", choice.reason);
            crate::timeline::stage(
                || format!("profile: {line}"),
                std::time::Duration::ZERO,
                self.run.0,
            );
            self.log.profile(line.clone());
            self.counters.profile(reason_label(choice.reason));

            let (extra, speaker) = match &choice.person {
                Some(person) => (person.instructions.clone(), Some(person.name.clone())),
                None => (self.people.everyone_else_instructions(), None),
            };
            self.notes.hear(
                choice
                    .person
                    .as_ref()
                    .map(|person| (person.id.clone(), person.name.clone())),
                transcript,
            );
            let everyone = self.people.notes_in(EVERYONE);
            let mine = choice
                .person
                .as_ref()
                .map(|person| (person.name.as_str(), self.people.notes_in(&person.id)));
            let section = notes_section(
                &self.live,
                &self.device,
                mine.as_ref().map(|(name, notes)| (*name, notes.as_slice())),
                &everyone,
            );
            let person = choice
                .person
                .as_ref()
                .map(|person| (person.id.clone(), person.name.clone()));
            let system = system_prompt(
                &self.live,
                &self.device,
                self.group.clone(),
                SystemTime::now(),
                Some(&extra),
                speaker,
                section.as_deref(),
                crate::tools::calendar::context(&self.live, person.as_ref()),
            );
            // Queued before the run's next event, so a reset comes before the
            // run's turn.
            let _ = self
                .inputs
                .send(Input::Profile {
                    run: self.run,
                    person: choice.speaker,
                    reset: choice.reset,
                    last_speaker: name.to_owned(),
                })
                .await;
            Some(Personal {
                system,
                history: choice.reset.then(Vec::new),
            })
        })
    }
}

/// A profile's reason as a metric label: no spaces, and short.
fn reason_label(reason: &'static str) -> &'static str {
    match reason {
        "recognized" => "recognized",
        "carried over on a follow-up" => "carried_over",
        "person removed" => "person_removed",
        "too late" => "too_late",
        "too short" => "too_short",
        "no model" => "no_model",
        "recognition failed" => "recognition_failed",
        _ => "uncertain",
    }
}

/// The other members of the satellite group, for the context (ADR 0026):
/// so the brain can name them to `send_message`, and say that one in Home
/// Assistant mode takes messages and control, not timers. Empty in no group.
pub fn group_context(group: Option<&Group>) -> Vec<GroupMember> {
    group.map_or_else(Vec::new, |group| {
        group
            .other_members()
            .into_iter()
            .map(|(member, mode)| GroupMember {
                name: member.name,
                mode: mode.map(|mode| match mode {
                    Mode::Standalone => MemberMode::Standalone,
                    Mode::HomeAssistant => MemberMode::HomeAssistant,
                }),
            })
            .collect()
    })
}

/// The `user` a hand-off agent keys its session on: the same for every
/// request from this satellite.
fn stable_user(device: &DeviceFacts) -> String {
    format!("pinna-{}", device.device_id)
}

/// A run's events, on their way to the Brain.
struct BrainEvents {
    run: RunId,
    inputs: mpsc::Sender<Input>,
}

impl RunEvents for BrainEvents {
    fn emit(&self, ev: RunEvent) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // The queue closes only when pinnad stops.
            let _ = self.inputs.send(Input::Assist { run: self.run, ev }).await;
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use bytes::Bytes;
    use futures::StreamExt;
    use futures::stream::BoxStream;
    use pinna_assist::chat::{Chat, ChatDelta, ChatRequest, Message};
    use pinna_assist::limits::RunLimits;
    use pinna_assist::observe::Guard;
    use pinna_assist::pipeline::Pipeline;
    use pinna_assist::presets::{Slots, preset};
    use pinna_assist::reply::{AudioBody, AudioKind, SpeechAudio};
    use pinna_assist::stt::Stt;
    use pinna_assist::tts::Tts;
    use pinna_audio::{Backend, Speaker, SpeakerConfig};
    use pinna_esphome::{DeviceEvent, EsphomeHandle};
    use tokio::sync::oneshot;

    use super::*;
    use crate::leds::LedState;
    use crate::people::notes::{EVERYONE, NoteEdit, Source};
    use crate::people::{Outcome, Paths, PersonEdit, Run};
    use crate::settings::{Mode, Settings};
    use crate::voice::{ApiCommand, ApiReply, Brain, Defaults, LocalOptions, Options, Shared};

    /// The wake word detector's noise floor in a quiet room.
    const QUIET_ENERGY: u64 = 256;

    /// What the speech-to-text fake does with an utterance.
    #[derive(Clone, Copy)]
    enum Heard {
        Text(&'static str),
        Fail(Reason),
        Panic,
    }

    struct FakeStt(Heard);

    impl Stt for FakeStt {
        fn transcribe<'a>(
            &'a self,
            _wav: Bytes,
            _language: Option<&'a str>,
        ) -> BoxFuture<'a, Result<String, ProviderError>> {
            let heard = self.0;
            Box::pin(async move {
                match heard {
                    Heard::Text(text) => Ok(text.to_owned()),
                    Heard::Fail(reason) => {
                        Err(ProviderError::new(Slot::Stt, PresetId::OpenAi, reason))
                    }
                    Heard::Panic => panic!("the speech-to-text fake panics"),
                }
            })
        }
    }

    /// A brain request as the fake chat saw it.
    #[derive(Clone, Debug)]
    struct Asked {
        system: String,
        messages: Vec<Message>,
        tools: Vec<String>,
        max_tokens: u32,
        user: Option<String>,
    }

    /// Answers every request with one sentence and records what it was asked.
    struct FakeChat {
        answer: &'static str,
        asked: Mutex<Vec<Asked>>,
    }

    impl FakeChat {
        fn answering(answer: &'static str) -> Arc<Self> {
            Arc::new(Self {
                answer,
                asked: Mutex::new(Vec::new()),
            })
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Chat for FakeChat {
        fn stream<'a>(
            &'a self,
            req: ChatRequest<'a>,
        ) -> BoxFuture<'a, Result<BoxStream<'a, Result<ChatDelta, ProviderError>>, ProviderError>>
        {
            self.asked.lock().unwrap().push(Asked {
                system: req.system.to_owned(),
                messages: req.messages.to_vec(),
                tools: req.tools.iter().map(|t| t.name.clone()).collect(),
                max_tokens: req.max_tokens,
                user: req.user.map(str::to_owned),
            });
            let deltas = [ChatDelta::Text(self.answer.into()), ChatDelta::End];
            Box::pin(async move { Ok(futures::stream::iter(deltas.map(Ok)).boxed()) })
        }
    }

    /// Speaks every sentence as 100 ms of WAV.
    struct FakeTts;

    impl Tts for FakeTts {
        fn speak<'a>(
            &'a self,
            _text: &'a str,
        ) -> BoxFuture<'a, Result<SpeechAudio, ProviderError>> {
            let samples: Vec<u8> = (0..1_600).flat_map(|_| 1_000i16.to_le_bytes()).collect();
            let wav = pinna_assist::audio::wav(&[Bytes::from(samples)]);
            Box::pin(async move {
                Ok(SpeechAudio {
                    kind: AudioKind::Sentence,
                    mime: Some("audio/wav".into()),
                    body: AudioBody::Stream(futures::stream::iter([Ok(wav)]).boxed()),
                })
            })
        }
    }

    fn pipeline(heard: Heard, chat: Arc<FakeChat>, brain: PresetId) -> Pipeline {
        Pipeline {
            stt: Arc::new(FakeStt(heard)),
            chat,
            tts: Arc::new(FakeTts),
            presets: Slots {
                chat: brain,
                ..Slots::all(PresetId::OpenAi)
            },
            behaviour: preset(brain).behaviour,
            label: format!("{}: test-model", brain.label()),
        }
    }

    /// One 10 ms microphone frame at `amplitude`.
    fn frame(amplitude: i16) -> Bytes {
        Bytes::from(
            (0..160)
                .flat_map(|_| amplitude.to_le_bytes())
                .collect::<Vec<u8>>(),
        )
    }

    /// 1.1 s of speech, then a second of quiet.
    fn speech() -> impl Iterator<Item = Bytes> {
        std::iter::repeat_n(frame(3_000), 110).chain(std::iter::repeat_n(frame(10), 100))
    }

    fn quiet(frames: usize) -> impl Iterator<Item = Bytes> {
        std::iter::repeat_n(frame(10), frames)
    }

    /// A standalone satellite: a real Brain on its own task with a speaker
    /// that writes a file, and the production spawner over fake providers.
    struct Satellite {
        inputs: mpsc::Sender<Input>,
        shared: Arc<Shared>,
        status: watch::Receiver<Snapshot>,
        events: mpsc::Receiver<DeviceEvent>,
        people: Arc<People>,
        /// The values "Last speaker" took, in order.
        last_speaker: Vec<String>,
        _live: watch::Sender<Arc<AssistLive>>,
        _dir: tempfile::TempDir,
    }

    impl Satellite {
        async fn start(pipeline: Pipeline) -> Self {
            Self::start_keeping(pipeline, false).await
        }

        /// `keep`: the owner keeps the conversation when someone else speaks.
        async fn start_keeping(pipeline: Pipeline, keep: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let people = People::open(
                &Paths::beside(&dir.path().join("settings.toml")),
                dir.path().join("no-model"),
            );
            let (esp, events) = EsphomeHandle::detached(256);
            let (status_tx, mut status) = watch::channel(Snapshot::default());
            let (inputs, rx) = mpsc::channel(64);
            let shared = Arc::new(Shared::default());
            shared.noise_energy.store(QUIET_ENERGY, Ordering::Relaxed);
            let speaker = Arc::new(Speaker::new(SpeakerConfig::new(Backend::WavFile(
                dir.path().join("speaker.wav"),
            ))));
            let (live_tx, live) = watch::channel(Arc::new(AssistLive {
                chat_gen: 1,
                ready: true,
                slots: Slots::all(true),
                label: pipeline.label.clone(),
                // A reply ends the conversation.
                follow_ups: false,
                keep_conversation_on_new_speaker: keep,
                pipeline: Some(Arc::new(pipeline)),
                ..AssistLive::empty()
            }));
            let spawner = ProdSpawner::new(
                inputs.clone(),
                status.clone(),
                Arc::new(shared.counters.standalone.clone()),
                ToolKit::new(shared.counters.clone()),
                people.clone(),
                shared.speaker.clone(),
            );
            let brain = Brain::new_with_local(
                esp,
                Some(speaker),
                shared.clone(),
                watch::channel(LedState::default()).0,
                status_tx,
                inputs.clone(),
                Options {
                    reminders: None,
                    key_file: dir.path().join("key"),
                    settings_file: dir.path().join("settings.toml"),
                    wake_words: crate::wakewords::test_catalogue(),
                    active_wake_words: vec!["alexa_v0.1".into()],
                    keywords: None,
                    defaults: Defaults {
                        node_name: "pinna-test".into(),
                        friendly_name: "Test".into(),
                        default_name: true,
                        wake_sound: false,
                        update_channel: crate::updates::UpdateChannel::Off,
                    },
                    updates: None,
                    mdns: None,
                    encrypted: false,
                    has_hw_privacy: false,
                    privacy_trigger: Vec::new(),
                    mute_lamp: None,
                    airplay: false,
                    bluetooth: false,
                    sendspin: None,
                    settings: Settings {
                        mode: Mode::Standalone,
                        ..Settings::default()
                    },
                },
                LocalOptions {
                    live,
                    spawner: Arc::new(spawner),
                    timers_file: dir.path().join("timers.toml"),
                },
            );
            tokio::spawn(brain.run(rx));
            status
                .wait_for(|s| s.name == "pinna-test")
                .await
                .expect("the Brain published no snapshot");
            Self {
                inputs,
                shared,
                status,
                events,
                people,
                last_speaker: Vec::new(),
                _live: live_tx,
                _dir: dir,
            }
        }

        async fn api(&self, cmd: impl FnOnce(ApiReply) -> ApiCommand) -> Result<Snapshot, String> {
            let (reply, answer) = oneshot::channel();
            self.inputs.send(Input::Api(cmd(reply))).await.unwrap();
            answer.await.unwrap()
        }

        /// Talk into the microphone until the run stops listening.
        async fn say(&self, frames: impl IntoIterator<Item = Bytes>) {
            let (mut seen, mut route) = (0, None);
            self.shared.mic.current(&mut seen, &mut route);
            let route = route.expect("the request listens");
            for frame in frames {
                if route.send(frame).await.is_err() {
                    return;
                }
            }
        }

        /// Type a question and wait for its reply to end.
        async fn ask(&mut self, question: &str) -> Vec<String> {
            let question = question.to_owned();
            self.api(|reply| ApiCommand::AskText(question, reply))
                .await
                .unwrap();
            self.voice_events_until("finished").await
        }

        /// The voice assistant events up to and including `last`.
        async fn voice_events_until(&mut self, last: &str) -> Vec<String> {
            let mut seen = Vec::new();
            loop {
                let event = tokio::time::timeout(Duration::from_secs(10), self.events.recv())
                    .await
                    .unwrap_or_else(|_| panic!("no {last:?} after {seen:?}"))
                    .expect("the Brain stopped");
                match event {
                    DeviceEvent::Event {
                        object_id,
                        event_type,
                    } if object_id == "voice_assistant" => {
                        let done = event_type == last;
                        seen.push(event_type);
                        if done {
                            return seen;
                        }
                    }
                    DeviceEvent::TextSensorState { object_id, value }
                        if object_id == "last_speaker" =>
                    {
                        self.last_speaker.push(value);
                    }
                    _ => {}
                }
            }
        }

        async fn idle(&mut self) -> Snapshot {
            self.status
                .wait_for(|s| s.phase == pinna_api::Phase::PHASE_IDLE)
                .await
                .unwrap()
                .clone()
        }
    }

    #[tokio::test]
    async fn a_spoken_request_runs_through_the_pipeline_to_idle() {
        let chat = FakeChat::answering("It is noon.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("What time is it?"),
            chat.clone(),
            PresetId::OpenAi,
        ))
        .await;

        sat.api(ApiCommand::StartConversation).await.unwrap();
        sat.say(speech()).await;

        assert_eq!(
            sat.voice_events_until("finished").await,
            ["listening", "thinking", "replying", "finished"]
        );
        assert_eq!(sat.idle().await.assist.last_error, None);
        let asked = chat.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            asked[0].messages,
            [Message::User("What time is it?".into())]
        );
        assert!(
            asked[0].system.ends_with("Satellite: Test."),
            "{}",
            asked[0].system
        );
        // A model gets the brain's device tools and no user.
        assert!(asked[0].tools.iter().any(|t| t == "set_volume"));
        assert!(!asked[0].tools.iter().any(|t| t == "status"));
        assert_eq!(asked[0].max_tokens, RunLimits::MODEL.max_tokens);
        assert_eq!(asked[0].user, None);
        assert_eq!(sat.shared.counters.runs.get(), 1);
    }

    #[tokio::test]
    async fn a_run_that_panics_fails_with_an_internal_error() {
        let mut sat = Satellite::start(pipeline(
            Heard::Panic,
            FakeChat::answering("Never."),
            PresetId::OpenAi,
        ))
        .await;

        sat.api(ApiCommand::StartConversation).await.unwrap();
        sat.say(speech()).await;

        assert_eq!(
            sat.voice_events_until("stopped").await,
            ["listening", "thinking", "stopped"]
        );
        assert_eq!(
            sat.idle()
                .await
                .assist
                .last_error
                .map(|f| f.error.to_string())
                .as_deref(),
            Some("brain via openai: internal error")
        );
        let counted = &sat.shared.counters.standalone;
        assert_eq!(counted.failure_total(Slot::Chat, Reason::Internal), 1);
    }

    #[tokio::test]
    async fn a_guard_and_a_failure_the_run_reports_count_once() {
        let mut sat = Satellite::start(pipeline(
            Heard::Fail(Reason::Http(401)),
            FakeChat::answering("Never."),
            PresetId::OpenAi,
        ))
        .await;

        sat.api(ApiCommand::StartConversation).await.unwrap();
        sat.say(quiet(600)).await;
        assert_eq!(
            sat.voice_events_until("stopped").await,
            ["listening", "stopped"]
        );

        sat.api(ApiCommand::StartConversation).await.unwrap();
        sat.say(speech()).await;
        assert_eq!(
            sat.voice_events_until("stopped").await,
            ["listening", "thinking", "stopped"]
        );

        let counted = &sat.shared.counters.standalone;
        assert_eq!(counted.guard_total(Guard::NoSpeech), 1);
        assert_eq!(counted.failure_total(Slot::Stt, Reason::Http(401)), 1);
        assert_eq!(
            sat.idle()
                .await
                .assist
                .last_error
                .map(|f| f.error.to_string())
                .as_deref(),
            Some("stt via openai: HTTP 401")
        );
    }

    #[tokio::test]
    async fn a_hermes_agent_gets_the_conversation_by_size_and_no_tools() {
        let chat = FakeChat::answering("Done.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("unused"),
            chat.clone(),
            PresetId::Hermes,
        ))
        .await;

        // More turns than a model keeps: an agent's history is bounded by size.
        for n in 1..=12 {
            assert_eq!(
                sat.ask(&format!("Question {n}?")).await,
                ["thinking", "replying", "finished"]
            );
        }

        let asked = chat.asked();
        let last = &asked[11].messages;
        assert_eq!(last.len(), 23);
        assert_eq!(last[0], Message::User("Question 1?".into()));
        assert_eq!(
            last[1],
            Message::Assistant {
                text: "Done.".into(),
                calls: Vec::new(),
                signature: None,
                content: None,
            }
        );
        assert_eq!(last[22], Message::User("Question 12?".into()));
        for request in &asked {
            assert!(request.tools.is_empty(), "an agent runs its own tools");
            assert_eq!(request.max_tokens, RunLimits::AGENT.max_tokens);
            assert_eq!(request.user, None);
        }
    }

    #[tokio::test]
    async fn an_openclaw_agent_gets_only_the_new_turn_under_a_stable_user() {
        let chat = FakeChat::answering("Done.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("unused"),
            chat.clone(),
            PresetId::OpenClaw,
        ))
        .await;

        for question in ["First?", "Second?"] {
            assert_eq!(
                sat.ask(question).await,
                ["thinking", "replying", "finished"]
            );
        }

        let asked = chat.asked();
        assert_eq!(asked[1].messages, [Message::User("Second?".into())]);
        for request in &asked {
            // Without mDNS the node name stands in for the MAC address.
            assert_eq!(request.user.as_deref(), Some("pinna-pinna-test"));
            assert!(request.tools.is_empty(), "an agent runs its own tools");
            assert_eq!(request.max_tokens, RunLimits::AGENT.max_tokens);
        }
    }

    fn person(sat: &Satellite, name: &str, instructions: &str) -> String {
        sat.people
            .set_person(PersonEdit {
                id: None,
                revision: 0,
                name: name.into(),
                instructions: instructions.into(),
            })
            .unwrap()
            .id
    }

    /// Recognition answered `outcome` for the request that just started.
    fn recognized(sat: &Satellite, id: &str, name: &str) {
        let slot = &sat.shared.speaker;
        let epoch = slot.epoch();
        assert!(slot.begin_run(epoch));
        slot.finish_run(
            epoch,
            Run {
                outcome: Outcome::Person {
                    id: id.into(),
                    name: name.into(),
                    score: 0.8,
                    margin: 0.3,
                },
                run: 1,
                seconds: 1.5,
                took: Duration::from_millis(700),
            },
        );
    }

    /// A spoken request, with `recognition` run after it starts.
    async fn spoken(sat: &mut Satellite, recognition: impl FnOnce(&Satellite)) {
        sat.api(ApiCommand::StartConversation).await.unwrap();
        recognition(sat);
        sat.say(speech()).await;
        assert_eq!(
            sat.voice_events_until("finished").await.last().unwrap(),
            "finished"
        );
        sat.idle().await;
    }

    #[tokio::test]
    async fn a_recognized_person_gets_their_instructions_and_name() {
        let chat = FakeChat::answering("Hi.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("Hello?"),
            chat.clone(),
            PresetId::OpenAi,
        ))
        .await;
        let anna = person(&sat, "Anna", "Call me Anna's friend.");
        sat.people
            .set_everyone_else("Be formal.".into(), 1)
            .unwrap();

        spoken(&mut sat, |sat| recognized(sat, &anna, "Anna")).await;

        let asked = chat.asked();
        let system = &asked[0].system;
        let at = |needle: &str| {
            system
                .find(needle)
                .unwrap_or_else(|| panic!("{needle}: {system}"))
        };
        assert!(at("Call me Anna's friend.") < at("Local time:"), "{system}");
        assert!(
            system.ends_with("Satellite: Test.\nThe speaker is Anna."),
            "{system}"
        );
        assert!(!system.contains("Be formal."));
        assert_eq!(sat.last_speaker.last().map(String::as_str), Some("Anna"));
    }

    #[tokio::test]
    async fn nobody_recognized_gets_everyone_elses_instructions_and_no_name() {
        let chat = FakeChat::answering("Hi.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("Hello?"),
            chat.clone(),
            PresetId::OpenAi,
        ))
        .await;
        person(&sat, "Anna", "Call me Anna's friend.");
        sat.people
            .set_everyone_else("Be formal.".into(), 1)
            .unwrap();

        // Recognition has nothing when the transcript returns: too late.
        spoken(&mut sat, |_| {}).await;

        let system = chat.asked()[0].system.clone();
        assert!(system.contains("Be formal."), "{system}");
        assert!(!system.contains("Anna"), "{system}");
        assert!(!system.contains("The speaker"), "{system}");
        assert_eq!(
            sat.last_speaker.last().map(String::as_str),
            Some("Everyone else")
        );
    }

    #[tokio::test]
    async fn a_late_outcome_leaves_last_speaker_as_the_request_used_it() {
        let mut sat = Satellite::start(pipeline(
            Heard::Text("Hello?"),
            FakeChat::answering("Hi."),
            PresetId::OpenAi,
        ))
        .await;
        let anna = person(&sat, "Anna", "");

        spoken(&mut sat, |_| {}).await;
        let shown = sat.last_speaker.clone();
        assert_eq!(shown.last().map(String::as_str), Some("Everyone else"));

        // Anna is recognized after the request had its profile: the tap
        // would have nothing to publish.
        let slot = &sat.shared.speaker;
        let epoch = slot.epoch();
        assert!(slot.begin_run(epoch));
        let late = Run {
            outcome: Outcome::Person {
                id: anna.clone(),
                name: "Anna".into(),
                score: 0.8,
                margin: 0.3,
            },
            run: 1,
            seconds: 1.5,
            took: Duration::from_millis(700),
        };
        assert_eq!(slot.finish_run(epoch, late).publish, None);
        assert_eq!(sat.last_speaker, shown);
    }

    #[tokio::test]
    async fn a_new_speaker_starts_a_new_conversation_unless_the_owner_keeps_it() {
        for keep in [false, true] {
            let chat = FakeChat::answering("Hi.");
            let mut sat = Satellite::start_keeping(
                pipeline(Heard::Text("Hello?"), chat.clone(), PresetId::OpenAi),
                keep,
            )
            .await;
            let anna = person(&sat, "Anna", "");
            let ben = person(&sat, "Ben", "");

            spoken(&mut sat, |sat| recognized(sat, &anna, "Anna")).await;
            spoken(&mut sat, |sat| recognized(sat, &ben, "Ben")).await;
            // Ben goes on: the same speaker keeps the conversation.
            spoken(&mut sat, |sat| recognized(sat, &ben, "Ben")).await;

            let asked = chat.asked();
            assert_eq!(asked[0].messages.len(), 1);
            let expected = if keep { 3 } else { 1 };
            assert_eq!(asked[1].messages.len(), expected, "keep: {keep}");
            // The new turn is the only one after a reset; then it grows.
            assert_eq!(asked[2].messages.len(), expected + 2, "keep: {keep}");
            assert!(asked[1].system.ends_with("The speaker is Ben."));
            assert_eq!(sat.last_speaker.last().map(String::as_str), Some("Ben"));
        }
    }

    #[tokio::test]
    async fn a_typed_question_keeps_the_owners_settings_and_last_speaker() {
        let chat = FakeChat::answering("Hi.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("unused"),
            chat.clone(),
            PresetId::OpenAi,
        ))
        .await;
        person(&sat, "Anna", "Call me Anna's friend.");
        sat.people
            .set_everyone_else("Be formal.".into(), 1)
            .unwrap();

        sat.ask("Typed?").await;

        let system = chat.asked()[0].system.clone();
        assert!(!system.contains("Be formal."), "{system}");
        assert!(!system.contains("The speaker"), "{system}");
        assert!(sat.last_speaker.is_empty());
    }

    #[test]
    fn web_search_needs_the_switch_and_a_brain_that_searches_in_a_tool_loop() {
        let live = |brain: PresetId, on: Option<bool>| AssistLive {
            pipeline: Some(Arc::new(pipeline(
                Heard::Text("Hi"),
                FakeChat::answering("Hi."),
                brain,
            ))),
            switches: on
                .map(|on| [(crate::tools::WEB_SEARCH.to_owned(), on)].into())
                .unwrap_or_default(),
            ..AssistLive::empty()
        };
        assert!(live(PresetId::Anthropic, Some(true)).web_search());
        assert!(live(PresetId::OpenRouter, Some(true)).web_search());
        // It starts off.
        assert!(!live(PresetId::Anthropic, None).web_search());
        assert!(!live(PresetId::Anthropic, Some(false)).web_search());
        // A service that can't search on our endpoint, and an agent.
        assert!(!live(PresetId::OpenAi, Some(true)).web_search());
        assert!(!live(PresetId::Gemini, Some(true)).web_search());
        assert!(!live(PresetId::Hermes, Some(true)).web_search());
        assert!(!AssistLive::empty().web_search());

        let device = DeviceFacts {
            name: "Kitchen".into(),
            time_zone: None,
            device_id: "d".into(),
        };
        let prompt = |live: &AssistLive| {
            system_prompt(
                live,
                &device,
                Vec::new(),
                SystemTime::UNIX_EPOCH,
                None,
                None,
                None,
                Vec::new(),
            )
        };
        assert!(prompt(&live(PresetId::Anthropic, Some(true))).contains(prompt::NAME_THE_SOURCE));
        assert!(!prompt(&live(PresetId::OpenAi, Some(true))).contains(prompt::NAME_THE_SOURCE));
    }

    #[tokio::test]
    async fn a_recognized_person_gets_their_notes_then_everyones() {
        let chat = FakeChat::answering("Hi.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("Hello?"),
            chat.clone(),
            PresetId::OpenAi,
        ))
        .await;
        let anna = person(&sat, "Anna", "");
        let ben = person(&sat, "Ben", "");
        for (list, text) in [
            (anna.as_str(), "my key is in the blue pot"),
            (ben.as_str(), "Ben's key is under the mat"),
            (EVERYONE, "the bins go out on Tuesday"),
        ] {
            sat.people
                .set_note(NoteEdit {
                    id: None,
                    revision: None,
                    list: list.into(),
                    text: text.into(),
                    source: Source::Voice,
                })
                .unwrap();
        }

        spoken(&mut sat, |sat| recognized(sat, &anna, "Anna")).await;

        let asked = chat.asked();
        let system = &asked[0].system;
        let anna_at = system
            .find("Notes Anna asked to keep:\n- n1 (")
            .unwrap_or_else(|| panic!("{system}"));
        let everyone_at = system
            .find("Notes for everyone:\n- n3 (")
            .unwrap_or_else(|| panic!("{system}"));
        assert!(anna_at < everyone_at, "{system}");
        assert!(
            everyone_at < system.find("Local time:").unwrap(),
            "{system}"
        );
        assert!(system.contains("my key is in the blue pot"), "{system}");
        assert!(!system.contains("Ben's key"), "{system}");
    }

    #[tokio::test]
    async fn a_typed_question_gets_the_notes_for_everyone_and_an_agent_none() {
        let chat = FakeChat::answering("Done.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("unused"),
            chat.clone(),
            PresetId::OpenAi,
        ))
        .await;
        sat.people
            .set_note(NoteEdit {
                id: None,
                revision: None,
                list: EVERYONE.into(),
                text: "the bins go out on Tuesday".into(),
                source: Source::Dashboard,
            })
            .unwrap();
        sat.ask("When do the bins go out?").await;
        let system = &chat.asked()[0].system;
        assert!(system.contains("Notes for everyone:\n- n1 ("), "{system}");
        assert!(!system.contains("asked to keep"), "{system}");

        let chat = FakeChat::answering("Done.");
        let mut sat = Satellite::start(pipeline(
            Heard::Text("unused"),
            chat.clone(),
            PresetId::Hermes,
        ))
        .await;
        sat.people
            .set_note(NoteEdit {
                id: None,
                revision: None,
                list: EVERYONE.into(),
                text: "the bins go out on Tuesday".into(),
                source: Source::Dashboard,
            })
            .unwrap();
        sat.ask("When do the bins go out?").await;
        let system = &chat.asked()[0].system;
        assert!(
            !system.contains("Notes"),
            "an agent keeps its own memory: {system}"
        );
    }
}
