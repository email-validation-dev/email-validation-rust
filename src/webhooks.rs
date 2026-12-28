//! Webhook signature verification (Standard Webhooks scheme).
//!
//! Signed content: `<webhook-id>.<webhook-timestamp>.<raw body>`, HMAC-SHA256 with the endpoint secret (the part after
//! `whsec_`, base64-decoded); header `webhook-signature: v1,<base64> [v1,<base64> …]`.
//!
//! Deduplicate deliveries on the `webhook-id` header (retries reuse it), answer with a 2xx quickly, and expect
//! `webhook.test` events when someone presses "Send test" in the dashboard.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::BuildHasher;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};
use base64::engine::DecodePaddingMode;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::constants::DEFAULT_WEBHOOK_TOLERANCE;
use crate::enums::WebhookEventType;
use crate::models::WebhookEvent;

type HmacSha256 = Hmac<Sha256>;

/// Strict standard base64 (RFC 4648 §4): only `A–Z a–z 0–9 + /`, `=` padding required, no whitespace.
const DECODER: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireCanonical)
        .with_decode_allow_trailing_bits(true),
);

/// Why a webhook delivery was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WebhookErrorKind {
    /// `webhook-id`, `webhook-timestamp` or `webhook-signature` is missing or empty.
    MissingHeaders,
    /// The timestamp is not 1–12 digits.
    InvalidTimestamp,
    /// The timestamp is too far from now.
    TimestampOutOfTolerance,
    /// The secret is empty.
    MissingSecret,
    /// The secret is not `whsec_` followed by base64.
    InvalidSecret,
    /// No `v1` signature matched.
    NoMatchingSignature,
    /// The signed body is not JSON.
    InvalidBody,
}

impl WebhookErrorKind {
    /// A stable identifier, e.g. `"no_matching_signature"`.
    pub fn id(self) -> &'static str {
        match self {
            Self::MissingHeaders => "missing_headers",
            Self::InvalidTimestamp => "invalid_timestamp",
            Self::TimestampOutOfTolerance => "timestamp_out_of_tolerance",
            Self::MissingSecret => "missing_secret",
            Self::InvalidSecret => "invalid_secret",
            Self::NoMatchingSignature => "no_matching_signature",
            Self::InvalidBody => "invalid_body",
        }
    }

    /// The fixed message.
    pub fn message(self) -> &'static str {
        match self {
            Self::MissingHeaders => "Missing webhook headers.",
            Self::InvalidTimestamp => "Invalid webhook timestamp.",
            Self::TimestampOutOfTolerance => "Webhook timestamp is outside the allowed tolerance.",
            Self::MissingSecret => "Missing webhook secret.",
            Self::InvalidSecret => "The webhook secret is not valid (expected whsec_ followed by base64).",
            Self::NoMatchingSignature => "No webhook signature matched.",
            Self::InvalidBody => "The webhook body is not JSON.",
        }
    }
}

/// A webhook delivery failed verification. Answer it with a 4xx; never process its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WebhookError {
    kind: WebhookErrorKind,
}

impl WebhookError {
    fn new(kind: WebhookErrorKind) -> Self {
        Self { kind }
    }

    /// Why the delivery was refused.
    pub fn kind(&self) -> WebhookErrorKind {
        self.kind
    }

    /// The fixed message.
    pub fn message(&self) -> &'static str {
        self.kind.message()
    }
}

impl fmt::Display for WebhookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.message())
    }
}

impl std::error::Error for WebhookError {}

/// Header maps the verifier can read. Names are matched case-insensitively; all values of a name (repeated pairs,
/// names differing only in case, several values in an `http::HeaderMap`) are joined with a space. Implemented for
/// `http::HeaderMap` (`reqwest::header::HeaderMap`, also used by axum, hyper and others), and for `HashMap`,
/// `BTreeMap`, slices, arrays and vectors of `(name, value)` pairs whose values are strings (`V: AsRef<str>`). For
/// values that are lists of strings, such as `HashMap<String, Vec<String>>`, wrap the map in [`HeaderLists`].
pub trait WebhookHeaders {
    /// Every value of the header `name` (given in lower case).
    fn header_values(&self, name: &str) -> Vec<String>;
}

fn pairs<'a, K, V, I>(iter: I, name: &str) -> Vec<String>
where
    K: AsRef<str> + 'a,
    V: AsRef<str> + 'a,
    I: IntoIterator<Item = (&'a K, &'a V)>,
{
    iter.into_iter()
        .filter(|(k, _)| k.as_ref().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_ref().to_owned())
        .collect()
}

impl<K: AsRef<str>, V: AsRef<str>> WebhookHeaders for [(K, V)] {
    fn header_values(&self, name: &str) -> Vec<String> {
        pairs(self.iter().map(|(k, v)| (k, v)), name)
    }
}

impl<K: AsRef<str>, V: AsRef<str>, const N: usize> WebhookHeaders for [(K, V); N] {
    fn header_values(&self, name: &str) -> Vec<String> {
        self.as_slice().header_values(name)
    }
}

impl<K: AsRef<str>, V: AsRef<str>> WebhookHeaders for Vec<(K, V)> {
    fn header_values(&self, name: &str) -> Vec<String> {
        self.as_slice().header_values(name)
    }
}

impl<K: AsRef<str>, V: AsRef<str>, S: BuildHasher> WebhookHeaders for HashMap<K, V, S> {
    fn header_values(&self, name: &str) -> Vec<String> {
        pairs(self.iter(), name)
    }
}

impl<K: AsRef<str>, V: AsRef<str>> WebhookHeaders for BTreeMap<K, V> {
    fn header_values(&self, name: &str) -> Vec<String> {
        pairs(self.iter(), name)
    }
}

/// A header map or pair list whose values are lists of strings: a `HashMap` or `BTreeMap`, or a slice, array or
/// vector of `(name, list)` pairs, where a list is a [`HeaderValueList`] (`Vec<S>`, `[S]`, `[S; N]`, `Box<[S]>` with
/// `S: AsRef<str>`), e.g. `HashMap<String, Vec<String>>`. All values of a name are joined with a space:
/// `verify_webhook(body, &HeaderLists(&headers), secret)`. Since 1.1.0.
#[derive(Clone, Copy, Debug)]
pub struct HeaderLists<T>(pub T);

/// The values of one header in a [`HeaderLists`] map: a list of strings. Since 1.1.0.
pub trait HeaderValueList {
    /// The values, in order.
    fn header_value_list(&self) -> Vec<String>;
}

impl<S: AsRef<str>> HeaderValueList for [S] {
    fn header_value_list(&self) -> Vec<String> {
        self.iter().map(|v| v.as_ref().to_owned()).collect()
    }
}

impl<S: AsRef<str>, const N: usize> HeaderValueList for [S; N] {
    fn header_value_list(&self) -> Vec<String> {
        self.as_slice().header_value_list()
    }
}

impl<S: AsRef<str>> HeaderValueList for Vec<S> {
    fn header_value_list(&self) -> Vec<String> {
        self.as_slice().header_value_list()
    }
}

impl<S: AsRef<str>> HeaderValueList for Box<[S]> {
    fn header_value_list(&self) -> Vec<String> {
        (**self).header_value_list()
    }
}

impl<T: HeaderValueList + ?Sized> HeaderValueList for &T {
    fn header_value_list(&self) -> Vec<String> {
        (**self).header_value_list()
    }
}

fn list_pairs<'a, K, L, I>(iter: I, name: &str) -> Vec<String>
where
    K: AsRef<str> + 'a,
    L: HeaderValueList + ?Sized + 'a,
    I: IntoIterator<Item = (&'a K, &'a L)>,
{
    iter.into_iter()
        .filter(|(k, _)| k.as_ref().eq_ignore_ascii_case(name))
        .flat_map(|(_, list)| list.header_value_list())
        .collect()
}

impl<K: AsRef<str>, L: HeaderValueList, S: BuildHasher> WebhookHeaders for HeaderLists<&HashMap<K, L, S>> {
    fn header_values(&self, name: &str) -> Vec<String> {
        list_pairs(self.0.iter(), name)
    }
}

impl<K: AsRef<str>, L: HeaderValueList> WebhookHeaders for HeaderLists<&BTreeMap<K, L>> {
    fn header_values(&self, name: &str) -> Vec<String> {
        list_pairs(self.0.iter(), name)
    }
}

impl<K: AsRef<str>, L: HeaderValueList> WebhookHeaders for HeaderLists<&[(K, L)]> {
    fn header_values(&self, name: &str) -> Vec<String> {
        list_pairs(self.0.iter().map(|(k, v)| (k, v)), name)
    }
}

impl<K: AsRef<str>, L: HeaderValueList, const N: usize> WebhookHeaders for HeaderLists<&[(K, L); N]> {
    fn header_values(&self, name: &str) -> Vec<String> {
        HeaderLists(self.0.as_slice()).header_values(name)
    }
}

impl<K: AsRef<str>, L: HeaderValueList> WebhookHeaders for HeaderLists<&Vec<(K, L)>> {
    fn header_values(&self, name: &str) -> Vec<String> {
        HeaderLists(self.0.as_slice()).header_values(name)
    }
}

#[cfg(feature = "default-transport")]
impl WebhookHeaders for reqwest::header::HeaderMap {
    fn header_values(&self, name: &str) -> Vec<String> {
        self.get_all(name)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect()
    }
}

impl<T: WebhookHeaders + ?Sized> WebhookHeaders for &T {
    fn header_values(&self, name: &str) -> Vec<String> {
        (**self).header_values(name)
    }
}

/// Options of [`verify_webhook_with`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerifyOptions {
    /// Allowed difference between the webhook timestamp and now (default 300 s).
    pub tolerance: Duration,
    /// The current time (default: the system clock). Set it in tests.
    pub now: Option<SystemTime>,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            tolerance: DEFAULT_WEBHOOK_TOLERANCE,
            now: None,
        }
    }
}

impl VerifyOptions {
    /// Defaults: 300 s tolerance, system clock.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `tolerance`.
    pub fn tolerance(mut self, tolerance: Duration) -> Self {
        self.tolerance = tolerance;
        self
    }

    /// Sets `now`.
    pub fn now(mut self, now: SystemTime) -> Self {
        self.now = Some(now);
        self
    }
}

fn secret_key(secret: &str) -> Result<Vec<u8>, WebhookError> {
    if secret.is_empty() {
        return Err(WebhookError::new(WebhookErrorKind::MissingSecret));
    }
    let encoded = secret.strip_prefix("whsec_").unwrap_or(secret);
    match DECODER.decode(encoded) {
        Ok(key) if !key.is_empty() => Ok(key),
        _ => Err(WebhookError::new(WebhookErrorKind::InvalidSecret)),
    }
}

fn mac(key: &[u8], id: &str, timestamp: &str, payload: &[u8]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(payload);
    mac
}

/// Builds the `webhook-signature` value (`v1,<base64>`) for a payload. Useful to test your endpoint locally.
pub fn sign_webhook(
    msg_id: &str,
    timestamp: i64,
    payload: impl AsRef<[u8]>,
    secret: &str,
) -> Result<String, WebhookError> {
    let key = secret_key(secret)?;
    let tag = mac(&key, msg_id, &timestamp.to_string(), payload.as_ref())
        .finalize()
        .into_bytes();
    Ok(format!("v1,{}", STANDARD.encode(tag)))
}

/// Verifies a delivery with the default options (300 s tolerance, system clock) and returns the parsed event.
///
/// Pass the **raw** request body, before any JSON parsing.
pub fn verify_webhook<H: WebhookHeaders + ?Sized>(
    payload: impl AsRef<[u8]>,
    headers: &H,
    secret: &str,
) -> Result<WebhookEvent, WebhookError> {
    verify_webhook_with(payload, headers, secret, VerifyOptions::default())
}

/// Verifies a delivery with explicit options and returns the parsed event.
pub fn verify_webhook_with<H: WebhookHeaders + ?Sized>(
    payload: impl AsRef<[u8]>,
    headers: &H,
    secret: &str,
    options: VerifyOptions,
) -> Result<WebhookEvent, WebhookError> {
    let payload = payload.as_ref();
    let get = |name: &str| headers.header_values(name).join(" ");
    let id = get("webhook-id");
    let timestamp = get("webhook-timestamp");
    let signatures = get("webhook-signature");
    if id.is_empty() || timestamp.is_empty() || signatures.is_empty() {
        return Err(WebhookError::new(WebhookErrorKind::MissingHeaders));
    }
    if timestamp.len() > 12 || !timestamp.bytes().all(|b| b.is_ascii_digit()) {
        return Err(WebhookError::new(WebhookErrorKind::InvalidTimestamp));
    }
    let sent: i64 = timestamp
        .parse()
        .map_err(|_| WebhookError::new(WebhookErrorKind::InvalidTimestamp))?;
    let now = options.now.unwrap_or_else(SystemTime::now);
    let now_s = match now.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
    };
    if (now_s - sent).unsigned_abs() as f64 > options.tolerance.as_secs_f64() {
        return Err(WebhookError::new(WebhookErrorKind::TimestampOutOfTolerance));
    }

    let key = secret_key(secret)?;
    let expected = mac(&key, &id, &timestamp, payload);
    // Runs of spaces separate entries; one trailing `,` is dropped (stacks that join repeated lines with ", ").
    for entry in signatures.split(' ').filter(|e| !e.is_empty()) {
        let entry = entry.strip_suffix(',').unwrap_or(entry);
        let Some((version, encoded)) = entry.split_once(',') else {
            continue;
        };
        if version != "v1" {
            continue;
        }
        let Ok(given) = DECODER.decode(encoded) else {
            continue;
        };
        // verify_slice compares in constant time.
        if expected.clone().verify_slice(&given).is_ok() {
            return event(payload);
        }
    }
    Err(WebhookError::new(WebhookErrorKind::NoMatchingSignature))
}

/// The signed body as an event: any JSON object is accepted whatever its fields (forward compatible; a missing or
/// non-string `type` or `timestamp` reads as empty, a missing `data` as `null`); anything else is not JSON.
fn event(payload: &[u8]) -> Result<WebhookEvent, WebhookError> {
    let Ok(serde_json::Value::Object(mut object)) = serde_json::from_slice::<serde_json::Value>(payload) else {
        return Err(WebhookError::new(WebhookErrorKind::InvalidBody));
    };
    let mut text = |name: &str| match object.remove(name) {
        Some(serde_json::Value::String(value)) => value,
        _ => String::new(),
    };
    let event_type = WebhookEventType::from(text("type"));
    let timestamp = text("timestamp");
    Ok(WebhookEvent {
        event_type,
        timestamp,
        data: object.remove("data").unwrap_or(serde_json::Value::Null),
    })
}
