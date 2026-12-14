//! How a response may be reused (ADR-0227): what HTTP's caching headers
//! say (RFC 9111) about how long a response is fresh, whether it may be
//! kept at all, and how to ask whether it changed. A cache that keeps
//! responses - the engine's, shared by its documents - reads it; a handler
//! that serves a scheme with such rules fills it (`http`, `https`), and
//! [`SchemeHandler::revalidate`](crate::SchemeHandler::revalidate) asks
//! the conditional question.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long a response may be reused, and how to check it afterwards. The
/// default - no rules - is kept and reused for as long as it's cached: a
/// file, an app asset, a custom scheme's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CachePolicy {
    /// How long after it was received it's fresh: reused without asking.
    /// `None`: for as long as it's kept. `Some(ZERO)`: asked about every
    /// time it's used again.
    pub fresh_for: Option<Duration>,
    /// Not to be kept once nothing uses it (`Cache-Control: no-store`).
    pub no_store: bool,
    /// The validators a conditional request sends back: `ETag` as
    /// `If-None-Match`, `Last-Modified` as `If-Modified-Since`.
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// Longest a response is fresh by heuristic, when it says only when it was
/// last modified (RFC 9111 section 4.2.2).
const HEURISTIC_MAX: Duration = Duration::from_secs(24 * 60 * 60);

impl CachePolicy {
    /// What an HTTP response's headers say, at `now`:
    /// - `Cache-Control: no-store` - not kept, and stale at once;
    ///   `no-cache` - stale at once, kept to be asked about;
    ///   `max-age=N` - fresh for N seconds less its `Age`;
    /// - else `Expires` - fresh until then, from its `Date`;
    /// - else `Last-Modified` - a tenth of how old it was when sent, at
    ///   most a day;
    /// - else stale at once: asked about every time it's used again.
    pub fn from_headers(headers: &http::HeaderMap, now: SystemTime) -> CachePolicy {
        let get = |name: http::header::HeaderName| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
        };
        let etag = get(http::header::ETAG).map(str::to_string);
        let last_modified = get(http::header::LAST_MODIFIED).map(str::to_string);
        let mut no_store = false;
        let mut no_cache = false;
        let mut max_age = None;
        for value in headers.get_all(http::header::CACHE_CONTROL) {
            let Ok(value) = value.to_str() else { continue };
            for d in value.split(',').map(str::trim) {
                let (name, arg) = d.split_once('=').unwrap_or((d, ""));
                match name.trim().to_ascii_lowercase().as_str() {
                    "no-store" => no_store = true,
                    "no-cache" => no_cache = true,
                    "max-age" => {
                        max_age = arg.trim().trim_matches('"').parse::<u64>().ok();
                    }
                    _ => {}
                }
            }
        }
        let date = get(http::header::DATE)
            .and_then(parse_http_date)
            .unwrap_or(now);
        let fresh_for = if no_store || no_cache {
            Duration::ZERO
        } else if let Some(secs) = max_age {
            let age = get(http::header::AGE)
                .and_then(|a| a.parse::<u64>().ok())
                .unwrap_or(0);
            Duration::from_secs(secs.saturating_sub(age))
        } else if let Some(expires) = get(http::header::EXPIRES) {
            // an Expires that isn't a date is in the past
            parse_http_date(expires)
                .and_then(|e| e.duration_since(date).ok())
                .unwrap_or(Duration::ZERO)
        } else if let Some(modified) = last_modified.as_deref().and_then(parse_http_date) {
            date.duration_since(modified)
                .map_or(Duration::ZERO, |d| (d / 10).min(HEURISTIC_MAX))
        } else {
            Duration::ZERO
        };
        CachePolicy {
            fresh_for: Some(fresh_for),
            no_store,
            etag,
            last_modified,
        }
    }

    /// Whether a response received `age` ago must be asked about before
    /// it's used again.
    pub fn is_stale(&self, age: Duration) -> bool {
        self.fresh_for.is_some_and(|f| age >= f)
    }
}

/// The answer to a conditional request
/// ([`SchemeHandler::revalidate`](crate::SchemeHandler::revalidate)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Revalidated {
    /// It hasn't changed (`304 Not Modified`): the kept response is fresh
    /// again, under these rules.
    NotModified(CachePolicy),
    /// It has: the new response.
    Modified(crate::Response),
}

/// An HTTP date in its preferred form, `Sun, 06 Nov 1994 08:49:37 GMT`
/// (IMF-fixdate, RFC 9110 section 5.6.7). The obsolete forms aren't
/// read: `None`, as for anything else that isn't one.
pub fn parse_http_date(s: &str) -> Option<SystemTime> {
    let mut parts = s.split_whitespace();
    let _weekday = parts.next()?.strip_suffix(',')?;
    let day: u32 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut hms = parts.next()?.split(':');
    let (h, m, sec): (u64, u64, u64) = (
        hms.next()?.parse().ok()?,
        hms.next()?.parse().ok()?,
        hms.next()?.parse().ok()?,
    );
    if parts.next()? != "GMT" || parts.next().is_some() || hms.next().is_some() {
        return None;
    }
    if !(1..=31).contains(&day) || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    // days since 1970-01-01 of a civil date (H. Hinnant's algorithm)
    let (y, mo) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * mo as i64 + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = u64::try_from(days).ok()? * 86_400 + h * 3600 + m * 60 + sec;
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> http::HeaderMap {
        let mut h = http::HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                http::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        h
    }

    fn at(s: &str) -> SystemTime {
        parse_http_date(s).unwrap()
    }

    #[test]
    fn http_dates_parse_to_their_instant() {
        let t = at("Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 784_111_777);
        let leap = at("Thu, 29 Feb 2024 00:00:00 GMT");
        assert_eq!(
            leap.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            1_709_164_800
        );
        for bad in [
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
            "Sun, 06 Nov 1994 08:49:37 UTC",
            "Sun, 32 Nov 1994 08:49:37 GMT",
            "Sun, 06 Foo 1994 08:49:37 GMT",
            "",
        ] {
            assert_eq!(parse_http_date(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn freshness_from_cache_control_expires_and_last_modified() {
        let now = at("Mon, 26 Oct 2026 12:00:00 GMT");
        let p = |h: &[(&str, &str)]| CachePolicy::from_headers(&headers(h), now);
        let secs = |s| Some(Duration::from_secs(s));

        assert_eq!(p(&[("cache-control", "max-age=60")]).fresh_for, secs(60));
        assert_eq!(
            p(&[("cache-control", "public, max-age=60"), ("age", "15")]).fresh_for,
            secs(45)
        );
        let no_cache = p(&[("cache-control", "no-cache, max-age=60")]);
        assert_eq!((no_cache.fresh_for, no_cache.no_store), (secs(0), false));
        let no_store = p(&[("cache-control", "no-store")]);
        assert_eq!((no_store.fresh_for, no_store.no_store), (secs(0), true));
        // max-age wins over Expires
        assert_eq!(
            p(&[
                ("cache-control", "max-age=5"),
                ("expires", "Mon, 26 Oct 2026 13:00:00 GMT")
            ])
            .fresh_for,
            secs(5)
        );
        // Expires counts from Date
        assert_eq!(
            p(&[
                ("date", "Mon, 26 Oct 2026 11:00:00 GMT"),
                ("expires", "Mon, 26 Oct 2026 11:10:00 GMT")
            ])
            .fresh_for,
            secs(600)
        );
        assert_eq!(
            p(&[("expires", "0")]).fresh_for,
            secs(0),
            "not a date: past"
        );
        // a tenth of its age when sent, at most a day
        assert_eq!(
            p(&[("last-modified", "Mon, 26 Oct 2026 02:00:00 GMT")]).fresh_for,
            secs(3600)
        );
        assert_eq!(
            p(&[("last-modified", "Mon, 26 Oct 2020 12:00:00 GMT")]).fresh_for,
            secs(24 * 3600)
        );
        // nothing said: asked about again
        let none = p(&[("etag", "\"v1\"")]);
        assert_eq!(none.fresh_for, secs(0));
        assert_eq!(none.etag.as_deref(), Some("\"v1\""));
    }

    #[test]
    fn staleness() {
        let fresh = CachePolicy {
            fresh_for: Some(Duration::from_secs(10)),
            ..CachePolicy::default()
        };
        assert!(!fresh.is_stale(Duration::from_secs(9)));
        assert!(fresh.is_stale(Duration::from_secs(10)));
        assert!(!CachePolicy::default().is_stale(Duration::from_secs(1 << 30)));
    }
}
