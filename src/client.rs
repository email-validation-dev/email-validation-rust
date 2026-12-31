//! The client: configuration, the request loop (retries, backoff, timeouts) and the single-address operations.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::bulk::Bulk;
use crate::constants::{is_api_error_code, DEFAULT_BASE_URL, SDK_VERSION};
use crate::enums::GroupBy;
use crate::error::{ConfigError, Error, ErrorKind};
use crate::models::{Credits, ServiceStatus, UsageResponse, ValidationResult};
use crate::transport::{
    Clock, HttpRequest, HttpResponse, Method, ResponseBody, Sleeper, SystemClock, TokioSleeper, Transport,
    TransportError,
};
use crate::util::{backoff, encode_component, is_request_id, parse_retry_after, quotes_request};

/// Default per-attempt timeout (30 s; a check may take up to 15 s on our side).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default number of retries after the first attempt.
pub const DEFAULT_MAX_RETRIES: u32 = 2;
/// Default longest single wait the client accepts before giving up on a retry.
pub const DEFAULT_MAX_RETRY_WAIT: Duration = Duration::from_secs(10);
/// The slowest upload rate a file upload is allowed: an upload attempt may take `timeout + size / 128 KiB/s`
/// (100 MB ≈ 13.5 min), because the HTTP stack cannot report upload progress while keeping `Content-Length`.
const UPLOAD_BYTES_PER_SECOND: f64 = 128.0 * 1024.0;
/// The drain allowance is `min(size, 4 MiB) / 128 KiB/s` (at most 32 s): the bytes still in the
/// kernel's send buffer when the HTTP stack handed over the last one drain while the answer is awaited.
const DRAIN_CAP: usize = 4 * 1024 * 1024;

/// Client for the email-validation.org REST API.
///
/// Cheap to clone (the configuration and transport are shared) and safe to use from many tasks at once: build it once
/// and reuse it. Every method is an `async fn`; cancel a call by dropping its future (for example with
/// `tokio::time::timeout` or `tokio::select!`). Nothing is retried after the future is dropped.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

#[derive(Clone)]
struct Inner {
    api_key: String,
    base_url: String,
    timeout: Duration,
    max_retries: u32,
    max_retry_wait: Duration,
    user_agent: String,
    transport: Arc<dyn Transport>,
    sleeper: Arc<dyn Sleeper>,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("api_key", &"[redacted]")
            .field("base_url", &self.inner.base_url)
            .field("timeout", &self.inner.timeout)
            .field("max_retries", &self.inner.max_retries)
            .field("max_retry_wait", &self.inner.max_retry_wait)
            .finish_non_exhaustive()
    }
}

/// Builds a [`Client`]: `Client::builder(api_key).max_retries(3).build()?`.
pub struct ClientBuilder {
    api_key: String,
    base_url: String,
    timeout: Duration,
    max_retries: u32,
    max_retry_wait: Duration,
    transport: Option<Arc<dyn Transport>>,
    sleeper: Option<Arc<dyn Sleeper>>,
    clock: Option<Arc<dyn Clock>>,
}

impl fmt::Debug for ClientBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientBuilder")
            .field("api_key", &"[redacted]")
            .field("base_url", &self.base_url)
            .field("timeout", &self.timeout)
            .field("max_retries", &self.max_retries)
            .field("max_retry_wait", &self.max_retry_wait)
            .field("custom_transport", &self.transport.is_some())
            .finish_non_exhaustive()
    }
}

impl ClientBuilder {
    /// Default `https://api.email-validation.org`. Must start with `https://` (plain `http://` only to localhost,
    /// 127.0.0.1 or [::1]); trailing `/` removed.
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Per-attempt timeout (default 30 s, must be > 0). For JSON calls it bounds the whole attempt (connect, send and
    /// the full answer; a [`BulkInput::Emails`](crate::BulkInput::Emails) list gets `min(size, 4 MiB) / 128 KiB/s`
    /// more for the send buffer to drain); keep it a few seconds above the `timeout` you pass to [`Client::validate_with`]. For
    /// transfers (file uploads, results downloads) it is an idle timeout: a download fails only when no byte arrives
    /// for this long, and an upload may take `timeout + size / 128 KiB/s`, plus `min(size, 4 MiB) / 128 KiB/s` for the
    /// send buffer to drain before the answer. [`Client::with_timeout`] changes it for
    /// some calls.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Retries after the first attempt (default 2).
    pub fn max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    /// Longest single wait the client accepts before giving up on a retry (default 10 s).
    pub fn max_retry_wait(mut self, max_retry_wait: Duration) -> Self {
        self.max_retry_wait = max_retry_wait;
        self
    }

    /// Replaces the HTTP stack (tests, proxies, another HTTP library).
    pub fn transport(mut self, transport: impl Transport + 'static) -> Self {
        self.transport = Some(Arc::new(transport));
        self
    }

    /// Replaces the wait between retries and polls (tests record waits instead of sleeping).
    pub fn sleeper(mut self, sleeper: impl Sleeper + 'static) -> Self {
        self.sleeper = Some(Arc::new(sleeper));
        self
    }

    /// Replaces the wall clock used for `Retry-After` dates (tests).
    pub fn clock(mut self, clock: impl Clock + 'static) -> Self {
        self.clock = Some(Arc::new(clock));
        self
    }

    /// Checks the options and builds the client.
    pub fn build(self) -> Result<Client, ConfigError> {
        // visible ASCII, as every key is
        if self.api_key.is_empty() || !self.api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ConfigError::new(
                "api_key is required (visible ASCII characters, without whitespace).",
            ));
        }
        let base_url = self.base_url.trim_end_matches('/').to_owned();
        // plain http only to this machine: anywhere else the key would cross the network in clear; and the URL must
        // name a host (`https:///v1` would otherwise give every call the host `v1`)
        if !allowed_base_url(&base_url) || !names_host(&self.base_url) {
            return Err(ConfigError::new(
                "base_url must be an https URL (plain http only to localhost).",
            ));
        }
        if self.timeout.is_zero() {
            return Err(ConfigError::new("timeout must be greater than zero."));
        }
        let transport = match self.transport {
            Some(t) => t,
            None => default_transport()?,
        };
        Ok(Client {
            inner: Arc::new(Inner {
                api_key: self.api_key,
                base_url,
                timeout: self.timeout,
                max_retries: self.max_retries,
                max_retry_wait: self.max_retry_wait,
                user_agent: format!("email-validation-rust/{SDK_VERSION}"),
                transport,
                sleeper: self.sleeper.unwrap_or_else(|| Arc::new(TokioSleeper)),
                clock: self.clock.unwrap_or_else(|| Arc::new(SystemClock)),
            }),
        })
    }
}

/// Whether a base URL names a host: the authority (after `://`, up to the first `/`, `\`, `?` or `#`)
/// without its user info and port, or the inside of its `[...]`, percent-decoded, must hold a byte other than `.` and
/// `:`, and no space or control character.
fn names_host(url: &str) -> bool {
    let Some(start) = url.find("://") else {
        return false;
    };
    let rest = &url.as_bytes()[start + 3..];
    let authority = &rest[..rest
        .iter()
        .position(|b| matches!(b, b'/' | b'\\' | b'?' | b'#'))
        .unwrap_or(rest.len())];
    let mut host = match authority.iter().rposition(|&b| b == b'@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    if host.first() == Some(&b'[') {
        let Some(end) = host.iter().position(|&b| b == b']') else {
            return false;
        };
        host = &host[1..end];
    } else if let Some(colon) = host.iter().position(|&b| b == b':') {
        host = &host[..colon];
    }
    let mut named = false;
    let mut i = 0;
    while i < host.len() {
        let mut b = host[i];
        if b == b'%' {
            let hex = |d: u8| (d as char).to_digit(16);
            match (
                host.get(i + 1).copied().and_then(hex),
                host.get(i + 2).copied().and_then(hex),
            ) {
                (Some(hi), Some(lo)) => b = (hi * 16 + lo) as u8,
                _ => return false,
            }
            i += 2;
        }
        if b <= 0x20 || b == 0x7f {
            return false;
        }
        named |= b != b'.' && b != b':';
        i += 1;
    }
    named
}

/// https, or plain http to a loopback host only: `localhost`, `127.0.0.1` or `[::1]`, an optional
/// `:port`, then `/` or the end.
fn allowed_base_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    for host in ["localhost", "127.0.0.1", "[::1]"] {
        if let Some(mut tail) = rest.strip_prefix(host) {
            if let Some(after) = tail.strip_prefix(':') {
                let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                if digits == 0 {
                    return false;
                }
                tail = &after[digits..];
            }
            return tail.is_empty() || tail.starts_with('/');
        }
    }
    false
}

#[cfg(feature = "default-transport")]
fn default_transport() -> Result<Arc<dyn Transport>, ConfigError> {
    crate::transport::ReqwestTransport::new()
        .map(|t| Arc::new(t) as Arc<dyn Transport>)
        .map_err(|_| ConfigError::new("The HTTP client could not be created."))
}

#[cfg(not(feature = "default-transport"))]
fn default_transport() -> Result<Arc<dyn Transport>, ConfigError> {
    Err(ConfigError::new(
        "No transport: enable the `default-transport` feature or call ClientBuilder::transport.",
    ))
}

/// Optional arguments of [`Client::validate_with`]. Unset fields are not sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidateOptions {
    /// The IP address the user signed up from.
    pub ip_address: Option<String>,
    /// Seconds the service may spend on the check, 5–15 (server default 10). This is not the client timeout.
    pub timeout: Option<u32>,
    /// `true` skips results reused from a recent check (server default `false`).
    pub fresh: Option<bool>,
}

impl ValidateOptions {
    /// No options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `ip_address`.
    pub fn ip_address(mut self, ip_address: impl Into<String>) -> Self {
        self.ip_address = Some(ip_address.into());
        self
    }

    /// Sets `timeout` (seconds, 5–15).
    pub fn timeout(mut self, seconds: u32) -> Self {
        self.timeout = Some(seconds);
        self
    }

    /// Sets `fresh`.
    pub fn fresh(mut self, fresh: bool) -> Self {
        self.fresh = Some(fresh);
        self
    }
}

/// Parameters of [`Client::usage`]. Unset fields are not sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsageParams {
    /// First day, `YYYY-MM-DD` (UTC).
    pub from: Option<String>,
    /// Last day, `YYYY-MM-DD` (UTC).
    pub to: Option<String>,
    /// `day` (server default) or `key`.
    pub group_by: Option<GroupBy>,
}

impl UsageParams {
    /// No parameters.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `from`.
    pub fn from(mut self, from: impl Into<String>) -> Self {
        self.from = Some(from.into());
        self
    }

    /// Sets `to`.
    pub fn to(mut self, to: impl Into<String>) -> Self {
        self.to = Some(to.into());
        self
    }

    /// Sets `group_by`.
    pub fn group_by(mut self, group_by: GroupBy) -> Self {
        self.group_by = Some(group_by);
        self
    }
}

/// One API call, before retries.
/// The media type of a results file, and the `Accept` that asks for one.
pub(crate) const CSV: &str = "text/csv";

/// The `Content-Type` in lower case without its parameters (empty when there is none).
fn media_type(response: &HttpResponse) -> String {
    let value = response.header("content-type").unwrap_or_default();
    value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// The error for a 2xx that is not CSV: a proxy's web page must never be taken for the results file.
fn not_csv(response: &HttpResponse, request_id: Option<String>) -> Error {
    let status = response.status;
    let said = match media_type(response).as_str() {
        "" => "no content type",
        "text/html" => "text/html",
        "text/plain" => "text/plain",
        "application/json" => "application/json",
        _ => "another type", // a stranger's text is not quoted
    };
    let message = format!("The API answered with something other than CSV (HTTP {status}, {said}).");
    Error::new(ErrorKind::EmailValidation, status, "unexpected_response", message).with_request_id(request_id)
}

pub(crate) struct Call {
    pub method: Method,
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    pub body: Option<(Arc<[u8]>, &'static str)>,
    pub accept: &'static str,
    pub range: Option<String>,
    /// Set by `bulk().create` only: the service makes one job per key, so the call may be sent again.
    pub idempotency_key: Option<String>,
    /// A file upload: the attempt may take `timeout + size / 128 KiB/s + min(size, 4 MiB) / 128 KiB/s`.
    pub upload: bool,
}

impl Call {
    pub(crate) fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            body: None,
            accept: "application/json",
            range: None,
            idempotency_key: None,
            upload: false,
        }
    }

    pub(crate) fn query(mut self, name: &'static str, value: Option<String>) -> Self {
        if let Some(value) = value {
            self.query.push((name, value));
        }
        self
    }

    pub(crate) fn json(mut self, value: &Value) -> Self {
        let bytes = serde_json::to_vec(value).unwrap_or_default();
        self.body = Some((Arc::from(bytes), "application/json"));
        self
    }
}

impl Client {
    /// A client with the default options. Fails when the key is empty or holds anything but visible ASCII.
    pub fn new(api_key: impl Into<String>) -> Result<Self, ConfigError> {
        Self::builder(api_key).build()
    }

    /// A builder for the other options.
    pub fn builder(api_key: impl Into<String>) -> ClientBuilder {
        ClientBuilder {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            timeout: DEFAULT_TIMEOUT,
            max_retries: DEFAULT_MAX_RETRIES,
            max_retry_wait: DEFAULT_MAX_RETRY_WAIT,
            transport: None,
            sleeper: None,
            clock: None,
        }
    }

    /// The API base URL in use (without a trailing `/`).
    pub fn base_url(&self) -> &str {
        &self.inner.base_url
    }

    /// The per-attempt timeout in use.
    pub fn timeout(&self) -> Duration {
        self.inner.timeout
    }

    /// A transport error as an SDK error keeps it: [`TransportError::without_key`] with this client's key.
    pub(crate) fn transport_cause(&self, err: &TransportError) -> TransportError {
        err.without_key(&self.inner.api_key)
    }

    /// Whether `text` quotes the key or an address ([`quotes_request`]): such a text never goes into an error.
    pub(crate) fn quotes_request(&self, text: &str) -> bool {
        quotes_request(text, &self.inner.api_key)
    }

    /// `value` when it is a request id of our shape that quotes neither the key nor an address.
    fn own_request_id(&self, value: Option<&str>) -> Option<String> {
        value
            .filter(|id| is_request_id(id) && !self.quotes_request(id))
            .map(str::to_owned)
    }

    /// The request id of an answer's `X-Request-Id` header, only as ours.
    pub(crate) fn request_id(&self, response: &HttpResponse) -> Option<String> {
        self.own_request_id(response.header("x-request-id"))
    }

    /// A copy of this client with another per-attempt timeout, for the calls made through it (the per-call
    /// `request_timeout`). It shares the transport, the retry settings, the sleeper and the clock, and is cheap to make:
    /// `client.with_timeout(Duration::from_secs(5))?.credits().await?`. Refuses a zero timeout.
    pub fn with_timeout(&self, timeout: Duration) -> Result<Client, ConfigError> {
        if timeout.is_zero() {
            return Err(ConfigError::new("timeout must be greater than zero."));
        }
        let mut inner = Inner::clone(&self.inner);
        inner.timeout = timeout;
        Ok(Client { inner: Arc::new(inner) })
    }

    /// Bulk jobs: `client.bulk().create(…)`, `get`, `start`, `cancel`, `results`, `wait`.
    pub fn bulk(&self) -> Bulk<'_> {
        Bulk::new(self)
    }

    /// Checks one address (`POST /v1/validate`). Costs 1 credit unless the result is `unknown` or answered locally.
    pub async fn validate(&self, email: &str) -> Result<ValidationResult, Error> {
        self.validate_with(email, ValidateOptions::default()).await
    }

    /// Checks one address with options.
    pub async fn validate_with(&self, email: &str, options: ValidateOptions) -> Result<ValidationResult, Error> {
        let mut body = Map::new();
        body.insert("email".into(), Value::from(email));
        if let Some(ip) = options.ip_address {
            body.insert("ip_address".into(), Value::from(ip));
        }
        if let Some(timeout) = options.timeout {
            body.insert("timeout".into(), Value::from(timeout));
        }
        if let Some(fresh) = options.fresh {
            body.insert("fresh".into(), Value::from(fresh));
        }
        self.json(Call::new(Method::Post, "/v1/validate").json(&Value::Object(body)))
            .await
    }

    /// Balance, debt, pending credits and credit lots (`GET /v1/credits`).
    pub async fn credits(&self) -> Result<Credits, Error> {
        self.json(Call::new(Method::Get, "/v1/credits")).await
    }

    /// Credit usage by day (default) or by API key (`GET /v1/usage`).
    pub async fn usage(&self, params: UsageParams) -> Result<UsageResponse, Error> {
        let call = Call::new(Method::Get, "/v1/usage")
            .query("from", params.from)
            .query("to", params.to)
            .query("group_by", params.group_by.map(|g| g.as_str().to_owned()));
        self.json(call).await
    }

    /// Public service status (`GET /v1/status`, no credits).
    pub async fn status(&self) -> Result<ServiceStatus, Error> {
        self.json(Call::new(Method::Get, "/v1/status")).await
    }

    pub(crate) async fn sleep(&self, duration: Duration) {
        self.inner.sleeper.sleep(duration).await;
    }

    /// Sends a JSON call and decodes the answer.
    pub(crate) async fn json<T: DeserializeOwned>(&self, call: Call) -> Result<T, Error> {
        let response = self.send(&call, true).await?;
        let request_id = self.request_id(&response);
        let status = response.status;
        let bytes = match response.body {
            ResponseBody::Full(bytes) => bytes,
            // `send` buffers JSON answers.
            ResponseBody::Stream(_) => Vec::new(),
        };
        let value: Value = serde_json::from_slice(&bytes).map_err(|err| {
            Error::new(
                ErrorKind::EmailValidation,
                status,
                "unexpected_response",
                "The API answered with something other than JSON.",
            )
            .with_request_id(request_id.clone())
            .with_parser_error(err, &self.inner.api_key)
        })?;
        // the message says it all: no source is kept
        serde_json::from_value(value).map_err(|_| {
            Error::new(
                ErrorKind::EmailValidation,
                status,
                "unexpected_response",
                "The API answer does not have the expected shape.",
            )
            .with_request_id(request_id)
        })
    }

    fn request(&self, call: &Call) -> HttpRequest {
        let mut url = format!("{}{}", self.inner.base_url, call.path);
        for (i, (name, value)) in call.query.iter().enumerate() {
            url.push(if i == 0 { '?' } else { '&' });
            url.push_str(name);
            url.push('=');
            url.push_str(&encode_component(value));
        }
        let mut headers = vec![
            ("authorization".to_owned(), format!("Bearer {}", self.inner.api_key)),
            ("accept".to_owned(), call.accept.to_owned()),
            ("user-agent".to_owned(), self.inner.user_agent.clone()),
        ];
        if let Some((_, content_type)) = &call.body {
            headers.push(("content-type".to_owned(), (*content_type).to_owned()));
        }
        if let Some(range) = &call.range {
            headers.push(("range".to_owned(), range.clone()));
        }
        if let Some(key) = &call.idempotency_key {
            headers.push(("idempotency-key".to_owned(), key.clone()));
        }
        HttpRequest {
            method: call.method,
            url,
            headers,
            body: call.body.as_ref().map(|(bytes, _)| Arc::clone(bytes)),
            timeout: self.inner.timeout,
        }
    }

    /// The bound of one attempt: the timeout, plus the drain allowance of a request body for the wait for the answer
    /// after the last byte (a list upload too); for a file upload, also the time it may take at 128 KiB/s.
    fn attempt_bound(&self, call: &Call) -> Duration {
        match &call.body {
            Some((bytes, _)) => {
                let size = bytes.len();
                let drain = Duration::from_secs_f64(size.min(DRAIN_CAP) as f64 / UPLOAD_BYTES_PER_SECOND);
                if call.upload {
                    self.inner.timeout + Duration::from_secs_f64(size as f64 / UPLOAD_BYTES_PER_SECOND) + drain
                } else {
                    self.inner.timeout + drain
                }
            }
            None => self.inner.timeout,
        }
    }

    /// One attempt bounded by `bound`; `buffer` reads the whole body inside the attempt. Without `buffer`, a 2xx answer
    /// is returned once its headers arrived (each later read of its body has its own idle bound).
    async fn attempt(
        &self,
        request: HttpRequest,
        bound: Duration,
        buffer: bool,
    ) -> Result<HttpResponse, TransportError> {
        let transport = Arc::clone(&self.inner.transport);
        let work = async move {
            let response = transport.send(request).await?;
            let success = (200..300).contains(&response.status);
            if success && !buffer {
                return Ok(response);
            }
            let HttpResponse { status, headers, body } = response;
            let bytes = if success {
                body.into_bytes().await?
            } else {
                // An unreadable error body falls through to the generic error.
                body.into_bytes().await.unwrap_or_default()
            };
            Ok(HttpResponse::new(status, headers, bytes))
        };
        match tokio::time::timeout(bound, work).await {
            Ok(result) => result,
            Err(elapsed) => Err(TransportError::timeout().with_source(elapsed)),
        }
    }

    /// Sends a call with the retry rules; returns the 2xx answer or the typed error.
    pub(crate) async fn send(&self, call: &Call, buffer: bool) -> Result<HttpResponse, Error> {
        self.send_passing(call, buffer, None).await
    }

    /// [`Self::send`], also returning an answer with the status `pass` (its body buffered) instead of an error.
    pub(crate) async fn send_passing(
        &self,
        call: &Call,
        buffer: bool,
        pass: Option<u16>,
    ) -> Result<HttpResponse, Error> {
        let bound = self.attempt_bound(call);
        let keyed = call.idempotency_key.is_some();
        let mut attempt: u32 = 0;
        loop {
            let mut response = match self.attempt(self.request(call), bound, buffer).await {
                Ok(response) => response,
                Err(err) => {
                    if (call.method == Method::Get || keyed) && attempt < self.inner.max_retries {
                        self.sleep(backoff(attempt)).await;
                        attempt += 1;
                        continue;
                    }
                    let (code, message) = if err.is_timeout() {
                        ("timeout", "The request timed out.")
                    } else {
                        ("connection_error", "The API could not be reached.")
                    };
                    // the source names the transport's error chain, never the error itself (it can hold the request)
                    let source = err.without_key(&self.inner.api_key);
                    return Err(Error::new(ErrorKind::Connection, 0, code, message).with_source(source));
                }
            };
            // a header that quotes the key or an address is dropped: a request id goes into errors
            response
                .headers
                .retain(|(_, value)| !quotes_request(value, &self.inner.api_key));
            if (200..300).contains(&response.status) || pass == Some(response.status) {
                if call.accept == CSV && (200..300).contains(&response.status) && media_type(&response) != CSV {
                    return Err(not_csv(&response, self.request_id(&response))); // dropped unread
                }
                return Ok(response);
            }
            let error = self.to_error(response);
            // a 409 with Retry-After: the first upload with this Idempotency-Key is still being stored
            let arriving = keyed && error.status() == 409 && error.retry_after().is_some();
            // a 429 or 503 of a proxy or gateway does not say whether the API got the request: like no answer
            let ours =
                error.code() != "unexpected_response" && error.request_id().is_some_and(|id| id.starts_with("req_"));
            let repeatable = ours || call.method == Method::Get || keyed;
            let unavailable = matches!(error.status(), 429 | 503) && error.code() != "key_daily_cap" && repeatable;
            if (arriving || unavailable) && attempt < self.inner.max_retries {
                let wait = match error.retry_after() {
                    Some(seconds) => Duration::from_secs(seconds),
                    None => backoff(attempt),
                };
                if wait <= self.inner.max_retry_wait {
                    self.sleep(wait).await;
                    attempt += 1;
                    continue;
                }
            }
            return Err(error);
        }
    }

    /// Builds the typed error of a non-2xx answer (its body is already buffered). A message or request id that quotes
    /// the key or an address (a proxy in front of the API can repeat the request) is left out.
    pub(crate) fn to_error(&self, response: HttpResponse) -> Error {
        let status = response.status;
        let header_request_id = self.request_id(&response);
        let retry_after = parse_retry_after(response.header("retry-after"), self.inner.clock.now());
        let bytes = match &response.body {
            ResponseBody::Full(bytes) => bytes.as_slice(),
            ResponseBody::Stream(_) => &[],
        };
        let kind = ErrorKind::from_status(status);
        let envelope = serde_json::from_slice::<Value>(bytes).ok();
        let envelope_error = envelope.as_ref().and_then(|v| v.get("error"));
        // The envelope's request id whatever its code (a code this version does not know still carries one).
        let request_id = self
            .own_request_id(envelope_error.and_then(|e| e.get("request_id")).and_then(Value::as_str))
            .or(header_request_id);
        let api_error = envelope_error.filter(|e| e.get("code").and_then(Value::as_str).is_some_and(is_api_error_code));
        let error = match api_error {
            Some(e) => {
                let code = e.get("code").and_then(Value::as_str).unwrap_or_default();
                // a message that quotes the key or an address (a proxy echoing the request) is not kept
                let message = e
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|text| !self.quotes_request(text))
                    .unwrap_or(code);
                Error::new(kind, status, code, message)
            }
            None => Error::new(
                kind,
                status,
                "unexpected_response",
                format!("Unexpected HTTP {status} from the API."),
            ),
        };
        error.with_request_id(request_id).with_retry_after(retry_after)
    }
}
