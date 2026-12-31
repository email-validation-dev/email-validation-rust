//! Errors. Branch on [`Error::kind`] or [`Error::code`], never on the message.

use std::error::Error as StdError;
use std::fmt;

/// The class of an [`Error`]. Each kind has a canonical error name
/// ([`ErrorKind::name`]), e.g. `ErrorKind::RateLimit` is `RateLimitError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// `EmailValidationError`: a 2xx answer whose body is not JSON (`unexpected_response`), or a `download` part that
    /// does not continue the partial file (`unexpected_response`, status 206).
    EmailValidation,
    /// `InvalidRequestError`: 400, 411, 413, any other 4xx without its own kind, checks refused before sending
    /// (status 0), and a range download answered without 206.
    InvalidRequest,
    /// `AuthenticationError`: 401, a missing, malformed, revoked or rolled key.
    Authentication,
    /// `InsufficientCreditsError`: 402, not enough credits (nothing charged).
    InsufficientCredits,
    /// `PermissionDeniedError`: 403, missing scope, disallowed origin, suspended account or billing hold.
    PermissionDenied,
    /// `NotFoundError`: 404.
    NotFound,
    /// `ConflictError`: 409, the resource is in the wrong state.
    Conflict,
    /// `RateLimitError`: 429. Retried automatically when the wait is short (except `key_daily_cap`).
    RateLimit,
    /// `ServiceUnavailableError`: 503, temporarily unavailable (nothing charged). Retried automatically.
    ServiceUnavailable,
    /// `ServerError`: 500, any other status ≥ 500, and any other non-2xx status such as a redirect.
    Server,
    /// `ConnectionError`: no HTTP answer (`connection_error`, `timeout`), or a `bulk().wait()` deadline (`timeout`).
    Connection,
    /// `InvalidArgumentError`: an argument the SDK refused before sending anything (status 0, code `invalid_request`,
    /// a [`ConfigError`] as its source, like a refused client option): a results `filter` outside `all` and the five
    /// statuses (an empty list, `all` inside a list, `risky`, a retired or unknown name), or a `range` set on a
    /// `download`. A malformed job id stays [`ErrorKind::InvalidRequest`].
    InvalidArgument,
}

impl ErrorKind {
    /// The canonical name, e.g. `"RateLimitError"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::EmailValidation => "EmailValidationError",
            Self::InvalidRequest => "InvalidRequestError",
            Self::Authentication => "AuthenticationError",
            Self::InsufficientCredits => "InsufficientCreditsError",
            Self::PermissionDenied => "PermissionDeniedError",
            Self::NotFound => "NotFoundError",
            Self::Conflict => "ConflictError",
            Self::RateLimit => "RateLimitError",
            Self::ServiceUnavailable => "ServiceUnavailableError",
            Self::Server => "ServerError",
            Self::Connection => "ConnectionError",
            Self::InvalidArgument => "InvalidArgumentError",
        }
    }

    /// The kind of a non-2xx HTTP status.
    pub fn from_status(status: u16) -> Self {
        match status {
            400 | 411 | 413 => Self::InvalidRequest,
            401 => Self::Authentication,
            402 => Self::InsufficientCredits,
            403 => Self::PermissionDenied,
            404 => Self::NotFound,
            409 => Self::Conflict,
            429 => Self::RateLimit,
            503 => Self::ServiceUnavailable,
            400..=499 => Self::InvalidRequest,
            _ => Self::Server,
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Every failure of an API call.
///
/// The string form shows the kind, status, code, request id and message; it never contains the API key, the request
/// body or the checked address.
pub struct Error {
    kind: ErrorKind,
    status: u16,
    code: String,
    message: String,
    request_id: Option<String>,
    retry_after: Option<u64>,
    source: Option<Box<dyn StdError + Send + Sync + 'static>>,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind,
            status,
            code: code.into(),
            message: message.into(),
            request_id: None,
            retry_after: None,
            source: None,
        }
    }

    pub(crate) fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id;
        self
    }

    pub(crate) fn with_retry_after(mut self, retry_after: Option<u64>) -> Self {
        self.retry_after = retry_after;
        self
    }

    /// The parser's error as the source, unless it quotes the key or an address: its text holds the value it could not
    /// read.
    pub(crate) fn with_parser_error(self, err: serde_json::Error, key: &str) -> Self {
        if crate::util::quotes_request(&err.to_string(), key) {
            return self;
        }
        self.with_source(err)
    }

    pub(crate) fn with_source(mut self, source: impl StdError + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// A check refused before sending (InvalidRequestError, status 0, `invalid_request`).
    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidRequest, 0, "invalid_request", message)
    }

    /// An argument refused before sending: [`ErrorKind::InvalidArgument`], status 0, `invalid_request`, with the
    /// [`ConfigError`] as its source.
    pub(crate) fn argument(message: &str) -> Self {
        Self::new(ErrorKind::InvalidArgument, 0, "invalid_request", message).with_source(ConfigError::new(message))
    }

    /// The error class.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The HTTP status, or `0` when no answer arrived (or the SDK refused the call before sending).
    pub fn status(&self) -> u16 {
        self.status
    }

    /// An API error code ([`crate::ERROR_CODES`]) or a client code: `connection_error`, `timeout`,
    /// `unexpected_response`, `aborted`.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// A message for people. It may change: never branch on it.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Our request id (quote it to support), when the API answered with one.
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// Whole seconds to wait before retrying, from the `Retry-After` header.
    pub fn retry_after(&self) -> Option<u64> {
        self.retry_after
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.kind)
            .field("status", &self.status)
            .field("code", &self.code)
            .field("message", &self.message)
            .field("request_id", &self.request_id)
            .field("retry_after", &self.retry_after)
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (status {}, code {}", self.kind.name(), self.status, self.code)?;
        if let Some(id) = &self.request_id {
            write!(f, ", request {id}")?;
        }
        write!(f, "): {}", self.message)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source.as_deref().map(|e| e as &(dyn StdError + 'static))
    }
}

/// A client option was refused when building the client (empty key, key with anything but visible ASCII, base URL that
/// is not http(s), zero timeout, or no transport available).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// What was wrong.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl StdError for ConfigError {}

impl From<ConfigError> for Error {
    /// The same argument error as the SDK's own checks: [`ErrorKind::InvalidArgument`], status 0.
    fn from(err: ConfigError) -> Self {
        Self::new(ErrorKind::InvalidArgument, 0, "invalid_request", err.message.clone()).with_source(err)
    }
}
