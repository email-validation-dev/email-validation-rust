//! Official Rust client for the [email-validation.org](https://email-validation.org) API: validate single addresses,
//! read credits, usage and service status, run bulk jobs and verify webhook signatures.
//!
//! ```no_run
//! use email_validation::{sandbox_address, Client};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let client = Client::new(std::env::var("EV_API_KEY")?)?;
//!     let result = client.validate(&sandbox_address("accepted")).await?; // free test address
//!     println!("{} {} {}", result.status, result.reason, result.action);
//!     Ok(())
//! }
//! ```
//!
//! - **Async:** every call is an `async fn` that works on Tokio (the default transport is `reqwest`). Cancel a call by
//!   dropping its future, e.g. with `tokio::time::timeout` or `tokio::select!`. The `blocking` feature adds
//!   [`blocking::Client`].
//! - **Retries:** `429` and `503` answers are retried with backoff, honouring `Retry-After`
//!   ([`ClientBuilder::max_retries`], [`ClientBuilder::max_retry_wait`]). Network failures are retried only for `GET`
//!   and for [`Bulk::create`], whose `Idempotency-Key` makes a second upload the first job: a validation that reached
//!   the service may already have been charged.
//! - **Errors:** one [`Error`] type; branch on [`Error::kind`] ([`ErrorKind`]) or [`Error::code`], never on the message.
//! - **Forward compatible:** unknown fields are ignored and unknown vocabulary values decode into `Other(raw)`.
//! - **Webhooks:** [`verify_webhook`] checks Standard Webhooks signatures.
//!
//! Documentation: <https://email-validation.org/docs/sdks/rust/>
#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations, rust_2018_idioms)]

mod bulk;
mod client;
mod constants;
mod enums;
mod error;
mod models;
pub mod transport;
mod util;
mod webhooks;

#[cfg(feature = "blocking")]
pub mod blocking;

pub use bulk::{
    Bulk, BulkColumn, BulkCreateOptions, BulkInput, FileContentType, ProgressCallback, ResultColumns, ResultsFilter,
    ResultsOptions, ResultsStream, WaitOptions,
};
pub use client::{
    Client, ClientBuilder, UsageParams, ValidateOptions, DEFAULT_MAX_RETRIES, DEFAULT_MAX_RETRY_WAIT, DEFAULT_TIMEOUT,
};
pub use constants::{
    is_reason, is_status, sandbox_address, ErrorCodeInfo, ReasonInfo, ACTIONS, BULK_JOB_ERROR_CODES, BULK_JOB_STATUSES,
    BULK_JSON_MAX_EMAILS, CLIENT_ERROR_CODES, COMPONENT_STATES, DEFAULT_BASE_URL, DEFAULT_WEBHOOK_TOLERANCE,
    ERROR_CODES, ERROR_CODE_INFO, EU_BASE_URL, REASONS, REASONS_BY_STATUS, REASON_INFO, SANDBOX_DOMAIN, SDK_VERSION,
    SMTP_PROVIDERS, STATUSES, STATUS_COMPONENTS, TERMINAL_BULK_JOB_STATUSES, WEBHOOK_EVENTS,
};
pub use enums::{
    Action, BulkJobErrorCode, BulkJobStatus, ComponentState, GroupBy, Reason, SmtpProvider, Status, WebhookEventType,
};
pub use error::{ConfigError, Error, ErrorKind};
pub use models::{
    BulkEventData, BulkJob, Components, CreditLot, Credits, CreditsExpiringData, CreditsLowData, PartialStatusCounts,
    ServiceStatus, StatusCounts, UsageByKey, UsageDay, UsageItems, UsageResponse, UsageTotals, ValidationResult,
    WebhookEvent, WebhookPayload, WebhookTestData,
};
pub use webhooks::{
    sign_webhook, verify_webhook, verify_webhook_with, HeaderLists, HeaderValueList, VerifyOptions, WebhookError,
    WebhookErrorKind, WebhookHeaders,
};

/// Compiles every Rust example of the README (`cargo test --all-features --doc`). The examples use both features
/// (the default transport and the blocking client), so a build without either skips them instead of failing.
#[cfg(all(doctest, feature = "default-transport", feature = "blocking"))]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
