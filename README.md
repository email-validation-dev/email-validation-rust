# email-validation.org Rust SDK

Official Rust client for the [email-validation.org](https://email-validation.org) API: validate single addresses, read
credits, usage and service status, run bulk jobs and verify webhook signatures. Async (`async fn` on Tokio), with an
optional blocking client. Runtime dependencies: `reqwest` (rustls, redirects disabled), `serde`, `serde_json`, `tokio`
(timers only), `hmac`, `sha2` and `base64`. Needs Rust 1.88 or later; tested on Rust 1.99.

Documentation: https://email-validation.org/docs/sdks/rust/

## Install

In a terminal (on Windows: PowerShell), make a new project, then add [Tokio](https://tokio.rs/), the async runtime
the examples use, and the SDK:

```bash
cargo new ev-quickstart
cd ev-quickstart
cargo add tokio --features "macros,rt-multi-thread"
cargo add email-validation-sdk
```

In an existing project, the same in `Cargo.toml`:

```toml
[dependencies]
email-validation-sdk = "1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The library is imported as `email_validation`. Features: `default-transport` (on by default: the built-in `reqwest`
transport) and `blocking` (adds `email_validation::blocking::Client`).

On Windows, Rust's default toolchain links with Microsoft's Visual Studio Build Tools (the MSVC compiler and linker):
install them with the **Desktop development with C++** workload before the first `cargo run` (`rustup` offers them
when it installs Rust). Without them, the build stops with `linker 'link.exe' not found`.

## Quick start

Replace everything in `src/main.rs` with:

```rust,no_run
use email_validation::Client;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::new(std::env::var("EV_API_KEY")?)?;
    let result = client.validate("accepted@sandbox.email-validation.org").await?;
    println!("{} {} {}", result.status, result.reason, result.action); // valid accepted send
    Ok(())
}
```

Create a key under [API keys](https://email-validation.org/app/api-keys/)
([quickstart step 1](https://email-validation.org/docs/quickstart/#key)). The code reads it from the `EV_API_KEY`
environment variable. In the same terminal, run the line for your system, paste the key and press Enter (the key does
not show). In Command Prompt (cmd.exe), run `set /p EV_API_KEY=` instead and paste the key: Command Prompt shows it as
you paste, so run `cls` afterwards to clear the screen.

```bash
# bash or zsh
read -rs EV_API_KEY && export EV_API_KEY
```

```powershell
# Windows PowerShell 5.1 and PowerShell 7 (this window only)
$env:EV_API_KEY = [Net.NetworkCredential]::new('', (Read-Host -AsSecureString)).Password
```

Then run it in the same terminal:
```bash
cargo run
```

`accepted@sandbox.email-validation.org` is a free test address: every `<reason>@sandbox.email-validation.org` answers
that reason without using a credit. Every result has one of five statuses: `valid`, `invalid`, `catch_all`, `unknown`
or `disposable`.

Keep the key on the server. Build the client once and share it: it is cheap to clone and safe to use from many tasks.

## Client options

```rust,no_run
use std::time::Duration;
use email_validation::Client;

fn build() -> Result<Client, email_validation::ConfigError> {
    Client::builder(std::env::var("EV_API_KEY").unwrap_or_default())
        .base_url("https://api.email-validation.org") // default; trailing "/" removed, must be https (http only to localhost)
        .timeout(Duration::from_secs(30))             // per attempt (default 30 s, must be > 0)
        .max_retries(2)                               // retries after the first attempt (default 2)
        .max_retry_wait(Duration::from_secs(10))      // longest single wait accepted (default 10 s)
        .build()
}
```

- `api_key`: required, visible ASCII characters only (no whitespace).
- `base_url`: default `https://api.email-validation.org`. For EU data residency (validated and stored in the EU) pass
  `.base_url(email_validation::EU_BASE_URL)` (`https://api-eu.email-validation.org`); see
  https://email-validation.org/docs/eu-data-residency/.
- `timeout`: per attempt, default 30 s. For JSON calls it bounds the whole attempt (connect, send, full answer; a
  `BulkInput::emails` list gets `min(size, 4 MiB) / 128 KiB/s` more for the send buffer to drain). For
  transfers (file uploads, results downloads) it is an idle timeout: a download fails only when no byte arrives for
  that long, and an upload may take `timeout + size / 128 KiB/s`, plus `min(size, 4 MiB) / 128 KiB/s` (at most 32 s)
  for the kernel's send buffer to drain before the answer (100 MB: about 14 minutes).
- Per call (`request_timeout`): `client.with_timeout(Duration::from_secs(5))?` is a cheap copy with another timeout
  that shares the transport, the retry settings, the sleeper and the clock.
- `max_retries` (default 2) and `max_retry_wait` (default 10 s): see
  [Retries, timeouts and cancellation](#retries-timeouts-and-cancellation).
- `transport`, `sleeper`, `clock`: see [Bring your own HTTP client](#bring-your-own-http-client).

`build()` returns a `ConfigError` for an empty key, a key with anything but visible ASCII characters, a base URL that is not `https://` (plain `http://` only to `localhost`, `127.0.0.1` or `[::1]`)
or a zero timeout.

## Validate an address

```rust,no_run
use email_validation::{Action, Client, Status, ValidateOptions};

async fn check(client: &Client) -> Result<(), email_validation::Error> {
    let options = ValidateOptions::new()
        .ip_address("203.0.113.7") // the sign-up IP, optional
        .timeout(10)               // seconds the service may spend, 5-15 (server default 10)
        .fresh(true);              // skip results reused from a recent check
    let result = client.validate_with("catch_all@sandbox.email-validation.org", options).await?;
    match (&result.action, &result.status) {
        // the action first: a known spam trap is `valid` too
        (Action::Remove, _) => println!("remove {}", result.email),
        (_, Status::Valid) => println!("deliverable"),
        _ => println!("{}: {}", result.status, result.reason),
    }
    println!("credits used: {}, request {}", result.credits_used, result.request_id);
    Ok(())
}
```

The validate `timeout` is the time the service may spend. The client `timeout` bounds each HTTP attempt and should stay
a few seconds above it.

Vocabulary fields are open enums: `Status`, `Reason`, `Action`, `SmtpProvider`, `BulkJobStatus`, `BulkJobErrorCode`,
`ComponentState`, `GroupBy` and `WebhookEventType`. A value this SDK version does not know yet decodes into
`Other(raw)` instead of failing, and unknown JSON fields are ignored. `Reason::status()` and `Reason::action()` give the
fixed status and action of a reason. `SmtpProvider::OtherProvider` is the API value `other`.

## Credits, usage and status

```rust,no_run
use email_validation::{Client, GroupBy, UsageParams};

async fn account(client: &Client) -> Result<(), email_validation::Error> {
    let credits = client.credits().await?;
    println!("balance {}, debt {}, pending {}", credits.balance, credits.debt, credits.pending);
    for lot in &credits.lots {
        println!("{} credits expire at {}", lot.remaining, lot.expires_at);
    }

    // days in the last 90 days (UTC)
    let usage = client
        .usage(UsageParams::new().from("2026-12-01").to("2026-12-20").group_by(GroupBy::Key))
        .await?;
    println!("used {}", usage.totals.credits_used);
    for key in usage.keys().unwrap_or_default() {
        println!("{:?} used {}", key.name, key.credits_used);
    }

    let status = client.status().await?; // no credits
    println!("service {}, api {}", status.status, status.components.api);
    Ok(())
}
```

`usage.items` is a `UsageItems` enum (`Days`, `Keys`); `days()` and `keys()` are typed accessors.

## Bulk jobs

Each block below creates exactly one job and follows that job's id: copy one of them, not several (every `create`
is a new job, and a job that starts uses credits).

```rust,no_run
use std::time::Duration;
use email_validation::{BulkCreateOptions, BulkInput, BulkJobStatus, Client, ResultsOptions, Status, WaitOptions};

async fn run(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    // A list (sent as JSON, up to 100,000 addresses)
    let job = client
        .bulk()
        .create(
            BulkInput::emails(["accepted@sandbox.email-validation.org", "no_mailbox@sandbox.email-validation.org"]),
            BulkCreateOptions::new(),
        )
        .await?;

    let job = client
        .bulk()
        .wait(
            &job.id,
            WaitOptions::new()
                .interval(Duration::from_secs(5))
                .timeout(Duration::from_secs(3600))
                .on_progress(|j| println!("{}: {} processed", j.status, j.processed)),
        )
        .await?;

    if job.status == BulkJobStatus::Completed {
        // Streamed into a file; called again after a failure, it resumes its own partial file.
        let path = format!("results-{}.csv", job.id); // one file per job
        let size = client.bulk().download(&job.id, &path, ResultsOptions::new(), true).await?;
        println!("{size} bytes");
        // Or in memory: only the valid rows.
        let valid = client.bulk().results(&job.id, ResultsOptions::new().filter(Status::Valid)).await?;
        println!("{} bytes of valid rows", valid.len());
    } else {
        // failed, cancelled or expired; or still ready: it could not start, e.g. insufficient_credits
        return Err(format!("job {}: {} ({:?})", job.id, job.status, job.error_code).into());
    }
    Ok(())
}
```

From a file instead of a list (then fetch the results as above):

```rust,no_run
use email_validation::{BulkCreateOptions, BulkInput, Client, FileContentType, WaitOptions};

async fn run(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    // A file (CSV or one address per line, up to 100 MB): from a path, a reader or bytes.
    let file = BulkInput::from_path("contacts.csv", FileContentType::Csv)?;
    let job = client
        .bulk()
        .create(file, BulkCreateOptions::new().column("email").has_header(true))
        .await?;
    let job = client.bulk().wait(&job.id, WaitOptions::new()).await?;
    println!("job ended as {}", job.status);
    Ok(())
}
```

This is your own list: the job starts by itself and spends credits, at most one for each address.

- Inputs: `BulkInput::emails`, `BulkInput::from_path(path, FileContentType)`,
  `BulkInput::from_reader(reader, FileContentType)` (read to the end once), `BulkInput::csv`, `BulkInput::text` or
  `BulkInput::file(bytes, FileContentType)`. Files are sent with their length (the API refuses chunked uploads) and the
  same bytes are re-sent on a retry.
- `BulkCreateOptions`: `column` (1-based index or header name), `has_header`, `start` (server default `true`),
  `webhook_endpoint_id`.
- Start, then wait: a job created with `start(false)` is analyzed first and then waits in `ready` until `start(id)`:
  call `start` once the job is `ready` (poll `get` while it is `analyzing`; a start before then answers `409`), then
  `wait`. `wait` returns when the job is `completed`, `failed`, `cancelled` or `expired`, or when it stays `ready` with
  an `error_code` (it could not start, e.g. `insufficient_credits`: buy credits, then call `start`). Check `job.status`
  before downloading results. The poll interval is at least 1 s (default 5 s); a `timeout` that would pass before the
  next poll gives a `Connection` error with code `timeout`.
- Results: `results` (the whole CSV in memory), `results_stream` (chunk by chunk) and `download` (into a file).
  `ResultsOptions`: `filter` (`ResultsFilter::All`, one `Status` or a non-empty `Vec<Status>`), `columns`
  (`ResultColumns::Original` or `EmailOnly`), `escape_formulas` (server default `true`) and `range`
  (e.g. `bytes=0-1048575`). When you request a byte range, the server must answer `206 Partial Content`; any other
  answer fails the call with `InvalidRequest` and its body is closed unread, so appended parts never duplicate data.
  That is what a shape the server cannot serve in parts gets (several statuses, `catch_all` or `disposable` alone,
  `email_only`, one status with formula escaping).
- `download(id, path, options, resume)` returns the file's length. It downloads into `<path>.<job id>.<shape>.part`
  beside `path` (e.g. `results.csv.job_7Hq2LmX9cV4bN8tR1zK6wD.all-original-escaped.part`; the shape names the filter,
  columns and formula escaping) and moves it onto `path` when complete. A file already at `path` is replaced only then,
  and left as it was if the call fails or is dropped. With `resume`, a call continues that job's own partial file of the
  same options, asking only for the missing bytes; it never resumes or returns the file at `path`, so the same path can
  be reused across jobs, and a second call after success downloads again. Resuming needs filter `all` (or a single
  status of `valid`, `invalid` or `unknown` with `escape_formulas(false)`) and columns `original`; other options always
  download from the start. Run one download per path at a time. A symbolic link at `path` is followed (its target is
  replaced), and the file keeps its permissions (not on Windows). A folder or other non-file at `path` is refused before
  any request. The partial file is readable only by its owner (so is a new file at `path`), and a symbolic link or
  other non-file at its name is refused before any request. A `206` answer that does not continue the partial file (`unexpected_response`) fails the same way on
  every call: call again with `resume` false to start over. Leftover `*.part` files of other jobs or options beside
  `path` can be deleted.
- A bad `filter` (an empty list, `all` inside a list, `risky`, a retired or unknown name) is an `InvalidArgument` error
  before any request. Job ids are checked locally (`job_` followed by 22 letters and digits) before any request.
- `job.counts` (`PartialStatusCounts`) holds the five statuses. A `counts` key this version does not know yet (a new
  status) does not fail decoding; `client.bulk().get_json(id)` returns the job exactly as the API sent it, with every
  key (for webhooks, `event.data`).

Large files can also be streamed:

```rust,no_run
use email_validation::{Client, ResultsOptions};

async fn stream(client: &Client, job_id: &str) -> Result<(), email_validation::Error> {
    let mut stream = client.bulk().results_stream(job_id, ResultsOptions::new()).await?;
    let mut size = 0;
    while let Some(chunk) = stream.chunk().await? {
        size += chunk.len(); // write the chunk somewhere here
    }
    println!("{size} bytes");
    Ok(())
}
```

## Handle errors

Every failed call returns `email_validation::Error`. Branch on `kind()` or `code()`, never on `message()`.

```rust,no_run
use email_validation::{Client, ErrorKind};

async fn handle(client: &Client) {
    match client.validate("accepted@sandbox.email-validation.org").await {
        Ok(result) => println!("{}", result.status),
        Err(err) => match err.kind() {
            ErrorKind::InsufficientCredits => println!("buy credits (nothing was charged)"),
            ErrorKind::RateLimit if err.code() == "key_daily_cap" => {
                println!("the key's daily cap is used: wait until 00:00 UTC or raise it")
            }
            ErrorKind::RateLimit => match err.retry_after() {
                Some(seconds) => println!("slow down, retry in {seconds} s"),
                None => println!("slow down; no Retry-After: wait a few seconds, then retry"),
            },
            ErrorKind::Connection => println!("no answer: {}", err.code()), // timeout or connection_error
            _ => println!("{err} (quote request {:?} to support)", err.request_id()),
        },
    }
}
```

| `ErrorKind` | When |
|---|---|
| `InvalidRequest` | 400, 411, 413, other 4xx, a malformed job id (status 0), a range answered without 206 |
| `Authentication` | 401 |
| `InsufficientCredits` | 402 (nothing charged) |
| `PermissionDenied` | 403 |
| `NotFound` | 404 |
| `Conflict` | 409 |
| `RateLimit` | 429 |
| `ServiceUnavailable` | 503 |
| `Server` | 500, other 5xx, any other non-2xx status such as a redirect (redirects are never followed) |
| `Connection` | no answer: `connection_error`, `timeout`; also the `wait` deadline (`timeout`) |
| `EmailValidation` | a 2xx answer that is not JSON (`unexpected_response`) |
| `InvalidArgument` | an argument refused before sending (status 0; its source is a `ConfigError`, as for a refused client option) |

Each error has `status()` (0 when no answer arrived), `code()` (an API code such as `insufficient_credits`, or
`connection_error`, `timeout`, `unexpected_response`), `message()`, `request_id()` (from the answer's error envelope,
else the `X-Request-Id` header) and `retry_after()` (whole seconds). `ErrorKind::name()` gives the canonical name
(`RateLimitError`, …) and `ERROR_CODE_INFO` lists every API code with its HTTP status and kind. The `Display` form
shows the kind, status, code and request id.

## Retries, timeouts and cancellation

- The API's `429` and `503` answers are never charged, so they are retried for every method, honouring `Retry-After`
  (seconds or an HTTP date), up to `max_retries` times, unless the wait would exceed `max_retry_wait`. `key_daily_cap`
  is not retried (it resets the next day).
- A `429` or `503` of something in between (a proxy, a gateway) does not say whether the API got the request: after it
  only a read, and a list with its `Idempotency-Key`, are sent again. A check sent twice could be charged twice.
  Starting a list again yourself is safe: a list that has begun is returned as it is and charged once, so do not cancel
  it because of such an answer.
- Results are taken only from an answer that says `text/csv`. A web page in its place (a company proxy, the sign-in page
  of a hotel network) is an error that names the status and the type, and an older results file stays as it was. If you
  put an HTTP client of your own into the SDK, it has to pass the answer's `Content-Type` on: without it, results are
  refused.
- Without `Retry-After` the wait is exponential with jitter: 0.25-0.5 s, then 0.5-1 s, 1-2 s, up to 4-8 s.
- A network failure or timeout is retried only for `GET` and `bulk().create`. A validation, start or cancel that got
  no answer is never sent again, because it may have reached the service and been charged or applied; the HTTP stack
  (hyper, under `reqwest`) never resends it by itself either, and the built-in client turns reqwest's own retry policy
  off (`reqwest::retry::never()`).
- Nothing else is retried (400-428, 500, 502, 504, …).
- `bulk().create` sends an `Idempotency-Key`, the same on every attempt of one call, so a list whose answer was lost
  is sent again and still makes one job, charged once. That key is random and ends with the call. **If your program
  may run twice** (a cron job, a queue, a restart), pass your own `BulkCreateOptions::idempotency_key`, the same for
  the same list, such as the SHA-256 of the file: within 24 hours the API answers with the first job, also when that
  one failed or was canceled. The API does not compare the content: another list of the same size under the same key
  gets the first job. The same key with another size, type or option is a `Conflict` error. A conflict with a
  `Retry-After` means the first upload is still being stored: look for its job before you send the list without that
  key.
- A `bulk().create` that still ends in a `Connection` error (`timeout` or `connection_error`), or whose future is
  dropped (cancelled), may still have created the job: the service can receive the whole list after the SDK stopped
  waiting, and unless you set `start(false)` that job runs and is charged. Call it again with the same key of your own.
  Without one, before you upload the list again, look for the job under **Bulk lists** in the dashboard (jobs created
  through the API are listed there too, as "Untitled list" with their upload time). A webhook cannot tell you: a job
  created through the API sends `bulk.completed` / `bulk.failed` only to the endpoint you passed as
  `webhook_endpoint_id(…)`, and only when the job ends.
- `timeout` bounds each attempt, not the whole call. JSON calls: the whole attempt (a list upload:
  `timeout + min(size, 4 MiB) / 128 KiB/s`). Transfers: idle time only (no byte
  sent or received for `timeout`), so a slow but progressing 100 MB download is never cut; an upload may take
  `timeout + size / 128 KiB/s + min(size, 4 MiB) / 128 KiB/s` (the last part lets the send buffer drain while the
  answer is awaited). A results stream waits at most `timeout` for each chunk and keeps no deadline while
  you handle a chunk; a read failure is a `Connection` error (`timeout` or `connection_error`) and is not retried once
  the body has started. `client.with_timeout(d)` changes the bound for the calls made through that copy.

Cancel a call by dropping its future, for example with `tokio::time::timeout` or `tokio::select!`. The request (or the
retry or poll wait, or the stream read) stops at once and nothing more is sent. Because the future is gone, no error
value is produced: the `aborted` code of the other SDKs never appears in Rust.

```rust,no_run
use std::time::Duration;
use email_validation::Client;

async fn bounded(client: &Client) {
    match tokio::time::timeout(Duration::from_secs(20), client.credits()).await {
        Ok(Ok(credits)) => println!("{}", credits.balance),
        Ok(Err(err)) => println!("{err}"),
        Err(_) => println!("cancelled after 20 s"),
    }
}
```

## Verify webhooks

```rust,no_run
use email_validation::{verify_webhook, WebhookHeaders, WebhookPayload};

/// `raw_body` is the request body exactly as received; `headers` can be an `http::HeaderMap` (axum, hyper, reqwest),
/// a `HashMap` or `BTreeMap` with string values, a list of `(name, value)` pairs, or such a map with `Vec<String>`
/// values wrapped in `email_validation::HeaderLists(&map)`.
fn on_delivery(raw_body: &[u8], headers: &impl WebhookHeaders, secret: &str) -> u16 {
    let event = match verify_webhook(raw_body, headers, secret) {
        Ok(event) => event,
        Err(err) => {
            eprintln!("refused: {err}");
            return 400;
        }
    };
    match event.payload() {
        Ok(WebhookPayload::BulkCompleted(data)) => println!("job {} completed", data.job_id),
        Ok(WebhookPayload::CreditsLow(data)) => println!("balance {}", data.balance),
        Ok(WebhookPayload::WebhookTest(_)) => println!("test delivery"),
        _ => println!("{} event", event.event_type),
    }
    200
}
```

- Pass the raw body, before any JSON parsing. Header names are case-insensitive. All values of one header (repeated
  pairs, names differing in case, list items) are joined with a space. Maps and pairs take any `AsRef<str>` value;
  for list values (`HashMap<String, Vec<String>>` and the like) pass `&HeaderLists(&map)`.
- Checks, in order: the `webhook-id`, `webhook-timestamp` and `webhook-signature` headers, a timestamp of 1-12 digits
  within the tolerance (`DEFAULT_WEBHOOK_TOLERANCE`, 300 s), the secret (`whsec_` followed by strict, padded base64),
  and an HMAC-SHA256 `v1` signature compared in constant time. Failures are `WebhookError` with a `WebhookErrorKind`.
  Any JSON object is returned as the event; another body is `InvalidBody`.
- `verify_webhook_with(body, headers, secret, VerifyOptions::new().tolerance(..).now(..))` sets the tolerance and
  the clock (tests). `sign_webhook(msg_id, timestamp, body, secret)` builds a signature to test your endpoint locally.
- Deduplicate on `webhook-id` (retries reuse it), answer with a 2xx quickly, and expect `webhook.test` events from
  "Send test" in the dashboard.

## Constants

`STATUSES`, `REASONS`, `REASONS_BY_STATUS`, `REASON_INFO`, `ACTIONS`, `SMTP_PROVIDERS`, `BULK_JOB_STATUSES`,
`TERMINAL_BULK_JOB_STATUSES`, `BULK_JOB_ERROR_CODES`, `ERROR_CODES`, `ERROR_CODE_INFO`, `CLIENT_ERROR_CODES`,
`WEBHOOK_EVENTS`, `DEFAULT_BASE_URL`, `EU_BASE_URL`, `SANDBOX_DOMAIN`, `DEFAULT_WEBHOOK_TOLERANCE`, `SDK_VERSION`,
`DEFAULT_TIMEOUT`, `DEFAULT_MAX_RETRIES`, `DEFAULT_MAX_RETRY_WAIT`, plus `is_status`, `is_reason` and
`sandbox_address(reason)`.

```rust
use email_validation::{is_reason, sandbox_address, Reason};

assert_eq!(sandbox_address(Reason::CatchAll), "catch_all@sandbox.email-validation.org");
assert!(is_reason("likely_typo"));
```

## Bring your own HTTP client

The client talks to the `Transport` trait: an `HttpRequest` in, an `HttpResponse` (status, lower-case headers, body)
or a `TransportError` (timeout or connection failure) out. Use it for tests, proxies or another HTTP library. A
transport must never follow redirects and never resend a request by itself. The client enforces its timeouts (the
attempt bound and the per-read idle bound) whatever the transport does. `ReqwestTransport::from_client` wraps your own
`reqwest::Client` (build it with `redirect(reqwest::redirect::Policy::none())` and `retry(reqwest::retry::never())`,
without a total `timeout`, which would cut long transfers, and without a retry layer, which could send a validation
or upload twice).

```rust,no_run
use email_validation::transport::{BoxFuture, HttpRequest, HttpResponse, Transport, TransportError};
use email_validation::Client;

struct Canned;

impl Transport for Canned {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        println!("{} {}", request.method, request.url); // Debug/Display never show the key or the body
        Box::pin(async {
            Ok(HttpResponse::new(200, vec![("content-type".into(), "application/json".into())], b"{}".to_vec()))
        })
    }
}

fn client() -> Client {
    Client::builder("test-key").transport(Canned).build().expect("valid options")
}
```

`ClientBuilder::sleeper` and `ClientBuilder::clock` replace the retry/poll wait and the clock used for `Retry-After`
dates (tests record waits without sleeping).

## Blocking client

With the `blocking` feature, `email_validation::blocking::Client` offers the same methods without `.await`, except
two: it has no `results_stream` (use `download` or `results`) and no `get_json` (use `get`; for a job exactly as the
API sent it, use the async client). It runs its own single-threaded runtime, so do not use it inside an async runtime.

```rust,no_run
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = email_validation::blocking::Client::new(std::env::var("EV_API_KEY")?)?;
    let result = client.validate("accepted@sandbox.email-validation.org")?;
    println!("{} {} {}", result.status, result.reason, result.action);
    Ok(())
}
```

## Privacy

The API key is sent only in the `Authorization` header. It never appears in a URL, in an error, or in the `Debug`
output of the client, its builder or a request (shown as `[redacted]` or hidden); request bodies (the checked
addresses) are not shown either, and `BulkInput`'s `Debug` shows only sizes. The SDK writes nothing to stdout or
stderr and has no telemetry.

## Licence

MIT, see `LICENSE`.
