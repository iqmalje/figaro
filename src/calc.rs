//! The calculator: sums, percentages, unit conversions and dates in plain words.

use jiff::Span;
use jiff::civil::Date;

/// An answered query.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The answer as shown, large.
    pub main: String,
    /// A line of detail under it.
    pub note: String,
    /// Other ways to copy it: text and description.
    pub copies: Vec<(String, &'static str)>,
}

/// Longest query tried, which also bounds how deep brackets can nest.
const MAX_LEN: usize = 200;

/// Units as names, kind, and size in the kind's base unit.
const UNITS: &[(&[&str], &str, f64)] = &[
    (&["mm"], "length", 0.001),
    (&["cm"], "length", 0.01),
    (&["m", "metre", "metres", "meter", "meters"], "length", 1.0),
    (&["km"], "length", 1000.0),
    (&["in", "inch", "inches"], "length", 0.0254),
    (&["ft", "foot", "feet"], "length", 0.3048),
    (&["mi", "mile", "miles"], "length", 1609.344),
    (&["g", "gram", "grams"], "mass", 0.001),
    (&["kg"], "mass", 1.0),
    (&["oz"], "mass", 0.028349523125),
    (&["lb", "lbs", "pound", "pounds"], "mass", 0.45359237),
    (&["ml"], "volume", 0.001),
    (&["l", "litre", "litres", "liter", "liters"], "volume", 1.0),
    (&["kb"], "data", 1e3),
    (&["mb"], "data", 1e6),
    (&["gb"], "data", 1e9),
    (&["tb"], "data", 1e12),
    (&["kib"], "data", 1024.0),
    (&["mib"], "data", 1048576.0),
    (&["gib"], "data", 1073741824.0),
    (&["s", "sec", "second", "seconds"], "time", 1.0),
    (&["min", "minute", "minutes"], "time", 60.0),
    (&["h", "hr", "hour", "hours"], "time", 3600.0),
    (&["day", "days"], "time", 86400.0),
    (&["week", "weeks"], "time", 604800.0),
];

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Answers `query` if it's a sum, a conversion or a date, with `today` as the current date.
pub fn answer(query: &str, today: Date) -> Option<Answer> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || query.len() > MAX_LEN {
        return None;
    }
    date(&query, today)
        .or_else(|| convert(&query))
        .or_else(|| sum(&query))
}

/// Answers `10 days ago`, `in 3 months`, `2 weeks from now`, `tomorrow` and `days until 25 dec`.
fn date(query: &str, today: Date) -> Option<Answer> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let day = match words[..] {
        ["today"] => today,
        ["tomorrow"] => today.tomorrow().ok()?,
        ["yesterday"] => today.yesterday().ok()?,
        [n, unit, "ago"] => today.checked_sub(span(n, unit)?).ok()?,
        ["in", n, unit] | [n, unit, "from", "now"] => today.checked_add(span(n, unit)?).ok()?,
        ["days", "until" | "to", ref rest @ ..] => {
            let target = named_day(rest, today)?;
            let days = today.until(target).ok()?.get_days();
            let main = format!("{days} {}", if days == 1 { "day" } else { "days" });
            return Some(Answer {
                note: target.strftime("%A, %-d %B %Y").to_string(),
                copies: vec![
                    (main.clone(), "With unit"),
                    (days.to_string(), "Number only"),
                ],
                main,
            });
        }
        _ => return None,
    };
    let long = day.strftime("%-d %B %Y").to_string();
    Some(Answer {
        main: long.clone(),
        note: day.strftime("%A").to_string(),
        copies: vec![
            (long, "Long date"),
            (day.strftime("%Y-%m-%d").to_string(), "ISO date"),
            (day.strftime("%d/%m/%Y").to_string(), "Short date"),
        ],
    })
}

/// A count and a unit of days or longer.
fn span(count: &str, unit: &str) -> Option<Span> {
    let count: i64 = if count == "a" || count == "an" {
        1
    } else {
        count.parse().ok()?
    };
    let span = Span::new();
    match unit.strip_suffix('s').unwrap_or(unit) {
        "day" => span.try_days(count),
        "week" => span.try_weeks(count),
        "month" => span.try_months(count),
        "year" => span.try_years(count),
        _ => return None,
    }
    .ok()
}

/// The next `25 dec` or `dec 25`, or the exact `2027-01-31`.
fn named_day(words: &[&str], today: Date) -> Option<Date> {
    let (day, month) = match words {
        [iso] => return iso.parse().ok(),
        [a, b] if a.starts_with(|c: char| c.is_ascii_digit()) => (a, b),
        [a, b] => (b, a),
        _ => return None,
    };
    let month = MONTHS.iter().position(|m| month.starts_with(m))? as i8 + 1;
    let day = day.parse().ok()?;
    // Eight years reach the next 29 February from any date.
    (0..=8)
        .filter_map(|years| Date::new(today.year() + years, month, day).ok())
        .find(|date| *date >= today)
}

/// Answers `72 kg in lb` and `30 c to f`.
fn convert(query: &str) -> Option<Answer> {
    let split = query.find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')?;
    let (value, rest) = query.split_at(split);
    let value: f64 = value.parse().ok()?;
    let words: Vec<&str> = rest.split_whitespace().collect();
    let [from, "in" | "to", to] = words[..] else {
        return None;
    };
    let result = match (from, to) {
        ("c", "f") => value * 9.0 / 5.0 + 32.0,
        ("f", "c") => (value - 32.0) * 5.0 / 9.0,
        _ => {
            let unit = |name: &str| UNITS.iter().find(|(names, ..)| names.contains(&name));
            let ((_, kind, from), (_, to_kind, to)) = (unit(from)?, unit(to)?);
            if kind != to_kind {
                return None;
            }
            value * from / to
        }
    };
    let rounded = number((result * 100.0).round() / 100.0);
    // Small results keep their digits instead of rounding to zero.
    let shown = if result.abs() < 1.0 {
        number(result)
    } else {
        rounded
    };
    let main = format!("{shown} {to}");
    Some(Answer {
        note: format!("{} {from}", number(value)),
        copies: vec![
            (main.clone(), "With unit"),
            (shown.replace(',', ""), "Number only"),
        ],
        main,
    })
}

/// Answers arithmetic. A lone number is not a question, so it gets no answer.
fn sum(query: &str) -> Option<Answer> {
    if !query.contains(['+', '-', '*', '/', '^', '%', 'x', '×', '÷']) {
        return None;
    }
    let text = query
        .replace(" of ", "*")
        .replace(['x', '×'], "*")
        .replace('÷', "/");
    let mut parser = Parser {
        chars: text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != ',')
            .collect(),
        at: 0,
    };
    let value = parser.sum()?;
    if parser.at != parser.chars.len() || !value.is_finite() {
        return None;
    }
    // `-5` alone is a number too.
    if query.trim_start_matches('-').parse::<f64>().is_ok() {
        return None;
    }
    let main = number(value);
    let mut copies = vec![(main.clone(), "Number")];
    if main.contains(',') {
        copies.push((main.replace(',', ""), "Without commas"));
    }
    Some(Answer {
        main,
        note: "Calculator".into(),
        copies,
    })
}

/// A recursive-descent parser over the characters of a sum.
struct Parser {
    chars: Vec<char>,
    at: usize,
}

impl Parser {
    /// Takes the next character if it's one of `any`.
    fn take(&mut self, any: &[char]) -> Option<char> {
        let c = *self.chars.get(self.at)?;
        any.contains(&c).then(|| {
            self.at += 1;
            c
        })
    }

    /// Terms joined by `+` and `-`. A percentage on the right is of the left: `80 + 10%` is 88.
    fn sum(&mut self) -> Option<f64> {
        let (mut total, _) = self.product()?;
        while let Some(op) = self.take(&['+', '-']) {
            let (value, is_percent) = self.product()?;
            let value = if is_percent { total * value } else { value };
            total += if op == '+' { value } else { -value };
        }
        Some(total)
    }

    /// Factors joined by `*` and `/`, and whether it was a lone percentage.
    fn product(&mut self) -> Option<(f64, bool)> {
        let (mut total, mut is_percent) = self.signed()?;
        while let Some(op) = self.take(&['*', '/']) {
            let (value, _) = self.signed()?;
            total = if op == '*' {
                total * value
            } else {
                total / value
            };
            is_percent = false;
        }
        Some((total, is_percent))
    }

    /// An optionally negated power, so `-2^2` is -4.
    fn signed(&mut self) -> Option<(f64, bool)> {
        if self.take(&['-']).is_some() {
            return self
                .signed()
                .map(|(value, is_percent)| (-value, is_percent));
        }
        let base = self.atom()?;
        if self.take(&['^']).is_some() {
            return Some((base.powf(self.signed()?.0), false));
        }
        if self.take(&['%']).is_some() {
            return Some((base / 100.0, true));
        }
        Some((base, false))
    }

    /// A number or a bracketed sum.
    fn atom(&mut self) -> Option<f64> {
        if self.take(&['(']).is_some() {
            let value = self.sum()?;
            return self.take(&[')']).map(|_| value);
        }
        let start = self.at;
        while self
            .chars
            .get(self.at)
            .is_some_and(|c| c.is_ascii_digit() || *c == '.')
        {
            self.at += 1;
        }
        self.chars[start..self.at]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }
}

/// Formats a number with thousands separators and at most six decimals.
fn number(value: f64) -> String {
    if value != 0.0 && !(1e-6..1e15).contains(&value.abs()) {
        return format!("{value:e}");
    }
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let (sign, text) = text
        .strip_prefix('-')
        .map_or(("", text), |rest| ("-", rest));
    let (whole, decimals) = text
        .split_once('.')
        .map_or((text, None), |(w, d)| (w, Some(d)));
    let mut out = String::from(if text == "0" { "" } else { sign });
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if let Some(decimals) = decimals {
        out.push('.');
        out.push_str(decimals);
    }
    out
}

/// Today's date on the local clock.
pub fn today() -> Date {
    jiff::Zoned::now().date()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date as day;

    /// The main answer to `query` on 28 December 2026.
    fn main(query: &str) -> Option<String> {
        answer(query, day(2026, 12, 28)).map(|a| a.main)
    }

    #[test]
    fn sums() {
        for (query, expected) in [
            ("10+5", "15"),
            ("(2+3)*4", "20"),
            ("2+3*4", "14"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("0.1+0.2", "0.3"),
            ("1,000 * 1,000", "1,000,000"),
            ("7 x 6", "42"),
            ("20% of 340", "68"),
            ("80 + 10%", "88"),
            ("80 - 10%", "72"),
            ("1/8", "0.125"),
        ] {
            assert_eq!(main(query).as_deref(), Some(expected), "{query}");
        }
    }

    #[test]
    fn conversions() {
        for (query, expected) in [
            ("72 kg in lb", "158.73 lb"),
            ("5km to miles", "3.11 miles"),
            ("30 c to f", "86 f"),
            ("10 in in cm", "25.4 cm"),
            ("1 mm in km", "0.000001 km"),
            ("90 min in h", "1.5 h"),
        ] {
            assert_eq!(main(query).as_deref(), Some(expected), "{query}");
        }
    }

    #[test]
    fn dates() {
        for (query, expected) in [
            ("10 days ago", "18 December 2026"),
            ("4 weeks ago", "30 November 2026"),
            ("in 3 months", "28 March 2027"),
            ("2 months from now", "28 February 2027"),
            ("a year ago", "28 December 2025"),
            ("tomorrow", "29 December 2026"),
            ("days until 31 dec", "3 days"),
            ("days until dec 25", "362 days"),
            ("days until 2026-12-29", "1 day"),
        ] {
            assert_eq!(main(query).as_deref(), Some(expected), "{query}");
        }
        assert_eq!(
            answer("10 days ago", day(2026, 12, 28)).unwrap().note,
            "Friday"
        );
        // The end of a longer month lands on the last day of a shorter one.
        assert_eq!(
            answer("1 month ago", day(2027, 3, 31)).unwrap().main,
            "28 February 2027"
        );
    }

    #[test]
    fn everything_else_is_left_to_search() {
        let deep = "(".repeat(5000);
        for query in [
            "",
            "zen",
            "42",
            "-5",
            "10-",
            "1/0",
            "vs-code",
            "c++",
            "5 kg in km",
            "()",
            "7-zip",
            "99999999999 years ago",
            "max",
            &deep,
        ] {
            assert_eq!(main(query), None, "{query}");
        }
    }
}
