//! A synchronous client (feature `blocking`). It runs the async [`crate::Client`] on its own single-threaded Tokio
//! runtime, so do not call it from inside an async runtime (use the async client there).
//!
//! ```no_run
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let client = email_validation::blocking::Client::new(std::env::var("EV_API_KEY")?)?;
//!     let result = client.validate("accepted@sandbox.email-validation.org")?;
//!     println!("{} {}", result.status, result.reason);
//!     Ok(())
//! }
//! ```

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::bulk::{BulkCreateOptions, BulkInput, ResultsOptions, WaitOptions};
use crate::client::{UsageParams, ValidateOptions};
use crate::error::{ConfigError, Error};
use crate::models::{BulkJob, Credits, ServiceStatus, UsageResponse, ValidationResult};

/// The synchronous client: same methods as [`crate::Client`], without `.await`. Its [`Bulk`] has no
/// `results_stream` (use `download` or `results`) and no `get_json` (use `get`).
#[derive(Clone)]
pub struct Client {
    inner: crate::Client,
    runtime: Arc<tokio::runtime::Runtime>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("blocking::Client").field("inner", &self.inner).finish()
    }
}

impl Client {
    /// A client with the default options.
    pub fn new(api_key: impl Into<String>) -> Result<Self, ConfigError> {
        Self::from_async(crate::Client::builder(api_key))
    }

    /// Wraps a configured builder: `blocking::Client::from_async(email_validation::Client::builder(key).max_retries(3))`.
    pub fn from_async(builder: crate::ClientBuilder) -> Result<Self, ConfigError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ConfigError::new("The runtime for the blocking client could not be created."))?;
        // Build inside the runtime: the default transport needs it.
        let inner = runtime.block_on(async { builder.build() })?;
        Ok(Self {
            inner,
            runtime: Arc::new(runtime),
        })
    }

    /// See [`crate::Client::with_timeout`]: a copy with another per-attempt timeout, sharing the transport and the
    /// runtime.
    pub fn with_timeout(&self, timeout: Duration) -> Result<Self, ConfigError> {
        Ok(Self {
            inner: self.inner.with_timeout(timeout)?,
            runtime: Arc::clone(&self.runtime),
        })
    }

    /// See [`crate::Client::validate`].
    pub fn validate(&self, email: &str) -> Result<ValidationResult, Error> {
        self.runtime.block_on(self.inner.validate(email))
    }

    /// See [`crate::Client::validate_with`].
    pub fn validate_with(&self, email: &str, options: ValidateOptions) -> Result<ValidationResult, Error> {
        self.runtime.block_on(self.inner.validate_with(email, options))
    }

    /// See [`crate::Client::credits`].
    pub fn credits(&self) -> Result<Credits, Error> {
        self.runtime.block_on(self.inner.credits())
    }

    /// See [`crate::Client::usage`].
    pub fn usage(&self, params: UsageParams) -> Result<UsageResponse, Error> {
        self.runtime.block_on(self.inner.usage(params))
    }

    /// See [`crate::Client::status`].
    pub fn status(&self) -> Result<ServiceStatus, Error> {
        self.runtime.block_on(self.inner.status())
    }

    /// Bulk jobs.
    pub fn bulk(&self) -> Bulk<'_> {
        Bulk { client: self }
    }
}

/// Synchronous bulk job operations, from [`Client::bulk`].
#[derive(Clone, Copy, Debug)]
pub struct Bulk<'c> {
    client: &'c Client,
}

impl Bulk<'_> {
    fn run<T>(&self, fut: impl std::future::Future<Output = T>) -> T {
        self.client.runtime.block_on(fut)
    }

    /// See [`crate::Bulk::create`].
    pub fn create(&self, input: BulkInput, options: BulkCreateOptions) -> Result<BulkJob, Error> {
        self.run(self.client.inner.bulk().create(input, options))
    }

    /// See [`crate::Bulk::get`].
    pub fn get(&self, job_id: &str) -> Result<BulkJob, Error> {
        self.run(self.client.inner.bulk().get(job_id))
    }

    /// See [`crate::Bulk::start`].
    pub fn start(&self, job_id: &str) -> Result<BulkJob, Error> {
        self.run(self.client.inner.bulk().start(job_id))
    }

    /// See [`crate::Bulk::cancel`].
    pub fn cancel(&self, job_id: &str) -> Result<BulkJob, Error> {
        self.run(self.client.inner.bulk().cancel(job_id))
    }

    /// See [`crate::Bulk::results`].
    pub fn results(&self, job_id: &str, options: ResultsOptions) -> Result<Vec<u8>, Error> {
        self.run(self.client.inner.bulk().results(job_id, options))
    }

    /// See [`crate::Bulk::download`].
    pub fn download(
        &self,
        job_id: &str,
        path: impl AsRef<Path>,
        options: ResultsOptions,
        resume: bool,
    ) -> Result<u64, Error> {
        self.run(self.client.inner.bulk().download(job_id, path, options, resume))
    }

    /// See [`crate::Bulk::wait`].
    pub fn wait(&self, job_id: &str, options: WaitOptions<'_>) -> Result<BulkJob, Error> {
        self.run(self.client.inner.bulk().wait(job_id, options))
    }
}
