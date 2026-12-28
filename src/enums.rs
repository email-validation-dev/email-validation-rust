//! Open enums for the API vocabulary. A value this SDK version does not know yet decodes into `Other(raw)` instead
//! of failing, so a new reason, provider or job status never breaks an older client.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident => $text:literal, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )+
            /// A value this SDK version does not know yet; the raw string is kept.
            Other(String),
        }

        impl $name {
            /// The API spelling of the value.
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $text, )+
                    Self::Other(raw) => raw.as_str(),
                }
            }

            /// `false` for [`Self::Other`].
            pub fn is_known(&self) -> bool {
                !matches!(self, Self::Other(_))
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match value {
                    $( $text => Self::$variant, )+
                    other => Self::Other(other.to_owned()),
                }
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                match Self::from(value.as_str()) {
                    Self::Other(_) => Self::Other(value),
                    known => known,
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = std::convert::Infallible;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Ok(Self::from(value))
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer).map(Self::from)
            }
        }
    };
}

open_enum! {
    /// The result status: `valid`, `invalid`, `catch_all`, `unknown` or `disposable`.
    Status {
        /// The mail server accepts mail for this address. Spam traps and frequent complainers are `valid` too, with the
        /// action `remove` (reason `spamtrap` / `complainer`).
        Valid => "valid",
        /// The address cannot receive mail.
        Invalid => "invalid",
        /// The domain accepts mail for every address, so the mailbox cannot be confirmed.
        CatchAll => "catch_all",
        /// No answer could be obtained (never charged).
        Unknown => "unknown",
        /// The address comes from a throwaway mail service whose inboxes are soon abandoned, so remove it.
        Disposable => "disposable",
    }
}

open_enum! {
    /// Why a result has its status. Each reason has a fixed status and action ([`Reason::status`],
    /// [`Reason::action`]).
    Reason {
        /// `valid`, `send`.
        Accepted => "accepted",
        /// `valid`, `send`.
        Alias => "alias",
        /// `valid`, `send`.
        Normalized => "normalized",
        /// `valid`, `send_with_caution`.
        LowEngagement => "low_engagement",
        /// `valid`, `send`.
        HighEngagement => "high_engagement",
        /// `valid`, `send`.
        TrustedCatchAll => "trusted_catch_all",
        /// `valid`, `send_with_caution`.
        AiAgent => "ai_agent",
        /// `valid`, `send_with_caution`.
        RoleAccount => "role_account",
        /// `valid`, `remove`.
        AbuseLinked => "abuse_linked",
        /// `valid`, `remove`.
        Suppressed => "suppressed",
        /// `valid`, `remove`.
        TrapPattern => "trap_pattern",
        /// `valid`, `remove`.
        Spamtrap => "spamtrap",
        /// `valid`, `remove`.
        Complainer => "complainer",
        /// `invalid`, `remove`.
        NoMailbox => "no_mailbox",
        /// `invalid`, `remove`.
        NoInboundMail => "no_inbound_mail",
        /// `invalid`, `remove`.
        InvalidSyntax => "invalid_syntax",
        /// `invalid`, `remove`.
        LikelyTypo => "likely_typo",
        /// `invalid`, `remove`.
        NoDns => "no_dns",
        /// `invalid`, `remove`.
        MailboxFull => "mailbox_full",
        /// `invalid`, `remove`.
        Unroutable => "unroutable",
        /// `invalid`, `remove`.
        Unspecified => "unspecified",
        /// `catch_all`, `send_with_caution`.
        CatchAll => "catch_all",
        /// `catch_all`, `send_with_caution`.
        RoleCatchAll => "role_catch_all",
        /// `catch_all`, `send_with_caution`.
        ForwardingDomain => "forwarding_domain",
        /// `disposable`, `remove`.
        Disposable => "disposable",
        /// `unknown`, `retry_later`.
        ServerUnavailable => "server_unavailable",
        /// `unknown`, `retry_later`.
        TemporaryError => "temporary_error",
        /// `unknown`, `retry_later`.
        Greylisted => "greylisted",
        /// `unknown`, `retry_later`.
        AntiSpamBlock => "anti_spam_block",
        /// `unknown`, `retry_later`.
        Timeout => "timeout",
        /// `unknown`, `retry_later`.
        InternalError => "internal_error",
    }
}

impl Reason {
    /// The status this reason belongs to (`None` for an unknown reason).
    pub fn status(&self) -> Option<Status> {
        crate::constants::reason_info(self.as_str()).map(|i| Status::from(i.status))
    }

    /// The fixed action of this reason (`None` for an unknown reason).
    pub fn action(&self) -> Option<Action> {
        crate::constants::reason_info(self.as_str()).map(|i| Action::from(i.action))
    }
}

open_enum! {
    /// What to do with an address.
    Action {
        /// Send.
        Send => "send",
        /// Send, watching bounces and engagement.
        SendWithCaution => "send_with_caution",
        /// Remove from the list.
        Remove => "remove",
        /// Check again later.
        RetryLater => "retry_later",
    }
}

open_enum! {
    /// The mailbox provider behind a domain.
    SmtpProvider {
        /// Google.
        Google => "google",
        /// Microsoft.
        Microsoft => "microsoft",
        /// Yahoo.
        Yahoo => "yahoo",
        /// Apple.
        Apple => "apple",
        /// Zoho.
        Zoho => "zoho",
        /// Proton.
        Proton => "proton",
        /// Fastmail.
        Fastmail => "fastmail",
        /// GMX.
        Gmx => "gmx",
        /// Yandex.
        Yandex => "yandex",
        /// Mail.ru.
        Mailru => "mailru",
        /// Amazon.
        Amazon => "amazon",
        /// Mimecast.
        Mimecast => "mimecast",
        /// Proofpoint.
        Proofpoint => "proofpoint",
        /// Barracuda.
        Barracuda => "barracuda",
        /// The API value `other`: a provider outside this list. (Not to be confused with [`SmtpProvider::Other`],
        /// which carries a value this SDK version does not know yet.)
        OtherProvider => "other",
    }
}

open_enum! {
    /// The state of a bulk job.
    BulkJobStatus {
        /// Reading and counting the upload.
        Analyzing => "analyzing",
        /// Counted; waiting for `start` (or refused to start, see `error_code`).
        Ready => "ready",
        /// Waiting for capacity.
        Queued => "queued",
        /// Checking addresses.
        Running => "running",
        /// Stopping after a cancel.
        Cancelling => "cancelling",
        /// Writing the results file.
        Finalizing => "finalizing",
        /// Done; results can be downloaded.
        Completed => "completed",
        /// Stopped with an `error_code`.
        Failed => "failed",
        /// Cancelled; unused credits returned.
        Cancelled => "cancelled",
        /// The job and its results were deleted.
        Expired => "expired",
    }
}

impl BulkJobStatus {
    /// `true` for `completed`, `failed`, `cancelled` and `expired`.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled | Self::Expired)
    }
}

open_enum! {
    /// Why a bulk job `failed` or waits in `ready`.
    BulkJobErrorCode {
        /// failed: the file is not valid CSV.
        InvalidCsv => "invalid_csv",
        /// failed: too many rows.
        TooManyRows => "too_many_rows",
        /// failed: the file is empty.
        EmptyFile => "empty_file",
        /// failed: no email column was found.
        EmailColumnNotFound => "email_column_not_found",
        /// failed: the upload is missing.
        UploadMissing => "upload_missing",
        /// failed: internal processing mismatch.
        PipelineMismatch => "pipeline_mismatch",
        /// failed: results are missing.
        MissingResults => "missing_results",
        /// failed: internal error.
        InternalError => "internal_error",
        /// ready: not enough credits to start.
        InsufficientCredits => "insufficient_credits",
        /// ready: no capacity right now.
        UpstreamCapacity => "upstream_capacity",
        /// ready: the account is suspended.
        AccountSuspended => "account_suspended",
        /// ready: billing hold.
        BillingHold => "billing_hold",
        /// ready: the key is no longer valid.
        InvalidKey => "invalid_key",
        /// ready: the key no longer has the `bulk` scope.
        ForbiddenScope => "forbidden_scope",
        /// ready: the job would take the key over its daily credit cap.
        KeyDailyCap => "key_daily_cap",
        /// ready: the upload is too old to start.
        UploadExpired => "upload_expired",
    }
}

open_enum! {
    /// The state of the service or one of its components.
    ComponentState {
        /// Working normally.
        Operational => "operational",
        /// Working with reduced performance.
        Degraded => "degraded",
        /// Not working.
        Outage => "outage",
    }
}

open_enum! {
    /// How `GET /v1/usage` groups its items.
    GroupBy {
        /// One item per day (default).
        Day => "day",
        /// One item per API key.
        Key => "key",
    }
}

open_enum! {
    /// The type of a webhook event.
    WebhookEventType {
        /// A bulk job completed.
        BulkCompleted => "bulk.completed",
        /// A bulk job failed.
        BulkFailed => "bulk.failed",
        /// The balance fell under the threshold.
        CreditsLow => "credits.low",
        /// Credits expire soon.
        CreditsExpiring => "credits.expiring",
        /// "Send test" in the dashboard.
        WebhookTest => "webhook.test",
    }
}
