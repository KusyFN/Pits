//! A CalDAV server for tests: the principal names a calendar home, the home
//! holds the calendars the test sets up, and events are kept in memory.
//! `/feed.ics` serves a subscription without a sign-in.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, Response};
use tokio::net::TcpListener;

pub const USER: &str = "anna@example.com";
pub const PASSWORD: &str = "abcd-efgh-ijkl-mnop";

#[derive(Default)]
pub struct State {
    /// By path segment: display name, writable, and events by file name
    /// with their ETag.
    pub calendars: BTreeMap<String, Cal>,
    /// The subscription's file.
    pub feed: String,
    /// `METHOD path`, in order.
    pub requests: Vec<String>,
    next_etag: u32,
}

#[derive(Default)]
pub struct Cal {
    pub name: String,
    pub writable: bool,
    /// Answers every request with 500.
    pub broken: bool,
    pub events: BTreeMap<String, (String, String)>,
}

pub struct Fake {
    /// `http://127.0.0.1:port`.
    pub base: String,
    pub state: Arc<Mutex<State>>,
}

impl Fake {
    pub fn calendar(&self, id: &str) -> String {
        format!("{}/cal/{id}/", self.base)
    }

    pub fn add(&self, calendar: &str, file: &str, ics: &str) {
        let mut state = self.state.lock().unwrap();
        state
            .calendars
            .get_mut(calendar)
            .expect("a calendar the test set up")
            .events
            .insert(file.to_owned(), ("\"0\"".to_owned(), ics.to_owned()));
    }

    /// The events' texts in `calendar`.
    pub fn events(&self, calendar: &str) -> Vec<String> {
        self.state.lock().unwrap().calendars[calendar]
            .events
            .values()
            .map(|(_, ics)| ics.clone())
            .collect()
    }

    pub fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }
}

/// A server with `calendars` as `(id, name, writable)`.
pub async fn start(calendars: &[(&str, &str, bool)]) -> Fake {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    let state = Arc::new(Mutex::new(State {
        calendars: calendars
            .iter()
            .map(|&(id, name, writable)| {
                (
                    id.to_owned(),
                    Cal {
                        name: name.to_owned(),
                        writable,
                        ..Cal::default()
                    },
                )
            })
            .collect(),
        ..State::default()
    }));
    let shared = state.clone();
    let app = Router::new().fallback(move |request: Request<Body>| {
        let state = shared.clone();
        async move { answer(&state, request).await }
    });
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    Fake { base, state }
}

fn multistatus(responses: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><multistatus xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">{responses}</multistatus>"#
    )
}

fn ok_props(href: &str, props: &str) -> String {
    format!(
        r#"<response><href>{href}</href><propstat><prop>{props}</prop><status>HTTP/1.1 200 OK</status></propstat></response>"#
    )
}

fn reply(status: u16, etag: Option<&str>, text: String) -> Response<Body> {
    let mut builder = Response::builder()
        .status(status)
        .header("content-type", "application/xml; charset=utf-8");
    if let Some(etag) = etag {
        builder = builder.header("etag", etag);
    }
    builder.body(Body::from(text)).unwrap()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

async fn answer(state: &Mutex<State>, request: Request<Body>) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let body = String::from_utf8(to_bytes(body, 1 << 20).await.unwrap().to_vec()).unwrap();
    let method = parts.method.as_str().to_owned();
    let path = parts.uri.path().to_owned();
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let mut state = state.lock().unwrap();
    state.requests.push(format!("{method} {path}"));
    if method == "GET" && path == "/feed.ics" {
        return reply(200, None, state.feed.clone());
    }
    // anna@example.com:abcd-efgh-ijkl-mnop
    if header("authorization").as_deref()
        != Some("Basic YW5uYUBleGFtcGxlLmNvbTphYmNkLWVmZ2gtaWprbC1tbm9w")
    {
        return reply(401, None, String::new());
    }
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method.as_str(), segments.as_slice()) {
        ("PROPFIND", [""]) => reply(
            207,
            None,
            multistatus(&ok_props(
                "/",
                "<current-user-principal><href>/p/</href></current-user-principal>",
            )),
        ),
        ("PROPFIND", ["p"]) => reply(
            207,
            None,
            multistatus(&ok_props(
                "/p/",
                "<C:calendar-home-set><href>/cal/</href></C:calendar-home-set><C:calendar-user-address-set><href>mailto:anna@example.com</href></C:calendar-user-address-set>",
            )),
        ),
        ("PROPFIND", ["cal"]) => {
            let kind = "<resourcetype><collection/><C:calendar/></resourcetype><C:supported-calendar-component-set><C:comp name=\"VEVENT\"/></C:supported-calendar-component-set>";
            let mut body = ok_props("/cal/", "<resourcetype><collection/></resourcetype>");
            for (id, cal) in &state.calendars {
                let rights = if cal.writable {
                    "<privilege><read/></privilege><privilege><write/></privilege>"
                } else {
                    "<privilege><read/></privilege>"
                };
                body.push_str(&ok_props(
                    &format!("/cal/{id}/"),
                    &format!(
                        "{kind}<displayname>{}</displayname><current-user-privilege-set>{rights}</current-user-privilege-set>",
                        escape(&cal.name)
                    ),
                ));
            }
            reply(207, None, multistatus(&body))
        }
        ("REPORT", ["cal", id]) => {
            let Some(cal) = state.calendars.get(*id) else {
                return reply(404, None, String::new());
            };
            if cal.broken {
                return reply(500, None, String::new());
            }
            assert!(body.contains("<c:time-range"), "a time range is asked for");
            let body: String = cal
                .events
                .iter()
                .map(|(file, (etag, ics))| {
                    ok_props(
                        &format!("/cal/{id}/{file}"),
                        &format!(
                            "<getetag>{etag}</getetag><C:calendar-data>{}</C:calendar-data>",
                            escape(ics)
                        ),
                    )
                })
                .collect();
            reply(207, None, multistatus(&body))
        }
        ("PUT", ["cal", id, file]) => {
            if header("if-none-match").as_deref() != Some("*") {
                return reply(412, None, String::new());
            }
            state.next_etag += 1;
            let etag = format!("\"e{}\"", state.next_etag);
            let Some(cal) = state.calendars.get_mut(*id) else {
                return reply(404, None, String::new());
            };
            if !cal.writable {
                return reply(403, None, String::new());
            }
            if cal.events.contains_key(*file) {
                return reply(412, None, String::new());
            }
            cal.events.insert((*file).to_owned(), (etag.clone(), body));
            reply(201, Some(&etag), String::new())
        }
        ("DELETE", ["cal", id, file]) => {
            let Some(cal) = state.calendars.get_mut(*id) else {
                return reply(404, None, String::new());
            };
            let Some((etag, _)) = cal.events.get(*file) else {
                return reply(404, None, String::new());
            };
            if header("if-match").is_some_and(|m| m != *etag) {
                return reply(412, None, String::new());
            }
            cal.events.remove(*file);
            reply(204, None, String::new())
        }
        _ => reply(404, None, String::new()),
    }
}
