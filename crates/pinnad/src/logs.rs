//! The log lines of pinnad and its media sources (AirPlay, Bluetooth) from
//! the journal, for the dashboard: the newest lines and new ones as they are
//! written (`watch`), and older pages and searches of the whole journal
//! (`page`).
//!
//! The page has no login, so DEBUG and TRACE lines (which carry voice
//! transcripts) never leave this module.

use std::process::Stdio;
use std::time::Duration;

use futures::Stream;
use pinna_api::LogLine;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::time::Instant;

const LEVELS: [&str; 5] = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

const UNITS: [&str; 5] = [
    "pinnad.service",
    "pinna-airplay.service",
    "pinna-bt.service",
    "bluetooth.service",
    "bluealsa.service",
];

/// What a page reads for each entry, besides the cursor and the time that
/// `-o json` always adds: the whole entry is ten times as long.
const FIELDS: &str = "--output-fields=MESSAGE,PRIORITY,SYSLOG_IDENTIFIER";

/// How long a page reads the journal before it answers with what it found,
/// so that a search for a rare text answers in pieces instead of all at once.
pub const PAGE_BUDGET: Duration = Duration::from_secs(2);

/// Why the journal can't be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0:?} is not a journal cursor")]
    Cursor(String),
    #[error("journalctl is not available: {0}")]
    Spawn(std::io::Error),
    #[error("reading the journal failed: {0}")]
    Read(std::io::Error),
    #[error("journalctl failed: {0}")]
    Journalctl(String),
    #[error("journalctl didn't answer within {0:?}")]
    Slow(Duration),
}

/// A journal cursor, such as `s=…;i=…;b=…;m=…;t=…;x=…`. journalctl takes it
/// as an argument, so nothing else gets that far.
fn check_cursor(cursor: &str) -> Result<(), Error> {
    let ok = cursor.len() <= 256
        && cursor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'=' || b == b';');
    if ok {
        Ok(())
    } else {
        Err(Error::Cursor(cursor.to_owned()))
    }
}

fn journalctl() -> Command {
    let mut cmd = Command::new("journalctl");
    for unit in UNITS {
        cmd.args(["-u", unit]);
    }
    cmd.args(["-o", "json", "--no-pager"]);
    cmd
}

/// `journalctl -f` for pinnad's unit and those it starts, from the line after
/// `after`, or from the last 1000 lines when it is empty; the child dies with
/// the stream.
pub fn watch(after: &str) -> Result<impl Stream<Item = LogLine> + use<>, Error> {
    let mut cmd = journalctl();
    if after.is_empty() {
        cmd.args(["-n", "1000"]);
    } else {
        check_cursor(after)?;
        cmd.arg(format!("--after-cursor={after}"));
    }
    let mut child = cmd
        .arg("-f")
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(Error::Spawn)?;
    let lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    Ok(futures::stream::unfold(
        (child, lines),
        |(child, mut lines): (Child, tokio::io::Lines<BufReader<ChildStdout>>)| async move {
            loop {
                match lines.next_line().await {
                    Ok(Some(raw)) => {
                        if let Some(line) = parse_journal_line(&raw) {
                            return Some((line, (child, lines)));
                        }
                    }
                    _ => return None,
                }
            }
        },
    ))
}

/// Which lines a page holds.
#[derive(Debug, Default)]
pub struct Query {
    /// Older than the line with this cursor; empty starts at the newest.
    pub before: String,
    /// The most lines in the page.
    pub limit: usize,
    /// Only lines whose level or message contains this, ignoring case.
    pub text: String,
    /// Only WARN and ERROR lines.
    pub only_problems: bool,
}

/// Lines from the journal, oldest first, and the cursor that the next older
/// page starts from: empty when the journal has no older lines.
#[derive(Debug, Default)]
pub struct Page {
    pub lines: Vec<LogLine>,
    pub next: String,
}

/// Reads the journal backwards from `query.before` until the page is full,
/// the journal ends or `budget` is spent.
pub async fn page(query: &Query, budget: Duration) -> Result<Page, Error> {
    let mut cmd = journalctl();
    cmd.args([FIELDS, "-r"]);
    if !query.before.is_empty() {
        check_cursor(&query.before)?;
        cmd.arg(format!("--after-cursor={}", query.before));
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(Error::Spawn)?;
    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let deadline = Instant::now() + budget;
    let mut scan = Scan::new(query);
    loop {
        match tokio::time::timeout_at(deadline, lines.next_line()).await {
            Ok(Ok(Some(raw))) => {
                if scan.push(&raw) {
                    return Ok(scan.page(false));
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(e)) => return Err(Error::Read(e)),
            Err(_) if scan.last.is_empty() => return Err(Error::Slow(budget)),
            Err(_) => return Ok(scan.page(false)),
        }
    }
    let status = child.wait().await.map_err(Error::Read)?;
    if !status.success() {
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr).await;
        }
        return Err(Error::Journalctl(stderr.trim().to_owned()));
    }
    Ok(scan.page(true))
}

/// The entries a page has read, newest first.
struct Scan<'a> {
    query: &'a Query,
    needle: String,
    lines: Vec<LogLine>,
    /// The cursor of the oldest entry read, kept or not: the next page starts
    /// after it.
    last: String,
}

impl<'a> Scan<'a> {
    fn new(query: &'a Query) -> Self {
        Self {
            query,
            needle: query.text.to_lowercase(),
            lines: Vec::new(),
            last: String::new(),
        }
    }

    /// Reads one `journalctl -o json` entry; true when the page is full.
    fn push(&mut self, raw: &str) -> bool {
        let Ok(entry) = serde_json::from_str::<Value>(raw) else {
            return false;
        };
        if let Some(cursor) = entry.get("__CURSOR").and_then(Value::as_str) {
            self.last = cursor.to_owned();
        }
        if let Some(line) = from_entry(&entry)
            && matches(&line, &self.needle, self.query.only_problems)
        {
            self.lines.push(line);
        }
        self.lines.len() >= self.query.limit
    }

    fn page(mut self, end: bool) -> Page {
        self.lines.reverse();
        Page {
            lines: self.lines,
            next: if end { String::new() } else { self.last },
        }
    }
}

/// The dashboard filters new lines the same way (`Logs.svelte`).
pub fn matches(line: &LogLine, needle: &str, only_problems: bool) -> bool {
    (!only_problems || line.level == "WARN" || line.level == "ERROR")
        && (needle.is_empty()
            || format!("{} {}", line.level, line.message)
                .to_lowercase()
                .contains(needle))
}

/// One `journalctl -o json` entry; `None` when it is malformed or not for
/// the page (DEBUG, TRACE).
pub fn parse_journal_line(raw: &str) -> Option<LogLine> {
    from_entry(&serde_json::from_str(raw).ok()?)
}

fn from_entry(entry: &Value) -> Option<LogLine> {
    let message = match entry.get("MESSAGE")? {
        Value::String(s) => s.clone(),
        // journald stores messages with control characters as byte arrays.
        Value::Array(a) => {
            let bytes: Vec<u8> = a
                .iter()
                .filter_map(|b| b.as_u64()?.try_into().ok())
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => return None,
    };
    let unix_ms = entry
        .get("__REALTIME_TIMESTAMP")
        .and_then(Value::as_str)
        .and_then(|us| us.parse::<u64>().ok())
        .unwrap_or_default()
        / 1000;
    let message = strip_ansi(&message);
    let (level, message) = match message.split_whitespace().next() {
        Some(first) if LEVELS.contains(&first) => (
            first.to_owned(),
            message.trim_start()[first.len()..].trim().to_owned(),
        ),
        _ => {
            let priority = entry
                .get("PRIORITY")
                .and_then(Value::as_str)
                .and_then(|p| p.parse::<u8>().ok());
            let level = match priority {
                Some(0..=3) => "ERROR",
                Some(4) => "WARN",
                Some(7) => "DEBUG",
                _ => "INFO",
            };
            (level.to_owned(), message)
        }
    };
    if level == "DEBUG" || level == "TRACE" {
        return None;
    }
    Some(LogLine {
        unix_ms,
        level,
        target: entry
            .get("SYSLOG_IDENTIFIER")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        message,
        cursor: entry
            .get("__CURSOR")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        ..Default::default()
    })
}

/// Drop `ESC [ … <final byte>` sequences (colours).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            let mut rest = chars.clone();
            if rest.next() == Some('[') {
                for c in rest.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
                chars = rest;
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_message_with_level() {
        let raw = r#"{"MESSAGE":"INFO esphome api listening addr=0.0.0.0:6053","PRIORITY":"6","SYSLOG_IDENTIFIER":"pinnad","__REALTIME_TIMESTAMP":"1731000000123456"}"#;
        let l = parse_journal_line(raw).unwrap();
        assert_eq!(l.unix_ms, 1_731_000_000_123);
        assert_eq!(l.level, "INFO");
        assert_eq!(l.target, "pinnad");
        assert_eq!(l.message, "esphome api listening addr=0.0.0.0:6053");
    }

    #[test]
    fn byte_array_message_with_ansi() {
        let text = "\x1b[33m WARN\x1b[0m wake word model is slow";
        let bytes: Vec<String> = text.bytes().map(|b| b.to_string()).collect();
        let raw = format!(
            r#"{{"MESSAGE":[{}],"__REALTIME_TIMESTAMP":"2000"}}"#,
            bytes.join(",")
        );
        let l = parse_journal_line(&raw).unwrap();
        assert_eq!(l.unix_ms, 2);
        assert_eq!(l.level, "WARN");
        assert_eq!(l.message, "wake word model is slow");
        assert_eq!(l.target, "");
    }

    #[test]
    fn debug_and_trace_are_dropped() {
        for level in ["DEBUG", "TRACE"] {
            let raw = format!(r#"{{"MESSAGE":"{level} transcript text=hello","PRIORITY":"6"}}"#);
            assert!(parse_journal_line(&raw).is_none());
        }
    }

    #[test]
    fn priority_is_the_fallback_level() {
        let raw = |p: &str| format!(r#"{{"MESSAGE":"Started pinnad.","PRIORITY":"{p}"}}"#);
        let l = parse_journal_line(&raw("6")).unwrap();
        assert_eq!(
            (l.level.as_str(), l.message.as_str()),
            ("INFO", "Started pinnad.")
        );
        assert_eq!(parse_journal_line(&raw("3")).unwrap().level, "ERROR");
        assert_eq!(parse_journal_line(&raw("4")).unwrap().level, "WARN");
        assert!(parse_journal_line(&raw("7")).is_none());
        let l = parse_journal_line(r#"{"MESSAGE":"no priority"}"#).unwrap();
        assert_eq!(l.level, "INFO");
    }

    fn entry(cursor: &str, message: &str) -> String {
        serde_json::json!({"__CURSOR": cursor, "MESSAGE": message, "__REALTIME_TIMESTAMP": "1000"})
            .to_string()
    }

    #[test]
    fn the_line_carries_its_cursor() {
        let l = parse_journal_line(&entry("s=1;i=2", "INFO ready")).unwrap();
        assert_eq!(l.cursor, "s=1;i=2");
    }

    #[test]
    fn a_full_page_starts_the_next_after_its_oldest_line() {
        let query = Query {
            limit: 2,
            ..Default::default()
        };
        let mut scan = Scan::new(&query);
        // Newest first, as `journalctl -r` writes them.
        assert!(!scan.push(&entry("c3", "INFO three")));
        assert!(!scan.push(&entry("c2", "DEBUG transcript text=hello")));
        assert!(scan.push(&entry("c1", "WARN one")));
        let page = scan.page(false);
        let messages: Vec<_> = page.lines.iter().map(|l| l.message.as_str()).collect();
        assert_eq!(messages, ["one", "three"]);
        assert_eq!(page.next, "c1");
    }

    #[test]
    fn a_page_that_runs_out_of_time_starts_the_next_after_the_last_entry_read() {
        let query = Query {
            limit: 10,
            text: "wake".into(),
            ..Default::default()
        };
        let mut scan = Scan::new(&query);
        scan.push(&entry("c2", "INFO wake word detected"));
        scan.push(&entry("c1", "INFO esphome api listening"));
        let page = scan.page(false);
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.next, "c1");
    }

    #[test]
    fn the_end_of_the_journal_has_no_next_page() {
        let query = Query {
            limit: 10,
            ..Default::default()
        };
        let mut scan = Scan::new(&query);
        scan.push(&entry("c1", "INFO ready"));
        assert_eq!(scan.page(true).next, "");
    }

    #[test]
    fn matching_ignores_case_and_covers_the_level() {
        let line = |level: &str, message: &str| LogLine {
            level: level.into(),
            message: message.into(),
            ..Default::default()
        };
        let wake = line("INFO", "Wake word detected");
        assert!(matches(&wake, "", false));
        assert!(matches(&wake, "wake word", false));
        assert!(matches(&wake, "info wake", false));
        assert!(!matches(&wake, "timer", false));
        assert!(!matches(&wake, "", true));
        assert!(matches(&line("WARN", "slow"), "warn", true));
        assert!(matches(&line("ERROR", "failed"), "", true));
    }

    #[test]
    fn only_cursors_reach_journalctl() {
        assert!(check_cursor("s=ea01;i=9d51df;b=ddae;m=aa67e7aef;t=661ad055f09da;x=d411").is_ok());
        for bad in ["--since=yesterday", "s=1 i=2", "s=1\n", &"a".repeat(257)] {
            assert!(check_cursor(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn malformed_json_is_none() {
        assert!(parse_journal_line("{not json").is_none());
        assert!(parse_journal_line(r#"{"PRIORITY":"6"}"#).is_none());
    }
}
