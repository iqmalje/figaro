//! Currencies and time zones, for the calculator.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use jiff::Zoned;
use jiff::civil::Time;
use jiff::tz::{self, TimeZone};
use serde::Deserialize;
use windows::Foundation::Uri;
use windows::Web::Http::HttpClient;
use windows::core::HSTRING;

/// Daily rates, free and without an account. The address says nothing about the user.
const RATES_URL: &str = "https://open.er-api.com/v6/latest/USD";

/// How old saved rates get before new ones are fetched. They change once a day.
const RATES_AGE: Duration = Duration::from_secs(12 * 60 * 60);

/// Places people name that aren't a time zone's own city.
const PLACES: &[(&str, &str)] = &[
    ("uk", "Europe/London"),
    ("england", "Europe/London"),
    ("nyc", "America/New_York"),
    ("boston", "America/New_York"),
    ("washington", "America/New_York"),
    ("miami", "America/New_York"),
    ("la", "America/Los_Angeles"),
    ("sf", "America/Los_Angeles"),
    ("san francisco", "America/Los_Angeles"),
    ("seattle", "America/Los_Angeles"),
    ("california", "America/Los_Angeles"),
    ("texas", "America/Chicago"),
    ("austin", "America/Chicago"),
    ("kl", "Asia/Kuala_Lumpur"),
    ("malaysia", "Asia/Kuala_Lumpur"),
    ("indonesia", "Asia/Jakarta"),
    ("thailand", "Asia/Bangkok"),
    ("philippines", "Asia/Manila"),
    ("vietnam", "Asia/Ho_Chi_Minh"),
    ("china", "Asia/Shanghai"),
    ("beijing", "Asia/Shanghai"),
    ("korea", "Asia/Seoul"),
    ("osaka", "Asia/Tokyo"),
    ("india", "Asia/Kolkata"),
    ("mumbai", "Asia/Kolkata"),
    ("delhi", "Asia/Kolkata"),
    ("bangalore", "Asia/Kolkata"),
    ("pakistan", "Asia/Karachi"),
    ("uae", "Asia/Dubai"),
    ("abu dhabi", "Asia/Dubai"),
    ("saudi", "Asia/Riyadh"),
    ("mecca", "Asia/Riyadh"),
    ("germany", "Europe/Berlin"),
    ("munich", "Europe/Berlin"),
    ("france", "Europe/Paris"),
    ("spain", "Europe/Madrid"),
    ("barcelona", "Europe/Madrid"),
    ("italy", "Europe/Rome"),
    ("milan", "Europe/Rome"),
    ("netherlands", "Europe/Amsterdam"),
    ("switzerland", "Europe/Zurich"),
    ("pst", "America/Los_Angeles"),
    ("pt", "America/Los_Angeles"),
    ("est", "America/New_York"),
    ("et", "America/New_York"),
    ("cet", "Europe/Paris"),
];

/// Exchange rates.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Rates {
    /// How much of each currency a dollar buys, by its three-letter code.
    pub rates: HashMap<String, f64>,
    /// When they're from, in seconds since 1970.
    #[serde(rename = "time_last_update_unix")]
    updated: i64,
}

impl Rates {
    /// Converts between two currencies, by code in any case.
    pub fn convert(&self, value: f64, from: &str, to: &str) -> Option<f64> {
        let rate = |code: &str| self.rates.get(&code.to_uppercase());
        Some(value / rate(from)? * rate(to)?)
    }

    /// The day they're from.
    pub fn day(&self) -> String {
        let time = jiff::Timestamp::from_second(self.updated).unwrap_or_default();
        time.strftime("%-d %b %Y").to_string()
    }
}

/// The saved rates, and whether it's time to fetch new ones.
pub fn saved_rates(file: &Path) -> (Option<Rates>, bool) {
    let rates = fs::read_to_string(file)
        .ok()
        .and_then(|text| parse(&text).ok());
    let age = fs::metadata(file)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.elapsed().ok());
    let is_old = rates.is_none() || age.is_none_or(|age| age > RATES_AGE);
    (rates, is_old)
}

/// Fetches today's rates and saves them. Blocks.
pub fn fetch_rates(file: &Path) -> Result<Rates> {
    let address = Uri::CreateUri(&HSTRING::from(RATES_URL))?;
    let text = HttpClient::new()?.GetStringAsync(&address)?.join()?;
    let text = text.to_string();
    let rates = parse(&text)?;
    fs::write(file, text).context("couldn't save them")?;
    Ok(rates)
}

/// Reads the service's reply.
fn parse(text: &str) -> Result<Rates> {
    let rates: Rates = serde_json::from_str(text)?;
    let is_sound = |rate: &f64| rate.is_finite() && *rate > 0.0;
    ensure!(
        !rates.rates.is_empty() && rates.rates.values().all(is_sound),
        "unusable rates"
    );
    Ok(rates)
}

/// A time somewhere, and what it was asked as.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    pub time: Zoned,
    pub note: String,
}

/// Answers `time in tokyo`, `3pm london` (there, shown here), `3pm in london` (here, shown
/// there) and `3pm london in tokyo`.
pub fn moment(query: &str, now: &Zoned) -> Option<Moment> {
    let query = query.replace(" to ", " in ");
    let place = query
        .strip_prefix("time in ")
        .or_else(|| query.strip_suffix(" time"));
    if let Some((name, zone)) = place.and_then(zone) {
        return Some(Moment {
            time: now.with_time_zone(zone),
            note: format!("Now in {name}"),
        });
    }
    let (clock, rest) = clock(&query)?;
    let (from, to) = match rest.strip_prefix("in ") {
        Some(to) => (None, Some(zone(to)?)),
        None => match rest.split_once(" in ") {
            Some((from, to)) => (Some(zone(from)?), Some(zone(to)?)),
            None => (Some(zone(rest)?), None),
        },
    };
    let here = || ("here".to_string(), now.time_zone().clone());
    let ((from, from_zone), (to, to_zone)) = (from.unwrap_or_else(here), to.unwrap_or_else(here));
    // Today, where the time was given.
    let there = now.with_time_zone(from_zone.clone()).date();
    let time = there.to_datetime(clock).to_zoned(from_zone).ok()?;
    let shown = clock.strftime("%H:%M");
    Some(Moment {
        time: time.with_time_zone(to_zone),
        note: match to.as_str() {
            "here" => format!("Your time, at {shown} in {from}"),
            _ if from == "here" => format!("In {to}, at {shown} your time"),
            _ => format!("In {to}, at {shown} in {from}"),
        },
    })
}

/// A leading `3pm`, `3:30 pm` or `15:00`, and the rest of the query.
fn clock(query: &str) -> Option<(Time, &str)> {
    let end = query.find(|c: char| !c.is_ascii_digit() && c != ':')?;
    let (digits, rest) = query.split_at(end);
    let (hour, minute) = digits.split_once(':').unwrap_or((digits, ""));
    let mut hour: i8 = hour.parse().ok()?;
    let half = rest.trim_start();
    let after = |half: &str| rest.trim_start().strip_prefix(half)?.strip_prefix(' ');
    let rest = if let Some(rest) = after("am").or_else(|| after("pm")) {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if half.starts_with("pm") { 12 } else { 0 };
        rest
    } else if minute.is_empty() {
        // A bare number isn't a time.
        return None;
    } else {
        half
    };
    let minute = if minute.is_empty() {
        0
    } else {
        minute.parse().ok()?
    };
    Some((Time::new(hour, minute, 0, 0).ok()?, rest.trim()))
}

/// The time zone of a place, with the place's name to show.
fn zone(place: &str) -> Option<(String, TimeZone)> {
    let place = place.trim();
    let known = PLACES.iter().find(|(name, _)| *name == place);
    let id = match known {
        Some((_, id)) => id.to_string(),
        // `America/New_York` is found by its city.
        None => tz::db().available().map(|id| id.to_string()).find(|id| {
            let city = id.rsplit('/').next().unwrap_or(id);
            city.replace('_', " ").eq_ignore_ascii_case(place)
        })?,
    };
    // Codes such as `uk` in capitals, names with one.
    let name = if place.len() <= 3 {
        place.to_uppercase()
    } else {
        let words = place.split(' ').map(|word| {
            let mut chars = word.chars();
            let first = chars.next().map(|c| c.to_uppercase().to_string());
            first.unwrap_or_default() + chars.as_str()
        });
        words.collect::<Vec<_>>().join(" ")
    };
    Some((name, tz::db().get(&id).ok()?))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A few made-up rates.
    pub fn rates() -> Rates {
        let reply = r#"{"time_last_update_unix":1798416151,"rates":{"USD":1,"MYR":4,"EUR":0.8}}"#;
        parse(reply).unwrap()
    }

    #[test]
    fn converts_currencies() {
        assert_eq!(rates().convert(100.0, "usd", "myr"), Some(400.0));
        assert_eq!(rates().convert(8.0, "eur", "myr"), Some(40.0));
        assert_eq!(rates().convert(8.0, "eur", "xxx"), None);
        assert_eq!(rates().day(), "28 Dec 2026");
        assert!(parse(r#"{"time_last_update_unix":1,"rates":{"USD":0}}"#).is_err());
    }

    #[test]
    fn tells_the_time_elsewhere() {
        // Noon in Kuala Lumpur is 04:00 in London and 13:00 in Tokyo.
        let now: Zoned = "2026-12-28T12:00[Asia/Kuala_Lumpur]".parse().unwrap();
        for (query, expected) in [
            ("time in tokyo", "28 13:00"),
            ("london time", "28 04:00"),
            ("3pm london", "28 23:00"),
            ("3:30 pm london", "28 23:30"),
            ("9pm london", "29 05:00"),
            ("15:00 in london", "28 07:00"),
            ("12am in new york", "27 11:00"),
            ("3pm sf to tokyo", "28 08:00"),
        ] {
            let found = moment(query, &now).map(|m| m.time.strftime("%d %H:%M").to_string());
            assert_eq!(found.as_deref(), Some(expected), "{query}");
        }
        assert_eq!(
            moment("3pm uk", &now).unwrap().note,
            "Your time, at 15:00 in UK"
        );
        for query in [
            "3 london",
            "13pm london",
            "25:00 london",
            "3pm nowhere",
            "game time",
            "3pm",
        ] {
            assert_eq!(moment(query, &now), None, "{query}");
        }
    }
}
