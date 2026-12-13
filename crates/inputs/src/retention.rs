//! When an uploaded artifact expires.
//!
//! No `retention-days` (or 0) leaves the expiry to the repository's setting. Otherwise the
//! artifact expires that many days from now, but never later than `GITHUB_RETENTION_DAYS`, the
//! repository's longest, which the runner sets; asking for more warns and uses the longest.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::Error;
use crate::js;
use crate::workflow::{Env, Log};

const DAY_MS: i64 = 86_400_000;
/// The last millisecond a JavaScript date holds, either side of 1970.
const DATE_LIMIT_MS: i64 = 8_640_000_000_000_000;

/// A protobuf timestamp, as `Timestamp.fromDate` makes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp {
    /// Whole seconds since 1970.
    pub seconds: i64,
    /// Nanoseconds past them.
    pub nanos: i32,
}

/// An expiry and the warning that goes with capping it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expiry {
    /// When the artifact expires; `None` for the repository's setting.
    pub at: Option<Timestamp>,
    /// The warning written when the days asked for were capped.
    pub warning: Option<Log>,
}

/// `GITHUB_RETENTION_DAYS` read as `parseInt` reads it; `None` when unset or not a number.
pub fn max_retention_days(env: &(impl Env + ?Sized)) -> Option<i64> {
    env.var("GITHUB_RETENTION_DAYS")
        .filter(|text| !text.is_empty())
        .and_then(|text| js::parse_int(&text, None))
        .map(js::to_i64)
}

/// `getExpiration` at `now_ms`, milliseconds since 1970.
pub fn expiration(
    retention_days: Option<i64>,
    max_days: Option<i64>,
    now_ms: i64,
) -> Result<Expiry, Error> {
    let Some(mut days) = retention_days.filter(|days| *days != 0) else {
        return Ok(Expiry {
            at: None,
            warning: None,
        });
    };
    let mut warning = None;
    if let Some(max) = max_days.filter(|max| *max != 0 && *max < days) {
        warning = Some(Log::Warning(format!(
            "Retention days cannot be greater than the maximum allowed retention set within the repository. Using {max} instead."
        )));
        days = max;
    }
    let at = days
        .checked_mul(DAY_MS)
        .and_then(|span| now_ms.checked_add(span))
        .filter(|at| at.abs() <= DATE_LIMIT_MS);
    let Some(at) = at else {
        return Err(Error::RetentionOutOfRange(days));
    };
    let nanos =
        i32::try_from((at % 1000) * 1_000_000).map_err(|_| Error::RetentionOutOfRange(days))?;
    Ok(Expiry {
        at: Some(Timestamp {
            seconds: at.div_euclid(1000),
            nanos,
        }),
        warning,
    })
}

/// The expiry for `retention_days` from now, writing the capping warning if there is one.
pub fn expires_at(
    env: &(impl Env + ?Sized),
    retention_days: Option<i64>,
) -> Result<Option<Timestamp>, Error> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    let expiry = expiration(retention_days, max_retention_days(env), now)?;
    if let Some(warning) = &expiry.warning {
        warning.emit();
    }
    Ok(expiry.at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000_123;

    #[test]
    fn no_days_or_zero_leave_the_repository_setting() {
        assert_eq!(
            expiration(None, Some(90), NOW).unwrap(),
            Expiry {
                at: None,
                warning: None
            }
        );
        assert_eq!(expiration(Some(0), Some(90), NOW).unwrap().at, None);
    }

    #[test]
    fn days_count_from_now_in_whole_days() {
        let at = expiration(Some(5), Some(90), NOW).unwrap().at.unwrap();
        assert_eq!(
            at,
            Timestamp {
                seconds: (NOW + 5 * DAY_MS) / 1000,
                nanos: 123_000_000
            }
        );
    }

    #[test]
    fn the_repository_longest_caps_with_a_warning() {
        let expiry = expiration(Some(400), Some(90), NOW).unwrap();
        assert_eq!(expiry.at.unwrap().seconds, (NOW + 90 * DAY_MS) / 1000);
        assert_eq!(
            expiry.warning,
            Some(Log::Warning(
                "Retention days cannot be greater than the maximum allowed retention set within the repository. Using 90 instead."
                    .to_owned()
            ))
        );
        // Without a known longest, nothing caps, and negative days are kept.
        assert_eq!(expiration(Some(400), None, NOW).unwrap().warning, None);
        assert!(
            expiration(Some(-2), Some(90), NOW)
                .unwrap()
                .at
                .unwrap()
                .seconds
                < NOW / 1000
        );
        assert!(expiration(Some(i64::MAX), None, NOW).is_err());
    }

    #[test]
    fn the_longest_is_read_with_parse_int() {
        let env = [("GITHUB_RETENTION_DAYS", "30 days")];
        assert_eq!(max_retention_days(&env[..]), Some(30));
        let env = [("GITHUB_RETENTION_DAYS", "x")];
        assert_eq!(max_retention_days(&env[..]), None);
    }
}
