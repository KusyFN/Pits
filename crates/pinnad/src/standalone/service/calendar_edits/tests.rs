//! Calendar accounts against a fake CalDAV server: adding one finds its
//! calendars, all off; reading it again keeps what the owner chose; a
//! subscription takes its file's name.

use std::sync::Arc;

use tokio::sync::watch;

use super::super::Paths;
use super::*;
use crate::standalone::calendars::fake::{self, PASSWORD, USER};
use crate::tools::weather::OpenMeteo;
use crate::voice::Snapshot;

struct Fixture {
    service: Arc<Service>,
    _status: watch::Sender<Snapshot>,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (status, rx) = watch::channel(Snapshot::default());
    let service = Service::load_with(
        Paths::beside(&dir.path().join("settings.toml")),
        rx,
        OpenMeteo::default(),
    );
    Fixture {
        service,
        _status: status,
        _dir: dir,
    }
}

fn caldav(url: &str, password: Option<&str>) -> CalendarAccountEdit {
    CalendarAccountEdit {
        id: None,
        revision: 0,
        kind: CalendarKind::Caldav,
        url: Some(Secret::new(url)),
        user: USER.into(),
        password: password.map(Secret::new),
    }
}

fn names(view: &AssistantView) -> Vec<(String, bool, bool)> {
    view.calendar_accounts
        .iter()
        .flat_map(|a| &a.calendars)
        .map(|c| (c.name.clone(), c.enabled, c.writable))
        .collect()
}

#[tokio::test]
async fn an_account_is_added_with_its_calendars_off() {
    let fake = fake::start(&[("home", "Home", true), ("holidays", "Holidays", false)]).await;
    let f = fixture();
    let view = f
        .service
        .set_calendar_account(caldav(&fake.base, Some(PASSWORD)))
        .await
        .unwrap();
    let account = &view.calendar_accounts[0];
    assert_eq!(account.id, "account-1");
    assert_eq!(account.host, fake.base.trim_start_matches("http://"));
    assert_eq!(account.user, USER);
    assert!(account.plain_http);
    assert_eq!(
        names(&view),
        [
            ("Holidays".to_owned(), false, false),
            ("Home".to_owned(), false, true)
        ]
    );
    assert!(f.service.live().borrow().calendars.list.is_empty());
}

#[tokio::test]
async fn a_calendar_turned_on_reaches_the_brain() {
    let fake = fake::start(&[("home", "Home", true)]).await;
    let f = fixture();
    let view = f
        .service
        .set_calendar_account(caldav(&fake.base, Some(PASSWORD)))
        .await
        .unwrap();
    let home = &view.calendar_accounts[0].calendars[0];
    let view = f
        .service
        .set_calendar(CalendarEdit {
            id: home.id.clone(),
            revision: home.revision,
            name: "Family".into(),
            enabled: true,
            person: "p-anna".into(),
        })
        .await
        .unwrap();
    assert_eq!(names(&view), [("Family".to_owned(), true, true)]);
    let live = f.service.live().borrow().clone();
    let calendar = &live.calendars.list[0];
    assert_eq!(
        (
            calendar.name.as_str(),
            calendar.person.as_str(),
            calendar.writable
        ),
        ("Family", "p-anna", true)
    );

    let stale = f
        .service
        .set_calendar(CalendarEdit {
            id: home.id.clone(),
            revision: home.revision,
            name: "Family".into(),
            enabled: false,
            person: String::new(),
        })
        .await;
    assert!(matches!(stale, Err(Refusal::Conflict(_))));
}

#[tokio::test]
async fn reading_an_account_again_keeps_what_the_owner_chose() {
    let fake = fake::start(&[("home", "Home", true), ("work", "Work", true)]).await;
    let f = fixture();
    let view = f
        .service
        .set_calendar_account(caldav(&fake.base, Some(PASSWORD)))
        .await
        .unwrap();
    let home = view.calendar_accounts[0]
        .calendars
        .iter()
        .find(|c| c.name == "Home")
        .unwrap()
        .clone();
    f.service
        .set_calendar(CalendarEdit {
            id: home.id.clone(),
            revision: home.revision,
            name: "Family".into(),
            enabled: true,
            person: String::new(),
        })
        .await
        .unwrap();
    {
        let mut state = fake.state.lock().unwrap();
        state.calendars.remove("work");
        state.calendars.insert(
            "garden".into(),
            fake::Cal {
                name: "Family".into(),
                writable: false,
                ..fake::Cal::default()
            },
        );
    }
    let revision = f.service.view().calendar_accounts[0].revision;
    let view = f
        .service
        .set_calendar_account(CalendarAccountEdit {
            id: Some("account-1".into()),
            revision,
            url: None,
            password: None,
            ..caldav("", None)
        })
        .await
        .unwrap();
    assert_eq!(
        names(&view),
        [
            ("Family 2".to_owned(), false, false),
            ("Family".to_owned(), true, true)
        ],
        "the new calendar gets a free name; the gone one is gone"
    );
    assert_eq!(view.calendar_accounts[0].calendars[1].id, home.id);
}

#[tokio::test]
async fn a_password_belongs_to_its_address_and_user_name() {
    let fake = fake::start(&[("home", "Home", true)]).await;
    let f = fixture();
    f.service
        .set_calendar_account(caldav(&fake.base, Some(PASSWORD)))
        .await
        .unwrap();
    let revision = f.service.view().calendar_accounts[0].revision;
    let other_user = f
        .service
        .set_calendar_account(CalendarAccountEdit {
            id: Some("account-1".into()),
            revision,
            url: None,
            user: "ben@example.com".into(),
            password: None,
            kind: CalendarKind::Caldav,
        })
        .await;
    assert_eq!(other_user, Err(Refusal::Invalid(PASSWORD_AGAIN.into())));
    let added_without = f
        .service
        .set_calendar_account(caldav(&fake.base, None))
        .await;
    assert_eq!(added_without, Err(Refusal::Invalid(NO_PASSWORD.into())));
}

#[tokio::test]
async fn a_wrong_password_is_named_and_nothing_is_stored() {
    let fake = fake::start(&[("home", "Home", true)]).await;
    let f = fixture();
    let refused = f
        .service
        .set_calendar_account(caldav(&fake.base, Some("wrong")))
        .await;
    let Err(Refusal::Precondition(sentence)) = refused else {
        panic!("{refused:?}");
    };
    assert!(sentence.contains("app password"), "{sentence}");
    assert!(f.service.view().calendar_accounts.is_empty());
}

#[tokio::test]
async fn a_removed_account_takes_its_calendars_and_secrets() {
    let fake = fake::start(&[("home", "Home", true)]).await;
    let f = fixture();
    let view = f
        .service
        .set_calendar_account(caldav(&fake.base, Some(PASSWORD)))
        .await
        .unwrap();
    let account = &view.calendar_accounts[0];
    let stale = f
        .service
        .delete_calendar_account(&account.id, account.revision + 1)
        .await;
    assert!(matches!(stale, Err(Refusal::Conflict(_))));
    let view = f
        .service
        .delete_calendar_account(&account.id, account.revision)
        .await
        .unwrap();
    assert!(view.calendar_accounts.is_empty());
    let state = f.service.committed.state.lock().unwrap();
    assert!(state.config.calendars.is_empty());
    assert!(state.secrets.calendar_url("account-1").is_none());
}

#[tokio::test]
async fn a_subscription_takes_its_files_name() {
    let fake = fake::start(&[]).await;
    fake.state.lock().unwrap().feed =
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Holidays in Germany\r\nEND:VCALENDAR\r\n"
            .into();
    let f = fixture();
    let view = f
        .service
        .set_calendar_account(CalendarAccountEdit {
            id: None,
            revision: 0,
            kind: CalendarKind::Subscription,
            url: Some(Secret::new(format!("{}/feed.ics", fake.base))),
            user: String::new(),
            password: None,
        })
        .await
        .unwrap();
    assert_eq!(
        names(&view),
        [("Holidays in Germany".to_owned(), false, false)]
    );

    fake.state.lock().unwrap().feed = "<html>Sign in</html>".into();
    let refused = f
        .service
        .set_calendar_account(CalendarAccountEdit {
            id: None,
            revision: 0,
            kind: CalendarKind::Subscription,
            url: Some(Secret::new(format!("{}/feed.ics", fake.base))),
            user: String::new(),
            password: None,
        })
        .await;
    assert!(
        matches!(&refused, Err(Refusal::Precondition(s)) if s.contains("iCalendar format")),
        "{refused:?}"
    );
}

#[test]
fn google_and_odd_addresses_are_refused() {
    let google = account_url(
        CalendarKind::Caldav,
        Some(&Secret::new(
            "https://apidata.googleusercontent.com/caldav/v2/",
        )),
    );
    assert_eq!(google, Err(Refusal::Invalid(GOOGLE.into())));
    let feed = Secret::new("webcal://example.org/basic.ics");
    assert!(account_url(CalendarKind::Subscription, Some(&feed)).is_ok());
    assert!(account_url(CalendarKind::Caldav, Some(&feed)).is_err());
    assert!(
        account_url(
            CalendarKind::Caldav,
            Some(&Secret::new("caldav.icloud.com"))
        )
        .is_err()
    );
    assert!(account_url(CalendarKind::Caldav, None).is_err());
}

#[test]
fn a_free_name_stays_within_the_limit() {
    assert_eq!(free_name("Home", vec!["work"]), "Home");
    assert_eq!(free_name("Home", vec!["home", "Home 2"]), "Home 3");
    let long = "x".repeat(60);
    let name = free_name(&long, vec![&"x".repeat(CALENDAR_NAME_MAX)]);
    assert_eq!(name.chars().count(), CALENDAR_NAME_MAX);
    assert!(name.ends_with(" 2"));
    assert_eq!(free_name("  ", vec![]), "Calendar");
}

#[tokio::test]
async fn a_removed_persons_calendars_become_everyones_and_off() {
    let fake = fake::start(&[("home", "Home", true), ("anna", "Anna", true)]).await;
    let f = fixture();
    let view = f
        .service
        .set_calendar_account(caldav(&fake.base, Some(PASSWORD)))
        .await
        .unwrap();
    for c in &view.calendar_accounts[0].calendars {
        let person = if c.name == "Anna" { "p-anna" } else { "" };
        f.service
            .set_calendar(CalendarEdit {
                id: c.id.clone(),
                revision: c.revision,
                name: c.name.clone(),
                enabled: true,
                person: person.into(),
            })
            .await
            .unwrap();
    }
    f.service.unlink_person("p-anna").await.unwrap();
    let calendars: Vec<(String, bool, String)> = f.service.view().calendar_accounts[0]
        .calendars
        .iter()
        .map(|c| (c.name.clone(), c.enabled, c.person.clone()))
        .collect();
    assert_eq!(
        calendars,
        [
            ("Anna".to_owned(), false, String::new()),
            ("Home".to_owned(), true, String::new())
        ]
    );
    assert_eq!(f.service.live().borrow().calendars.list.len(), 1);
}
