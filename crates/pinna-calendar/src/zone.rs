//! A TZID as calendars write it, made into a time zone (ADR 0044). Most write the IANA
//! name (`Europe/Berlin`); some put a path before it
//! (`/mozilla.org/20050126_1/Europe/Berlin`); Outlook and Exchange write
//! Windows names (`W. Europe Standard Time`). A TZID none of these resolve
//! uses the VTIMEZONE of the same name: its `X-LIC-LOCATION`, or the offset of
//! its last standard time.

use jiff::tz::{Offset, TimeZone};

use crate::ics::Component;

/// The time zones of one calendar object, resolved once each.
pub struct Zones<'a> {
    vtimezones: Vec<&'a Component>,
    seen: Vec<(String, Option<TimeZone>)>,
}

impl<'a> Zones<'a> {
    /// The VTIMEZONE components of `calendar`.
    pub fn of(calendar: &'a Component) -> Self {
        Self {
            vtimezones: calendar.children("VTIMEZONE").collect(),
            seen: Vec::new(),
        }
    }

    /// The zone `tzid` stands for; `None` when nothing resolves it, and the
    /// caller uses the satellite's.
    pub fn get(&mut self, tzid: &str) -> Option<TimeZone> {
        if let Some((_, tz)) = self.seen.iter().find(|(id, _)| id == tzid) {
            return tz.clone();
        }
        let tz = by_name(tzid).or_else(|| self.in_vtimezone(tzid));
        self.seen.push((tzid.to_owned(), tz.clone()));
        tz
    }

    fn in_vtimezone(&self, tzid: &str) -> Option<TimeZone> {
        let vtz = self
            .vtimezones
            .iter()
            .find(|c| c.prop("TZID").is_some_and(|p| p.value.trim() == tzid))?;
        if let Some(tz) = vtz.prop("X-LIC-LOCATION").and_then(|p| by_name(&p.value)) {
            return Some(tz);
        }
        // The standard time's offset: daylight saving is lost, but the hour
        // is right for half the year rather than wrong all year.
        let standard = vtz.children("STANDARD").last()?;
        let offset = offset(&standard.prop("TZOFFSETTO")?.value)?;
        Some(TimeZone::fixed(offset))
    }
}

/// An IANA name, the IANA name at the end of a path, or a Windows name.
pub fn by_name(tzid: &str) -> Option<TimeZone> {
    let tzid = tzid.trim().trim_matches('"');
    if tzid.is_empty() {
        return None;
    }
    if let Ok(tz) = TimeZone::get(tzid) {
        return Some(tz);
    }
    let parts: Vec<&str> = tzid.split('/').filter(|p| !p.is_empty()).collect();
    for skip in 1..parts.len() {
        if let Ok(tz) = TimeZone::get(&parts[skip..].join("/")) {
            return Some(tz);
        }
    }
    let i = WINDOWS.binary_search_by(|(name, _)| name.cmp(&tzid)).ok()?;
    TimeZone::get(WINDOWS[i].1).ok()
}

/// `+0100`, `-0530` or `+013000`.
fn offset(value: &str) -> Option<Offset> {
    let value = value.trim();
    let (sign, digits) = match value.split_at_checked(1)? {
        ("+", d) => (1, d),
        ("-", d) => (-1, d),
        _ => return None,
    };
    if !(digits.len() == 4 || digits.len() == 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i32 = digits[0..2].parse().ok()?;
    let m: i32 = digits[2..4].parse().ok()?;
    let s: i32 = digits.get(4..6).map_or(Some(0), |s| s.parse().ok())?;
    Offset::from_seconds(sign * (h * 3600 + m * 60 + s)).ok()
}

/// Windows time zone names, as Outlook and Exchange write them in TZID, and
/// the IANA zone each stands for: CLDR's `windowsZones.xml` (Unicode License
/// v3, in `LICENSE-UNICODE`), territory 001, sorted by name for a binary
/// search.
pub(crate) static WINDOWS: &[(&str, &str)] = &[
    ("AUS Central Standard Time", "Australia/Darwin"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("Afghanistan Standard Time", "Asia/Kabul"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("Alberta Standard Time", "America/Edmonton"),
    ("Aleutian Standard Time", "America/Adak"),
    ("Altai Standard Time", "Asia/Barnaul"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Argentina Standard Time", "America/Buenos_Aires"),
    ("Astrakhan Standard Time", "Europe/Astrakhan"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Aus Central W. Standard Time", "Australia/Eucla"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Azores Standard Time", "Atlantic/Azores"),
    ("Bahia Standard Time", "America/Bahia"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Bougainville Standard Time", "Pacific/Bougainville"),
    ("British Columbia Standard Time", "America/Vancouver"),
    ("Canada Central Standard Time", "America/Regina"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Asia Standard Time", "Asia/Bishkek"),
    ("Central Brazilian Standard Time", "America/Cuiaba"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"),
    ("Central Standard Time", "America/Chicago"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Cuba Standard Time", "America/Havana"),
    ("Dateline Standard Time", "Etc/GMT+12"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Easter Island Standard Time", "Pacific/Easter"),
    ("Eastern Standard Time", "America/New_York"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("Fiji Standard Time", "Pacific/Fiji"),
    ("GMT Standard Time", "Europe/London"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("Greenland Standard Time", "America/Godthab"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("Haiti Standard Time", "America/Port-au-Prince"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("India Standard Time", "Asia/Calcutta"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Jordan Standard Time", "Asia/Amman"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Libya Standard Time", "Africa/Tripoli"),
    ("Line Islands Standard Time", "Pacific/Kiritimati"),
    ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Magadan Standard Time", "Asia/Magadan"),
    ("Magallanes Standard Time", "America/Punta_Arenas"),
    ("Manitoba Standard Time", "America/Winnipeg"),
    ("Marquesas Standard Time", "Pacific/Marquesas"),
    ("Mauritius Standard Time", "Indian/Mauritius"),
    ("Middle East Standard Time", "Asia/Beirut"),
    ("Montevideo Standard Time", "America/Montevideo"),
    ("Morocco Standard Time", "Africa/Casablanca"),
    ("Mountain Standard Time", "America/Denver"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"),
    ("Myanmar Standard Time", "Asia/Rangoon"),
    ("N. Central Asia Standard Time", "Asia/Novosibirsk"),
    ("Namibia Standard Time", "Africa/Windhoek"),
    ("Nepal Standard Time", "Asia/Katmandu"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("Norfolk Standard Time", "Pacific/Norfolk"),
    ("North Asia East Standard Time", "Asia/Irkutsk"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"),
    ("North Korea Standard Time", "Asia/Pyongyang"),
    ("Omsk Standard Time", "Asia/Omsk"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("Paraguay Standard Time", "America/Asuncion"),
    ("Qyzylorda Standard Time", "Asia/Qyzylorda"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Russia Time Zone 10", "Asia/Srednekolymsk"),
    ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("Russia Time Zone 3", "Europe/Samara"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("SA Eastern Standard Time", "America/Cayenne"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Samoa Standard Time", "Pacific/Apia"),
    ("Sao Tome Standard Time", "Africa/Sao_Tome"),
    ("Saratov Standard Time", "Europe/Saratov"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("South Sudan Standard Time", "Africa/Juba"),
    ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Sudan Standard Time", "Africa/Khartoum"),
    ("Syria Standard Time", "Asia/Damascus"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Tasmania Standard Time", "Australia/Hobart"),
    ("Tocantins Standard Time", "America/Araguaina"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Tomsk Standard Time", "Asia/Tomsk"),
    ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Transbaikal Standard Time", "Asia/Chita"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"),
    ("US Eastern Standard Time", "America/Indianapolis"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("UTC", "Etc/UTC"),
    ("UTC+12", "Etc/GMT-12"),
    ("UTC+13", "Etc/GMT-13"),
    ("UTC-02", "Etc/GMT+2"),
    ("UTC-08", "Etc/GMT+8"),
    ("UTC-09", "Etc/GMT+9"),
    ("UTC-11", "Etc/GMT+11"),
    ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("Venezuela Standard Time", "America/Caracas"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"),
    ("Volgograd Standard Time", "Europe/Volgograd"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("West Bank Standard Time", "Asia/Hebron"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"),
    ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Yukon Standard Time", "America/Whitehorse"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ics;

    fn name(tz: Option<TimeZone>) -> Option<String> {
        tz.and_then(|tz| tz.iana_name().map(str::to_owned))
    }

    #[test]
    fn iana_names_paths_and_windows_names_resolve() {
        assert_eq!(
            name(by_name("Europe/Berlin")).as_deref(),
            Some("Europe/Berlin")
        );
        assert_eq!(
            name(by_name("/mozilla.org/20050126_1/America/New_York")).as_deref(),
            Some("America/New_York")
        );
        assert_eq!(
            name(by_name(
                "/freeassociation.sourceforge.net/Tzfile/Europe/London"
            ))
            .as_deref(),
            Some("Europe/London")
        );
        assert_eq!(
            name(by_name("W. Europe Standard Time")).as_deref(),
            Some("Europe/Berlin")
        );
        assert_eq!(
            name(by_name("Pacific Standard Time")).as_deref(),
            Some("America/Los_Angeles")
        );
        assert!(by_name("Somewhere Odd").is_none());
        assert!(by_name("").is_none());
    }

    #[test]
    fn the_windows_table_is_sorted_for_its_search() {
        assert!(WINDOWS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(
            WINDOWS.iter().all(|(_, iana)| TimeZone::get(iana).is_ok()),
            "every target resolves"
        );
    }

    #[test]
    fn an_unknown_tzid_uses_its_vtimezone() {
        let cal = ics::parse(
            "BEGIN:VCALENDAR\r\n\
             BEGIN:VTIMEZONE\r\nTZID:Custom Lightning\r\nX-LIC-LOCATION:Europe/Paris\r\nEND:VTIMEZONE\r\n\
             BEGIN:VTIMEZONE\r\nTZID:Custom Fixed\r\n\
             BEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nDTSTART:19701025T030000\r\nEND:STANDARD\r\n\
             BEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nDTSTART:19700329T020000\r\nEND:DAYLIGHT\r\n\
             END:VTIMEZONE\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        let mut zones = Zones::of(&cal[0]);
        assert_eq!(
            name(zones.get("Custom Lightning")).as_deref(),
            Some("Europe/Paris")
        );
        let fixed = zones.get("Custom Fixed").unwrap();
        assert_eq!(fixed.to_fixed_offset().unwrap(), jiff::tz::offset(1));
        assert!(zones.get("Nowhere").is_none());
    }

    #[test]
    fn offsets_parse() {
        assert_eq!(offset("+0100"), Some(jiff::tz::offset(1)));
        assert_eq!(offset("-0530").unwrap().seconds(), -(5 * 3600 + 30 * 60));
        assert_eq!(offset("+013015").unwrap().seconds(), 3600 + 30 * 60 + 15);
        assert_eq!(offset("0100"), None);
        assert_eq!(offset("+1"), None);
    }
}
