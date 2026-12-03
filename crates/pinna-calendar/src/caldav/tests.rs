//! The client against a fake server that answers the way iCloud does: the
//! well-known address redirects, the principal names a calendar home on
//! another host, and the home holds calendars for events, a reminder list
//! and a read-only calendar.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, Response, StatusCode};
use tokio::net::TcpListener;

use super::*;

const USER: &str = "anna@example.com";
const PASSWORD: &str = "abcd-efgh-ijkl-mnop";

#[derive(Default)]
struct Seen {
    /// `METHOD path depth`, in order.
    requests: Vec<String>,
    put: Option<(String, HeaderMap, String)>,
}

struct Fake {
    /// `http://127.0.0.1:port`: where the account starts.
    first: String,
    /// `http://localhost:port`: the same server under another host, where
    /// the calendar home is.
    second: String,
    seen: Arc<Mutex<Seen>>,
}

fn multistatus(responses: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><multistatus xmlns="DAV:">{responses}</multistatus>"#
    )
}

fn ok_props(href: &str, props: &str) -> String {
    format!(
        r#"<response><href>{href}</href><propstat><prop>{props}</prop><status>HTTP/1.1 200 OK</status></propstat></response>"#
    )
}

const EVENT: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:d1\r\nDTSTART:20261204T140000Z\r\nDTEND:20261204T150000Z\r\nSUMMARY:Dentist & co\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

async fn fake() -> Fake {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let first = format!("http://127.0.0.1:{port}");
    let second = format!("http://localhost:{port}");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (home_host, log) = (second.clone(), seen.clone());
    let app = Router::new().fallback(move |request: Request<Body>| {
        let (home_host, log) = (home_host.clone(), log.clone());
        async move {
            let (parts, body) = request.into_parts();
            let body = String::from_utf8(to_bytes(body, 1 << 20).await.unwrap().to_vec()).unwrap();
            let method = parts.method.as_str().to_owned();
            let path = parts.uri.path().to_owned();
            let depth = parts
                .headers
                .get("depth")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("-")
                .to_owned();
            log.lock().unwrap().requests.push(format!("{method} {path} {depth}"));
            let signed_in = parts
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                == Some("Basic YW5uYUBleGFtcGxlLmNvbTphYmNkLWVmZ2gtaWprbC1tbm9w");
            let reply = |status: u16, text: String| {
                Response::builder()
                    .status(status)
                    .header("content-type", "application/xml; charset=utf-8")
                    .body(Body::from(text))
                    .unwrap()
            };
            if path == "/.well-known/caldav" {
                return Response::builder()
                    .status(301)
                    .header("location", "/")
                    .body(Body::empty())
                    .unwrap();
            }
            if !signed_in {
                return reply(401, String::new());
            }
            match (method.as_str(), path.as_str()) {
                ("PROPFIND", "/") => reply(
                    207,
                    multistatus(&ok_props(
                        "/",
                        "<current-user-principal><href>/123/principal/</href></current-user-principal>",
                    )),
                ),
                ("PROPFIND", "/123/principal/") => reply(
                    207,
                    multistatus(&ok_props(
                        "/123/principal/",
                        &format!(r#"<C:calendar-home-set xmlns:C="urn:ietf:params:xml:ns:caldav"><href>{home_host}/123/calendars/</href></C:calendar-home-set><C:calendar-user-address-set xmlns:C="urn:ietf:params:xml:ns:caldav"><href>urn:uuid:123</href><href>mailto:Anna@Example.com</href></C:calendar-user-address-set>"#),
                    )),
                ),
                ("PROPFIND", "/123/calendars/") => {
                    let cal = r#"<resourcetype><collection/><C:calendar xmlns:C="urn:ietf:params:xml:ns:caldav"/></resourcetype>"#;
                    let events = r#"<C:supported-calendar-component-set xmlns:C="urn:ietf:params:xml:ns:caldav"><C:comp name="VEVENT"/></C:supported-calendar-component-set>"#;
                    let tasks = r#"<C:supported-calendar-component-set xmlns:C="urn:ietf:params:xml:ns:caldav"><C:comp name="VTODO"/></C:supported-calendar-component-set>"#;
                    let write = "<current-user-privilege-set><privilege><read/></privilege><privilege><write/></privilege></current-user-privilege-set>";
                    let read = "<current-user-privilege-set><privilege><read/></privilege></current-user-privilege-set>";
                    let order = |n: u8| format!(r#"<A:calendar-order xmlns:A="http://apple.com/ns/ical/">{n}</A:calendar-order>"#);
                    let body = [
                        ok_props("/123/calendars/", "<resourcetype><collection/></resourcetype>"),
                        ok_props(
                            "/123/calendars/work/",
                            &format!("{cal}<displayname>Work</displayname>{read}{}", order(2)),
                        ),
                        ok_props(
                            "/123/calendars/home/",
                            &format!("{cal}{events}<displayname>Home</displayname>{write}{}", order(1)),
                        ),
                        ok_props("/123/calendars/tasks/", &format!("{cal}{tasks}<displayname>Reminders</displayname>")),
                        ok_props(
                            "/123/calendars/inbox/",
                            r#"<resourcetype><collection/><C:schedule-inbox xmlns:C="urn:ietf:params:xml:ns:caldav"/></resourcetype>"#,
                        ),
                    ]
                    .concat();
                    reply(207, multistatus(&body))
                }
                ("REPORT", "/123/calendars/home/") => {
                    assert!(body.contains(r#"<c:time-range start="20261204T000000Z" end="20261205T000000Z"/>"#));
                    let escaped = EVENT.replace('&', "&amp;");
                    let cdata = EVENT.replace("Dentist & co", "Lunch");
                    let data = |text: &str| {
                        format!(r#"<C:calendar-data xmlns:C="urn:ietf:params:xml:ns:caldav">{text}</C:calendar-data><getetag>"1"</getetag>"#)
                    };
                    reply(
                        207,
                        multistatus(&format!(
                            "{}{}",
                            ok_props("/123/calendars/home/d1.ics", &data(&escaped)),
                            ok_props("/123/calendars/home/l1.ics", &data(&format!("<![CDATA[{cdata}]]>"))),
                        )),
                    )
                }
                ("PUT", put) if put.starts_with("/123/calendars/home/") => {
                    log.lock().unwrap().put = Some((put.to_owned(), parts.headers.clone(), body));
                    Response::builder()
                        .status(201)
                        .header("etag", "\"e1\"")
                        .body(Body::empty())
                        .unwrap()
                }
                ("DELETE", "/123/calendars/home/pinna-1.ics") => {
                    let current = parts.headers.get("if-match").is_some_and(|v| v == "\"e1\"");
                    reply(if current { 204 } else { 412 }, String::new())
                }
                ("PUT", _) => reply(403, String::new()),
                _ => reply(404, String::new()),
            }
        }
    });
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    Fake {
        first,
        second,
        seen,
    }
}

fn client() -> Client {
    pinna_http::client(pinna_http::ClientKind::Mcp)
}

fn sign_in(password: &str) -> SignIn {
    SignIn {
        user: USER.into(),
        password: password.into(),
    }
}

#[tokio::test]
async fn an_account_is_found_from_its_server_address() {
    let fake = fake().await;
    let client = client();
    let sign_in = sign_in(PASSWORD);
    let dav = Dav {
        client: &client,
        sign_in: &sign_in,
    };
    let discovered = dav.discover(&fake.first.parse().unwrap()).await.unwrap();
    assert_eq!(discovered.addresses, ["mailto:anna@example.com"]);
    let found = discovered.calendars;
    let names: Vec<(&str, bool)> = found
        .iter()
        .map(|f| (f.name.as_str(), f.writable))
        .collect();
    // By the server's order; the reminder list and the inbox are left out.
    assert_eq!(names, [("Home", true), ("Work", false)]);
    assert_eq!(
        found[0].url.as_str(),
        format!("{}/123/calendars/home/", fake.second)
    );
    let requests = fake.seen.lock().unwrap().requests.clone();
    assert_eq!(
        requests,
        [
            "PROPFIND /.well-known/caldav 0",
            "PROPFIND / 0",
            "PROPFIND /123/principal/ 0",
            "PROPFIND /123/calendars/ 1",
        ]
    );
}

#[tokio::test]
async fn a_wrong_password_is_named() {
    let fake = fake().await;
    let client = client();
    let sign_in = sign_in("wrong");
    let dav = Dav {
        client: &client,
        sign_in: &sign_in,
    };
    assert_eq!(
        dav.discover(&fake.first.parse().unwrap())
            .await
            .unwrap_err(),
        DavError::SignIn
    );
}

#[tokio::test]
async fn events_come_back_escaped_or_as_cdata() {
    let fake = fake().await;
    let client = client();
    let sign_in = sign_in(PASSWORD);
    let dav = Dav {
        client: &client,
        sign_in: &sign_in,
    };
    let home: Url = format!("{}/123/calendars/home/", fake.second)
        .parse()
        .unwrap();
    let texts = dav
        .events(&home, "20261204T000000Z", "20261205T000000Z")
        .await
        .unwrap();
    assert_eq!(texts.len(), 2);
    assert!(texts[0].contains("SUMMARY:Dentist & co"));
    assert!(texts[1].contains("SUMMARY:Lunch"));
    assert_eq!(
        fake.seen.lock().unwrap().requests,
        ["REPORT /123/calendars/home/ 1"]
    );
}

#[tokio::test]
async fn an_event_is_put_only_where_none_is_and_removed_unless_changed() {
    let fake = fake().await;
    let client = client();
    let sign_in = sign_in(PASSWORD);
    let dav = Dav {
        client: &client,
        sign_in: &sign_in,
    };
    let home: Url = format!("{}/123/calendars/home", fake.second)
        .parse()
        .unwrap();
    let written = dav.put(&home, "pinna-1", EVENT.into()).await.unwrap();
    assert_eq!(written.etag.as_deref(), Some("\"e1\""));
    let (path, headers, body) = fake.seen.lock().unwrap().put.clone().unwrap();
    assert_eq!(path, "/123/calendars/home/pinna-1.ics");
    assert_eq!(headers.get("if-none-match").unwrap(), "*");
    assert_eq!(
        headers.get("content-type").unwrap(),
        "text/calendar; charset=utf-8"
    );
    assert_eq!(body, EVENT);
    let work: Url = format!("{}/123/calendars/work/", fake.second)
        .parse()
        .unwrap();
    assert_eq!(
        dav.put(&work, "pinna-2", EVENT.into()).await,
        Err(DavError::Forbidden)
    );
    let changed = Written {
        etag: Some("\"e0\"".into()),
        ..written.clone()
    };
    assert_eq!(dav.delete(&changed).await, Err(DavError::Changed));
    dav.delete(&written).await.unwrap();
}

#[tokio::test]
async fn a_subscription_is_read_after_redirects() {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/old.ics", socket.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/old.ics",
            axum::routing::get(|| async {
                (StatusCode::MOVED_PERMANENTLY, [("location", "/feed.ics")])
            }),
        )
        .route("/feed.ics", axum::routing::get(|| async { EVENT }));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let client = client();
    assert_eq!(fetch(&client, &url.parse().unwrap()).await.unwrap(), EVENT);
}

#[tokio::test]
async fn an_answer_past_the_limit_is_refused() {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/big.ics", socket.local_addr().unwrap());
    let app = Router::new().route(
        "/big.ics",
        axum::routing::get(|| async { "x".repeat(MAX_FILE + 1) }),
    );
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let client = client();
    assert_eq!(
        fetch(&client, &url.parse().unwrap()).await.unwrap_err(),
        DavError::TooLarge
    );
}

#[test]
fn webcal_is_read_over_https() {
    let url: Url = "webcal://p01-calendars.icloud.com/published/2/abc"
        .parse()
        .unwrap();
    assert_eq!(
        subscription_url(&url).unwrap().as_str(),
        "https://p01-calendars.icloud.com/published/2/abc"
    );
    assert!(subscription_url(&"ftp://example.com/a.ics".parse().unwrap()).is_err());
}

#[test]
fn a_redirect_never_goes_from_https_to_http() {
    let from: Url = "https://caldav.example.com/.well-known/caldav"
        .parse()
        .unwrap();
    assert_eq!(
        redirect(&from, "/dav/").unwrap().as_str(),
        "https://caldav.example.com/dav/"
    );
    assert_eq!(
        redirect(&from, "https://p52-caldav.example.com/")
            .unwrap()
            .as_str(),
        "https://p52-caldav.example.com/"
    );
    assert_eq!(
        redirect(&from, "http://caldav.example.com/dav/"),
        Err(DavError::Downgrade)
    );
}
