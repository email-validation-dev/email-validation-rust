//! Small helpers: `Retry-After`, HTTP dates, query encoding, backoff jitter, job id check.

use std::collections::hash_map::RandomState;
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// `Retry-After`: digits → seconds (saturating); an HTTP date → `max(0, ceil(date − now))`; anything else → `None`.
pub(crate) fn parse_retry_after(value: Option<&str>, now: SystemTime) -> Option<u64> {
    let s = value?.trim();
    if s.is_empty() {
        return None;
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        // Too many digits for a u64: still a (very long) wait, longer than any `max_retry_wait`.
        return Some(s.parse().unwrap_or(u64::MAX));
    }
    let at = parse_http_date(s)?;
    let at = if at >= 0 {
        UNIX_EPOCH + Duration::from_secs(at as u64)
    } else {
        return Some(0);
    };
    Some(match at.duration_since(now) {
        Ok(d) => d.as_secs() + u64::from(d.subsec_nanos() > 0),
        Err(_) => 0,
    })
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn month(name: &str) -> Option<u32> {
    MONTHS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(name))
        .map(|i| i as u32 + 1)
}

fn hms(s: &str) -> Option<(u32, u32, u32)> {
    let mut parts = s.split(':');
    let h = parts.next()?.parse().ok()?;
    let m = parts.next()?.parse().ok()?;
    let sec = parts.next()?.parse().ok()?;
    if parts.next().is_some() || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    Some((h, m, sec))
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn to_unix(y: i64, mo: u32, d: u32, (h, mi, s): (u32, u32, u32)) -> Option<i64> {
    // an HTTP date's year has four digits
    if !(1..=31).contains(&d) || !(0..=9999).contains(&y) {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s))
}

/// Parses the three HTTP date formats of RFC 9110 §5.6.7 into Unix seconds.
pub(crate) fn parse_http_date(s: &str) -> Option<i64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    match parts.as_slice() {
        // IMF-fixdate: Sun, 06 Nov 1994 08:49:37 GMT
        [wd, d, mo, y, t, "GMT"] if wd.ends_with(',') => to_unix(y.parse().ok()?, month(mo)?, d.parse().ok()?, hms(t)?),
        // RFC 850: Sunday, 06-Nov-94 08:49:37 GMT
        [wd, date, t, "GMT"] if wd.ends_with(',') => {
            let mut dp = date.split('-');
            let d = dp.next()?.parse().ok()?;
            let mo = month(dp.next()?)?;
            let yy: i64 = dp.next()?.parse().ok()?;
            let y = if yy < 70 {
                2000 + yy
            } else if yy < 100 {
                1900 + yy
            } else {
                yy
            };
            to_unix(y, mo, d, hms(t)?)
        }
        // asctime: Sun Nov  6 08:49:37 1994
        [_wd, mo, d, t, y] => to_unix(y.parse().ok()?, month(mo)?, d.parse().ok()?, hms(t)?),
        _ => None,
    }
}

/// Percent-encodes a query component (RFC 3986 unreserved characters stay as they are).
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

static RNG_STATE: AtomicU64 = AtomicU64::new(0);

/// A random number in `[0, 1)` (splitmix64 seeded from the standard library's random hasher keys; good enough for
/// jitter, not for anything secret).
pub(crate) fn random_unit() -> f64 {
    let mut state = RNG_STATE.load(Ordering::Relaxed);
    if state == 0 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        state = h.finish() | 1;
    }
    let next = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    RNG_STATE.store(next, Ordering::Relaxed);
    let mut z = next;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// A new `Idempotency-Key`: 32 lowercase hex characters (16 bytes) of the operating system's secure random source. On
/// Unix that is `/dev/urandom`. The keys of the standard library's hasher, which the system's secure source seeds on
/// every platform, are hashed in too: they are the source where that file does not exist (Windows). The clock and the
/// process id keep a forked process, which inherits those hasher keys, from repeating a key.
pub(crate) fn random_key() -> String {
    let mut hash = Sha256::new();
    if cfg!(unix) {
        let mut bytes = [0u8; 32];
        if File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .is_ok()
        {
            hash.update(bytes);
        }
    }
    for _ in 0..4 {
        hash.update(RandomState::new().build_hasher().finish().to_le_bytes());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    hash.update(now.as_nanos().to_le_bytes());
    hash.update(std::process::id().to_le_bytes());
    hash.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// Backoff with jitter: `base = min(8, 0.5 × 2^attempt)` s, wait between `base/2` and `base`.
pub(crate) fn backoff(attempt: u32) -> Duration {
    let base = (0.5 * 2f64.powi(attempt.min(16) as i32)).min(8.0);
    Duration::from_secs_f64(base / 2.0 + random_unit() * base / 2.0)
}

/// `^job_[0-9A-Za-z]{22}$` over the whole string.
pub(crate) fn is_job_id(id: &str) -> bool {
    id.len() == 26 && id.starts_with("job_") && id.as_bytes()[4..].iter().all(u8::is_ascii_alphanumeric)
}

/// Our request id's shape: `req_` and 1 to 60 letters or digits.
pub(crate) fn is_request_id(id: &str) -> bool {
    id.strip_prefix("req_")
        .is_some_and(|rest| (1..=60).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// `true` when `text` holds 12 or more bytes of the key in a row (the whole key when it is shorter): such a text never
/// goes into an error.
pub(crate) fn shares_key(text: &str, key: &str) -> bool {
    const RUN: usize = 12;
    let (text, key) = (text.as_bytes(), key.as_bytes());
    if key.len() < RUN {
        return !key.is_empty() && text.windows(key.len()).any(|w| w == key);
    }
    key.windows(RUN).any(|run| text.windows(RUN).any(|w| w == run))
}

/// `true` when `text` holds the key ([`shares_key`]) or an address (an `@`, or the `%40` a URL has for it): a proxy in
/// front of the API can answer with the request it saw, and an error's text ends in logs.
pub(crate) fn quotes_request(text: &str, key: &str) -> bool {
    text.contains('@') || text.contains("%40") || shares_key(text, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_dates() {
        assert_eq!(parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(parse_http_date("Sun Nov  6 08:49:37 1994"), Some(784_111_777));
        assert_eq!(parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT"), Some(1_445_412_480));
        assert_eq!(parse_http_date("soon"), None);
        // a year of more than four digits is no HTTP date
        for year in ["10000", "9223372036854775807", "-5"] {
            assert_eq!(parse_http_date(&format!("Sun, 06 Nov {year} 08:49:37 GMT")), None);
            assert_eq!(parse_http_date(&format!("Sunday, 06-Nov-{year} 08:49:37 GMT")), None);
            assert_eq!(parse_http_date(&format!("Sun Nov  6 08:49:37 {year}")), None);
        }
        assert_eq!(parse_http_date("Wed, 21 Foo 2015 07:28:00 GMT"), None);
    }

    #[test]
    fn retry_after_values() {
        let now = UNIX_EPOCH + Duration::from_secs(1_445_412_477);
        assert_eq!(parse_retry_after(Some("120"), now), Some(120));
        assert_eq!(parse_retry_after(Some(" 7 "), now), Some(7));
        assert_eq!(parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT"), now), Some(3));
        let half = now + Duration::from_millis(500);
        assert_eq!(parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT"), half), Some(3));
        assert_eq!(parse_retry_after(Some("Wed, 21 Oct 2015 07:20:00 GMT"), now), Some(0));
        assert_eq!(parse_retry_after(Some("-1"), now), None);
        assert_eq!(parse_retry_after(Some("1.5"), now), None);
        assert_eq!(parse_retry_after(Some("later"), now), None);
        assert_eq!(parse_retry_after(Some(""), now), None);
        assert_eq!(parse_retry_after(None, now), None);
    }

    #[test]
    fn backoff_ranges() {
        for _ in 0..200 {
            let d0 = backoff(0).as_secs_f64();
            assert!((0.25..=0.5).contains(&d0), "{d0}");
            let d1 = backoff(1).as_secs_f64();
            assert!((0.5..=1.0).contains(&d1), "{d1}");
            let d9 = backoff(9).as_secs_f64();
            assert!((4.0..=8.0).contains(&d9), "{d9}");
            let u = random_unit();
            assert!((0.0..1.0).contains(&u));
        }
    }

    #[test]
    fn job_ids() {
        assert!(is_job_id("job_3Fv8QpL2xM7nC1rT9kW4yB"));
        assert!(!is_job_id("job_3Fv8QpL2xM7nC1rT9kW4yB\n"));
        assert!(!is_job_id("job_3Fv8QpL2xM7nC1rT9kW4y\u{e9}"));
        assert!(!is_job_id("job_123"));
        assert!(!is_job_id(""));
    }

    #[test]
    fn query_encoding() {
        assert_eq!(encode_component("valid,catch_all"), "valid%2Ccatch_all");
        assert_eq!(encode_component("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn key_runs() {
        // built at run time: no key-like literal in the repository
        let key: String = (b'a'..=b'z').map(char::from).collect();
        // a run of exactly 12 bytes, anywhere, the end of the text included
        assert!(shares_key(&format!("x {}", &key[3..15]), &key));
        assert!(shares_key(&format!("{} y", &key[0..12]), &key));
        assert!(shares_key(&format!("..{}", &key[14..26]), &key));
        // 11 bytes in a row, or a run broken by one byte, is not a run
        assert!(!shares_key(&format!("x {} y", &key[3..14]), &key));
        assert!(!shares_key(&format!("{}\u{fffd}{}", &key[0..6], &key[6..12]), &key));
        // a key shorter than 12 bytes: only the whole key counts
        assert!(shares_key("the key short1 here", "short1"));
        assert!(!shares_key("the key short here", "short1"));
        assert!(!shares_key("anything", ""));
    }
}
