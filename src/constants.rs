//! The API vocabulary as constants.

use std::time::Duration;

use crate::error::ErrorKind;

/// The SDK version, sent in the `User-Agent` header (`email-validation-rust/<version>`).
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The production API.
pub const DEFAULT_BASE_URL: &str = "https://api.email-validation.org";

/// The EU endpoint (EU data residency: validated and stored in the EU). Pass it to `ClientBuilder::base_url`.
pub const EU_BASE_URL: &str = "https://api-eu.email-validation.org";

/// Addresses `<reason>@sandbox.email-validation.org` are free and answer that reason.
pub const SANDBOX_DOMAIN: &str = "sandbox.email-validation.org";

/// Allowed clock difference when verifying a webhook (300 s).
pub const DEFAULT_WEBHOOK_TOLERANCE: Duration = Duration::from_secs(300);

/// Result statuses.
pub const STATUSES: &[&str] = &["valid", "invalid", "catch_all", "unknown", "disposable"];

/// Every reason, grouped by the status it belongs to.
pub const REASONS_BY_STATUS: &[(&str, &[&str])] = &[
    (
        "valid",
        &[
            "accepted",
            "alias",
            "normalized",
            "low_engagement",
            "high_engagement",
            "trusted_catch_all",
            "ai_agent",
            "role_account",
            "abuse_linked",
            "suppressed",
            "trap_pattern",
            "spamtrap",
            "complainer",
        ],
    ),
    (
        "invalid",
        &[
            "no_mailbox",
            "no_inbound_mail",
            "invalid_syntax",
            "likely_typo",
            "no_dns",
            "mailbox_full",
            "unroutable",
            "unspecified",
        ],
    ),
    ("catch_all", &["catch_all", "role_catch_all", "forwarding_domain"]),
    (
        "unknown",
        &[
            "server_unavailable",
            "temporary_error",
            "greylisted",
            "anti_spam_block",
            "timeout",
            "internal_error",
        ],
    ),
    ("disposable", &["disposable"]),
];

/// Every reason, in catalogue order.
pub const REASONS: &[&str] = &[
    "accepted",
    "alias",
    "normalized",
    "low_engagement",
    "high_engagement",
    "trusted_catch_all",
    "ai_agent",
    "role_account",
    "abuse_linked",
    "suppressed",
    "trap_pattern",
    "spamtrap",
    "complainer",
    "no_mailbox",
    "no_inbound_mail",
    "invalid_syntax",
    "likely_typo",
    "no_dns",
    "mailbox_full",
    "unroutable",
    "unspecified",
    "catch_all",
    "role_catch_all",
    "forwarding_domain",
    "disposable",
    "server_unavailable",
    "temporary_error",
    "greylisted",
    "anti_spam_block",
    "timeout",
    "internal_error",
];

/// The fixed status and action of a reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReasonInfo {
    /// The reason.
    pub reason: &'static str,
    /// The status it belongs to.
    pub status: &'static str,
    /// What to do with the address.
    pub action: &'static str,
}

const fn info(reason: &'static str, status: &'static str, action: &'static str) -> ReasonInfo {
    ReasonInfo { reason, status, action }
}

/// Status and action of every reason, in catalogue order.
pub const REASON_INFO: &[ReasonInfo] = &[
    info("accepted", "valid", "send"),
    info("alias", "valid", "send"),
    info("normalized", "valid", "send"),
    info("low_engagement", "valid", "send_with_caution"),
    info("high_engagement", "valid", "send"),
    info("trusted_catch_all", "valid", "send"),
    info("ai_agent", "valid", "send_with_caution"),
    info("role_account", "valid", "send_with_caution"),
    info("abuse_linked", "valid", "remove"),
    info("suppressed", "valid", "remove"),
    info("trap_pattern", "valid", "remove"),
    info("spamtrap", "valid", "remove"),
    info("complainer", "valid", "remove"),
    info("no_mailbox", "invalid", "remove"),
    info("no_inbound_mail", "invalid", "remove"),
    info("invalid_syntax", "invalid", "remove"),
    info("likely_typo", "invalid", "remove"),
    info("no_dns", "invalid", "remove"),
    info("mailbox_full", "invalid", "remove"),
    info("unroutable", "invalid", "remove"),
    info("unspecified", "invalid", "remove"),
    info("catch_all", "catch_all", "send_with_caution"),
    info("role_catch_all", "catch_all", "send_with_caution"),
    info("forwarding_domain", "catch_all", "send_with_caution"),
    info("disposable", "disposable", "remove"),
    info("server_unavailable", "unknown", "retry_later"),
    info("temporary_error", "unknown", "retry_later"),
    info("greylisted", "unknown", "retry_later"),
    info("anti_spam_block", "unknown", "retry_later"),
    info("timeout", "unknown", "retry_later"),
    info("internal_error", "unknown", "retry_later"),
];

/// What to do with an address.
pub const ACTIONS: &[&str] = &["send", "send_with_caution", "remove", "retry_later"];

/// Mailbox providers detected from the domain's mail servers.
pub const SMTP_PROVIDERS: &[&str] = &[
    "google",
    "microsoft",
    "yahoo",
    "apple",
    "zoho",
    "proton",
    "fastmail",
    "gmx",
    "yandex",
    "mailru",
    "amazon",
    "mimecast",
    "proofpoint",
    "barracuda",
    "other",
];

/// Bulk job states.
pub const BULK_JOB_STATUSES: &[&str] = &[
    "analyzing",
    "ready",
    "queued",
    "running",
    "cancelling",
    "finalizing",
    "completed",
    "failed",
    "cancelled",
    "expired",
];

/// Bulk job states that never change again.
pub const TERMINAL_BULK_JOB_STATUSES: &[&str] = &["completed", "failed", "cancelled", "expired"];

/// Why a bulk job `failed` or waits in `ready`: `(error_code, job status)`.
pub const BULK_JOB_ERROR_CODES: &[(&str, &str)] = &[
    ("invalid_csv", "failed"),
    ("too_many_rows", "failed"),
    ("empty_file", "failed"),
    ("email_column_not_found", "failed"),
    ("upload_missing", "failed"),
    ("pipeline_mismatch", "failed"),
    ("missing_results", "failed"),
    ("internal_error", "failed"),
    ("insufficient_credits", "ready"),
    ("upstream_capacity", "ready"),
    ("account_suspended", "ready"),
    ("billing_hold", "ready"),
    ("invalid_key", "ready"),
    ("forbidden_scope", "ready"),
    ("key_daily_cap", "ready"),
    ("upload_expired", "ready"),
];

/// The API error codes, in catalogue order.
pub const ERROR_CODES: &[&str] = &[
    "invalid_request",
    "unauthorized",
    "insufficient_credits",
    "forbidden",
    "forbidden_origin",
    "not_found",
    "conflict",
    "length_required",
    "payload_too_large",
    "rate_limited",
    "abuse_throttled",
    "key_daily_cap",
    "internal_error",
    "service_unavailable",
    "upstream_capacity",
];

/// One API error code with its HTTP status, error kind and whether the client retries it by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorCodeInfo {
    /// The `error.code` value.
    pub code: &'static str,
    /// The HTTP status it comes with.
    pub http_status: u16,
    /// The error kind the SDK raises.
    pub kind: ErrorKind,
    /// `true` when the client retries it automatically (429 / 503, except `key_daily_cap`).
    pub auto_retry: bool,
}

const fn code(code: &'static str, http_status: u16, kind: ErrorKind, auto_retry: bool) -> ErrorCodeInfo {
    ErrorCodeInfo {
        code,
        http_status,
        kind,
        auto_retry,
    }
}

/// Details of every API error code, in the order of [`ERROR_CODES`].
pub const ERROR_CODE_INFO: &[ErrorCodeInfo] = &[
    code("invalid_request", 400, ErrorKind::InvalidRequest, false),
    code("unauthorized", 401, ErrorKind::Authentication, false),
    code("insufficient_credits", 402, ErrorKind::InsufficientCredits, false),
    code("forbidden", 403, ErrorKind::PermissionDenied, false),
    code("forbidden_origin", 403, ErrorKind::PermissionDenied, false),
    code("not_found", 404, ErrorKind::NotFound, false),
    code("conflict", 409, ErrorKind::Conflict, false),
    code("length_required", 411, ErrorKind::InvalidRequest, false),
    code("payload_too_large", 413, ErrorKind::InvalidRequest, false),
    code("rate_limited", 429, ErrorKind::RateLimit, true),
    code("abuse_throttled", 429, ErrorKind::RateLimit, true),
    code("key_daily_cap", 429, ErrorKind::RateLimit, false),
    code("internal_error", 500, ErrorKind::Server, false),
    code("service_unavailable", 503, ErrorKind::ServiceUnavailable, true),
    code("upstream_capacity", 503, ErrorKind::ServiceUnavailable, true),
];

/// Codes the SDK sets itself when no usable API answer arrived.
pub const CLIENT_ERROR_CODES: &[&str] = &["connection_error", "timeout", "unexpected_response", "aborted"];

/// Webhook event types.
pub const WEBHOOK_EVENTS: &[&str] = &[
    "bulk.completed",
    "bulk.failed",
    "credits.low",
    "credits.expiring",
    "webhook.test",
];

/// States of the service and its components.
pub const COMPONENT_STATES: &[&str] = &["operational", "degraded", "outage"];

/// Components listed by `GET /v1/status`.
pub const STATUS_COMPONENTS: &[&str] = &["website", "api", "bulk", "sign_in", "payments", "support"];

/// Most addresses one JSON bulk upload may carry.
pub const BULK_JSON_MAX_EMAILS: u64 = 100_000;

/// `true` when `value` is one of [`STATUSES`].
pub fn is_status(value: &str) -> bool {
    STATUSES.contains(&value)
}

/// `true` when `value` is one of [`REASONS`].
pub fn is_reason(value: &str) -> bool {
    REASONS.contains(&value)
}

/// The free sandbox address that answers `reason`, e.g. `accepted@sandbox.email-validation.org`.
pub fn sandbox_address(reason: impl AsRef<str>) -> String {
    format!("{}@{}", reason.as_ref(), SANDBOX_DOMAIN)
}

pub(crate) fn reason_info(reason: &str) -> Option<&'static ReasonInfo> {
    REASON_INFO.iter().find(|i| i.reason == reason)
}

pub(crate) fn is_api_error_code(value: &str) -> bool {
    ERROR_CODES.contains(&value)
}
