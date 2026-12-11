//! `pinna.v1.DotsService` for the dashboard (ADR 0050).
//!
//! The handlers only translate: `Dots` checks and saves the settings, the Brain decides
//! whether a call may start or end (the same check as the wake word and Action), and the
//! connection task does the rest. The token comes in and never goes out: responses carry only
//! whether one is set and its last four characters.

use std::sync::Arc;
use std::time::{Duration, Instant};

use buffa::{EnumValue, MessageField};
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use pinna_api::{
    DotsCallPhase, DotsError, DotsErrorKind, DotsLink, DotsService, DotsSettings, DotsStatus,
    EndDotsCallRequest, EndDotsCallResponse, GetDotsRequest, GetDotsResponse, SetDotsRequest,
    SetDotsResponse, StartDotsCallRequest, StartDotsCallResponse, TestDotsRequest,
    TestDotsResponse,
};
use pinna_dots::Phase;
use pinna_http::Secret;
use tokio::sync::{mpsc, oneshot};

use super::config::{DotsFile, Edit, Refusal, TokenEdit};
use super::{Dots, EditError, ErrorKind, LastError, Link, Status, TestResult, unix_ms};
use crate::voice::{ApiCommand, ApiReply, Input};

/// The route on the dashboard's listener. Not public in the sign-in's classes, so it sits
/// behind the dashboard password like every other service (ADR 0029).
pub const ROUTE: &str = "/pinna.v1.DotsService/{method}";

/// The check waits this long for the task: a connection attempt plus the pong.
const TEST_WAIT: Duration = Duration::from_secs(20);

pub struct DotsApi {
    dots: Arc<Dots>,
    /// The Brain, which starts and ends calls.
    inputs: mpsc::Sender<Input>,
}

impl DotsApi {
    pub fn new(dots: Arc<Dots>, inputs: mpsc::Sender<Input>) -> Self {
        Self { dots, inputs }
    }

    /// Asks the Brain and waits for its answer: a refusal becomes a sentence for the page.
    async fn brain(&self, make: impl FnOnce(ApiReply) -> ApiCommand) -> Result<(), ConnectError> {
        let (tx, rx) = oneshot::channel();
        self.inputs
            .send(Input::Api(make(tx)))
            .await
            .map_err(|_| ConnectError::unavailable("pinnad is shutting down"))?;
        rx.await
            .map_err(|_| ConnectError::unavailable("pinnad is shutting down"))?
            .map(|_| ())
            .map_err(ConnectError::failed_precondition)
    }
}

pub fn router(api: Arc<DotsApi>) -> Router {
    Router::new().add_service(api)
}

fn settings(f: &DotsFile) -> DotsSettings {
    DotsSettings {
        enabled: f.enabled,
        url: f.url.clone(),
        token_set: f.token.is_some(),
        token_last4: f.token_last4(),
        wake_word: f.wake_word.clone(),
        action_button: f.action_button,
        idle_timeout_s: f.idle_timeout_s,
        max_call_s: f.max_call_s,
        reconnect: f.reconnect,
        reconnect_max_s: f.reconnect_max_s,
        revision: f.revision,
        ..Default::default()
    }
}

fn error_message(e: &LastError) -> DotsError {
    DotsError {
        kind: EnumValue::Known(match e.kind {
            ErrorKind::LoginNeeded => DotsErrorKind::DOTS_ERROR_KIND_LOGIN_NEEDED,
            ErrorKind::Unreachable => DotsErrorKind::DOTS_ERROR_KIND_UNREACHABLE,
            ErrorKind::TokenRejected => DotsErrorKind::DOTS_ERROR_KIND_TOKEN_REJECTED,
            ErrorKind::Bridge => DotsErrorKind::DOTS_ERROR_KIND_BRIDGE,
            ErrorKind::Settings => DotsErrorKind::DOTS_ERROR_KIND_SETTINGS,
            ErrorKind::Incompatible => DotsErrorKind::DOTS_ERROR_KIND_INCOMPATIBLE,
        }),
        code: e.code.clone(),
        message: e.message.clone(),
        at_ms: unix_ms(e.at),
        ..Default::default()
    }
}

fn status(s: &Status) -> DotsStatus {
    DotsStatus {
        link: EnumValue::Known(match s.link {
            Link::Off => DotsLink::DOTS_LINK_OFF,
            Link::Connecting => DotsLink::DOTS_LINK_CONNECTING,
            Link::Connected => DotsLink::DOTS_LINK_CONNECTED,
            Link::Waiting => DotsLink::DOTS_LINK_WAITING,
        }),
        phase: EnumValue::Known(match s.phase {
            Phase::Idle => DotsCallPhase::DOTS_CALL_PHASE_IDLE,
            Phase::Connecting => DotsCallPhase::DOTS_CALL_PHASE_CONNECTING,
            Phase::Listening => DotsCallPhase::DOTS_CALL_PHASE_LISTENING,
            Phase::Speaking => DotsCallPhase::DOTS_CALL_PHASE_SPEAKING,
        }),
        backend: s.backend.clone(),
        last_connected_ms: s.last_connected.map_or(0, unix_ms),
        retry_in_s: s.retry_at.map_or(0, |t| {
            t.saturating_duration_since(Instant::now()).as_secs() as u32
        }),
        call_since_ms: s.call_since.map_or(0, unix_ms),
        last_error: s
            .last_error
            .as_ref()
            .map_or_else(MessageField::none, |e| MessageField::some(error_message(e))),
        ..Default::default()
    }
}

#[allow(refining_impl_trait)]
impl DotsService for DotsApi {
    async fn get_dots(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetDotsRequest>,
    ) -> ServiceResult<GetDotsResponse> {
        Response::ok(GetDotsResponse {
            settings: MessageField::some(settings(&self.dots.settings())),
            status: MessageField::some(status(&self.dots.status())),
            ..Default::default()
        })
    }

    async fn set_dots(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, SetDotsRequest>,
    ) -> ServiceResult<SetDotsResponse> {
        let token = match (request.token, request.clear_token) {
            (Some(_), true) => {
                return Err(ConnectError::invalid_argument(
                    "Enter a token or remove it, not both.",
                ));
            }
            (Some(t), false) => TokenEdit::Set(Secret::new(t)),
            (None, true) => TokenEdit::Clear,
            (None, false) => TokenEdit::Keep,
        };
        let edit = Edit {
            revision: request.revision,
            enabled: request.enabled,
            url: request.url.to_owned(),
            token,
            wake_word: request.wake_word.to_owned(),
            action_button: request.action_button,
            idle_timeout_s: request.idle_timeout_s,
            max_call_s: request.max_call_s,
            reconnect: request.reconnect,
            reconnect_max_s: request.reconnect_max_s,
        };
        let saved = self.dots.edit(edit).map_err(|e| match e {
            EditError::Refused(Refusal::Invalid(s)) => ConnectError::invalid_argument(s),
            EditError::Refused(Refusal::Stale) => ConnectError::aborted(
                "The settings changed meanwhile. Reload the page and try again.",
            ),
            EditError::NotSaved(e) => {
                tracing::warn!("dots: saving dots.toml: {e}");
                ConnectError::failed_precondition(format!(
                    "The satellite couldn't save the settings ({e}). Nothing changed."
                ))
            }
        })?;
        Response::ok(SetDotsResponse {
            settings: MessageField::some(settings(&saved)),
            status: MessageField::some(status(&self.dots.status())),
            ..Default::default()
        })
    }

    async fn test_dots(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, TestDotsRequest>,
    ) -> ServiceResult<TestDotsResponse> {
        let (tx, rx) = oneshot::channel();
        if !self.dots.test(tx) {
            return Err(ConnectError::unavailable(
                "The satellite is busy. Try again in a moment.",
            ));
        }
        let result = tokio::time::timeout(TEST_WAIT, rx).await;
        Response::ok(match result {
            Ok(Ok(TestResult::Ok {
                backend,
                round_trip_ms,
            })) => TestDotsResponse {
                ok: true,
                backend,
                round_trip_ms,
                ..Default::default()
            },
            Ok(Ok(TestResult::Failed(e))) => TestDotsResponse {
                error: MessageField::some(error_message(&e)),
                ..Default::default()
            },
            Ok(Err(_)) | Err(_) => TestDotsResponse {
                error: MessageField::some(DotsError {
                    kind: EnumValue::Known(DotsErrorKind::DOTS_ERROR_KIND_UNREACHABLE),
                    code: "no_answer".into(),
                    message: "The check didn't finish in time.".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        })
    }

    async fn start_dots_call(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, StartDotsCallRequest>,
    ) -> ServiceResult<StartDotsCallResponse> {
        self.brain(ApiCommand::StartDotsCall).await?;
        Response::ok(StartDotsCallResponse {
            status: MessageField::some(status(&self.dots.status())),
            ..Default::default()
        })
    }

    async fn end_dots_call(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, EndDotsCallRequest>,
    ) -> ServiceResult<EndDotsCallResponse> {
        self.brain(ApiCommand::EndDotsCall).await?;
        Response::ok(EndDotsCallResponse {
            status: MessageField::some(status(&self.dots.status())),
            ..Default::default()
        })
    }
}
