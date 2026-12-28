//! Bulk jobs: create, get, start, cancel, download results, wait.

use std::fmt;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

// Tokio's clock: the same as `std::time::Instant` normally, and it follows `tokio::time::pause()` in tests.
use tokio::time::Instant;

use serde_json::json;

use crate::client::{Call, Client};
use crate::enums::Status;
use crate::error::{Error, ErrorKind};
use crate::models::BulkJob;
use crate::transport::{HttpResponse, Method, ResponseBody, TransportError};
use crate::util::{is_job_id, random_key};

const BAD_JOB_ID: &str = "Not a bulk job id (expected job_ followed by 22 letters and digits).";
const RANGE_REFUSED: &str = "This download cannot be fetched in parts: use filter \"all\" (or \"valid\", \
                             \"invalid\" or \"unknown\" alone with escape_formulas false) and columns \"original\" \
                             with a range.";
const DOWNLOAD_RANGE: &str = "download sets the range itself: leave ResultsOptions::range unset.";
const FILE_FAILED: &str = "The results file could not be opened or written.";
const MISMATCH: &str = "The partial download does not match the result file.";

/// The content type of an uploaded file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileContentType {
    /// `text/csv` (default): a CSV file; pick the column with [`BulkCreateOptions::column`].
    #[default]
    Csv,
    /// `text/plain`: one address per line.
    PlainText,
}

impl FileContentType {
    /// The MIME type sent as `Content-Type`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "text/csv",
            Self::PlainText => "text/plain",
        }
    }
}

/// What a bulk job checks: a list of addresses (sent as JSON) or a file (sent as the raw body).
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BulkInput {
    /// Up to 100,000 addresses (4 MB of JSON), sent as `{"emails": […]}`.
    Emails(Vec<String>),
    /// A CSV or text file of up to 100 MB, sent with its length.
    File {
        /// The file content.
        body: Vec<u8>,
        /// `text/csv` or `text/plain`.
        content_type: FileContentType,
    },
}

impl BulkInput {
    /// A list of addresses.
    pub fn emails<I, S>(emails: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Emails(emails.into_iter().map(Into::into).collect())
    }

    /// A CSV file.
    pub fn csv(body: impl Into<Vec<u8>>) -> Self {
        Self::file(body, FileContentType::Csv)
    }

    /// A text file with one address per line.
    pub fn text(body: impl Into<Vec<u8>>) -> Self {
        Self::file(body, FileContentType::PlainText)
    }

    /// A file with an explicit content type.
    pub fn file(body: impl Into<Vec<u8>>, content_type: FileContentType) -> Self {
        Self::File {
            body: body.into(),
            content_type,
        }
    }

    /// The file at `path`, read into memory once (it is sent with its length and re-sent from memory on a retry).
    pub fn from_path(path: impl AsRef<Path>, content_type: FileContentType) -> io::Result<Self> {
        Ok(Self::file(std::fs::read(path)?, content_type))
    }

    /// Everything `reader` yields, read to the end once (the API needs the length up front).
    pub fn from_reader(mut reader: impl Read, content_type: FileContentType) -> io::Result<Self> {
        let mut body = Vec::new();
        reader.read_to_end(&mut body)?;
        Ok(Self::file(body, content_type))
    }
}

impl fmt::Debug for BulkInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Addresses are personal data: show only sizes.
        match self {
            Self::Emails(emails) => write!(f, "BulkInput::Emails({} addresses)", emails.len()),
            Self::File { body, content_type } => {
                write!(f, "BulkInput::File({} bytes, {})", body.len(), content_type.as_str())
            }
        }
    }
}

/// Which column of a CSV holds the addresses: a 1-based index (1–512) or a header name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BulkColumn {
    /// 1-based column number.
    Index(u32),
    /// Header name.
    Name(String),
}

impl From<u32> for BulkColumn {
    fn from(index: u32) -> Self {
        Self::Index(index)
    }
}

impl From<&str> for BulkColumn {
    fn from(name: &str) -> Self {
        Self::Name(name.to_owned())
    }
}

impl From<String> for BulkColumn {
    fn from(name: String) -> Self {
        Self::Name(name)
    }
}

/// Options of [`Bulk::create`]. Unset fields are not sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BulkCreateOptions {
    /// The column with the addresses (CSV).
    pub column: Option<BulkColumn>,
    /// Whether the first row is a header.
    pub has_header: Option<bool>,
    /// `false` leaves the job in `ready` until [`Bulk::start`] (server default `true`).
    pub start: Option<bool>,
    /// A webhook endpoint notified when the job ends.
    pub webhook_endpoint_id: Option<String>,
    /// Your own `Idempotency-Key` for this list, 1 to 255 visible ASCII characters without spaces: use the same key for
    /// the same list, such as the SHA-256 of the file, and a second run of your program gets the first job instead of a
    /// second one. Unset, the call sends a new random key, which protects only its own retries.
    pub idempotency_key: Option<String>,
}

impl BulkCreateOptions {
    /// No options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `column`.
    pub fn column(mut self, column: impl Into<BulkColumn>) -> Self {
        self.column = Some(column.into());
        self
    }

    /// Sets `has_header`.
    pub fn has_header(mut self, has_header: bool) -> Self {
        self.has_header = Some(has_header);
        self
    }

    /// Sets `start`.
    pub fn start(mut self, start: bool) -> Self {
        self.start = Some(start);
        self
    }

    /// Sets `webhook_endpoint_id`.
    pub fn webhook_endpoint_id(mut self, id: impl Into<String>) -> Self {
        self.webhook_endpoint_id = Some(id.into());
        self
    }

    /// Sets `idempotency_key`.
    pub fn idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }
}

/// Which rows to download.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ResultsFilter {
    /// Every row.
    All,
    /// Rows with one of these statuses (joined with `,`).
    Statuses(Vec<Status>),
}

impl From<Status> for ResultsFilter {
    fn from(status: Status) -> Self {
        Self::Statuses(vec![status])
    }
}

impl From<Vec<Status>> for ResultsFilter {
    fn from(statuses: Vec<Status>) -> Self {
        Self::Statuses(statuses)
    }
}

impl ResultsFilter {
    fn to_query(&self) -> Result<String, Error> {
        match self {
            Self::All => Ok("all".to_owned()),
            Self::Statuses(statuses) => {
                if statuses.is_empty() || statuses.iter().any(|s| !s.is_known()) {
                    return Err(Error::argument(
                        "filter must be \"all\" or one or more of valid, invalid, catch_all, unknown, disposable.",
                    ));
                }
                Ok(statuses.iter().map(Status::as_str).collect::<Vec<_>>().join(","))
            }
        }
    }
}

/// The columns of the results file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResultColumns {
    /// The original columns plus the result columns (server default).
    #[default]
    Original,
    /// Only the address plus the result columns.
    EmailOnly,
}

impl ResultColumns {
    /// The API spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::EmailOnly => "email_only",
        }
    }
}

/// Options of [`Bulk::results`] and [`Bulk::results_stream`]. Unset fields are not sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResultsOptions {
    /// Rows to include (server default `all`).
    pub filter: Option<ResultsFilter>,
    /// Columns to include (server default `original`).
    pub columns: Option<ResultColumns>,
    /// Prefix cells that start with `=`, `+`, `-` or `@` so spreadsheets do not run them (server default `true`).
    pub escape_formulas: Option<bool>,
    /// A byte range such as `bytes=0-1048575`. The answer must be a `206` part, else the call fails.
    pub range: Option<String>,
}

impl ResultsOptions {
    /// No options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `filter`.
    pub fn filter(mut self, filter: impl Into<ResultsFilter>) -> Self {
        self.filter = Some(filter.into());
        self
    }

    /// Sets `columns`.
    pub fn columns(mut self, columns: ResultColumns) -> Self {
        self.columns = Some(columns);
        self
    }

    /// Sets `escape_formulas`.
    pub fn escape_formulas(mut self, escape: bool) -> Self {
        self.escape_formulas = Some(escape);
        self
    }

    /// Sets `range`.
    pub fn range(mut self, range: impl Into<String>) -> Self {
        self.range = Some(range.into());
        self
    }
}

/// The `on_progress` callback of [`WaitOptions`].
pub type ProgressCallback<'a> = Box<dyn FnMut(&BulkJob) + Send + 'a>;

/// Options of [`Bulk::wait`].
#[derive(Default)]
#[non_exhaustive]
pub struct WaitOptions<'a> {
    /// Time between polls (default 5 s, at least 1 s).
    pub interval: Option<Duration>,
    /// Give up after this long (default: never).
    pub timeout: Option<Duration>,
    /// Called with every polled job.
    pub on_progress: Option<ProgressCallback<'a>>,
}

impl<'a> WaitOptions<'a> {
    /// Defaults: poll every 5 s, no deadline.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `interval`.
    pub fn interval(mut self, interval: Duration) -> Self {
        self.interval = Some(interval);
        self
    }

    /// Sets `timeout`.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sets `on_progress`.
    pub fn on_progress(mut self, callback: impl FnMut(&BulkJob) + Send + 'a) -> Self {
        self.on_progress = Some(Box::new(callback));
        self
    }
}

impl fmt::Debug for WaitOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaitOptions")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

/// A results download read chunk by chunk. Dropping it closes the connection.
///
/// Each read waits at most the client timeout for data (ConnectionError `timeout`, whatever the transport); no deadline
/// runs between reads, so the caller may take its time with each chunk.
pub struct ResultsStream {
    status: u16,
    headers: Vec<(String, String)>,
    body: ResponseBody,
    idle: Duration,
    /// For a read failure's source ([`Client::transport_cause`]).
    client: Client,
}

impl ResultsStream {
    /// The HTTP status (`200`, or `206` for a range).
    pub fn status(&self) -> u16 {
        self.status
    }

    /// A response header (name in any case), e.g. `content-range`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The next chunk of CSV bytes, or `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let failed = match tokio::time::timeout(self.idle, self.body.chunk()).await {
            Ok(Ok(chunk)) => return Ok(chunk),
            Ok(Err(err)) => err,
            Err(elapsed) => TransportError::timeout().with_source(elapsed),
        };
        Err(stream_error(self.client.transport_cause(&failed)))
    }

    /// Reads the rest of the body.
    pub async fn bytes(mut self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }
}

impl fmt::Debug for ResultsStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResultsStream")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

fn stream_error(err: TransportError) -> Error {
    let (code, message) = if err.is_timeout() {
        ("timeout", "The request timed out.")
    } else {
        ("connection_error", "The API could not be reached.")
    };
    Error::new(ErrorKind::Connection, 0, code, message).with_source(err)
}

fn file_error(err: io::Error) -> Error {
    Error::refused(FILE_FAILED).with_source(err)
}

/// A shape the API serves in parts: filter `all` (or unset), or `valid`, `invalid` or `unknown` alone with
/// `escape_formulas` false; columns `original` (or unset). `catch_all` or `disposable` alone share one stored file
/// with each other, so the API answers them with the whole file, built on the fly.
fn resumable(options: &ResultsOptions) -> bool {
    let columns = matches!(options.columns, None | Some(ResultColumns::Original));
    let filter = match &options.filter {
        None | Some(ResultsFilter::All) => true,
        Some(ResultsFilter::Statuses(list)) => {
            options.escape_formulas == Some(false)
                && matches!(list.as_slice(), [Status::Valid | Status::Invalid | Status::Unknown])
        }
    };
    columns && filter
}

/// The shape key of a download, `<filter>-<columns>-<escaping>` (e.g. `valid+catch_all-original-escaped`): the same in
/// every official SDK, so a partial file is continued only with the options that wrote it.
fn shape_key(options: &ResultsOptions) -> Result<String, Error> {
    let filter = match &options.filter {
        // Checked like the request's own filter.
        Some(filter) => filter.to_query()?.replace(',', "+"),
        None => "all".to_owned(),
    };
    let columns = options.columns.unwrap_or_default().as_str();
    let escaping = if options.escape_formulas == Some(false) {
        "raw"
    } else {
        "escaped"
    };
    Ok(format!("{filter}-{columns}-{escaping}"))
}

/// `<path>.<job_id>.<shape>.part`, in the same folder as `path` (so the final move stays on one file system).
fn part_path(path: &Path, job_id: &str, shape: &str) -> Result<PathBuf, Error> {
    let Some(name) = path.file_name() else {
        return Err(file_error(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path has no file name",
        )));
    };
    let mut part = name.to_owned();
    part.push(format!(".{job_id}.{shape}.part"));
    Ok(path.with_file_name(part))
}

/// The part's own metadata before any request (a link is never followed), or `None` when there is none. Anything but
/// a regular file there (a symbolic link, a folder, a FIFO) is a file error: it is never written through or replaced.
fn part_meta(part: &Path) -> Result<Option<Metadata>, Error> {
    match std::fs::symlink_metadata(part) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some(meta)),
        Ok(_) => Err(file_error(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the partial file is not a regular file: remove it",
        ))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(file_error(err)),
    }
}

fn part_replaced() -> Error {
    file_error(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "the partial file was replaced during the download",
    ))
}

/// `O_NOFOLLOW`: an open of the part fails on a symbolic link instead of following it. The value is the platform's
/// own (the crate has no `libc` dependency); a part open through a link is tested to fail. Elsewhere it is 0, and the
/// exclusive create (which never follows a link) and the same-file checks stand alone.
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos",
    target_os = "watchos",
    target_os = "visionos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
const O_NOFOLLOW: i32 = 0x100;
#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64",
        target_arch = "m68k"
    )
))]
const O_NOFOLLOW: i32 = 0o100_000;
#[cfg(all(
    any(target_os = "linux", target_os = "android"),
    any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "riscv32",
        target_arch = "riscv64",
        target_arch = "loongarch64",
        target_arch = "s390x",
        target_arch = "mips",
        target_arch = "mips64",
        target_arch = "sparc",
        target_arch = "sparc64"
    )
))]
const O_NOFOLLOW: i32 = 0o400_000;
#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "m68k",
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "riscv32",
                target_arch = "riscv64",
                target_arch = "loongarch64",
                target_arch = "s390x",
                target_arch = "mips",
                target_arch = "mips64",
                target_arch = "sparc",
                target_arch = "sparc64"
            )
        )
    ))
))]
const O_NOFOLLOW: i32 = 0;

/// Open options for the part: never through a symbolic link (`O_NOFOLLOW` on Unix; on Windows the name is opened as
/// a reparse point, and while it is open it cannot be renamed or deleted), and a new part readable only by its owner.
fn part_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(O_NOFOLLOW).mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options
}

/// This user's id: a new pipe's owner, which is the process's effective user id (the standard library has no
/// `geteuid` without unsafe code). `None` when it cannot be read: then no partial file is continued.
#[cfg(unix)]
fn this_user() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    use std::sync::OnceLock;
    #[cfg(test)]
    if let Some(id) = part_tests::FAKE_USER.with(std::cell::Cell::get) {
        return Some(id);
    }
    static USER: OnceLock<Option<u32>> = OnceLock::new();
    *USER.get_or_init(|| {
        let (reader, _writer) = io::pipe().ok()?;
        let file = File::from(std::os::fd::OwnedFd::from(reader));
        file.metadata().ok().map(|meta| meta.uid())
    })
}

/// A part that may be continued: one name only (no other hard link), owned by this user. The standard library reads
/// neither on Windows: there the exclusive create and the checks on the open part stand in.
#[cfg(unix)]
fn continuable(meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1 && this_user() == Some(meta.uid())
}

#[cfg(not(unix))]
fn continuable(_meta: &Metadata) -> bool {
    true
}

/// Whether `now` is still the part `then` was: a regular file, and on Unix the same device and inode with one name.
#[cfg(unix)]
fn same_part(then: &Metadata, now: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    now.file_type().is_file() && now.dev() == then.dev() && now.ino() == then.ino() && now.nlink() == 1
}

#[cfg(not(unix))]
fn same_part(_then: &Metadata, now: &Metadata) -> bool {
    now.file_type().is_file()
}

/// Opens the checked part to append: never through a link, and only the very file checked before the request (the
/// same file, one name, the same length). A part an older version left readable by others is readable by its owner
/// only from now on.
fn open_part(part: &Path, checked: &Metadata) -> Result<(File, Metadata), Error> {
    let file = part_options().append(true).open(part).map_err(file_error)?;
    let meta = file.metadata().map_err(file_error)?;
    if !same_part(checked, &meta) || meta.len() != checked.len() {
        return Err(part_replaced());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(file_error)?;
    }
    Ok((file, meta))
}

/// Creates a new part of this call's own, readable by its owner only (`O_CREAT | O_EXCL`, which never follows a
/// link). With `replace`, whatever sits at its name is removed first (a link itself, never what it points to); the
/// exclusive create fails rather than open a name that came back.
fn create_part(part: &Path, replace: bool) -> Result<(File, Metadata), Error> {
    if replace {
        match std::fs::remove_file(part) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(file_error(err)),
            _ => {}
        }
    }
    let file = part_options().create_new(true).open(part).map_err(file_error)?;
    let meta = file.metadata().map_err(file_error)?;
    Ok((file, meta))
}

/// Before the move: the part is still the file this call wrote or checked (never a link), `length` bytes long.
fn check_part(part: &Path, opened: &Metadata, length: u64) -> Result<(), Error> {
    let now = std::fs::symlink_metadata(part).map_err(file_error)?;
    if same_part(opened, &now) && now.len() == length {
        Ok(())
    } else {
        Err(part_replaced())
    }
}

/// Ends a download's partial file on failure (an error, or the future dropped): it deletes a part file that cannot
/// be continued (a shape that is not resumable) or holds nothing; a resumable part keeps its bytes for the next call.
struct PartGuard<'a> {
    path: &'a Path,
    always: bool,
    armed: bool,
}

impl Drop for PartGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let empty = std::fs::symlink_metadata(self.path).is_ok_and(|meta| meta.is_file() && meta.len() == 0);
        if self.always || empty {
            std::fs::remove_file(self.path).ok();
        }
    }
}

/// The total of a `Content-Range: bytes <start>-<last>/<total>` whose start is `size`, else `None`.
fn continues(content_range: Option<&str>, size: u64) -> Option<u64> {
    let (span, total) = content_range?.strip_prefix("bytes ")?.split_once('/')?;
    let (start, last) = span.split_once('-')?;
    let number = |s: &str| {
        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse::<u64>().ok()
        } else {
            None
        }
    };
    let (start, last, total) = (number(start)?, number(last)?, number(total)?);
    (start == size && last >= start && total > last).then_some(total)
}

/// Settles the destination before any request: a symbolic link at `path` is resolved fully (every link), so the part
/// file sits beside the real file and the move replaces the link's target, never the link; a link that does not
/// resolve, or a folder, FIFO or device at the destination, is a file error.
fn destination(path: &Path) -> Result<PathBuf, Error> {
    let path = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(path).map_err(file_error)?,
        _ => path.to_path_buf(),
    };
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_dir() => Err(file_error(io::Error::new(
            io::ErrorKind::IsADirectory,
            "a folder is at the path",
        ))),
        Ok(meta) if !meta.is_file() => Err(file_error(not_a_file())),
        Ok(_) => Ok(path),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(err) => Err(file_error(err)),
    }
}

fn not_a_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "the path is not a regular file")
}

/// Copies the permission bits of a regular file at `path` onto the part just before the move, so a file the caller
/// restricted (e.g. `0600`) stays restricted.
#[cfg(unix)]
fn keep_mode(part: &Path, path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            let mode = meta.permissions().mode() & 0o7777;
            std::fs::set_permissions(part, std::fs::Permissions::from_mode(mode)).map_err(file_error)
        }
        Ok(_) => Err(file_error(not_a_file())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(file_error(err)),
    }
}

/// Windows has no POSIX permission bits: the file gets default permissions.
#[cfg(not(unix))]
fn keep_mode(_part: &Path, _path: &Path) -> Result<(), Error> {
    Ok(())
}

/// Error D: an answer that does not continue the partial file.
fn mismatch(status: u16, request_id: Option<String>) -> Error {
    Error::new(ErrorKind::EmailValidation, status, "unexpected_response", MISMATCH).with_request_id(request_id)
}

fn check_job_id(id: &str) -> Result<&str, Error> {
    if is_job_id(id) {
        Ok(id)
    } else {
        Err(Error::refused(BAD_JOB_ID))
    }
}

/// The caller's `Idempotency-Key`, checked (a line break would add a header), or a new random one.
fn list_key(given: Option<String>) -> Result<String, Error> {
    match given {
        None => Ok(random_key()),
        Some(key) if (1..=255).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic()) => Ok(key),
        Some(_) => Err(Error::argument(
            "idempotency_key must be 1 to 255 visible ASCII characters without spaces.",
        )),
    }
}

/// Bulk job operations, from [`Client::bulk`]. Needs a key with the `bulk` scope.
#[derive(Clone, Copy, Debug)]
pub struct Bulk<'c> {
    client: &'c Client,
}

impl<'c> Bulk<'c> {
    pub(crate) fn new(client: &'c Client) -> Self {
        Self { client }
    }

    /// Creates a job (`POST /v1/bulk`, HTTP 202) from a list of addresses or a file. It sends an `Idempotency-Key`, the
    /// same on every attempt of the call, so a list sent again after a lost answer makes no second job.
    pub async fn create(&self, input: BulkInput, options: BulkCreateOptions) -> Result<BulkJob, Error> {
        let mut call = Call::new(Method::Post, "/v1/bulk")
            .query(
                "column",
                options.column.map(|c| match c {
                    BulkColumn::Index(i) => i.to_string(),
                    BulkColumn::Name(name) => name,
                }),
            )
            .query("has_header", options.has_header.map(|b| b.to_string()))
            .query("start", options.start.map(|b| b.to_string()))
            .query("webhook_endpoint_id", options.webhook_endpoint_id);
        call.idempotency_key = Some(list_key(options.idempotency_key)?);
        call = match input {
            BulkInput::Emails(emails) => call.json(&json!({ "emails": emails })),
            BulkInput::File { body, content_type } => {
                call.body = Some((Arc::from(body), content_type.as_str()));
                call.upload = true;
                call
            }
        };
        self.client.json(call).await
    }

    /// Reads a job (`GET /v1/bulk/{id}`).
    pub async fn get(&self, job_id: &str) -> Result<BulkJob, Error> {
        let id = check_job_id(job_id)?;
        self.client.json(Call::new(Method::Get, format!("/v1/bulk/{id}"))).await
    }

    /// The job exactly as the API sent it (`GET /v1/bulk/{id}`), as JSON: every field and every `counts` key, also
    /// those this SDK version does not know yet (a new status in `counts`, which [`crate::PartialStatusCounts`] does not
    /// keep). Same request, retries and errors as [`Bulk::get`]. Since 1.1.0.
    pub async fn get_json(&self, job_id: &str) -> Result<serde_json::Value, Error> {
        let id = check_job_id(job_id)?;
        self.client.json(Call::new(Method::Get, format!("/v1/bulk/{id}"))).await
    }

    /// Starts a job waiting in `ready` (`POST /v1/bulk/{id}/start`); credits are held now.
    pub async fn start(&self, job_id: &str) -> Result<BulkJob, Error> {
        let id = check_job_id(job_id)?;
        self.client
            .json(Call::new(Method::Post, format!("/v1/bulk/{id}/start")))
            .await
    }

    /// Cancels a job (`DELETE /v1/bulk/{id}`); unused credits are returned.
    pub async fn cancel(&self, job_id: &str) -> Result<BulkJob, Error> {
        let id = check_job_id(job_id)?;
        self.client
            .json(Call::new(Method::Delete, format!("/v1/bulk/{id}")))
            .await
    }

    fn results_call(job_id: &str, options: &ResultsOptions) -> Result<Call, Error> {
        let id = check_job_id(job_id)?;
        let filter = options.filter.as_ref().map(ResultsFilter::to_query).transpose()?;
        let mut call = Call::new(Method::Get, format!("/v1/bulk/{id}/results"))
            .query("filter", filter)
            .query("columns", options.columns.map(|c| c.as_str().to_owned()))
            .query("escape_formulas", options.escape_formulas.map(|b| b.to_string()));
        call.accept = crate::client::CSV;
        call.range = options.range.clone();
        Ok(call)
    }

    fn check_range(&self, options: &ResultsOptions, response: HttpResponse) -> Result<HttpResponse, Error> {
        if options.range.is_some() && response.status != 206 {
            let request_id = self.client.request_id(&response);
            let status = response.status;
            drop(response); // discard the whole file
            return Err(
                Error::new(ErrorKind::InvalidRequest, status, "invalid_request", RANGE_REFUSED)
                    .with_request_id(request_id),
            );
        }
        Ok(response)
    }

    fn stream(&self, response: HttpResponse) -> ResultsStream {
        ResultsStream {
            status: response.status,
            headers: response.headers,
            body: response.body,
            idle: self.client.timeout(),
            client: self.client.clone(),
        }
    }

    /// Downloads the results CSV as a stream (`GET /v1/bulk/{id}/results`). Use it for large files. The client
    /// timeout bounds the wait for the answer and then each read (an idle timeout), never the whole download. Failures
    /// before the answer follow the retry rules; a failure while reading the body is not retried.
    pub async fn results_stream(&self, job_id: &str, options: ResultsOptions) -> Result<ResultsStream, Error> {
        let call = Self::results_call(job_id, &options)?;
        // With a range the status is checked before reading: a refused part is the whole file, closed unread.
        let response = self.check_range(&options, self.client.send(&call, false).await?)?;
        Ok(self.stream(response))
    }

    /// Downloads the whole results CSV into memory (bytes unchanged, UTF-8). Same timeouts as
    /// [`Bulk::results_stream`]; for large files prefer [`Bulk::download`] or the stream.
    pub async fn results(&self, job_id: &str, options: ResultsOptions) -> Result<Vec<u8>, Error> {
        self.results_stream(job_id, options).await?.bytes().await
    }

    /// Streams the results CSV into the file at `path` (never holding it whole in memory) and returns the file's
    /// length in bytes.
    ///
    /// The download goes into `<path>.<job id>.<shape>.part` beside `path` (the shape is `<filter>-<columns>-<escaping>`,
    /// e.g. `results.csv.job_7Hq2LmX9cV4bN8tR1zK6wD.all-original-escaped.part`) and is moved onto `path` when complete,
    /// replacing a file already there only then; a failed or cancelled call leaves `path` as it was. With `resume`, the
    /// call continues this job's own partial file of the same options (`Range: bytes=<size>-`), never the file at
    /// `path`, so the same path can be reused across jobs; a second call after success downloads the whole file again.
    /// A failure while writing or reading keeps the bytes received in the partial file, so the next call resumes.
    /// Only filter `all` (or `valid`, `invalid` or `unknown` alone with `escape_formulas(false)`) with columns `original`
    /// can resume; other options always download from byte 0, and their partial file is deleted on failure (best effort,
    /// also when the future is dropped). Without `resume` the partial file starts over. Run one download per destination
    /// at a time.
    ///
    /// A symbolic link at `path` is followed (its target is replaced, the partial file sits beside it), and a file at
    /// `path` keeps its permission bits (not on Windows). A folder or other non-file at `path` is refused before any
    /// request. The partial file is readable only by its owner (so is a new file at `path`), and a symbolic link or
    /// other non-file at its name is refused before any request.
    ///
    /// A part that does not continue the partial file is an EmailValidationError (`unexpected_response`); the same call
    /// fails the same way again, so call again with `resume` false to start over. A path that cannot be opened or
    /// written (a missing folder, a folder, FIFO or device at `path`, a link that does not resolve) is an
    /// InvalidRequestError (status 0) with the I/O error as its source.
    ///
    /// Writes use `std::fs` (no extra runtime feature); each write is one chunk of the answer.
    pub async fn download(
        &self,
        job_id: &str,
        path: impl AsRef<Path>,
        options: ResultsOptions,
        resume: bool,
    ) -> Result<u64, Error> {
        let path = path.as_ref();
        let id = check_job_id(job_id)?;
        if options.range.is_some() {
            return Err(Error::argument(DOWNLOAD_RANGE));
        }
        let shape = shape_key(&options)?;
        let resumable = resumable(&options);
        let path = &destination(path)?;
        let part = part_path(path, id, &shape)?;
        // Before any request: a link or other non-file at the part's name is a file error.
        let found = part_meta(&part)?;
        let size = match &found {
            Some(meta) if resume && resumable && meta.len() > 0 && continuable(meta) => meta.len(),
            _ => 0,
        };
        // Opened before the request (a bad path sends nothing); a part that is not continued is replaced only once the
        // answer is there. Declared after the guard so the file is closed before the guard may delete it.
        let mut guard = PartGuard {
            path: &part,
            always: !resumable,
            armed: true,
        };
        let opened = match &found {
            Some(meta) if size > 0 => Some(open_part(&part, meta)?),
            Some(_) => None,
            None => Some(create_part(&part, false)?),
        };
        let (length, meta) = match opened {
            None => {
                let stream = self.results_stream(job_id, options).await?;
                let (mut file, meta) = create_part(&part, true)?;
                (write_stream(stream, &mut file).await?, meta)
            }
            Some((mut file, meta)) if size == 0 => {
                let stream = self.results_stream(job_id, options).await?;
                (write_stream(stream, &mut file).await?, meta)
            }
            Some((mut file, meta)) => {
                let ranged = ResultsOptions {
                    range: Some(format!("bytes={size}-")),
                    ..options
                };
                let call = Self::results_call(job_id, &ranged)?;
                let response = self.client.send_passing(&call, false, Some(416)).await?;
                match response.status {
                    416 if response.header("content-range") == Some(format!("bytes */{size}").as_str()) => (size, meta),
                    416 => {
                        drop(file);
                        std::fs::remove_file(&part).ok();
                        return Err(self.client.to_error(response));
                    }
                    206 => {
                        let request_id = self.client.request_id(&response);
                        // Checked before reading: a part that does not continue the file is closed unread.
                        let Some(total) = continues(response.header("content-range"), size) else {
                            return Err(mismatch(206, request_id));
                        };
                        let length = size + write_stream(self.stream(response), &mut file).await?;
                        if length != total {
                            return Err(mismatch(206, request_id));
                        }
                        (length, meta)
                    }
                    // The whole file (the API cannot serve this one in parts): a new part, nothing appended.
                    _ => {
                        let stream = self.stream(response);
                        drop(file);
                        let (mut file, meta) = create_part(&part, true)?;
                        (write_stream(stream, &mut file).await?, meta)
                    }
                }
            }
        };
        check_part(&part, &meta, length)?;
        keep_mode(&part, path)?;
        std::fs::rename(&part, path).map_err(file_error)?;
        guard.armed = false;
        Ok(length)
    }

    /// Polls a job until it is completed, failed, cancelled or expired, or `ready` with an `error_code` (it could not
    /// start, e.g. `insufficient_credits`: buy credits, then call [`Bulk::start`]). Check `job.status` before
    /// downloading results. A job created with `start = false` waits in `ready` until you call `start`, so call
    /// `start` before `wait`.
    pub async fn wait(&self, job_id: &str, options: WaitOptions<'_>) -> Result<BulkJob, Error> {
        let WaitOptions {
            interval,
            timeout,
            mut on_progress,
        } = options;
        let interval = interval.unwrap_or(Duration::from_secs(5)).max(Duration::from_secs(1));
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            let job = self.get(job_id).await?;
            if let Some(callback) = on_progress.as_mut() {
                callback(&job);
            }
            if job.is_terminal() || job.is_stuck_ready() {
                return Ok(job);
            }
            if deadline.is_some_and(|d| Instant::now() + interval > d) {
                // the status only when it is one of ours: the answer could quote the key
                let state = if job.status.is_known() {
                    job.status.as_str()
                } else {
                    "in an unknown state"
                };
                return Err(Error::new(
                    ErrorKind::Connection,
                    0,
                    "timeout",
                    format!("Bulk job {job_id} is still {state}."),
                ));
            }
            self.client.sleep(interval).await;
        }
    }
}

/// Writes every chunk of `stream` to `file`; returns the bytes written.
async fn write_stream(mut stream: ResultsStream, file: &mut File) -> Result<u64, Error> {
    let mut written = 0u64;
    while let Some(chunk) = stream.chunk().await? {
        file.write_all(&chunk).map_err(file_error)?;
        written += chunk.len() as u64;
    }
    file.flush().map_err(file_error)?;
    Ok(written)
}

/// Compile-time check that the futures are `Send` (usable with `tokio::spawn`).
#[allow(dead_code)]
fn _assert_send(client: &Client) {
    fn is_send<T: Send>(_: T) {}
    is_send(client.validate("a"));
    is_send(client.bulk().wait("a", WaitOptions::new()));
    is_send(client.bulk().results_stream("a", ResultsOptions::new()));
    is_send(client.bulk().download("a", "results.csv", ResultsOptions::new(), true));
}

/// `bulk().download()`'s partial file, from inside the crate: another user's part (the user id is faked here; the
/// tests in `tests/download.rs` cover the rest).
#[cfg(all(test, unix))]
mod part_tests {
    use std::cell::Cell;
    use std::sync::Mutex;

    use super::*;
    use crate::transport::{BoxFuture, HttpRequest, Transport};

    thread_local! {
        /// The user id `this_user` reports on this thread (`None`: the real one).
        pub(super) static FAKE_USER: Cell<Option<u32>> = const { Cell::new(None) };
    }

    /// Answers every request with the whole file and records its `Range` header.
    struct WholeFile {
        body: Vec<u8>,
        ranges: Arc<Mutex<Vec<Option<String>>>>,
    }

    impl Transport for WholeFile {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
            let range = request
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("range"))
                .map(|(_, value)| value.clone());
            self.ranges.lock().unwrap().push(range);
            let body = self.body.clone();
            Box::pin(async move {
                Ok(HttpResponse::new(
                    200,
                    vec![("content-type".into(), "text/csv".into())],
                    body,
                ))
            })
        }
    }

    /// The part's own opens (append and exclusive create) fail on a symbolic link: `O_NOFOLLOW` is this platform's.
    #[test]
    fn the_part_is_never_opened_through_a_link() {
        let dir = std::env::temp_dir().join(format!("ev-part-nofollow-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.txt");
        std::fs::write(&target, b"not ours").unwrap();
        let link = dir.join("link.part");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        const { assert!(O_NOFOLLOW != 0) };
        assert!(part_options().append(true).open(&link).is_err());
        assert!(part_options().create_new(true).open(&link).is_err());
        assert!(
            OpenOptions::new().append(true).open(&link).is_ok(),
            "a plain open follows the link"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"not ours");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_part_of_another_user_is_replaced_not_continued() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("ev-part-user-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("results.csv");
        let part = dir.join("results.csv.job_3Fv8QpL2xM7nC1rT9kW4yB.all-original-escaped.part");
        let body = b"email,ev_status\nsomeone@example.com,valid\n".to_vec();
        std::fs::write(&part, &body[..20]).unwrap();
        let owner = std::fs::metadata(&part).unwrap().uid();
        let ranges = Arc::default();
        let client = Client::builder("a-fake-key-for-unit-tests")
            .base_url("https://api.test")
            .transport(WholeFile {
                body: body.clone(),
                ranges: Arc::clone(&ranges),
            })
            .build()
            .unwrap();
        FAKE_USER.with(|user| user.set(Some(owner + 1)));
        let result = client
            .bulk()
            .download("job_3Fv8QpL2xM7nC1rT9kW4yB", &path, ResultsOptions::new(), true)
            .await;
        FAKE_USER.with(|user| user.set(None));
        assert_eq!(result.unwrap(), body.len() as u64);
        assert_eq!(*ranges.lock().unwrap(), [None], "not continued");
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(!part.exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
