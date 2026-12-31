# Changelog

All notable changes to the Rust SDK are listed here. The SDK follows [Semantic Versioning](https://semver.org): a new
vocabulary value, option or operation is a minor release; a removed or renamed public item is a major one.

## [1.2.2] - 2026-12-31

### Security

- Security fixes. Please update to 1.2.2.

## [1.2.1] - 2026-12-30

### Fixed

- The README's example of a check looks at the action before the status. Before, it called a known spam trap or
  frequent complainer (`valid` with the action `remove`) deliverable. Only the version number changes in the code.

## [1.2.0] - 2026-12-28

### Added

- The reason `unspecified` (`Reason::Unspecified`): an `invalid` address whose exact cause is not known. Its action is
  `remove`, as for every other `invalid`.
- `bulk().create` (async and blocking) sends an `Idempotency-Key`, the same on every attempt of one call, so a list sent
  again after a lost answer makes one job and is charged once. It is now retried after a network failure or a timeout,
  and after a `409` with `Retry-After` (the first upload is still being stored). `BulkCreateOptions::idempotency_key`
  sets your own key, for a program that may run twice.

### Changed

- The manifest requires serde_json 1.0.157 or later (was any 1.x). Cargo updates an older one in your `Cargo.lock` by
  itself, within serde_json 1.

### Fixed

- Security fixes. Please update to 1.2.0.
- `validate`, `bulk().start` and `bulk().cancel` are sent again after a `429` or `503` only when the answer is the API's
  own. The error page of a proxy or gateway in between does not say whether the API got the request, and a check sent
  twice is charged twice: the call now ends with the error. Reads, and `bulk().create` with its key, are sent again as
  before.
- Results are taken only from an answer that says `text/csv`. When something in between answers with a web page (a
  company proxy, the sign-in page of a hotel network), the call ends with an error that names the status and the type.
  Before, that page was handed over as the results, and a download replaced an older file with it. If you put an HTTP
  client of your own into the SDK, it has to pass the answer's `Content-Type` on: without it, results are refused.

### Security

- Security fixes. Please update to 1.2.0.

## [1.1.1] - not released separately (included in 1.2.0)

Bug fixes, and one stricter check: the base URL must be `https://` (plain `http://` only to `localhost`, `127.0.0.1` or
`[::1]`) and must name a host, so a mistyped one fails when the client is created. The crate now needs reqwest 0.12.23
or later.

### Changed

- `base_url` must be an `https://` URL; plain `http://` is accepted only for `localhost`, `127.0.0.1` and `[::1]` (local
  testing). Any other `http://` base URL is now refused when the client is created.
- The built-in transport turns reqwest's own retry policy off (`.retry(reqwest::retry::never())`), so only the client
  decides what is sent again. The manifest requires reqwest 0.12.23 or later (the first with `reqwest::retry`).
- The manifest requires tokio 1.13.1 or later (was any 1.x). Cargo updates an older one in your `Cargo.lock` by itself,
  within tokio 1.
- Docs: the README and the doc comment give the validate `timeout` as 5 to 15 seconds with a service default of 10
  (since 2026-11-10); the 1.1.0 README still said 15. Nothing changes in the code: the SDK sends no `timeout` unless you
  pass one.
- Docs: a `bulk().create` that ends in a `timeout` or `connection_error`, or whose future is dropped (cancelled), may
  still have created the job (and, unless `start` was off, charged it). The README says to look for it under **Bulk
  lists** in the dashboard before uploading the list again. A webhook reaches only the job's own
  `webhook_endpoint_id(…)` endpoint, and only when the job ends.
- A list of addresses may take up to 32 seconds longer than `timeout`.
- `download` writes a `.part` file beside the path and moves it onto the path when complete. A second call downloads
  again.

### Fixed

- Reliability fixes for list runs. Please update.
- Fixes for list downloads. Please update to 1.2.0.
- Docs: the 1.1.0 README said that there is no idempotency header. That was wrong: the API takes an `Idempotency-Key`
  for a list.
- A `base_url` that names no host is now refused with a `ConfigError` from `build()` when the client is created, instead
  of creating a client whose every call fails. That covers `https:///v1` (`v1` is a path, not a host; `https://` and
  `https:///` were already refused). It also covers an authority with only a user info, a port or empty brackets
  (`https://user@/v1`, `https://:8443`, `https://[]`), `https://[::]`, a host of only dots, a bad percent escape, and a
  percent-encoded dot or space. A host with an ASCII space or control character is refused the same way, so a base URL
  read from an env file with a trailing newline now fails at construction.
- A `Retry-After` of more digits than a `u64` holds now counts as a very long wait, so the 429 or 503 is returned at
  once instead of being retried after a short backoff.
- Docs: the README's licence line no longer uses a relative link (crates.io could not resolve it), and "Blocking client"
  now says that the blocking client has no `get_json` (and no `results_stream`).

### Security

- Security fixes. Please update to 1.2.0.

## [1.1.0] - 2026-11-06

Hardening: one behaviour for retries, timeouts, errors, bulk transfers and webhooks across the official SDKs.

- Transfers are bounded by idle time, not in total: the default transport no longer sets reqwest's whole-request
  timeout, so a slow but progressing upload or download is never cut at 30 s. Each read of a results body waits at
  most the client timeout for data, whatever the transport (a custom transport whose body never yields used to hang);
  an upload attempt may take `timeout + size / 128 KiB/s`, plus `min(size, 4 MiB) / 128 KiB/s` (at most 32 s) for
  the send buffer to drain before the answer. JSON calls keep the hard per-attempt bound.
- `bulk().results()` reads the body through the stream: a failure part-way is no longer retried from byte 0.
- New: `Client::with_timeout` (the per-call `request_timeout`; also on `blocking::Client`) and `Client::timeout`.
- New: `bulk().download(job_id, path, options, resume)` streams the results into a file and resumes a partial one
  (also on `blocking::Bulk`).
- New: `BulkInput::from_path` and `BulkInput::from_reader`.
- New: `ErrorKind::InvalidArgument` (`InvalidArgumentError`) for arguments refused before sending: a bad results
  `filter` (empty list, `all` in a list, `risky`, retired or unknown names) and a download shape that cannot be
  resumed. Its source is a `ConfigError`, and `From<ConfigError> for Error` gives the same kind. (Before, a bad filter
  was `InvalidRequest`; a malformed job id still is.)
- Errors: the error envelope's `request_id` is used even when its code is one this version does not know.
- New: `bulk().get_json(job_id)`, the job exactly as the API sent it, including `counts` keys this version does not
  know. `PartialStatusCounts` keeps its 1.0 shape (five fields), so 1.0 struct literals and patterns still compile.
- Webhooks: header maps and pair lists with list values (`HashMap<String, Vec<String>>`, `[&str; N]`, …) through the
  new `HeaderLists` wrapper (`&HeaderLists(&map)`, values that are `HeaderValueList`s); maps and pairs with any
  `AsRef<str>` value work as in 1.0; signature entries separated by runs of spaces with one trailing `,` (headers joined
  with `, `); strict base64 (padding required) for secrets and signatures; any JSON object is an event (a missing
  `type` reads as empty) and any other body is `InvalidBody`.
- Tests: the dead-socket test (a `POST`/`DELETE` that reached a server which closed the connection is sent once),
  timeouts on the real transport, the blocking client, the download cases, and the new shared test cases.
- Tests: `tests/compat_1_0.rs` compiles and runs caller code written against 1.0.0.
- README in the shared shape, with a Privacy section and a compiled blocking example (the README doctests need
  `--all-features`; a build without the features skips them).

## 1.0.0 (2026-11-04)

First version, at parity with the JavaScript and Python SDKs 1.0.0 (API v1).

- `Client` (`Client::new`, `Client::builder`): `validate`, `validate_with`, `credits`, `usage`, `status`, and
  `bulk()` with `create`, `get`, `start`, `cancel`, `results`, `results_stream` and `wait`.
- Retries for 429 and 503 answers (every method, honouring `Retry-After`, except `key_daily_cap`) and for network
  failures of `GET` requests, with jittered exponential backoff; per-attempt timeout; redirects never followed.
- One `Error` type with `ErrorKind`, `status`, `code`, `message`, `request_id` and `retry_after`; `ConfigError` for
  refused client options.
- Typed models with open enums (`Other(raw)` for values this version does not know yet).
- Webhook verification (`verify_webhook`, `verify_webhook_with`, `sign_webhook`) for the Standard Webhooks scheme.
- Vocabulary constants, `sandbox_address`, `is_status`, `is_reason`.
- `Transport`, `Sleeper` and `Clock` seams; the default transport uses `reqwest` with rustls.
- Optional `blocking` feature with `blocking::Client`.
