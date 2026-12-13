//! Protobuf JSON timestamps and the artifact retention.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DAY: u64 = 86_400;

/// When an artifact expires, from the retention days asked for and the repository's most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    /// Days kept.
    pub days: u32,
    /// Whether the days asked for were more than the repository allows.
    pub clamped: bool,
}

impl Retention {
    /// The retention for `days` asked for, held to `max`, as `@actions/artifact` does: `None`
    /// for 0, which keeps the repository's default.
    pub fn new(days: u32, max: Option<u32>) -> Option<Self> {
        if days == 0 {
            return None;
        }
        Some(match max {
            Some(max) if max > 0 && max < days => Self {
                days: max,
                clamped: true,
            },
            _ => Self {
                days,
                clamped: false,
            },
        })
    }

    /// The repository's most retention days, from `GITHUB_RETENTION_DAYS` read as `parseInt`
    /// does.
    pub fn max_from(value: Option<&str>) -> Option<u32> {
        let value = value?.trim_start();
        let digits = value
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(value.len());
        value[..digits].parse().ok()
    }

    /// The moment the artifact expires, counted from `now`.
    pub fn expires_at(&self, now: SystemTime) -> SystemTime {
        now + Duration::from_secs(u64::from(self.days) * DAY)
    }

    /// The warning `@actions/artifact` prints when the days were held to the repository's most.
    pub fn warning(&self) -> Option<String> {
        self.clamped.then(|| {
            format!(
                "Retention days cannot be greater than the maximum allowed retention set within the repository. Using {} instead.",
                self.days
            )
        })
    }
}

/// `time` as a protobuf JSON timestamp: RFC 3339 in UTC, with milliseconds when there are any.
pub fn format_timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (year, month, day) = civil(secs / DAY);
    let of_day = secs % DAY;
    let mut text = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60
    );
    let millis = since.subsec_millis();
    if millis > 0 {
        text.push_str(&format!(".{millis:03}"));
    }
    text.push('Z');
    text
}

/// A protobuf JSON timestamp: `YYYY-MM-DDTHH:MM:SS`, an optional fraction, then `Z` or an offset.
pub fn parse_timestamp(text: &str) -> Option<SystemTime> {
    let bytes = text.as_bytes();
    let num = |from: usize, to: usize| -> Option<u64> { text.get(from..to)?.parse().ok() };
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut at = 19;
    let mut nanos = 0u32;
    if bytes[at] == b'.' {
        let digits = bytes[at + 1..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        let fraction = &text[at + 1..at + 1 + digits.min(9)];
        nanos = fraction.parse::<u32>().ok()? * 10u32.pow(9 - fraction.len() as u32);
        at += 1 + digits;
    }
    let offset: i64 = match text.get(at..)? {
        "Z" | "z" => 0,
        zone if zone.len() == 6
            && (zone.starts_with('+') || zone.starts_with('-'))
            && &zone[3..4] == ":" =>
        {
            let minutes = zone[1..3].parse::<i64>().ok()? * 60 + zone[4..6].parse::<i64>().ok()?;
            if zone.starts_with('-') {
                -minutes * 60
            } else {
                minutes * 60
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day)?;
    let secs = i64::try_from(days * DAY + hour * 3600 + minute * 60 + second).ok()? - offset;
    let secs = u64::try_from(secs).ok()?;
    Some(UNIX_EPOCH + Duration::new(secs, nanos))
}

/// The date `days` after 1970-01-01, by Howard Hinnant's `civil_from_days`.
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// Days from 1970-01-01 to a date on or after it, by Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: u64, month: u64, day: u64) -> Option<u64> {
    let year = year.checked_sub(u64::from(month <= 2))?;
    let era = year / 400;
    let yoe = year % 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe).checked_sub(719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_round_trip_through_rfc3339() {
        let at = UNIX_EPOCH + Duration::from_millis(1_765_627_200_123);
        let text = format_timestamp(at);
        assert_eq!(text, "2025-12-13T12:00:00.123Z");
        assert_eq!(parse_timestamp(&text), Some(at));
        assert_eq!(parse_timestamp("2025-12-13T14:00:00.123+02:00"), Some(at));
        assert_eq!(
            format_timestamp(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(parse_timestamp("2025-12-13"), None);
    }

    #[test]
    fn retention_is_held_to_the_repository_most() {
        assert_eq!(Retention::new(0, Some(5)), None);
        let held = Retention::new(30, Retention::max_from(Some("7"))).unwrap();
        assert_eq!(
            held,
            Retention {
                days: 7,
                clamped: true
            }
        );
        assert!(held.warning().unwrap().ends_with("Using 7 instead."));
        assert_eq!(
            Retention::new(3, Some(7)).unwrap().expires_at(UNIX_EPOCH),
            UNIX_EPOCH + Duration::from_secs(3 * DAY)
        );
        assert_eq!(Retention::max_from(Some("90days")), Some(90));
        assert_eq!(Retention::max_from(Some("x")), None);
    }
}
