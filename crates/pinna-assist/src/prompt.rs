//! The system prompt: the voice rules, the owner's text, the speaker's extra
//! instructions and the context block sent with every request (ADR 0017
//! §"The prompt is the owner's", ADR 0038 §"Standalone mode: prompt and typed
//! questions").
//!
//! The prompt is spoken, so the rules keep replies short and plain. The context
//! is appended whatever the owner wrote, and models and agents get the same
//! text.

/// The owner's prompt is edited in full, at most this many characters.
pub const PROMPT_MAX: usize = 4_000;

/// pinnad's voice rules, the starting prompt. A reset brings them back. The
/// last sentence is for models that answer "timer set" without calling the
/// tool, which the owner can't tell from a spoken reply.
pub const VOICE_RULES: &str = "You are a voice assistant on a small speaker. Answer in speech: short, \
plain text, with no markdown, lists or links. Write numbers the way they are said aloud. Ask a \
question only when you need an answer. Do things only by calling your tools, and never say you did \
something that no tool did; if no tool can do it, say so.";

/// What pinnad appends after the owner's prompt with each request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// The local time as it is spoken, e.g. `Tuesday 17 November 2026, 14:03`.
    pub time: String,
    /// The IANA zone name, e.g. `Europe/Berlin`. Empty with the time is UTC.
    pub zone: String,
    /// The place set on the dashboard, if any.
    pub place: Option<String>,
    /// The language to answer in, if set.
    pub language: Option<String>,
    /// The satellite's name.
    pub satellite: String,
    /// The other members of the satellite's group (ADR 0026); empty in no
    /// group.
    pub group: Vec<GroupMember>,
    /// The person recognized for this request (ADR 0038); `None` names
    /// nobody.
    pub speaker: Option<String>,
    /// The brain may search the web (ADR 0017).
    pub web_search: bool,
    /// The calendars the request sees (ADR 0044), each as the brain names
    /// it, with whose it is and whether it is read-only: `Anna (the
    /// speaker's)`, `Holidays (read-only)`. Empty without calendar tools.
    pub calendars: Vec<String>,
}

/// Another satellite of the group, as the brain hears of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMember {
    pub name: String,
    /// `None` until the member was heard from.
    pub mode: Option<MemberMode>,
}

/// A member's mode. A member in Home Assistant mode takes messages and
/// control but not timers, and sends nothing (ADR 0026).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberMode {
    Standalone,
    /// Takes messages and control, not timers: the brain says so when asked
    /// for a timer there.
    HomeAssistant,
}

/// The system prompt for one request. `owner` is the stored prompt:
/// `None` gives [`VOICE_RULES`], an empty string gives the context only, and
/// anything else comes first. Then come the `extra` instructions of the
/// speaker's profile, when not empty (ADR 0038), then the `notes` section,
/// when not empty (ADR 0042), and the context.
pub fn system(
    owner: Option<&str>,
    extra: Option<&str>,
    notes: Option<&str>,
    ctx: &Context,
) -> String {
    let mut out = String::new();
    match owner {
        None => out.push_str(VOICE_RULES),
        Some("") => {}
        Some(text) => out.push_str(text.trim()),
    }
    if let Some(extra) = extra.map(str::trim).filter(|extra| !extra.is_empty()) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(extra);
    }
    if let Some(notes) = notes.map(str::trim).filter(|notes| !notes.is_empty()) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(notes);
    }
    let block = context_block(ctx);
    if !block.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&block);
    }
    out
}

/// A spoken reply can't show links, and Anthropic asks that what its search
/// found names its source (ADR 0017). In the context, so an owner's own
/// prompt keeps it.
pub const NAME_THE_SOURCE: &str = "When you answer from a web search, name the source in a few \
words, such as the site or the publisher.";

/// The context lines. `None` fields are left out.
fn context_block(ctx: &Context) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !ctx.time.is_empty() {
        if ctx.zone.is_empty() {
            lines.push(format!("Local time: {}.", ctx.time));
        } else {
            lines.push(format!("Local time: {} ({}).", ctx.time, ctx.zone));
        }
    }
    if let Some(place) = &ctx.place
        && !place.is_empty()
    {
        lines.push(format!("Place: {place}."));
    }
    if let Some(language) = &ctx.language
        && !language.is_empty()
    {
        lines.push(format!("Language: {language}."));
    }
    if !ctx.satellite.is_empty() {
        lines.push(format!("Satellite: {}.", ctx.satellite));
    }
    if let Some(speaker) = &ctx.speaker {
        lines.push(format!("The speaker is {speaker}."));
    }
    if !ctx.group.is_empty() {
        let members: Vec<String> = ctx
            .group
            .iter()
            .map(|m| match m.mode {
                Some(MemberMode::Standalone) => format!("{} (standalone mode)", m.name),
                Some(MemberMode::HomeAssistant) => {
                    format!(
                        "{} (Home Assistant mode: takes messages and control, not timers)",
                        m.name
                    )
                }
                None => m.name.clone(),
            })
            .collect();
        lines.push(format!(
            "Other satellites in its group: {}.",
            members.join(", ")
        ));
    }
    if !ctx.calendars.is_empty() {
        lines.push(format!("Calendars: {}.", ctx.calendars.join(", ")));
    }
    if ctx.web_search {
        lines.push(NAME_THE_SOURCE.to_owned());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Context {
        Context {
            time: "Tuesday 17 November 2026, 14:03".into(),
            zone: "Europe/Berlin".into(),
            place: Some("Munich".into()),
            language: Some("de".into()),
            satellite: "Kitchen Dot".into(),
            group: Vec::new(),
            speaker: None,
            web_search: false,
            calendars: Vec::new(),
        }
    }

    #[test]
    fn default_prompt_uses_the_voice_rules() {
        let prompt = system(None, None, None, &full());
        assert!(prompt.starts_with(VOICE_RULES));
        assert!(prompt.contains("Local time: Tuesday 17 November 2026, 14:03 (Europe/Berlin)."));
        assert!(prompt.contains("Place: Munich."));
        assert!(prompt.contains("Language: de."));
        assert!(prompt.contains("Satellite: Kitchen Dot."));
    }

    #[test]
    fn empty_prompt_is_only_the_context() {
        let prompt = system(Some(""), None, None, &full());
        assert!(!prompt.contains(VOICE_RULES));
        assert!(prompt.starts_with("Local time:"));
    }

    #[test]
    fn custom_prompt_comes_first() {
        let prompt = system(Some("  Be brief.  "), None, None, &full());
        assert!(prompt.starts_with("Be brief.\n\nLocal time:"));
        assert!(!prompt.contains(VOICE_RULES));
    }

    #[test]
    fn context_lines_are_omitted_when_unset() {
        let ctx = Context {
            time: "14:03".into(),
            zone: "UTC".into(),
            place: None,
            language: None,
            satellite: "Dot".into(),
            group: Vec::new(),
            speaker: None,
            web_search: false,
            calendars: Vec::new(),
        };
        let prompt = system(None, None, None, &ctx);
        assert!(prompt.contains("Local time: 14:03 (UTC)."));
        assert!(prompt.contains("Satellite: Dot."));
        assert!(!prompt.contains("Place:"));
        assert!(!prompt.contains("Language:"));
        assert!(!prompt.contains("group"));
    }

    #[test]
    fn the_group_names_each_member_with_its_mode_when_known() {
        let member = |name: &str, mode| GroupMember {
            name: name.into(),
            mode,
        };
        let ctx = Context {
            group: vec![
                member("Kitchen", Some(MemberMode::Standalone)),
                member("Office", None),
                member("Porch", Some(MemberMode::HomeAssistant)),
            ],
            ..full()
        };
        let prompt = system(None, None, None, &ctx);
        assert!(
            prompt.ends_with(
                "Satellite: Kitchen Dot.\nOther satellites in its group: Kitchen (standalone \
                 mode), Office, Porch (Home Assistant mode: takes messages and control, not timers)."
            ),
            "{prompt}"
        );
    }

    #[test]
    fn empty_context_is_empty() {
        assert_eq!(system(Some(""), None, None, &Context::default()), "");
        assert_eq!(system(None, None, None, &Context::default()), VOICE_RULES);
    }

    #[test]
    fn missing_zone_is_just_the_time() {
        let ctx = Context {
            time: "14:03".into(),
            ..Context::default()
        };
        assert_eq!(system(Some(""), None, None, &ctx), "Local time: 14:03.");
    }

    #[test]
    fn extra_instructions_come_between_the_owner_and_the_context() {
        let prompt = system(Some("Be brief."), Some("  Call me Anna.  "), None, &full());
        assert!(
            prompt.starts_with("Be brief.\n\nCall me Anna.\n\nLocal time:"),
            "{prompt}"
        );
        let prompt = system(None, Some("Call me Anna."), None, &full());
        assert!(prompt.starts_with(&format!("{VOICE_RULES}\n\nCall me Anna.\n\nLocal time:")));
        assert_eq!(
            system(Some(""), Some("Call me Anna."), None, &Context::default()),
            "Call me Anna."
        );
    }

    #[test]
    fn notes_come_after_the_extra_instructions_and_before_the_context() {
        let prompt = system(
            Some("Be brief."),
            Some("Call me Anna."),
            Some("Notes Anna asked to keep:\n- n1: my key is in the blue pot"),
            &full(),
        );
        assert!(
            prompt.starts_with(
                "Be brief.\n\nCall me Anna.\n\nNotes Anna asked to keep:\n- n1: my key is in \
                 the blue pot\n\nLocal time:"
            ),
            "{prompt}"
        );
        assert_eq!(
            system(None, None, Some(" \n"), &full()),
            system(None, None, None, &full())
        );
    }

    #[test]
    fn empty_extra_instructions_change_nothing() {
        assert_eq!(
            system(None, Some(" \n"), None, &full()),
            system(None, None, None, &full())
        );
    }

    #[test]
    fn a_recognized_speaker_is_named_in_the_context() {
        let ctx = Context {
            speaker: Some("Anna".into()),
            ..full()
        };
        let prompt = system(None, None, None, &ctx);
        assert!(
            prompt.contains("Satellite: Kitchen Dot.\nThe speaker is Anna."),
            "{prompt}"
        );
        assert!(!system(None, None, None, &full()).contains("The speaker"));
    }

    #[test]
    fn web_search_asks_for_the_source_even_with_the_owners_prompt() {
        let ctx = Context {
            web_search: true,
            ..full()
        };
        let prompt = system(Some("Be a pirate."), None, None, &ctx);
        assert!(prompt.ends_with(NAME_THE_SOURCE), "{prompt}");
        assert!(!system(None, None, None, &full()).contains(NAME_THE_SOURCE));
    }

    #[test]
    fn the_calendars_the_request_sees_are_named() {
        let ctx = Context {
            calendars: vec!["Anna (the speaker's)".into(), "Holidays (read-only)".into()],
            ..full()
        };
        let prompt = system(None, None, None, &ctx);
        assert!(
            prompt.contains("Calendars: Anna (the speaker's), Holidays (read-only)."),
            "{prompt}"
        );
        assert!(!system(None, None, None, &full()).contains("Calendars"));
    }
}
