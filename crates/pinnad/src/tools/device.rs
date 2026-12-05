//! Device tools: each checks its arguments with `checks.rs` and sends the
//! `ApiCommand` the dashboard sends, so it reaches the same Brain setters as
//! Home Assistant's entities (ADR 0017).

use std::time::Instant;

use pinna_esphome::{MediaPlayerCommand, MediaPlayerStateKind};
use serde_json::{Value, json};

use tokio::sync::oneshot;

use super::{
    Args, Caller, DeviceTools, SHUTTING_DOWN, calendar, message, notes, radio, reminders, update,
};
use crate::call::machine::{Member as CallMember, Refusal};
use crate::call::{Event, Rung};
use crate::checks::{self, TIMER_NAME_MAX};
use crate::group::Group;
use crate::group::model::{ALL, Member, name_key};
use crate::leds::LightEffect;
use crate::settings::Mode;
use crate::voice::{
    ApiCommand, Input, RingLight, RingLightPatch, SettingsPatch, Snapshot, TimerSnapshot,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    SetVolume,
    ChangeVolume,
    SetReplyVolume,
    RingLight,
    PlayUrl,
    PauseMedia,
    ResumeMedia,
    StopMedia,
    ClearNotification,
    MuteMicrophone,
    SwitchAssistant,
    Updates,
    CheckForUpdates,
    InstallUpdate,
    SetTimer,
    ListTimers,
    CancelTimer,
    SetReminder,
    ListReminders,
    CancelReminder,
    CancelRequest,
    Speak,
    SendMessage,
    StartCall,
    BabyMonitor,
    Status,
    Time,
    Weather,
    PlayStation,
    ListStations,
    SearchRadio,
    /// The brain's service searches, not pinnad (ADR 0017).
    WebSearch,
    SaveNote,
    ForgetNote,
    CalendarEvents,
    AddEvent,
    RemoveAddedEvent,
}

/// Runs a device tool: what it did, or why not.
pub(super) async fn run(tools: &DeviceTools, op: Op, args: &Args) -> Result<String, String> {
    match op {
        Op::WebSearch => Err(super::NOT_A_CALL.into()),
        Op::Time => {
            let zone = tools.status.borrow().settings.time_zone.clone();
            let (time, zone) =
                crate::clock::local_now(zone.as_deref(), std::time::SystemTime::now());
            Ok(format!("{time} ({zone})"))
        }
        Op::Weather => {
            let language = tools.live.language.as_deref();
            let weather = &tools.kit.weather;
            let out = match args.text("place").map(str::trim).filter(|p| !p.is_empty()) {
                Some(name) => weather.forecast_at(name, language).await,
                None => weather.forecast(tools.live.place.as_ref(), language).await,
            };
            if out.is_error {
                Err(out.text)
            } else {
                Ok(out.text)
            }
        }
        Op::SetVolume => {
            let percent = percent(args, "percent")?;
            let s = tools.ask(|r| ApiCommand::SetVolume(percent, r)).await?;
            Ok(format!("The volume is {}%.", s.volume))
        }
        Op::ChangeVolume => {
            let by = args.need_int("by")?;
            let volume = i64::from(tools.status.borrow().volume);
            let target = volume.saturating_add(by).clamp(0, 100) as u8;
            let s = tools.ask(|r| ApiCommand::SetVolume(target, r)).await?;
            Ok(format!("The volume is {}%.", s.volume))
        }
        Op::SetReplyVolume => {
            let patch = SettingsPatch {
                reply_volume: Some(percent(args, "percent")?),
                ..Default::default()
            };
            let s = tools.ask(|r| ApiCommand::UpdateSettings(patch, r)).await?;
            Ok(format!("Replies play at {}%.", s.settings.reply_volume()))
        }
        Op::RingLight => {
            let patch = light_patch(args)?;
            let s = tools.ask(|r| ApiCommand::SetRingLight(patch, r)).await?;
            Ok(describe_light(&s.ring_light))
        }
        Op::PlayUrl => {
            let url = checks::media_url(args.need_text("url")?)?;
            tools.ask(|r| ApiCommand::PlayMediaChecked(url, r)).await?;
            Ok("Playing.".into())
        }
        Op::PlayStation => radio::play_station(tools, args.need_text("name")?).await,
        Op::ListStations => Ok(radio::list_stations(&tools.live.stations)),
        Op::SearchRadio => tools.kit.radio.search(args.need_text("name")?).await,
        Op::SaveNote => notes::save(tools, args),
        Op::ForgetNote => notes::forget(tools, args),
        Op::SetReminder => reminders::set(tools, args).await,
        Op::ListReminders => reminders::list(tools),
        Op::CancelReminder => reminders::cancel(tools, args),
        Op::CalendarEvents => calendar::events(tools, args).await,
        Op::AddEvent => calendar::add(tools, args).await,
        Op::RemoveAddedEvent => calendar::remove(tools, args).await,
        Op::PauseMedia => media(tools, MediaPlayerCommand::Pause, "Paused.").await,
        Op::ResumeMedia => media(tools, MediaPlayerCommand::Play, "Resumed.").await,
        Op::StopMedia => media(tools, MediaPlayerCommand::Stop, "Stopped.").await,
        Op::ClearNotification => {
            // "Cleared" for nothing reads as done: asked to clear the ring,
            // a brain would stop there instead of switching the light off.
            if !tools.status.borrow().settings.notification {
                return Ok("No notification is showing, so nothing was cleared. \
                    The ring light is switched with ring_light."
                    .into());
            }
            tools.ask(ApiCommand::ClearNotification).await?;
            Ok("The notification is cleared.".into())
        }
        Op::MuteMicrophone => {
            tools.ask(ApiCommand::VoiceMute).await?;
            Ok(match tools.caller {
                // The Brain mutes once the run that asked has ended.
                Caller::Run(_) => {
                    "The microphone mutes when this reply ends. Only a person can unmute it."
                }
                Caller::Mcp | Caller::Peer => {
                    "The microphone is muted. Only a person can unmute it."
                }
            }
            .into())
        }
        Op::SwitchAssistant => {
            let mode = match args.need_text("mode")? {
                "home_assistant" => Mode::HomeAssistant,
                "standalone" => Mode::Standalone,
                other => {
                    return Err(format!(
                        "mode must be home_assistant or standalone, not {other}."
                    ));
                }
            };
            let label = mode.label();
            if tools.status.borrow().mode == mode {
                // The Brain drops a switch still waiting for the other mode.
                tools.ask(|r| ApiCommand::SwitchMode(mode, r)).await?;
                return Ok(format!("The satellite is already in {label} mode."));
            }
            let snapshot = tools.ask(|r| ApiCommand::SwitchMode(mode, r)).await?;
            let said = match (snapshot.mode == mode, tools.caller) {
                (true, _) => format!("Switched to {label} mode."),
                (false, Caller::Run(_)) => {
                    format!("Switching to {label} once this reply has played.")
                }
                (false, Caller::Mcp | Caller::Peer) => {
                    format!("Switching to {label} once the satellite is idle.")
                }
            };
            // Reminders ring only in standalone mode (ADR 0047): the switch
            // says how many go quiet, as the dashboard's does.
            let kept = match (mode, tools.kit.reminders()) {
                (Mode::HomeAssistant, Some(store)) => store.all().len(),
                _ => 0,
            };
            Ok(match kept {
                0 => said,
                1 => format!("{said} 1 reminder won't ring in Home Assistant mode."),
                n => format!("{said} {n} reminders won't ring in Home Assistant mode."),
            })
        }
        Op::Updates => update::updates(tools).await,
        Op::CheckForUpdates => update::check(tools).await,
        Op::InstallUpdate => update::install(tools, args).await,
        Op::SetTimer => {
            // The Brain refuses a length out of range with its own sentence.
            let seconds = unsigned(args.need_int("seconds")?);
            let name = timer_name(args.text("name"))?;
            let label = name
                .as_deref()
                .map(|n| format!("Timer \"{n}\""))
                .unwrap_or_else(|| "Timer".into());
            let id = tools
                .ask(|reply| ApiCommand::SetTimer {
                    name,
                    seconds,
                    reply,
                })
                .await?;
            Ok(format!("{label} set for {} (id {id}).", spoken(seconds)))
        }
        Op::ListTimers => {
            let s = tools.status.borrow();
            Ok(json!({ "timers": timers(&s.timers, Instant::now()) }).to_string())
        }
        Op::CancelTimer => {
            let timer = args.need_text("timer")?.trim().to_owned();
            tools.ask(|r| ApiCommand::CancelTimer(timer, r)).await?;
            Ok("The timer is cancelled.".into())
        }
        Op::CancelRequest => {
            match tools.caller {
                // For another member it also stops a message or `speak`
                // (ADR 0026); `/mcp`'s stops the request and the alarm only
                // (ADR 0017).
                Caller::Peer => tools.ask(ApiCommand::CancelForGroup).await?,
                Caller::Run(_) | Caller::Mcp => tools.ask(ApiCommand::StopConversation).await?,
            };
            Ok("Stopped.".into())
        }
        Op::Speak => {
            let text = checks::speak_text(args.need_text("text")?)?;
            // The Brain answers once the text sounds.
            tools.ask(|r| ApiCommand::Speak(text, r)).await?;
            Ok("Speaking.".into())
        }
        Op::SendMessage => {
            let group = tools.kit.group().ok_or(message::NO_ONE)?;
            message::send(group, args.need_text("to")?, args.need_text("text")?).await
        }
        Op::StartCall => start_call(tools, args).await,
        Op::BabyMonitor => baby_monitor(tools, args).await,
        Op::Status => Ok(status(&tools.status.borrow(), Instant::now()).to_string()),
    }
}

/// `start_call` (ADR 0037): rings the member `to` names, or every other one
/// for `all`, and says what each did. Only a member in standalone mode rings.
async fn start_call(tools: &DeviceTools, args: &Args) -> Result<String, String> {
    let group = tools.kit.group().ok_or(message::NO_ONE)?;
    let to = args.need_text("to")?;
    let everyone = name_key(to) == name_key(ALL);
    let members = group.other_members();
    if members.is_empty() {
        return Err(message::NO_ONE.into());
    }
    let chosen = if everyone {
        members
    } else {
        vec![message::named(group, &members, to)?]
    };
    let mut lines = Vec::new();
    let mut ring: Vec<CallMember> = Vec::new();
    for (member, mode) in chosen {
        match mode {
            Some(Mode::Standalone) => ring.push(CallMember {
                mac: member.mac,
                name: member.name,
            }),
            Some(Mode::HomeAssistant) => lines.push(format!(
                "{} is in Home Assistant mode, so it can't take calls.",
                member.name
            )),
            None => lines.push(format!("{} can't be reached.", member.name)),
        }
    }
    if !ring.is_empty() {
        let (reply, answer) = oneshot::channel();
        let dial = Event::Dial {
            to: ring,
            everyone,
            reply,
        };
        tools
            .inputs
            .send(Input::Call(dial))
            .await
            .map_err(|_| SHUTTING_DOWN.to_owned())?;
        // This satellite's own refusal, before any member is asked.
        let rung: Rung = match answer.await.map_err(|_| SHUTTING_DOWN.to_owned())? {
            Ok(rung) => rung,
            Err(why) => return Err(own_refusal(why).into()),
        };
        lines.extend(rung.iter().map(|(m, result)| ring_line(&m.name, *result)));
    }
    Ok(lines.join("\n"))
}

/// What a member did with the ring, for the brain (ADR 0037).
fn ring_line(name: &str, result: Result<(), Refusal>) -> String {
    match result {
        Ok(()) => format!("{name} is ringing."),
        Err(Refusal::CallsOff) => format!("{name} has Calls turned off."),
        Err(Refusal::Muted) => format!("{name} is muted."),
        Err(Refusal::Busy) => format!("{name} is busy."),
        Err(Refusal::Mode) => format!("{name} is in Home Assistant mode."),
        Err(Refusal::Password) => {
            format!("{name} has a dashboard password, and this satellite has none.")
        }
        Err(Refusal::Unavailable) => format!("{name} can't be reached."),
    }
}

/// Why this satellite can't call, for the brain (ADR 0037).
fn own_refusal(why: Refusal) -> &'static str {
    match why {
        Refusal::Busy => "This satellite is busy.",
        Refusal::Muted => "This satellite is muted.",
        Refusal::CallsOff => "This satellite has Calls turned off.",
        Refusal::Mode => "This satellite is in Home Assistant mode, so it can't call.",
        Refusal::Unavailable => {
            "This satellite can't call: its satellite group is off, or nobody is there to call."
        }
        Refusal::Password => "This satellite can't call right now.",
    }
}

/// `baby_monitor` (ADR 0046): play a member's room on this satellite, or stop
/// the room that plays. Stopping always works.
async fn baby_monitor(tools: &DeviceTools, args: &Args) -> Result<String, String> {
    let listener = tools
        .kit
        .listener()
        .ok_or_else(|| "This satellite can't play a baby monitor.".to_owned())?;
    match args.need_text("action")? {
        "stop" => Ok(match listener.playing() {
            Some((_, name)) => {
                listener.stop().await;
                format!("Stopped playing {name}'s baby monitor.")
            }
            None => "No baby monitor was playing.".to_owned(),
        }),
        "listen" => {
            let group = tools
                .kit
                .group()
                .ok_or_else(|| "This satellite isn't in a group.".to_owned())?;
            let mode = match args.text("mode") {
                None | Some("on_noise") => crate::monitor::tap::Mode::OnNoise,
                Some("always") => crate::monitor::tap::Mode::Always,
                Some(other) => {
                    return Err(format!("{other} isn't a mode: use on_noise or always."));
                }
            };
            let member = room(group, args.text("satellite"))?;
            listener
                .start(&member.mac, mode)
                .await
                .map_err(|refused| refused.sentence().to_owned())?;
            Ok(format!(
                "Playing {}'s baby monitor. The satellite says so itself, so don't repeat it.",
                member.name
            ))
        }
        other => Err(format!("{other} isn't an action: use listen or stop.")),
    }
}

/// The member whose room `listen` plays: the one named, or the only other
/// member whose baby monitor is on (ADR 0046).
fn room(group: &Group, satellite: Option<&str>) -> Result<Member, String> {
    let members = group.other_members();
    if let Some(name) = satellite {
        return message::named(group, &members, name).map(|(member, _)| member);
    }
    let on: Vec<Member> = members
        .into_iter()
        .map(|(member, _)| member)
        .filter(|member| {
            group
                .peer(&member.mac)
                .is_some_and(|peer| peer.baby_monitor)
        })
        .collect();
    match on.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("No member's baby monitor is on. Hold Action for 2 seconds on the satellite in the room to turn it on.".to_owned()),
        many => {
            let names: Vec<&str> = many.iter().map(|member| member.name.as_str()).collect();
            Err(format!(
                "More than one member's baby monitor is on: {}. Name the satellite to play.",
                names.join(", ")
            ))
        }
    }
}

async fn media(
    tools: &DeviceTools,
    command: MediaPlayerCommand,
    done: &str,
) -> Result<String, String> {
    tools
        .ask(|r| ApiCommand::ControlMedia(Some(command), None, r))
        .await?;
    Ok(done.into())
}

/// A negative or huge number becomes one that every range check refuses.
fn unsigned(v: i64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

fn percent(args: &Args, name: &str) -> Result<u8, String> {
    checks::percent(name, unsigned(args.need_int(name)?))
}

fn light_patch(args: &Args) -> Result<RingLightPatch, String> {
    let brightness = match args.int("brightness") {
        Some(b) => Some(checks::percent("brightness", unsigned(b))?),
        None => None,
    };
    let rgb = args.text("color").map(color).transpose()?;
    let effect =
        match args.text("effect") {
            Some(name) => Some(LightEffect::from_name(name).ok_or_else(|| {
                format!("effect must be one of {}", LightEffect::NAMES.join(", "))
            })?),
            None => None,
        };
    let patch = RingLightPatch {
        on: args.flag("on"),
        brightness: brightness.map(|b| f32::from(b) / 100.0),
        rgb,
        effect,
    };
    if patch.on.is_none()
        && patch.brightness.is_none()
        && patch.rgb.is_none()
        && patch.effect.is_none()
    {
        return Err("ring_light needs on, brightness, color or effect.".into());
    }
    Ok(patch)
}

/// `#rrggbb` (the `#` is optional) as the Brain's 0..=1 channels.
fn color(text: &str) -> Result<(f32, f32, f32), String> {
    let hex = text.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    let rgb = (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
        .ok_or("color must be a hex colour such as #ff8800")?;
    let channel = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
    Ok((channel(16), channel(8), channel(0)))
}

fn describe_light(light: &RingLight) -> String {
    if !light.on {
        return "The ring light is off.".into();
    }
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = light.rgb;
    format!(
        "The ring light is on at {}%, colour #{:02x}{:02x}{:02x}, effect {}.",
        (light.brightness * 100.0).round(),
        byte(r),
        byte(g),
        byte(b),
        light.effect.name()
    )
}

/// A timer name as given, trimmed; empty means none.
fn timer_name(name: Option<&str>) -> Result<Option<String>, String> {
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if name.chars().count() > TIMER_NAME_MAX || name.chars().any(char::is_control) {
        return Err(format!(
            "A timer name must be one line of at most {TIMER_NAME_MAX} characters."
        ));
    }
    Ok(Some(name.to_owned()))
}

/// A length the way it is said, such as `1 hour 30 minutes`.
fn spoken(seconds: u32) -> String {
    let parts: Vec<String> = [
        (seconds / 3600, "hour"),
        (seconds / 60 % 60, "minute"),
        (seconds % 60, "second"),
    ]
    .into_iter()
    .filter(|&(n, _)| n > 0)
    .map(|(n, unit)| format!("{n} {unit}{}", if n == 1 { "" } else { "s" }))
    .collect();
    if parts.is_empty() {
        "0 seconds".into()
    } else {
        parts.join(" ")
    }
}

fn timers(timers: &[TimerSnapshot], now: Instant) -> Value {
    timers
        .iter()
        .map(|t| {
            let left = if t.active {
                let elapsed = now.saturating_duration_since(t.at).as_secs();
                t.left
                    .saturating_sub(u32::try_from(elapsed).unwrap_or(u32::MAX))
            } else {
                t.left
            };
            json!({
                "id": t.id,
                "name": t.name,
                "seconds_left": left,
                "total_seconds": t.total,
                "paused": !t.active,
            })
        })
        .collect()
}

/// What an MCP client may see of the device. Media addresses can carry
/// tokens, so no URL is ever part of it.
fn status(s: &Snapshot, now: Instant) -> Value {
    let phase = match s.phase {
        pinna_api::Phase::PHASE_LISTENING => "listening",
        pinna_api::Phase::PHASE_THINKING => "thinking",
        pinna_api::Phase::PHASE_SPEAKING => "speaking",
        _ => "idle",
    };
    let state = match s.media.state {
        MediaPlayerStateKind::Idle => "idle",
        MediaPlayerStateKind::Playing => "playing",
        MediaPlayerStateKind::Paused => "paused",
        MediaPlayerStateKind::Announcing => "announcing",
    };
    let mut media = json!({ "state": state });
    let track = &s.media.track;
    for (key, value) in [
        ("title", &track.title),
        ("artist", &track.artist),
        ("station", &track.station),
    ] {
        if !value.is_empty() {
            media[key] = value.as_str().into();
        }
    }
    json!({
        "mode": s.mode,
        "phase": phase,
        "volume": s.volume,
        "reply_volume": s.settings.reply_volume(),
        "muted": s.hw_muted || s.sw_muted,
        "media": media,
        "timers": timers(&s.timers, now),
        "alarm_ringing": s.alarm_ringing,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::settings::{Mode, Settings};
    use crate::voice::MediaSnapshot;

    #[test]
    fn lengths_are_spoken_in_units() {
        assert_eq!(spoken(1), "1 second");
        assert_eq!(spoken(300), "5 minutes");
        assert_eq!(spoken(5_400), "1 hour 30 minutes");
        assert_eq!(spoken(86_400), "24 hours");
        assert_eq!(spoken(3_661), "1 hour 1 minute 1 second");
    }

    #[test]
    fn colours_are_six_hex_digits() {
        assert_eq!(color("#ff0000"), Ok((1.0, 0.0, 0.0)));
        assert_eq!(color(" 00FF00 "), Ok((0.0, 1.0, 0.0)));
        for bad in ["#fff", "+fffff", "#gg0000", "#ff00000", "red", ""] {
            assert!(color(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn timer_names_are_one_short_line() {
        assert_eq!(timer_name(None), Ok(None));
        assert_eq!(timer_name(Some("  ")), Ok(None));
        assert_eq!(timer_name(Some(" Tea ")), Ok(Some("Tea".into())));
        assert!(timer_name(Some(&"é".repeat(TIMER_NAME_MAX))).is_ok());
        assert!(timer_name(Some(&"é".repeat(TIMER_NAME_MAX + 1))).is_err());
        assert!(timer_name(Some("tea\nnow")).is_err());
    }

    #[test]
    fn status_never_shows_a_media_address() {
        let now = Instant::now();
        let s = Snapshot {
            mode: Mode::Standalone,
            phase: pinna_api::Phase::PHASE_SPEAKING,
            volume: 40,
            settings: Settings {
                volume: 40,
                reply_volume: Some(25),
                ..Default::default()
            },
            sw_muted: true,
            alarm_ringing: true,
            timers: vec![TimerSnapshot {
                id: "local-1".into(),
                name: "Tea".into(),
                total: 300,
                left: 120,
                active: true,
                at: now,
            }],
            media: MediaSnapshot {
                state: MediaPlayerStateKind::Playing,
                url: Some("https://radio.test/live?token=secret".into()),
                error: Some("https://radio.test/old failed".into()),
                error_url: Some("https://radio.test/old".into()),
                track: pinna_audio::Track {
                    title: "Song".into(),
                    station: "Radio".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        };

        let shown = status(&s, now + Duration::from_secs(20));

        assert_eq!(
            shown,
            json!({
                "mode": "standalone",
                "phase": "speaking",
                "volume": 40,
                "reply_volume": 25,
                "muted": true,
                "media": {"state": "playing", "title": "Song", "station": "Radio"},
                "timers": [{
                    "id": "local-1",
                    "name": "Tea",
                    "seconds_left": 100,
                    "total_seconds": 300,
                    "paused": false,
                }],
                "alarm_ringing": true,
            })
        );
        assert!(!shown.to_string().contains("radio.test"));
    }

    #[test]
    fn a_paused_timer_keeps_its_seconds() {
        let now = Instant::now();
        let paused = TimerSnapshot {
            id: "ha".into(),
            name: String::new(),
            total: 60,
            left: 30,
            active: false,
            at: now,
        };
        assert_eq!(
            timers(&[paused], now + Duration::from_secs(10))[0]["seconds_left"],
            30
        );
    }
}

#[cfg(test)]
mod call_tests {
    use super::*;

    #[test]
    fn each_member_says_what_it_did_with_the_ring() {
        assert_eq!(ring_line("Kitchen", Ok(())), "Kitchen is ringing.");
        assert_eq!(
            ring_line("Kitchen", Err(Refusal::CallsOff)),
            "Kitchen has Calls turned off."
        );
        assert_eq!(
            ring_line("Kitchen", Err(Refusal::Muted)),
            "Kitchen is muted."
        );
        assert_eq!(ring_line("Kitchen", Err(Refusal::Busy)), "Kitchen is busy.");
        assert_eq!(
            ring_line("Kitchen", Err(Refusal::Mode)),
            "Kitchen is in Home Assistant mode."
        );
        assert_eq!(
            ring_line("Kitchen", Err(Refusal::Password)),
            "Kitchen has a dashboard password, and this satellite has none."
        );
        assert_eq!(
            ring_line("Kitchen", Err(Refusal::Unavailable)),
            "Kitchen can't be reached."
        );
    }

    #[test]
    fn this_satellite_says_why_it_cannot_call() {
        assert_eq!(own_refusal(Refusal::Busy), "This satellite is busy.");
        assert_eq!(own_refusal(Refusal::Muted), "This satellite is muted.");
    }
}
