//! Response models. Field names on the wire are exactly the API's; `null` fields are `Option`s and encode back to
//! `null`. Unknown fields are ignored and unknown vocabulary values decode into `Other(raw)`.
//!
//! Times are kept as the exact ISO 8601 strings the API sends (`2026-10-20T09:30:00.000Z`); dates as `YYYY-MM-DD`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::enums::{
    Action, BulkJobErrorCode, BulkJobStatus, ComponentState, GroupBy, Reason, SmtpProvider, Status, WebhookEventType,
};

/// The result of checking one address (`POST /v1/validate`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationResult {
    /// The normalised address.
    pub email: String,
    /// `valid`, `invalid`, `catch_all`, `unknown` or `disposable`.
    pub status: Status,
    /// Why the result has this status.
    pub reason: Reason,
    /// What to do with the address.
    pub action: Action,
    /// The part before `@`.
    pub account: Option<String>,
    /// The part after `@`.
    pub domain: Option<String>,
    /// A suggested correction for a likely typo.
    pub did_you_mean: Option<String>,
    /// A free mailbox provider.
    pub free_email: Option<bool>,
    /// A role address such as `info@`.
    pub role_account: Option<bool>,
    /// A disposable mailbox.
    pub disposable: Option<bool>,
    /// The domain accepts every address.
    pub catch_all_domain: Option<bool>,
    /// The domain has mail servers.
    pub mx_found: Option<bool>,
    /// The preferred mail server.
    pub mx_record: Option<String>,
    /// The mailbox provider.
    pub smtp_provider: Option<SmtpProvider>,
    /// Age of the domain in days.
    pub domain_age_days: Option<i64>,
    /// When this result was produced (a reused result can come from a check made up to 12 months earlier).
    pub processed_at: String,
    /// `0` or `1`: `unknown`, malformed and sandbox answers are free.
    pub credits_used: i64,
    /// Our request id (quote it to support).
    pub request_id: String,
}

/// Balance and credit lots (`GET /v1/credits`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credits {
    /// Credits available now.
    pub balance: i64,
    /// Credits owed (≥ 0).
    pub debt: i64,
    /// Credits held by running jobs (≥ 0).
    pub pending: i64,
    /// Credit lots, soonest-expiring first.
    pub lots: Vec<CreditLot>,
}

/// A batch of credits with one expiry date.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditLot {
    /// Credits left in this lot.
    pub remaining: i64,
    /// When the lot expires.
    pub expires_at: String,
}

/// Results per status (all five present).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCounts {
    /// `valid` results.
    pub valid: i64,
    /// `invalid` results.
    pub invalid: i64,
    /// `catch_all` results.
    pub catch_all: i64,
    /// `unknown` results.
    pub unknown: i64,
    /// `disposable` results.
    pub disposable: i64,
}

/// Results per status where only some statuses may be present (bulk job and webhook `counts`). Encoding gives back
/// exactly the five status keys received (no zero-filled extras). A key that is not one of the five statuses is not
/// kept here (the struct keeps its 1.0 shape); read it from [`crate::Bulk::get_json`] or a webhook's
/// [`WebhookEvent::data`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialStatusCounts {
    /// `valid` results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid: Option<i64>,
    /// `invalid` results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<i64>,
    /// `catch_all` results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_all: Option<i64>,
    /// `unknown` results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<i64>,
    /// `disposable` results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposable: Option<i64>,
}

/// Usage totals for the period.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTotals {
    /// Credits used.
    pub credits_used: i64,
    /// Results per status.
    pub by_status: StatusCounts,
}

/// Usage of one day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageDay {
    /// The day (`YYYY-MM-DD`, UTC).
    pub date: String,
    /// Credits used.
    pub credits_used: i64,
    /// Results per status (approximate).
    pub by_status: StatusCounts,
}

/// Usage of one API key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageByKey {
    /// The key id.
    pub key_id: String,
    /// The key name (`None` for a deleted key).
    pub name: Option<String>,
    /// The last four characters of the key.
    pub last4: Option<String>,
    /// Credits used.
    pub credits_used: i64,
}

/// The items of a usage answer, by `group_by`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum UsageItems {
    /// `group_by = day`.
    Days(Vec<UsageDay>),
    /// `group_by = key`.
    Keys(Vec<UsageByKey>),
    /// A grouping this SDK version does not know yet (raw JSON items).
    Other(Vec<Value>),
}

/// Credit usage (`GET /v1/usage`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawUsage")]
pub struct UsageResponse {
    /// First day (`YYYY-MM-DD`).
    pub from: String,
    /// Last day (`YYYY-MM-DD`).
    pub to: String,
    /// `day` or `key`.
    pub group_by: GroupBy,
    /// Totals for the period.
    pub totals: UsageTotals,
    /// One item per day or per key.
    pub items: UsageItems,
}

impl UsageResponse {
    /// The items when grouped by day.
    pub fn days(&self) -> Option<&[UsageDay]> {
        match &self.items {
            UsageItems::Days(days) => Some(days),
            _ => None,
        }
    }

    /// The items when grouped by key.
    pub fn keys(&self) -> Option<&[UsageByKey]> {
        match &self.items {
            UsageItems::Keys(keys) => Some(keys),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct RawUsage {
    from: String,
    to: String,
    group_by: GroupBy,
    totals: UsageTotals,
    items: Vec<Value>,
}

impl TryFrom<RawUsage> for UsageResponse {
    type Error = serde_json::Error;

    fn try_from(raw: RawUsage) -> Result<Self, Self::Error> {
        let items = match raw.group_by {
            GroupBy::Day => UsageItems::Days(serde_json::from_value(Value::Array(raw.items))?),
            GroupBy::Key => UsageItems::Keys(serde_json::from_value(Value::Array(raw.items))?),
            _ => UsageItems::Other(raw.items),
        };
        Ok(Self {
            from: raw.from,
            to: raw.to,
            group_by: raw.group_by,
            totals: raw.totals,
            items,
        })
    }
}

/// A bulk job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkJob {
    /// `job_` followed by 22 letters and digits.
    pub id: String,
    /// The job state.
    pub status: BulkJobStatus,
    /// The uploaded file name.
    pub filename: Option<String>,
    /// Rows in the upload (`None` while `analyzing`).
    pub total_rows: Option<i64>,
    /// Unique addresses (`None` while `analyzing`).
    pub unique_emails: Option<i64>,
    /// Duplicate rows (`None` while `analyzing`).
    pub duplicates: Option<i64>,
    /// Rows with invalid syntax (`None` while `analyzing`).
    pub syntax_invalid: Option<i64>,
    /// Rows answered without a check (`None` while `analyzing`).
    pub local_answered: Option<i64>,
    /// Addresses checked so far.
    pub processed: i64,
    /// Credits held for the job.
    pub credits_reserved: i64,
    /// Credits charged so far.
    pub credits_charged: i64,
    /// Results per status so far (may be empty).
    pub counts: PartialStatusCounts,
    /// Why the job `failed` or waits in `ready`.
    pub error_code: Option<BulkJobErrorCode>,
    /// The webhook endpoint notified when the job ends.
    pub webhook_endpoint_id: Option<String>,
    /// When the job was created.
    pub created_at: String,
    /// When the job started.
    pub started_at: Option<String>,
    /// When the job ended.
    pub finished_at: Option<String>,
    /// When the job and its results are deleted.
    pub expires_at: String,
}

impl BulkJob {
    /// `true` when the job never changes again.
    pub fn is_terminal(&self) -> bool {
        self.status.is_terminal()
    }

    /// `true` for a job left in `ready` because its start was refused (it never moves on by itself).
    pub fn is_stuck_ready(&self) -> bool {
        self.status == BulkJobStatus::Ready && self.error_code.as_ref().is_some_and(|c| !c.as_str().is_empty())
    }
}

/// Service status (`GET /v1/status`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    /// Overall state.
    pub status: ComponentState,
    /// State of each component.
    pub components: Components,
    /// When the status was last updated.
    pub updated_at: String,
}

/// The components of [`ServiceStatus`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Components {
    /// The website.
    pub website: ComponentState,
    /// The API.
    pub api: ComponentState,
    /// Bulk jobs.
    pub bulk: ComponentState,
    /// Sign-in.
    pub sign_in: ComponentState,
    /// Payments.
    pub payments: ComponentState,
    /// Support.
    pub support: ComponentState,
}

/// A verified webhook delivery: `{ "type", "timestamp", "data" }`. Use [`WebhookEvent::payload`] for typed data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebhookEvent {
    /// The event type.
    #[serde(rename = "type")]
    pub event_type: WebhookEventType,
    /// When the event happened.
    pub timestamp: String,
    /// The event data as JSON.
    pub data: Value,
}

impl WebhookEvent {
    /// Decodes `data` by `type`. An unknown type gives [`WebhookPayload::Other`].
    pub fn payload(&self) -> Result<WebhookPayload, serde_json::Error> {
        let data = self.data.clone();
        Ok(match &self.event_type {
            WebhookEventType::BulkCompleted => WebhookPayload::BulkCompleted(serde_json::from_value(data)?),
            WebhookEventType::BulkFailed => WebhookPayload::BulkFailed(serde_json::from_value(data)?),
            WebhookEventType::CreditsLow => WebhookPayload::CreditsLow(serde_json::from_value(data)?),
            WebhookEventType::CreditsExpiring => WebhookPayload::CreditsExpiring(serde_json::from_value(data)?),
            WebhookEventType::WebhookTest => WebhookPayload::WebhookTest(serde_json::from_value(data)?),
            other => WebhookPayload::Other(other.as_str().to_owned(), data),
        })
    }
}

/// Typed webhook data.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum WebhookPayload {
    /// `bulk.completed`.
    BulkCompleted(BulkEventData),
    /// `bulk.failed`.
    BulkFailed(BulkEventData),
    /// `credits.low`.
    CreditsLow(CreditsLowData),
    /// `credits.expiring`.
    CreditsExpiring(CreditsExpiringData),
    /// `webhook.test` (sent by "Send test" in the dashboard; answer it with 2xx).
    WebhookTest(WebhookTestData),
    /// An event type this SDK version does not know yet: the type and the raw data.
    Other(String, Value),
}

/// Data of `bulk.completed` and `bulk.failed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkEventData {
    /// The job id.
    pub job_id: String,
    /// The job state.
    pub status: BulkJobStatus,
    /// Rows in the upload.
    pub total_rows: Option<i64>,
    /// Unique addresses.
    pub unique_emails: Option<i64>,
    /// Addresses checked.
    pub processed: i64,
    /// Credits charged.
    pub credits_charged: i64,
    /// Results per status.
    pub counts: PartialStatusCounts,
    /// Why the job failed.
    pub error_code: Option<BulkJobErrorCode>,
}

/// Data of `credits.low`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditsLowData {
    /// The balance now.
    pub balance: i64,
    /// The threshold that was crossed.
    pub threshold: i64,
}

/// Data of `credits.expiring`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditsExpiringData {
    /// Credits that expire.
    pub credits: i64,
    /// When they expire.
    pub expires_at: String,
}

/// Data of `webhook.test`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookTestData {
    /// The endpoint the test was sent to.
    pub endpoint_id: String,
}
