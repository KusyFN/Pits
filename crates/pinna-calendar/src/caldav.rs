//! A small CalDAV client (RFC 4791, RFC 6764, ADR 0044): find an account's
//! calendars, ask one for the events in a time range, add an event and
//! remove it again. Also the plain GET of a subscription's iCalendar file.
//!
//! Every CalDAV request signs in with Basic. Redirects are followed here, at
//! most five, so the sign-in goes only where the owner's server sends it,
//! and never from `https` to `http`. Every answer is read up to a limit,
//! for the satellite's memory.

use pinna_http::reqwest::{
    self, Client, Method, RequestBuilder, Response, StatusCode, Url, header,
};
use pinna_http::trace::{self, Kind};
use roxmltree::{Document, Node};

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const APPLE: &str = "http://apple.com/ns/ical/";

/// A CalDAV answer is read up to this many bytes.
pub const MAX_ANSWER: usize = 2 << 20;
/// A subscription's file is read up to this many bytes.
pub const MAX_FILE: usize = 4 << 20;
const MAX_REDIRECTS: usize = 5;
const USER_AGENT: &str = "pinna";

/// Why a CalDAV server or a subscription couldn't be used, as the owner and
/// the brain hear it.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DavError {
    #[error("the server couldn't be reached")]
    Unreachable,
    #[error("the server didn't answer in time")]
    Timeout,
    #[error("the secure connection to the server failed")]
    Tls,
    #[error("the server refused the user name or password")]
    SignIn,
    #[error("the server doesn't let this account do that")]
    Forbidden,
    #[error("no calendars were found at this address")]
    NoCalendars,
    #[error("the address isn't there")]
    NotFound,
    #[error("it was changed since")]
    Changed,
    #[error("the server answered {0}")]
    Status(u16),
    #[error("the answer is too large")]
    TooLarge,
    #[error("the server's answer couldn't be read")]
    Malformed,
    #[error("the server sent the request on too many times")]
    Redirects,
    #[error("the server sent the request from https to http")]
    Downgrade,
}

impl DavError {
    fn net(e: &reqwest::Error) -> Self {
        match pinna_http::classify(e) {
            pinna_http::NetError::Timeout => DavError::Timeout,
            pinna_http::NetError::Tls => DavError::Tls,
            pinna_http::NetError::Unreachable => DavError::Unreachable,
            pinna_http::NetError::Protocol => DavError::Malformed,
        }
    }

    fn status(status: StatusCode) -> Self {
        match status.as_u16() {
            401 => DavError::SignIn,
            403 => DavError::Forbidden,
            404 | 410 => DavError::NotFound,
            412 => DavError::Changed,
            n => DavError::Status(n),
        }
    }

    /// A short word for logs and metrics.
    pub fn reason(&self) -> &'static str {
        match self {
            DavError::Unreachable => "unreachable",
            DavError::Timeout => "timeout",
            DavError::Tls => "tls",
            DavError::SignIn => "sign_in",
            DavError::Forbidden => "forbidden",
            DavError::NoCalendars => "no_calendars",
            DavError::NotFound => "not_found",
            DavError::Changed => "changed",
            DavError::Status(_) => "status",
            DavError::TooLarge => "too_large",
            DavError::Malformed => "malformed",
            DavError::Redirects => "redirects",
            DavError::Downgrade => "downgrade",
        }
    }
}

/// The sign-in of a CalDAV account.
#[derive(Clone)]
pub struct SignIn {
    pub user: String,
    pub password: String,
}

/// A calendar the account holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The calendar's whole address.
    pub url: Url,
    /// The server's name for it, or the last part of its path.
    pub name: String,
    /// The account may write to it, as far as the server says.
    pub writable: bool,
}

/// What discovery found for an account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Discovered {
    /// The calendars that take events, in the server's order.
    pub calendars: Vec<Found>,
    /// The account's own addresses (`calendar-user-address-set`), such as
    /// `mailto:anna@example.com`: an attendee with one of them is the
    /// account's person.
    pub addresses: Vec<String>,
}

/// Where an added event is, to remove it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub url: Url,
    pub etag: Option<String>,
}

/// A client for one account.
pub struct Dav<'a> {
    pub client: &'a Client,
    pub sign_in: &'a SignIn,
}

const START_PROPS: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:current-user-principal/><c:calendar-home-set/><c:calendar-user-address-set/><d:resourcetype/><d:displayname/><d:current-user-privilege-set/><c:supported-calendar-component-set/></d:prop></d:propfind>"#;
const HOME_PROPS: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:resourcetype/><d:displayname/><d:current-user-privilege-set/><c:supported-calendar-component-set/><a:calendar-order/></d:prop></d:propfind>"#;

impl Dav<'_> {
    /// The calendars at `address` that take events, by RFC 6764's path: the
    /// address itself and `/.well-known/caldav`, then the principal and its
    /// calendar home. An address that is a calendar is that calendar.
    pub async fn discover(&self, address: &Url) -> Result<Discovered, DavError> {
        let mut starts = vec![address.clone()];
        let well_known = address
            .join("/.well-known/caldav")
            .map_err(|_| DavError::NotFound)?;
        if matches!(address.path(), "" | "/") {
            starts.insert(0, well_known);
        } else {
            starts.push(well_known);
        }
        let mut last = DavError::NoCalendars;
        for start in starts {
            match self.home(&start).await {
                Ok(Home::Calendars { home, addresses }) => {
                    return Ok(Discovered {
                        calendars: self.calendars(&home).await?,
                        addresses,
                    });
                }
                Ok(Home::Calendar(found)) => {
                    return Ok(Discovered {
                        calendars: vec![found],
                        addresses: Vec::new(),
                    });
                }
                // A sign-in refused is the answer; another start won't help.
                Err(DavError::SignIn) => return Err(DavError::SignIn),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// The calendar home from a start address, through the principal.
    async fn home(&self, start: &Url) -> Result<Home, DavError> {
        let (at, xml) = self.propfind(start, "0", START_PROPS).await?;
        let doc = Document::parse(&xml).map_err(|_| DavError::Malformed)?;
        let Some(response) = responses(&doc).next() else {
            return Err(DavError::NoCalendars);
        };
        if is_calendar(response) {
            return calendar(&at, response)
                .map(Home::Calendar)
                .ok_or(DavError::NoCalendars);
        }
        if let Some(home) = href_in(response, CALDAV, "calendar-home-set") {
            return Ok(Home::Calendars {
                home: at.join(&home).map_err(|_| DavError::Malformed)?,
                addresses: addresses(response),
            });
        }
        let principal =
            href_in(response, DAV, "current-user-principal").ok_or(DavError::NoCalendars)?;
        let principal = at.join(&principal).map_err(|_| DavError::Malformed)?;
        let (at, xml) = self.propfind(&principal, "0", START_PROPS).await?;
        let doc = Document::parse(&xml).map_err(|_| DavError::Malformed)?;
        let response = responses(&doc).next().ok_or(DavError::NoCalendars)?;
        let home = href_in(response, CALDAV, "calendar-home-set").ok_or(DavError::NoCalendars)?;
        Ok(Home::Calendars {
            home: at.join(&home).map_err(|_| DavError::Malformed)?,
            addresses: addresses(response),
        })
    }

    async fn calendars(&self, home: &Url) -> Result<Vec<Found>, DavError> {
        let (at, xml) = self.propfind(home, "1", HOME_PROPS).await?;
        let doc = Document::parse(&xml).map_err(|_| DavError::Malformed)?;
        let mut found: Vec<(i64, Found)> = responses(&doc)
            .filter(|r| is_calendar(*r) && takes_events(*r))
            .filter_map(|r| {
                let order = prop(r, APPLE, "calendar-order")
                    .and_then(|n| n.text())
                    .and_then(|t| t.trim().parse().ok())
                    .unwrap_or(i64::MAX);
                Some((order, calendar(&at, r)?))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        if found.is_empty() {
            return Err(DavError::NoCalendars);
        }
        Ok(found.into_iter().map(|(_, f)| f).collect())
    }

    /// The calendar objects of `calendar` with an event between `start` and
    /// `end` (UTC, `YYYYMMDDTHHMMSSZ`). The server picks them, repeating
    /// events included; the caller expands them.
    pub async fn events(
        &self,
        calendar: &Url,
        start: &str,
        end: &str,
    ) -> Result<Vec<String>, DavError> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{start}" end="{end}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
        );
        let report = Method::from_bytes(b"REPORT").expect("method");
        let (_, xml) = self.dav(report, calendar, "1", &body).await?;
        let doc = Document::parse(&xml).map_err(|_| DavError::Malformed)?;
        Ok(responses(&doc)
            .filter_map(|r| prop(r, CALDAV, "calendar-data"))
            .map(|n| n.descendants().filter_map(|t| t.text()).collect::<String>())
            .filter(|t| !t.trim().is_empty())
            .collect())
    }

    /// Adds `ics` to `calendar` as `<uid>.ics`, refused if one is there.
    pub async fn put(&self, calendar: &Url, uid: &str, ics: String) -> Result<Written, DavError> {
        let mut base = calendar.clone();
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let url = base
            .join(&format!("{uid}.ics"))
            .map_err(|_| DavError::Malformed)?;
        let request = self
            .signed(self.client.put(url.clone()))
            .header(header::CONTENT_TYPE, "text/calendar; charset=utf-8")
            .header(header::IF_NONE_MATCH, "*")
            .body(ics);
        let response = trace::send(Kind::Calendar, request)
            .await
            .map_err(|e| DavError::net(&e))?;
        let status = response.status();
        if !status.is_success() {
            return Err(DavError::status(status));
        }
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        Ok(Written { url, etag })
    }

    /// Removes an event this satellite wrote, unless it was changed since.
    pub async fn delete(&self, written: &Written) -> Result<(), DavError> {
        let mut request = self.signed(self.client.delete(written.url.clone()));
        if let Some(etag) = &written.etag {
            request = request.header(header::IF_MATCH, etag);
        }
        let response = trace::send(Kind::Calendar, request)
            .await
            .map_err(|e| DavError::net(&e))?;
        match response.status() {
            s if s.is_success() => Ok(()),
            // Gone already: what was asked for is done.
            StatusCode::NOT_FOUND | StatusCode::GONE => Ok(()),
            s => Err(DavError::status(s)),
        }
    }

    fn signed(&self, request: RequestBuilder) -> RequestBuilder {
        request
            .basic_auth(&self.sign_in.user, Some(&self.sign_in.password))
            .header(header::USER_AGENT, USER_AGENT)
    }

    async fn propfind(
        &self,
        url: &Url,
        depth: &str,
        body: &str,
    ) -> Result<(Url, String), DavError> {
        let method = Method::from_bytes(b"PROPFIND").expect("method");
        self.dav(method, url, depth, body).await
    }

    /// Sends a WebDAV request, following redirects, and reads the answer.
    /// Returns the address that answered, which relative hrefs are read
    /// against.
    async fn dav(
        &self,
        method: Method,
        url: &Url,
        depth: &str,
        body: &str,
    ) -> Result<(Url, String), DavError> {
        let mut url = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let request = self
                .signed(self.client.request(method.clone(), url.clone()))
                .header("Depth", depth)
                .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
                .body(body.to_owned());
            let response = trace::send(Kind::Calendar, request)
                .await
                .map_err(|e| DavError::net(&e))?;
            let status = response.status();
            if status.is_redirection() {
                url = next(&url, &response)?;
                continue;
            }
            if status != StatusCode::MULTI_STATUS && !status.is_success() {
                return Err(DavError::status(status));
            }
            let text = read(response, MAX_ANSWER).await?;
            return Ok((url, text));
        }
        Err(DavError::Redirects)
    }
}

/// What a start address led to.
enum Home {
    Calendars { home: Url, addresses: Vec<String> },
    Calendar(Found),
}

/// Reads a subscription's iCalendar file. `webcal://` is read as
/// `https://`.
pub async fn fetch(client: &Client, address: &Url) -> Result<String, DavError> {
    let mut url = subscription_url(address)?;
    for _ in 0..=MAX_REDIRECTS {
        let request = client
            .get(url.clone())
            .header(header::ACCEPT, "text/calendar, */*;q=0.5")
            .header(header::USER_AGENT, USER_AGENT);
        let response = trace::send(Kind::Calendar, request)
            .await
            .map_err(|e| DavError::net(&e))?;
        let status = response.status();
        if status.is_redirection() {
            url = next(&url, &response)?;
            continue;
        }
        if !status.is_success() {
            return Err(DavError::status(status));
        }
        return read(response, MAX_FILE).await;
    }
    Err(DavError::Redirects)
}

/// A subscription's address as it is read: `webcal://` and `webcals://` as
/// `https://`.
pub fn subscription_url(address: &Url) -> Result<Url, DavError> {
    match address.scheme() {
        "http" | "https" => Ok(address.clone()),
        "webcal" | "webcals" => {
            let rest = &address.as_str()[address.scheme().len()..];
            Url::parse(&format!("https{rest}")).map_err(|_| DavError::Malformed)
        }
        _ => Err(DavError::Malformed),
    }
}

/// The redirect's target.
fn next(from: &Url, response: &Response) -> Result<Url, DavError> {
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .ok_or(DavError::Malformed)?;
    redirect(from, location)
}

/// Where `location` sends a request to `from`, never from https to http.
fn redirect(from: &Url, location: &str) -> Result<Url, DavError> {
    let to = from.join(location).map_err(|_| DavError::Malformed)?;
    if from.scheme() == "https" && to.scheme() != "https" {
        return Err(DavError::Downgrade);
    }
    Ok(to)
}

/// The body as text, refused past `limit` bytes.
async fn read(mut response: Response, limit: usize) -> Result<String, DavError> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(DavError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| DavError::net(&e))? {
        if body.len() + chunk.len() > limit {
            return Err(DavError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| DavError::Malformed)
}

fn responses<'a>(doc: &'a Document<'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    doc.descendants()
        .filter(|n| n.has_tag_name((DAV, "response")))
}

/// A property of a response, from a propstat that answered 200.
fn prop<'a>(response: Node<'a, 'a>, ns: &str, name: &str) -> Option<Node<'a, 'a>> {
    response
        .children()
        .filter(|n| n.has_tag_name((DAV, "propstat")))
        .filter(|ps| {
            ps.children()
                .find(|n| n.has_tag_name((DAV, "status")))
                .and_then(|n| n.text())
                .is_none_or(|s| s.contains(" 200"))
        })
        .flat_map(|ps| ps.children().filter(|n| n.has_tag_name((DAV, "prop"))))
        .flat_map(|p| p.children())
        .find(|n| n.has_tag_name((ns, name)))
}

fn href_in(response: Node<'_, '_>, ns: &str, name: &str) -> Option<String> {
    prop(response, ns, name)?
        .descendants()
        .find(|n| n.has_tag_name((DAV, "href")))
        .and_then(|n| n.text())
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
}

/// The principal's `mailto:` addresses, lowercased.
fn addresses(response: Node<'_, '_>) -> Vec<String> {
    let Some(set) = prop(response, CALDAV, "calendar-user-address-set") else {
        return Vec::new();
    };
    set.descendants()
        .filter(|n| n.has_tag_name((DAV, "href")))
        .filter_map(|n| n.text())
        .map(|t| t.trim().to_lowercase())
        .filter(|t| t.starts_with("mailto:"))
        .collect()
}

fn is_calendar(response: Node<'_, '_>) -> bool {
    prop(response, DAV, "resourcetype")
        .is_some_and(|rt| rt.children().any(|n| n.has_tag_name((CALDAV, "calendar"))))
}

/// A calendar that doesn't list its components takes events (RFC 4791
/// §5.2.3).
fn takes_events(response: Node<'_, '_>) -> bool {
    match prop(response, CALDAV, "supported-calendar-component-set") {
        None => true,
        Some(set) => set.children().any(|n| {
            n.has_tag_name((CALDAV, "comp"))
                && n.attribute("name")
                    .is_some_and(|c| c.eq_ignore_ascii_case("VEVENT"))
        }),
    }
}

/// A server that lists the privileges without write can't be written to; one
/// that doesn't list them may be.
fn writable(response: Node<'_, '_>) -> bool {
    match prop(response, DAV, "current-user-privilege-set") {
        None => true,
        Some(set) => set.descendants().any(|n| {
            n.tag_name().namespace() == Some(DAV)
                && matches!(
                    n.tag_name().name(),
                    "write" | "write-content" | "bind" | "all"
                )
        }),
    }
}

fn calendar(at: &Url, response: Node<'_, '_>) -> Option<Found> {
    let href = response
        .children()
        .find(|n| n.has_tag_name((DAV, "href")))?
        .text()?
        .trim();
    let url = at.join(href).ok()?;
    let name = prop(response, DAV, "displayname")
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            url.path_segments()?
                .rfind(|s| !s.is_empty())
                .map(|s| s.to_owned())
        })?;
    Some(Found {
        url,
        name,
        writable: writable(response),
    })
}

#[cfg(test)]
mod tests;
