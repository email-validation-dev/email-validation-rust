//! The interface for replacing the SDK's HTTP transport. The client talks to a small [`Transport`] trait (request
//! in; status, headers and body out, or a [`TransportError`] flagged as timeout or connection failure), so tests and
//! proxies can replace the HTTP stack.
//! The default, [`ReqwestTransport`], uses `reqwest` with rustls and never follows redirects.

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// A boxed, `Send` future (the transport and sleeper traits return these so they stay object safe).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// HTTP methods the SDK uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Method {
    /// `GET`
    Get,
    /// `POST`
    Post,
    /// `DELETE`
    Delete,
}

impl Method {
    /// The method name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One HTTP attempt.
///
/// Its `Debug` form hides the headers (they carry the API key) and the body (it carries the checked addresses).
#[derive(Clone)]
#[non_exhaustive]
pub struct HttpRequest {
    /// The method.
    pub method: Method,
    /// The full URL including the query string.
    pub url: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    /// The body. The client holds it once and shares it between retries; the default transport copies it into the
    /// HTTP stack once per attempt.
    pub body: Option<Arc<[u8]>>,
    /// The client's `timeout` for this call. The client itself enforces it (a hard bound on JSON attempts, an idle
    /// bound per body read for downloads), so a transport may use it as a connect or idle limit, or ignore it.
    pub timeout: Duration,
}

impl HttpRequest {
    /// The first value of a header (name in any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &"[hidden]")
            .field(
                "body",
                &self.body.as_ref().map(|b| format!("[{} bytes hidden]", b.len())),
            )
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// An HTTP answer (any status: the client decides what is an error).
#[non_exhaustive]
pub struct HttpResponse {
    /// The HTTP status.
    pub status: u16,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: ResponseBody,
}

impl HttpResponse {
    /// An answer with a body already in memory.
    pub fn new(status: u16, headers: Vec<(String, String)>, body: impl Into<Vec<u8>>) -> Self {
        Self::with_body(status, headers, ResponseBody::Full(body.into()))
    }

    /// An answer with any body (e.g. [`ResponseBody::Stream`]).
    pub fn with_body(status: u16, headers: Vec<(String, String)>, body: ResponseBody) -> Self {
        let headers = headers.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
        Self { status, headers, body }
    }

    /// The first value of a header (name in any case).
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("body", &self.body)
            .finish()
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// A body read chunk by chunk (the default transport streams; result downloads can be large).
pub trait BodyStream: Send {
    /// The next chunk, or `None` at the end.
    fn next_chunk(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, TransportError>>;
}

/// The body of an [`HttpResponse`].
pub enum ResponseBody {
    /// The whole body in memory.
    Full(Vec<u8>),
    /// A body read in chunks. Dropping it closes the underlying connection.
    Stream(Box<dyn BodyStream>),
}

impl ResponseBody {
    /// The next chunk, or `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        match self {
            Self::Full(bytes) => {
                if bytes.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(std::mem::take(bytes)))
                }
            }
            Self::Stream(stream) => stream.next_chunk().await,
        }
    }

    /// Reads the whole body.
    pub async fn into_bytes(self) -> Result<Vec<u8>, TransportError> {
        match self {
            Self::Full(bytes) => Ok(bytes),
            Self::Stream(mut stream) => {
                let mut out = Vec::new();
                while let Some(chunk) = stream.next_chunk().await? {
                    out.extend_from_slice(&chunk);
                }
                Ok(out)
            }
        }
    }
}

impl fmt::Debug for ResponseBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full(bytes) => write!(f, "ResponseBody::Full({} bytes)", bytes.len()),
            Self::Stream(_) => f.write_str("ResponseBody::Stream(..)"),
        }
    }
}

/// Why a request got no HTTP answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransportErrorKind {
    /// The attempt timed out.
    Timeout,
    /// Network failure (DNS, connect, TLS, reset…).
    Connection,
}

/// The request got no HTTP answer.
pub struct TransportError {
    kind: TransportErrorKind,
    source: Option<Box<dyn StdError + Send + Sync + 'static>>,
    /// The type name of `source`, for [`TransportError::without_key`]'s description.
    source_type: Option<&'static str>,
}

impl TransportError {
    /// An attempt that timed out.
    pub fn timeout() -> Self {
        Self {
            kind: TransportErrorKind::Timeout,
            source: None,
            source_type: None,
        }
    }

    /// A network failure.
    pub fn connection() -> Self {
        Self {
            kind: TransportErrorKind::Connection,
            source: None,
            source_type: None,
        }
    }

    /// Attaches the underlying error.
    pub fn with_source(mut self, source: impl StdError + Send + Sync + 'static) -> Self {
        self.source_type = Some(std::any::type_name_of_val(&source));
        self.source = Some(Box::new(source));
        self
    }

    /// The error an SDK error keeps as its source, for debugging: a new `TransportError` of the same kind whose source
    /// names each error of this one's chain (its type, then the `Display` text of each), and holds nothing else.
    /// Never this error's own source: a custom transport's error can hold the request it sent, `Authorization`
    /// header included, in fields a `{:?}` or an error reporter walking the chain prints. No source when that
    /// description, or the text kept of it, holds a run of the key. Never more than 6 errors of the chain are visited.
    pub(crate) fn without_key(&self, key: &str) -> TransportError {
        const DEPTH: usize = 6;
        const PART: usize = 300;
        let mut stand_in = TransportError {
            kind: self.kind,
            source: None,
            source_type: None,
        };
        let Some(first) = self.source.as_deref() else {
            return stand_in;
        };
        let mut parts: Vec<String> = Vec::new();
        // At most DEPTH errors are visited, kept or not: a source() that returns its own error (or repeats its text)
        // must not loop forever.
        let first: &(dyn StdError + 'static) = first;
        let chain = std::iter::successors(Some(first), |&err| err.source()).take(DEPTH);
        for (i, err) in chain.enumerate() {
            let part = match (i, self.source_type) {
                (0, Some(name)) => format!("{name}: {err}"),
                _ => err.to_string(),
            };
            if parts.last() != Some(&part) {
                parts.push(part);
            }
        }
        if crate::util::quotes_request(&parts.join("\n"), key) {
            return stand_in;
        }
        for part in &mut parts {
            if let Some((cut, _)) = part.char_indices().nth(PART) {
                part.truncate(cut);
                part.push_str("...");
            }
        }
        let text = match parts.split_first() {
            Some((head, rest)) if !rest.is_empty() => format!("{head} ({})", rest.join("; ")),
            _ => parts.concat(),
        };
        // The text kept is checked as well, as it stands.
        if crate::util::quotes_request(&text, key) {
            return stand_in;
        }
        stand_in.source = Some(Box::new(DescribedCause(text)));
        stand_in
    }

    /// Timeout or connection failure.
    pub fn kind(&self) -> TransportErrorKind {
        self.kind
    }

    /// `true` for a timeout.
    pub fn is_timeout(&self) -> bool {
        self.kind == TransportErrorKind::Timeout
    }
}

impl fmt::Debug for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportError")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            TransportErrorKind::Timeout => f.write_str("The request timed out."),
            TransportErrorKind::Connection => f.write_str("The API could not be reached."),
        }
    }
}

impl StdError for TransportError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source.as_deref().map(|e| e as &(dyn StdError + 'static))
    }
}

/// The text [`TransportError::without_key`] keeps in place of a transport's error: nothing else, and no source.
struct DescribedCause(String);

impl fmt::Debug for DescribedCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DescribedCause").field(&self.0).finish()
    }
}

impl fmt::Display for DescribedCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for DescribedCause {}

/// Sends one HTTP attempt. Implement it to replace the HTTP stack (tests, proxies, another HTTP library).
///
/// A transport must not follow redirects (the `Authorization` header must never reach another host) and must not
/// resend a request by itself (the client's retry rules are the only place a request is repeated: a `POST` that
/// reached the service may already have been charged). The client bounds every attempt and every body read with its
/// timeout, so a transport that ignores [`HttpRequest::timeout`] cannot hang a call.
pub trait Transport: Send + Sync {
    /// Sends the request and returns the answer, whatever its status.
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>>;
}

impl<T: Transport + ?Sized> Transport for Arc<T> {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        (**self).send(request)
    }
}

/// Waits between retries and polls. Inject one to record waits in tests instead of sleeping.
pub trait Sleeper: Send + Sync {
    /// Completes after `duration`.
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;
}

/// The default [`Sleeper`] (`tokio::time::sleep`).
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioSleeper;

impl Sleeper for TokioSleeper {
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// The wall clock used to turn a `Retry-After` HTTP date into seconds. Inject one in tests.
pub trait Clock: Send + Sync {
    /// The current time.
    fn now(&self) -> std::time::SystemTime;
}

/// The default [`Clock`] (`SystemTime::now`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> std::time::SystemTime {
        std::time::SystemTime::now()
    }
}

impl<F: Fn() -> std::time::SystemTime + Send + Sync> Clock for F {
    fn now(&self) -> std::time::SystemTime {
        self()
    }
}

#[cfg(feature = "default-transport")]
pub use reqwest_transport::ReqwestTransport;

#[cfg(feature = "default-transport")]
mod reqwest_transport {
    use std::time::Duration;

    use super::{BodyStream, BoxFuture, HttpRequest, HttpResponse, Method, ResponseBody, Transport, TransportError};

    /// The default transport: `reqwest` with rustls, redirects never followed.
    ///
    /// It sets no total timeout on the request (that would cut a slow but progressing 100 MB transfer): the client
    /// bounds each attempt itself, and each read of a response body waits at most the request's `timeout`.
    #[derive(Clone, Debug)]
    pub struct ReqwestTransport {
        client: reqwest::Client,
    }

    impl ReqwestTransport {
        /// A transport with its own `reqwest::Client` (redirect policy `none`, retry policy `never`: the client
        /// decides every retry itself, so a request that may have been applied is never sent twice).
        pub fn new() -> Result<Self, reqwest::Error> {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .build()?;
            Ok(Self { client })
        }

        /// A transport on your own `reqwest::Client` (proxies, custom TLS). Build it with
        /// `.redirect(reqwest::redirect::Policy::none())` (the API key must never follow a redirect) and
        /// `.retry(reqwest::retry::never())` (only the client decides what is sent again).
        pub fn from_client(client: reqwest::Client) -> Self {
            Self { client }
        }
    }

    fn map_error(err: reqwest::Error) -> TransportError {
        // The reqwest error may mention the URL; it never contains the key (sent only in a header).
        if err.is_timeout() {
            TransportError::timeout().with_source(err)
        } else {
            TransportError::connection().with_source(err)
        }
    }

    /// A response body read chunk by chunk; each read waits at most `idle` for data.
    struct ReqwestBody {
        response: reqwest::Response,
        idle: Duration,
    }

    impl BodyStream for ReqwestBody {
        fn next_chunk(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, TransportError>> {
            Box::pin(async move {
                match tokio::time::timeout(self.idle, self.response.chunk()).await {
                    Ok(Ok(chunk)) => Ok(chunk.map(|b| b.to_vec())),
                    Ok(Err(err)) => Err(map_error(err)),
                    Err(elapsed) => Err(TransportError::timeout().with_source(elapsed)),
                }
            })
        }
    }

    impl Transport for ReqwestTransport {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
            Box::pin(async move {
                let method = match request.method {
                    Method::Get => reqwest::Method::GET,
                    Method::Post => reqwest::Method::POST,
                    Method::Delete => reqwest::Method::DELETE,
                };
                // No `.timeout()`: reqwest's covers the whole body, which would cut a long transfer (the client bounds it).
                let mut builder = self.client.request(method, &request.url);
                for (name, value) in &request.headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                if let Some(body) = &request.body {
                    builder = builder.body(body.to_vec());
                }
                let response = builder.send().await.map_err(map_error)?;
                let status = response.status().as_u16();
                let headers = response
                    .headers()
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.as_str().to_owned(),
                            String::from_utf8_lossy(v.as_bytes()).into_owned(),
                        )
                    })
                    .collect();
                Ok(HttpResponse::with_body(
                    status,
                    headers,
                    ResponseBody::Stream(Box::new(ReqwestBody {
                        response,
                        idle: request.timeout,
                    })),
                ))
            })
        }
    }
}
