//! iCalendar's text format (RFC 5545 §3.1, ADR 0044): lines unfolded into content
//! lines, and content lines into components. Only the structure is read
//! here; [`crate::event`] reads the properties of events.

use crate::Error;

/// Components nest at most this deep: VCALENDAR, VEVENT, VALARM and a little
/// room. A deeper file is refused, so a crafted one can't recurse far.
const MAX_DEPTH: usize = 6;

/// A property: its name in upper case, its parameters and its raw value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Property {
    /// The parameter's value, its name matched without case.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A component such as VCALENDAR, VEVENT or VTIMEZONE, with its properties
/// and the components inside it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Component {
    pub name: String,
    pub props: Vec<Property>,
    pub children: Vec<Component>,
}

impl Component {
    /// The first property by that name.
    pub fn prop(&self, name: &str) -> Option<&Property> {
        self.props.iter().find(|p| p.name == name)
    }

    /// Every property by that name.
    pub fn props<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Property> {
        self.props.iter().filter(move |p| p.name == name)
    }

    /// The components inside by that name.
    pub fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Component> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

/// Reads every top-level component of `text`, usually one VCALENDAR. A
/// CalDAV resource holds one; a subscription file too, and some servers
/// concatenate several. Lines outside a component are ignored.
pub fn parse(text: &str) -> Result<Vec<Component>, Error> {
    let mut top = Vec::new();
    let mut open: Vec<Component> = Vec::new();
    for line in unfold(text) {
        if line.trim().is_empty() {
            continue;
        }
        let prop = content_line(&line).ok_or(Error::Malformed("a line has no value"))?;
        match prop.name.as_str() {
            "BEGIN" => {
                if open.len() >= MAX_DEPTH {
                    return Err(Error::Malformed("components nest too deep"));
                }
                open.push(Component {
                    name: prop.value.trim().to_ascii_uppercase(),
                    ..Component::default()
                });
            }
            "END" => {
                let name = prop.value.trim().to_ascii_uppercase();
                let done = open.pop().ok_or(Error::Malformed("an END has no BEGIN"))?;
                if done.name != name {
                    return Err(Error::Malformed("an END doesn't match its BEGIN"));
                }
                match open.last_mut() {
                    Some(parent) => parent.children.push(done),
                    None => top.push(done),
                }
            }
            _ => {
                if let Some(current) = open.last_mut() {
                    current.props.push(prop);
                }
            }
        }
    }
    if !open.is_empty() {
        return Err(Error::Malformed("a component isn't closed"));
    }
    Ok(top)
}

/// Joins folded lines: a line that starts with a space or a tab continues the
/// one before it, without that first character (RFC 5545 §3.1).
fn unfold(text: &str) -> impl Iterator<Item = String> + '_ {
    let mut lines = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .peekable();
    std::iter::from_fn(move || {
        let mut line = lines.next()?.to_owned();
        while let Some(next) = lines.peek() {
            match next.strip_prefix([' ', '\t']) {
                Some(rest) => {
                    line.push_str(rest);
                    lines.next();
                }
                None => break,
            }
        }
        Some(line)
    })
}

/// `NAME;PARAM=value;PARAM="quoted:value":VALUE`. The value starts after the
/// first colon outside quotes.
fn content_line(line: &str) -> Option<Property> {
    let mut quoted = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            Some((k.trim().to_ascii_uppercase(), v.to_owned()))
        })
        .collect();
    Some(Property {
        name,
        params,
        value: value.to_owned(),
    })
}

/// Splits on `sep` outside double quotes.
fn split_unquoted(s: &str, sep: char) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    let mut start = 0;
    let mut done = false;
    let mut chars = s.char_indices();
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        for (i, c) in chars.by_ref() {
            if c == '"' {
                quoted = !quoted;
            } else if c == sep && !quoted {
                let part = &s[start..i];
                start = i + c.len_utf8();
                return Some(part);
            }
        }
        done = true;
        Some(&s[start..])
    })
}

/// A TEXT value without its escapes (RFC 5545 §3.3.11): `\\`, `\;`, `\,`
/// and `\n` or `\N` for a line break.
pub fn text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// `text` escaped as a TEXT value.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// A content line folded at 75 octets, as RFC 5545 §3.1 asks, without
/// splitting a character. Ends with CRLF.
pub fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + line.len() / 70 * 3 + 2);
    let mut width = 0;
    for c in line.chars() {
        let n = c.len_utf8();
        if width + n > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += n;
    }
    out.push_str("\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_lines_are_joined() {
        let cal = parse(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Team \r\n meeting\r\n\tabout lunch\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        let event = cal[0].children("VEVENT").next().unwrap();
        assert_eq!(
            event.prop("SUMMARY").unwrap().value,
            "Team meetingabout lunch"
        );
    }

    #[test]
    fn parameters_may_quote_colons_and_semicolons() {
        let p =
            content_line(r#"DTSTART;TZID="America/New_York";X-A="a:b;c":20261204T150000"#).unwrap();
        assert_eq!(p.name, "DTSTART");
        assert_eq!(p.param("tzid"), Some("America/New_York"));
        assert_eq!(p.param("X-A"), Some("a:b;c"));
        assert_eq!(p.value, "20261204T150000");
    }

    #[test]
    fn a_value_keeps_its_colons() {
        let p = content_line("LOCATION:Room 1: east").unwrap();
        assert_eq!(p.value, "Room 1: east");
    }

    #[test]
    fn names_are_upper_case_and_lf_lines_work() {
        let cal = parse("begin:vcalendar\nversion:2.0\nend:vcalendar\n").unwrap();
        assert_eq!(cal[0].name, "VCALENDAR");
        assert_eq!(cal[0].prop("VERSION").unwrap().value, "2.0");
    }

    #[test]
    fn broken_nesting_is_refused() {
        assert!(parse("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VCALENDAR\r\n").is_err());
        assert!(parse("BEGIN:VCALENDAR\r\n").is_err());
        assert!(parse("END:VEVENT\r\n").is_err());
        let deep = "BEGIN:X\r\n".repeat(10) + &"END:X\r\n".repeat(10);
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn text_escapes_round_trip() {
        let raw = "Dentist; then lunch, at 1\\2\nbring card";
        assert_eq!(text(&escape(raw)), raw);
        assert_eq!(text(r"a\,b\;c\Nd\\e"), "a,b;c\nd\\e");
    }

    #[test]
    fn long_lines_fold_at_75_octets_without_splitting_characters() {
        let line = format!("SUMMARY:{}", "ä".repeat(60));
        let folded = fold(&line);
        for part in folded.split("\r\n").filter(|p| !p.is_empty()) {
            assert!(part.len() <= 75, "{} octets", part.len());
        }
        let back: String = unfold(&folded).collect::<Vec<_>>().concat();
        assert_eq!(back, line);
    }
}
