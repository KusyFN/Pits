//! The owner's calendar accounts (ADR 0044): adding, changing and removing
//! one, which reads its calendars first, and each calendar's switch, name
//! and person.

use pinna_assist::config::{
    CALENDAR_NAME_MAX, Calendar, CalendarAccount, CalendarKind, MAX_CALENDAR_ACCOUNTS,
    MAX_CALENDARS, calendar_name,
};
use pinna_assist::secrets::Secrets;
use pinna_calendar::caldav::{self, SignIn};
use pinna_http::Secret;
use pinna_http::reqwest::Url;

use super::{AssistantView, Refusal, Service};
use crate::standalone::calendars::{self as live, LiveCalendar, Lookup, Source};
use pinna_assist::config::AssistConfig;

const ACCOUNT_CHANGED: &str = "This calendar account was changed meanwhile. Reload and try again.";
const ACCOUNT_REMOVED: &str = "This calendar account was removed meanwhile. Reload and try again.";
const CALENDAR_CHANGED: &str = "This calendar was changed meanwhile. Reload and try again.";
const CALENDAR_REMOVED: &str = "This calendar was removed meanwhile. Reload and try again.";
const CALDAV_URL: &str = "Enter the server's whole address, starting with https:// or http://.";
const FEED_URL: &str =
    "Enter the calendar's whole address, starting with https://, http:// or webcal://.";
const GOOGLE: &str = "Google Calendar takes no app password over CalDAV. Add its secret address \
in iCal format as a subscription instead.";
const NO_USER: &str = "Enter the user name, often the account's email address.";
const NO_PASSWORD: &str = "Enter the password: an app password for iCloud and Fastmail.";
const PASSWORD_AGAIN: &str =
    "Enter the password again: it belongs to the address and user name it was entered for.";

/// Add (`id: None`) or change a calendar account. Sending one unchanged
/// reads its calendars again.
#[derive(Clone, Debug)]
pub struct CalendarAccountEdit {
    pub id: Option<String>,
    /// The revision the owner edited; ignored when adding.
    pub revision: u64,
    /// Used when adding; an account keeps its kind.
    pub kind: CalendarKind,
    /// The whole address. `None` keeps the stored one; needed when adding.
    pub url: Option<Secret>,
    /// A CalDAV account's user name.
    pub user: String,
    /// `None` keeps the stored password, for the same address and user name.
    pub password: Option<Secret>,
}

/// A calendar's switch, name and person.
#[derive(Clone, Debug)]
pub struct CalendarEdit {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub enabled: bool,
    /// A person's id, which the caller checked; empty for everyone.
    pub person: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarAccountView {
    pub id: String,
    pub kind: CalendarKind,
    pub host: String,
    pub user: String,
    pub revision: u64,
    pub plain_http: bool,
    /// Why the last request for its events failed.
    pub problem: Option<String>,
    pub calendars: Vec<CalendarView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarView {
    pub id: String,
    pub name: String,
    pub server_name: String,
    pub enabled: bool,
    pub person: String,
    pub writable: bool,
    pub revision: u64,
}

/// A calendar as discovery found it.
struct Found {
    /// Empty for a subscription.
    url: String,
    name: String,
    writable: bool,
}

impl Service {
    pub async fn set_calendar_account(
        &self,
        e: CalendarAccountEdit,
    ) -> Result<AssistantView, Refusal> {
        // What to read the account with: the edit, else what is stored.
        let (kind, url, user, password, desk) = {
            let state = self.committed.state.lock().unwrap();
            let stored = match &e.id {
                Some(id) => {
                    let account = state
                        .config
                        .calendar_accounts
                        .iter()
                        .find(|a| a.id == *id)
                        .ok_or_else(|| Refusal::Conflict(ACCOUNT_REMOVED.into()))?;
                    if account.revision != e.revision {
                        return Err(Refusal::Conflict(ACCOUNT_CHANGED.into()));
                    }
                    Some((account.kind, id.clone()))
                }
                None => None,
            };
            let kind = stored.as_ref().map_or(e.kind, |(kind, _)| *kind);
            let stored_url = stored
                .as_ref()
                .and_then(|(_, id)| state.secrets.calendar_url(id).cloned());
            let url = account_url(kind, e.url.as_ref().or(stored_url.as_ref()))?;
            let user = match kind {
                CalendarKind::Caldav => {
                    let user = e.user.trim();
                    if user.is_empty() {
                        return Err(Refusal::Invalid(NO_USER.into()));
                    }
                    user.to_owned()
                }
                CalendarKind::Subscription => String::new(),
            };
            let password = match (kind, &e.password) {
                (CalendarKind::Subscription, _) => None,
                (CalendarKind::Caldav, Some(password)) if !password.expose().is_empty() => {
                    Some(password.clone())
                }
                (CalendarKind::Caldav, _) => {
                    // Kept only for the address and user name it was
                    // entered for.
                    let kept = stored.as_ref().and_then(|(_, id)| {
                        let (stored_user, password) = state.secrets.calendar_sign_in(id)?;
                        let same_url = stored_url.as_ref() == Some(&url);
                        (same_url && stored_user == user).then(|| password.clone())
                    });
                    match (kept, &stored) {
                        (Some(password), _) => Some(password),
                        (None, None) => return Err(Refusal::Invalid(NO_PASSWORD.into())),
                        (None, Some(_)) => return Err(Refusal::Invalid(PASSWORD_AGAIN.into())),
                    }
                }
            };
            (kind, url, user, password, state.desk.clone())
        };
        let parsed = Url::parse(url.expose()).map_err(|_| {
            Refusal::Invalid(match kind {
                CalendarKind::Caldav => CALDAV_URL.into(),
                CalendarKind::Subscription => FEED_URL.into(),
            })
        })?;
        let sign_in = password.as_ref().map(|password| SignIn {
            user: user.clone(),
            password: password.expose().to_owned(),
        });
        let read_from = match kind {
            CalendarKind::Caldav => parsed,
            CalendarKind::Subscription => {
                caldav::subscription_url(&parsed).map_err(|_| Refusal::Invalid(FEED_URL.into()))?
            }
        };
        let lookup = live::look_up(&desk.client, &read_from, sign_in.as_ref())
            .await
            .map_err(Refusal::Precondition)?;
        let (found, addresses) = match lookup {
            Lookup::CalDav(discovered) => (
                discovered
                    .calendars
                    .into_iter()
                    .map(|f| Found {
                        url: f.url.to_string(),
                        name: f.name,
                        writable: f.writable,
                    })
                    .collect::<Vec<_>>(),
                discovered.addresses,
            ),
            Lookup::Subscription { name } => (
                vec![Found {
                    url: String::new(),
                    name,
                    writable: false,
                }],
                Vec::new(),
            ),
        };
        // An email address as the user name is the account's own address
        // when the server doesn't list one.
        let addresses = if addresses.is_empty() && user.contains('@') {
            vec![format!("mailto:{}", user.to_lowercase())]
        } else {
            addresses
        };
        self.commit(|d| {
            let id = match &e.id {
                None => {
                    if d.config.calendar_accounts.len() >= MAX_CALENDAR_ACCOUNTS {
                        return Err(Refusal::Invalid(format!(
                            "At most {MAX_CALENDAR_ACCOUNTS} calendar accounts."
                        )));
                    }
                    let id = next_id(&d.config, "account");
                    // A stale entry written by another image must not linger.
                    d.secrets.clear_calendar(&id);
                    d.config.calendar_accounts.push(CalendarAccount {
                        id: id.clone(),
                        kind,
                        host: String::new(),
                        user: String::new(),
                        addresses: Vec::new(),
                        revision: 0,
                    });
                    id
                }
                Some(id) => id.clone(),
            };
            d.secrets.set_calendar(&id, url.clone(), &user);
            if let Some(password) = &password {
                d.secrets.set_calendar_password(&id, password.clone());
            }
            let host = d.secrets.calendar_host(&id).unwrap_or_default();
            let account = d
                .config
                .calendar_accounts
                .iter_mut()
                .find(|a| a.id == id)
                .ok_or_else(|| Refusal::Conflict(ACCOUNT_REMOVED.into()))?;
            if e.id.is_some() && account.revision != e.revision {
                return Err(Refusal::Conflict(ACCOUNT_CHANGED.into()));
            }
            account.host = host;
            account.user.clone_from(&user);
            account.addresses.clone_from(&addresses);
            account.revision += 1;
            merge(&mut d.config, &id, found)?;
            Ok(())
        })
        .await
    }

    /// Remove a calendar account, its calendars and its secrets.
    pub async fn delete_calendar_account(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<AssistantView, Refusal> {
        let mut gone = Vec::new();
        let view = self
            .commit(|d| {
                let Some(account) = d.config.calendar_accounts.iter().find(|a| a.id == id) else {
                    return Ok(());
                };
                if account.revision != revision {
                    return Err(Refusal::Conflict(ACCOUNT_CHANGED.into()));
                }
                gone = d
                    .config
                    .calendars
                    .iter()
                    .filter(|c| c.account == id)
                    .map(|c| c.id.clone())
                    .collect();
                d.config.calendars.retain(|c| c.account != id);
                d.config.calendar_accounts.retain(|a| a.id != id);
                d.secrets.clear_calendar(id);
                Ok(())
            })
            .await?;
        self.committed
            .state
            .lock()
            .unwrap()
            .desk
            .forget_account(id, &gone);
        Ok(view)
    }

    pub async fn set_calendar(&self, e: CalendarEdit) -> Result<AssistantView, Refusal> {
        let name = calendar_name(&e.name).map_err(Refusal::Invalid)?;
        self.commit(|d| {
            if d.config
                .calendars
                .iter()
                .any(|c| c.id != e.id && same_name(&c.name, &name))
            {
                return Err(Refusal::Invalid(format!(
                    "Another calendar is called {name}."
                )));
            }
            let calendar = d
                .config
                .calendars
                .iter_mut()
                .find(|c| c.id == e.id)
                .ok_or_else(|| Refusal::Conflict(CALENDAR_REMOVED.into()))?;
            if calendar.revision != e.revision {
                return Err(Refusal::Conflict(CALENDAR_CHANGED.into()));
            }
            if calendar.name == name && calendar.enabled == e.enabled && calendar.person == e.person
            {
                return Ok(());
            }
            calendar.name = name;
            calendar.enabled = e.enabled;
            calendar.person = e.person;
            calendar.revision += 1;
            Ok(())
        })
        .await
    }
}

impl Service {
    /// A removed person's calendars become calendars for everyone, off, so
    /// no request reads them before the owner says whose they are.
    pub async fn unlink_person(&self, person: &str) -> Result<(), Refusal> {
        let linked = {
            let state = self.committed.state.lock().unwrap();
            state.config.calendars.iter().any(|c| c.person == person)
        };
        if !linked {
            return Ok(());
        }
        self.commit(|d| {
            for calendar in d.config.calendars.iter_mut().filter(|c| c.person == person) {
                calendar.person.clear();
                calendar.enabled = false;
                calendar.revision += 1;
            }
            Ok(())
        })
        .await
        .map(|_| ())
    }
}

/// The address an account is read from, checked.
fn account_url(kind: CalendarKind, url: Option<&Secret>) -> Result<Secret, Refusal> {
    let missing = || {
        Refusal::Invalid(match kind {
            CalendarKind::Caldav => CALDAV_URL.into(),
            CalendarKind::Subscription => FEED_URL.into(),
        })
    };
    let url = url.ok_or_else(missing)?;
    let trimmed = url.expose().trim();
    let parsed = Url::parse(trimmed).map_err(|_| missing())?;
    let schemes: &[&str] = match kind {
        CalendarKind::Caldav => &["https", "http"],
        CalendarKind::Subscription => &["https", "http", "webcal", "webcals"],
    };
    if !schemes.contains(&parsed.scheme()) || parsed.host_str().is_none_or(str::is_empty) {
        return Err(missing());
    }
    if kind == CalendarKind::Caldav && is_google(&parsed) {
        return Err(Refusal::Invalid(GOOGLE.into()));
    }
    Ok(Secret::new(trimmed))
}

/// Google's CalDAV wants OAuth.
fn is_google(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        let host = host.to_ascii_lowercase();
        ["google.com", "googleapis.com", "googleusercontent.com"]
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
    })
}

/// Puts what discovery found in place of the account's calendars: one found
/// before keeps its id, name, switch and person; a new one starts off.
fn merge(config: &mut AssistConfig, account: &str, found: Vec<Found>) -> Result<(), Refusal> {
    let others = config
        .calendars
        .iter()
        .filter(|c| c.account != account)
        .count();
    if others + found.len() > MAX_CALENDARS {
        return Err(Refusal::Invalid(format!(
            "This account has {} calendars, which would make {}. A satellite takes at most \
{MAX_CALENDARS}, on or off. Remove another account first.",
            found.len(),
            others + found.len()
        )));
    }
    let mut kept: Vec<Calendar> = Vec::with_capacity(found.len());
    for f in found {
        let before = config
            .calendars
            .iter()
            .find(|c| c.account == account && c.url == f.url)
            .cloned();
        let calendar = match before {
            Some(mut c) => {
                if c.server_name != f.name || c.writable != f.writable {
                    c.server_name = f.name;
                    c.writable = f.writable;
                    c.revision += 1;
                }
                c
            }
            None => {
                let taken = config
                    .calendars
                    .iter()
                    .map(|c| c.name.as_str())
                    .chain(kept.iter().map(|c| c.name.as_str()));
                let name = free_name(&f.name, taken.collect());
                let id = next_calendar_id(config, &kept);
                Calendar {
                    id,
                    account: account.to_owned(),
                    url: f.url,
                    server_name: f.name,
                    name,
                    enabled: false,
                    person: String::new(),
                    writable: f.writable,
                    revision: 1,
                }
            }
        };
        kept.push(calendar);
    }
    config.calendars.retain(|c| c.account != account);
    config.calendars.extend(kept);
    Ok(())
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The server's name, or with a number after it when another calendar has
/// it, within the name's limit.
fn free_name(server: &str, taken: Vec<&str>) -> String {
    let short: String = server
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(CALENDAR_NAME_MAX)
        .collect();
    let base = calendar_name(&short).unwrap_or_else(|_| "Calendar".into());
    if !taken.iter().any(|t| same_name(t, &base)) {
        return base;
    }
    (2..)
        .map(|n| {
            let suffix = format!(" {n}");
            let room = CALENDAR_NAME_MAX - suffix.chars().count();
            let short: String = base.chars().take(room).collect();
            format!("{}{suffix}", short.trim_end())
        })
        .find(|name| !taken.iter().any(|t| same_name(t, name)))
        .expect("an unbounded range has a free name")
}

fn next_id(config: &AssistConfig, prefix: &str) -> String {
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| config.calendar_accounts.iter().all(|a| a.id != *id))
        .expect("an unbounded range has a free id")
}

fn next_calendar_id(config: &AssistConfig, kept: &[Calendar]) -> String {
    (1..)
        .map(|n| format!("cal-{n}"))
        .find(|id| config.calendars.iter().all(|c| c.id != *id) && kept.iter().all(|c| c.id != *id))
        .expect("an unbounded range has a free id")
}

/// The calendars the brain may read: on, of an account with what it needs.
pub(super) fn live_calendars(config: &AssistConfig, secrets: &Secrets) -> Vec<LiveCalendar> {
    config
        .calendars
        .iter()
        .filter(|c| c.enabled)
        .filter_map(|c| {
            let account = config
                .calendar_accounts
                .iter()
                .find(|a| a.id == c.account)?;
            let source = match account.kind {
                CalendarKind::Caldav => {
                    let (user, password) = secrets.calendar_sign_in(&account.id)?;
                    Source::CalDav {
                        url: Url::parse(&c.url).ok()?,
                        sign_in: SignIn {
                            user: user.to_owned(),
                            password: password.expose().to_owned(),
                        },
                        addresses: account.addresses.clone().into(),
                    }
                }
                CalendarKind::Subscription => {
                    let url = Url::parse(secrets.calendar_url(&account.id)?.expose()).ok()?;
                    Source::Subscription {
                        url: caldav::subscription_url(&url).ok()?,
                    }
                }
            };
            Some(LiveCalendar {
                id: c.id.clone(),
                account: account.id.clone(),
                name: c.name.clone(),
                person: c.person.clone(),
                writable: c.writable && account.kind == CalendarKind::Caldav,
                source,
            })
        })
        .collect()
}

/// The accounts as the dashboard shows them, without their problems, which
/// the service adds.
pub(super) fn accounts_view(config: &AssistConfig, secrets: &Secrets) -> Vec<CalendarAccountView> {
    config
        .calendar_accounts
        .iter()
        .map(|a| CalendarAccountView {
            id: a.id.clone(),
            kind: a.kind,
            host: a.host.clone(),
            user: a.user.clone(),
            revision: a.revision,
            plain_http: secrets.calendar_plain_http(&a.id),
            problem: None,
            calendars: config
                .calendars
                .iter()
                .filter(|c| c.account == a.id)
                .map(|c| CalendarView {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    server_name: c.server_name.clone(),
                    enabled: c.enabled,
                    person: c.person.clone(),
                    writable: c.writable && a.kind == CalendarKind::Caldav,
                    revision: c.revision,
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
