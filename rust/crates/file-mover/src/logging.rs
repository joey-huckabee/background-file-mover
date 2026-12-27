//! Lossy diagnostic sinks, independent of transfer authority and lifetime guards.
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CAPACITY: usize = 1024;
const SHUTDOWN: Duration = Duration::from_millis(250);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Off,
    Error,
    Warn,
    Info,
    Debug,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Logging {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default = "bytes_default")]
    pub max_file_bytes: u64,
    #[serde(default = "files_default")]
    pub max_files: u32,
}
fn bytes_default() -> u64 {
    crate::config_options::LOG_BYTES.default
}
fn files_default() -> u32 {
    crate::config_options::LOG_FILES.default
}
impl Default for Logging {
    fn default() -> Self {
        Self {
            enabled: false,
            level: Level::Off,
            file: None,
            max_file_bytes: bytes_default(),
            max_files: files_default(),
        }
    }
}
impl Logging {
    pub fn active(&self) -> bool {
        self.enabled && self.level != Level::Off
    }
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if !crate::config_options::LOG_BYTES.accepts(self.max_file_bytes)
            || !crate::config_options::LOG_FILES.accepts(self.max_files)
            || self
                .max_file_bytes
                .checked_mul(u64::from(self.max_files))
                .is_none_or(|v| v > crate::config_options::LOG_TOTAL_BYTES)
        {
            return Err("invalid logging rotation budget");
        }
        if self.active() && self.file.is_none() {
            return Err("enabled logging requires an absolute file path");
        }
        if let Some(file) = &self.file
            && (!file.starts_with('/')
                || file.len() > 4095
                || file[1..].split('/').any(|p| {
                    p.is_empty()
                        || p == "."
                        || p == ".."
                        || p.contains('\\')
                        || p.chars().any(char::is_control)
                })
                || Path::new(file).file_name().is_none_or(|n| n.len() > 240)
                || file.len() + 5 > 4095
                || Path::new(file).parent() == Some(Path::new("/")))
        {
            return Err("invalid logging file path");
        }
        Ok(())
    }
    pub(crate) fn exclude(&self, scope: &str) -> Result<(), &'static str> {
        if let Some(file) = &self.file {
            let parent = Path::new(file).parent().ok_or("logging parent required")?;
            let scope = Path::new(scope);
            if parent.starts_with(scope) || scope.starts_with(parent) {
                return Err("logging parent overlaps protected scope");
            }
        }
        Ok(())
    }
    pub(crate) fn validate_config(&self, c: &crate::Config) -> Result<(), &'static str> {
        self.validate()?;
        if self.file.is_none() {
            return Ok(());
        }
        for scope in [&c.source_root, &c.destination_root] {
            self.exclude(scope)?;
        }
        self.exclude(
            Path::new(&c.state_database)
                .parent()
                .and_then(Path::to_str)
                .ok_or("state parent required")?,
        )?;
        let mut paths = Vec::new();
        if let Some(i) = &c.protected_ingress {
            paths.extend([i.producer_socket.as_str(), i.operator_socket.as_str()]);
        }
        if let Some(i) = &c.native_ingress {
            paths.push(i.operator_socket());
            paths.extend(i.credential_paths());
        }
        if let Some(i) = &c.admin_ingress {
            self.exclude(&i.account_directory)?;
            paths.extend(i.credential_paths());
        }
        for path in paths {
            self.exclude(
                Path::new(path)
                    .parent()
                    .and_then(Path::to_str)
                    .ok_or("private parent required")?,
            )?;
        }
        Ok(())
    }
}
/// Only construct from failure_diagnostic or an already validated worker
/// diagnostic, never an arbitrary Display/error/request/config string.
#[derive(Clone, Copy)]
pub(crate) struct Detail {
    bytes: [u8; 240],
    len: u8,
    errno: Option<i32>,
}
impl Detail {
    pub(crate) fn from_diagnostic(text: &str) -> Option<Self> {
        if text.is_empty() || !crate::diagnostic::valid(text) {
            return None;
        }
        let mut bytes = [0; 240];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        let errno = text.split_ascii_whitespace().find_map(|part| {
            part.strip_prefix("errno=")?
                .trim_end_matches(';')
                .parse::<i32>()
                .ok()
        });
        Some(Self {
            bytes,
            len: text.len() as u8,
            errno,
        })
    }
    pub(crate) fn error(error: &(dyn std::error::Error + 'static)) -> Self {
        // Store/OS errors may contain paths in their Display implementation.
        // Preserve a fixed class and numeric OS error, never that raw text.
        if let Some(error) = error.downcast_ref::<mover_store::StoreError>() {
            let (tag, errno) = match error {
                mover_store::StoreError::Io(e) => ("store_io_error", e.raw_os_error()),
                mover_store::StoreError::Sqlite(_) => ("store_sqlite_error", None),
                mover_store::StoreError::Protocol(_) => ("store_protocol", None),
                mover_store::StoreError::UnsupportedSchema => ("store_unsupported_schema", None),
                mover_store::StoreError::MigrationRequired => ("store_migration_required", None),
                mover_store::StoreError::UnsupportedIdentity => {
                    ("store_unsupported_identity", None)
                }
                mover_store::StoreError::UnsupportedSqliteConfiguration => {
                    ("store_unsupported_sqlite_configuration", None)
                }
                mover_store::StoreError::InvalidContext => ("store_invalid_context", None),
                mover_store::StoreError::CorruptState => ("store_corrupt_state", None),
                mover_store::StoreError::Quarantined => ("store_quarantined", None),
                mover_store::StoreError::AllocationRecoveryRequired => {
                    ("store_allocation_recovery_required", None)
                }
                mover_store::StoreError::SourceObjectFenced => ("store_source_object_fenced", None),
                mover_store::StoreError::SourceReserved => ("store_source_reserved", None),
                mover_store::StoreError::SourcePermitMissing => {
                    ("store_source_permit_missing", None)
                }
                mover_store::StoreError::SourceRootChanged => ("store_source_root_changed", None),
                mover_store::StoreError::SourceEnrollmentRequired => {
                    ("store_source_enrollment_required", None)
                }
                mover_store::StoreError::DestinationEnrollmentRequired => {
                    ("store_destination_enrollment_required", None)
                }
                mover_store::StoreError::DestinationBindingChanged => {
                    ("store_destination_binding_changed", None)
                }
                mover_store::StoreError::WorkerStopped => ("store_worker_stopped", None),
                mover_store::StoreError::AdmissionFull => ("store_admission_full", None),
                mover_store::StoreError::SourceSpaceLow => ("store_source_space_low", None),
                mover_store::StoreError::SourceSpaceUnavailable => {
                    ("store_source_space_unavailable", None)
                }
                mover_store::StoreError::SourceCustodyRefused => {
                    ("store_source_custody_refused", None)
                }
                mover_store::StoreError::NotFound => ("store_not_found", None),
                mover_store::StoreError::ReviewConflict => ("store_review_conflict", None),
                mover_store::StoreError::ActionConflict => ("store_action_conflict", None),
                mover_store::StoreError::AuditFull => ("store_audit_full", None),
                mover_store::StoreError::ReceiptCapacity => ("store_receipt_capacity", None),
                mover_store::StoreError::Cancelled => ("store_cancelled", None),
            };
            let mut detail = Self::from_diagnostic(tag).expect("constant diagnostic");
            detail.errno = errno;
            return detail;
        }
        if let Some(error) = error.downcast_ref::<std::io::Error>() {
            let mut detail = Self::from_diagnostic("io_error").expect("constant diagnostic");
            detail.errno = error.raw_os_error();
            return detail;
        }
        Self::from_diagnostic(&crate::diagnostic::describe(error))
            .expect("bounded native diagnostic")
    }
    fn text(&self) -> &str {
        // Construction admits printable ASCII only.
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("ASCII diagnostic")
    }
}
#[derive(Clone, Copy)]
struct Event {
    level: Level,
    code: &'static str,
    count: u64,
    job: Option<i64>,
    file: Option<usize>,
    detail: Option<Detail>,
}
impl Event {
    fn line(self, journal: bool) -> String {
        let prefix = if journal {
            match self.level {
                Level::Error => "<3>",
                Level::Warn => "<4>",
                Level::Info => "<6>",
                Level::Debug => "<7>",
                Level::Off => "",
            }
        } else {
            ""
        };
        let name = match self.level {
            Level::Off => "off",
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        };
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let detail = self.detail.map_or_else(String::new, |d| {
            format!(
                " operation={:?} errno={}",
                d.text(),
                d.errno.map_or_else(|| "-".into(), |n| n.to_string())
            )
        });
        format!(
            "{prefix}time={}.{:03} pid={} level={name} code={} count={} job={} file={}{detail}\n",
            time.as_secs(),
            time.subsec_millis(),
            std::process::id(),
            self.code,
            self.count,
            self.job.map_or_else(|| "-".into(), |n| n.to_string()),
            self.file.map_or_else(|| "-".into(), |n| n.to_string())
        )
    }
}
#[derive(Default)]
struct Counters {
    ready_pending: AtomicBool,
    dropped: AtomicU64,
    errors: AtomicU64,
    pending: AtomicU64,
    abandoned: AtomicU64,
    limiter: AtomicU64,
    coalesced: AtomicU64,
    evicted: AtomicU64,
}
#[derive(Clone)]
struct Sink {
    sender: mpsc::SyncSender<Event>,
    counters: Arc<Counters>,
}
impl Sink {
    fn send_ready(&self) {
        self.counters.pending.fetch_add(1, Ordering::Relaxed);
        self.counters.ready_pending.store(true, Ordering::Release);
    }
    fn send(&self, event: Event) {
        self.counters.pending.fetch_add(1, Ordering::Relaxed);
        if self.sender.try_send(event).is_err() {
            self.counters.pending.fetch_sub(1, Ordering::Relaxed);
            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
struct Dispatch {
    level: Level,
    active: AtomicBool,
    ready_sent: AtomicBool,
    stderr: Sink,
    file: Sink,
    limiter: Mutex<Vec<(&'static str, Option<i64>, Instant)>>,
}
impl Dispatch {
    fn emit(&self, level: Level, code: &'static str, job: Option<i64>, file: Option<usize>) {
        self.emit_detailed(level, code, job, file, None);
    }
    fn emit_detailed(
        &self,
        level: Level,
        code: &'static str,
        job: Option<i64>,
        file: Option<usize>,
        detail: Option<Detail>,
    ) {
        if level == Level::Off || level > self.level {
            return;
        }
        // Only constant event identifiers, never interpolated error/request data.
        if code.len() > 64
            || !code
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return;
        }
        // One fixed lifecycle receipt gets a reserved per-sink mailbox. Worker
        // debug contention or a full ordinary queue must not erase readiness.
        // Filtering still precedes this; filesystem failure remains fail-open.
        if code == "service_ready" {
            if !self.ready_sent.swap(true, Ordering::AcqRel) {
                self.stderr.send_ready();
                self.file.send_ready();
            }
            return;
        }
        let Ok(mut limiter) = self.limiter.try_lock() else {
            for sink in [&self.stderr, &self.file] {
                sink.counters.limiter.fetch_add(1, Ordering::Relaxed);
            }
            return;
        };
        let now = Instant::now();
        if let Some((_, _, last)) = limiter
            .iter_mut()
            .find(|(key, id, _)| *key == code && *id == job)
        {
            if now.duration_since(*last) < Duration::from_secs(1) {
                for sink in [&self.stderr, &self.file] {
                    sink.counters.coalesced.fetch_add(1, Ordering::Relaxed);
                }
                return;
            }
            *last = now;
        } else {
            if limiter.len() == 256 {
                limiter.remove(0);
                for sink in [&self.stderr, &self.file] {
                    sink.counters.evicted.fetch_add(1, Ordering::Relaxed);
                }
            }
            limiter.push((code, job, now));
        }
        drop(limiter);
        let event = Event {
            level,
            code,
            count: 1,
            job,
            file,
            detail,
        };
        self.stderr.send(event);
        self.file.send(event);
    }
}
static LOGGER: OnceLock<Arc<Dispatch>> = OnceLock::new();
pub(crate) fn emit(level: Level, code: &'static str) {
    context(level, code, None, None);
}
pub(crate) fn enabled(level: Level) -> bool {
    LOGGER.get().is_some_and(|l| {
        l.active.load(Ordering::Relaxed) && level != Level::Off && level <= l.level
    })
}
pub(crate) fn context(level: Level, code: &'static str, job: Option<i64>, file: Option<usize>) {
    if let Some(l) = LOGGER.get().filter(|d| d.active.load(Ordering::Relaxed)) {
        l.emit(level, code, job, file);
    }
}
// Retain original print expressions exclusively on the byte-identical OFF path.
#[inline]
fn route_to(
    dispatch: Option<&Dispatch>,
    level: Level,
    code: &'static str,
    job: Option<i64>,
    file: Option<usize>,
    legacy: impl FnOnce(),
) {
    if let Some(l) = dispatch.filter(|d| d.active.load(Ordering::Relaxed)) {
        l.emit(level, code, job, file);
    } else {
        legacy();
    }
}
pub(crate) fn route(
    level: Level,
    code: &'static str,
    job: Option<i64>,
    file: Option<usize>,
    legacy: impl FnOnce(),
) {
    route_to(
        LOGGER.get().map(Arc::as_ref),
        level,
        code,
        job,
        file,
        legacy,
    );
}
fn route_detailed_to(
    dispatch: Option<&Dispatch>,
    level: Level,
    code: &'static str,
    job: Option<i64>,
    file: Option<usize>,
    detail: impl FnOnce() -> Option<Detail>,
    legacy: impl FnOnce(),
) {
    if let Some(l) = dispatch.filter(|d| d.active.load(Ordering::Relaxed)) {
        if level != Level::Off && level <= l.level {
            l.emit_detailed(level, code, job, file, detail());
        }
    } else {
        legacy();
    }
}
pub(crate) fn route_detailed(
    level: Level,
    code: &'static str,
    job: Option<i64>,
    file: Option<usize>,
    detail: impl FnOnce() -> Option<Detail>,
    legacy: impl FnOnce(),
) {
    route_detailed_to(
        LOGGER.get().map(Arc::as_ref),
        level,
        code,
        job,
        file,
        detail,
        legacy,
    );
}
macro_rules! diagnostic_line {
    ($level:ident, $code:literal, $job:expr, $file:expr, $detail:expr, $legacy:expr) => {{
        $crate::logging::route_detailed(
            $crate::logging::Level::$level,
            $code,
            $job,
            $file,
            || $detail,
            || $legacy,
        );
    }};
    ($level:ident, $code:literal, $job:expr, $file:expr, $legacy:expr) => {{
        $crate::logging::route($crate::logging::Level::$level, $code, $job, $file, || {
            $legacy
        });
    }};
}
pub(crate) use diagnostic_line;

pub(crate) struct Guard {
    quit: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
    dispatch: Arc<Dispatch>,
}
fn shutdown(quit: &AtomicBool, handles: &mut Vec<JoinHandle<()>>) {
    quit.store(true, Ordering::Release);
    let deadline = Instant::now() + SHUTDOWN;
    while handles.iter().any(|h| !h.is_finished()) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    for handle in handles.drain(..) {
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
    // A blocked diagnostic thread owns no custody. Process exit ends it; never
    // pretend it joined or add a second 250ms allowance for the other sink.
}
impl Drop for Guard {
    fn drop(&mut self) {
        shutdown(&self.quit, &mut self.handles);
        for sink in [&self.dispatch.stderr, &self.dispatch.file] {
            sink.counters.abandoned.store(
                sink.counters.pending.load(Ordering::Relaxed),
                Ordering::Relaxed,
            );
        }
        self.dispatch.active.store(false, Ordering::Relaxed);
    }
}
fn sink() -> (Sink, mpsc::Receiver<Event>) {
    let (sender, rx) = mpsc::sync_channel(CAPACITY);
    (
        Sink {
            sender,
            counters: Arc::new(Counters::default()),
        },
        rx,
    )
}
fn run_sink(
    rx: mpsc::Receiver<Event>,
    counters: Arc<Counters>,
    quit: Arc<AtomicBool>,
    level: Level,
    mut write: impl FnMut(Event) -> Result<(), ()>,
) {
    let mut last = Instant::now();
    let mut reported = [0; 4];
    loop {
        let event = if counters.ready_pending.swap(false, Ordering::AcqRel) {
            Some(Event {
                level: Level::Info,
                code: "service_ready",
                count: 1,
                job: None,
                file: None,
                detail: None,
            })
        } else if quit.load(Ordering::Acquire) {
            rx.try_recv().ok()
        } else {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(e) => Some(e),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => break,
            }
        };
        if let Some(event) = event {
            let result = write(event);
            counters.pending.fetch_sub(1, Ordering::Relaxed);
            if result.is_err() {
                counters.errors.fetch_add(1, Ordering::Relaxed);
                break;
            }
        } else if quit.load(Ordering::Acquire) {
            break;
        }
        if level >= Level::Warn && last.elapsed() >= Duration::from_secs(1) {
            if report_losses(&counters, &mut reported, &mut write).is_err() {
                counters.errors.fetch_add(1, Ordering::Relaxed);
                break;
            }
            last = Instant::now();
        }
    }
}
fn report_losses(
    counters: &Counters,
    reported: &mut [u64; 4],
    write: &mut impl FnMut(Event) -> Result<(), ()>,
) -> Result<(), ()> {
    for ((code, counter), previous) in [
        ("logging_queue_dropped", &counters.dropped),
        ("logging_limiter_contended", &counters.limiter),
        ("logging_coalesced", &counters.coalesced),
        ("logging_limiter_evicted", &counters.evicted),
    ]
    .into_iter()
    .zip(reported.iter_mut())
    {
        let total = counter.load(Ordering::Relaxed);
        if total != *previous {
            write(Event {
                level: Level::Warn,
                code,
                count: total.wrapping_sub(*previous),
                job: None,
                file: None,
                detail: None,
            })?;
            *previous = total;
        }
    }
    Ok(())
}
fn guarded(counters: &Counters, operation: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)).is_err() {
        counters.errors.fetch_add(1, Ordering::Relaxed);
    }
}
pub(crate) fn start(config: &Logging) -> Option<Guard> {
    if !config.active() {
        return None;
    }
    let (stderr, errors) = sink();
    let (file, events) = sink();
    let dispatch = Arc::new(Dispatch {
        level: config.level,
        active: AtomicBool::new(true),
        ready_sent: AtomicBool::new(false),
        stderr,
        file,
        limiter: Mutex::new(Vec::with_capacity(256)),
    });
    if LOGGER.set(dispatch.clone()).is_err() {
        return None;
    }
    let quit = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    let counters = dispatch.stderr.counters.clone();
    let stop = quit.clone();
    let level = config.level;
    if let Ok(handle) = thread::Builder::new()
        .name("mover-log-stderr".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            guarded(&counters, || {
                if let Ok(mut file) = mover_fs::log_file::diagnostic_stderr() {
                    run_sink(errors, counters.clone(), stop, level, |e| {
                        file.write_all(e.line(true).as_bytes()).map_err(|_| ())
                    });
                } else {
                    counters.errors.fetch_add(1, Ordering::Relaxed);
                }
            });
        })
    {
        handles.push(handle);
    } else {
        dispatch
            .stderr
            .counters
            .errors
            .fetch_add(1, Ordering::Relaxed);
    }
    let reported = Arc::new(AtomicBool::new(false));
    let failure_reported = reported.clone();
    let (ready, prepared) = mpsc::sync_channel(1);
    let gate = Arc::new(AtomicU8::new(0));
    let state = gate.clone();
    let c = config.clone();
    let stop = quit.clone();
    let diagnostics = dispatch.clone();
    if let Ok(handle) = thread::Builder::new()
        .name("mover-log-file".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            guarded(&diagnostics.file.counters, || {
                let result = mover_fs::log_file::LogFile::open(
                    c.file.as_deref().unwrap_or(""),
                    c.max_file_bytes,
                    c.max_files,
                );
                if let Ok(mut file) = result {
                    if state
                        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        return;
                    }
                    let _ = ready.try_send(());
                    run_sink(
                        events,
                        diagnostics.file.counters.clone(),
                        stop,
                        c.level,
                        |e| {
                            if state.load(Ordering::Acquire) != 1 {
                                return Err(());
                            }
                            file.append(e.line(false).as_bytes()).map_err(|_| ())
                        },
                    );
                } else {
                    diagnostics
                        .file
                        .counters
                        .errors
                        .fetch_add(1, Ordering::Relaxed);
                }
            });
            if diagnostics.file.counters.errors.load(Ordering::Relaxed) > 0
                && !failure_reported.swap(true, Ordering::Relaxed)
            {
                diagnostics.stderr.send(Event {
                    level: Level::Error,
                    code: "logging_file_unavailable",
                    count: 1,
                    job: None,
                    file: None,
                    detail: None,
                });
            }
        })
    {
        handles.push(handle);
    } else {
        dispatch
            .file
            .counters
            .errors
            .fetch_add(1, Ordering::Relaxed);
    }
    if prepared.recv_timeout(Duration::from_millis(500)).is_err() {
        gate.store(2, Ordering::Release);
        let _ = dispatch.file.counters.errors.compare_exchange(
            0,
            1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        if !reported.swap(true, Ordering::Relaxed) {
            dispatch.stderr.send(Event {
                level: Level::Error,
                code: "logging_file_unavailable",
                count: 1,
                job: None,
                file: None,
                detail: None,
            });
        }
    }
    Some(Guard {
        quit,
        handles,
        dispatch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local(level: Level) -> (Dispatch, mpsc::Receiver<Event>, mpsc::Receiver<Event>) {
        let (stderr, a) = sink();
        let (file, b) = sink();
        (
            Dispatch {
                level,
                active: AtomicBool::new(true),
                ready_sent: AtomicBool::new(false),
                stderr,
                file,
                limiter: Mutex::new(Vec::with_capacity(256)),
            },
            a,
            b,
        )
    }
    #[test]
    fn readiness_is_not_lost_to_worker_limiter_contention() {
        let (d, _stderr, file) = local(Level::Debug);
        let d = Arc::new(d);
        let held = d.limiter.lock().unwrap();
        let emit = d.clone();
        let (done, completed) = mpsc::sync_channel(1);
        let writer = thread::spawn(move || {
            emit.emit(Level::Info, "service_ready", None, None);
            done.send(()).unwrap();
        });
        let result = completed.recv_timeout(Duration::from_secs(2));
        drop(held);
        writer.join().unwrap();
        assert!(
            result.is_ok(),
            "readiness must not wait for a diagnostic limiter"
        );
        let mut codes = Vec::new();
        run_sink(
            file,
            d.file.counters.clone(),
            Arc::new(AtomicBool::new(true)),
            Level::Debug,
            |event| {
                codes.push(event.code);
                Ok(())
            },
        );
        assert_eq!(codes, ["service_ready"], "readiness was silently discarded");
    }
    #[test]
    fn readiness_has_a_reserved_slot_and_drains_before_a_full_debug_queue() {
        let (d, stderr, file) = local(Level::Debug);
        let ordinary = Event {
            level: Level::Debug,
            code: "worker_debug",
            count: 1,
            job: None,
            file: None,
            detail: None,
        };
        for _ in 0..CAPACITY {
            d.stderr.send(ordinary);
            d.file.send(ordinary);
        }
        // Even a failed/coalesced ordinary attempt does not consume the slot.
        d.file.send(ordinary);
        d.emit(Level::Info, "service_ready", None, None);
        d.emit(Level::Info, "service_ready", None, None);
        for (sink, events) in [(&d.stderr, stderr), (&d.file, file)] {
            let mut codes = Vec::new();
            run_sink(
                events,
                sink.counters.clone(),
                Arc::new(AtomicBool::new(true)),
                Level::Debug,
                |event| {
                    codes.push(event.code);
                    Ok(())
                },
            );
            assert_eq!(codes.first(), Some(&"service_ready"));
            assert_eq!(
                codes.iter().filter(|&&c| c == "worker_debug").count(),
                CAPACITY
            );
            assert_eq!(codes.iter().filter(|&&c| c == "service_ready").count(), 1);
            assert_eq!(sink.counters.pending.load(Ordering::Relaxed), 0);
            assert!(!sink.counters.ready_pending.load(Ordering::Relaxed));
        }
        assert_eq!(d.file.counters.dropped.load(Ordering::Relaxed), 1);
    }
    #[test]
    fn readiness_still_obeys_the_configured_level() {
        for level in [Level::Off, Level::Error, Level::Warn] {
            let (d, stderr, file) = local(level);
            d.emit(Level::Info, "service_ready", None, None);
            assert!(!d.ready_sent.load(Ordering::Relaxed));
            for sink in [&d.stderr, &d.file] {
                assert!(!sink.counters.ready_pending.load(Ordering::Relaxed));
                assert_eq!(sink.counters.pending.load(Ordering::Relaxed), 0);
            }
            assert!(stderr.try_recv().is_err());
            assert!(file.try_recv().is_err());
        }
    }
    #[test]
    fn configuration_defaults_off_and_enforces_budget_path_and_level() {
        let c: Logging = serde_json::from_str("{}").unwrap();
        assert!(!c.active());
        assert_eq!(c.max_file_bytes * u64::from(c.max_files), 1073741824);
        assert!(start(&c).is_none());
        for raw in [
            r#"{"level":"trace"}"#,
            r#"{"unexpected":true}"#,
            r#"{"enabled":1}"#,
        ] {
            assert!(serde_json::from_str::<Logging>(raw).is_err());
        }
        let mut c = Logging {
            enabled: true,
            level: Level::Info,
            ..Logging::default()
        };
        assert!(c.validate().is_err());
        for path in [
            "relative",
            "/",
            "/logs/../secret",
            "/logs//file",
            "/logs/\\file",
            "/logs/line\n",
        ] {
            c.file = Some(path.into());
            assert!(c.validate().is_err());
        }
        c.file = Some("/private-logs/service.log".into());
        assert!(c.validate().is_ok());
        assert!(c.exclude("/private-logs/nested").is_err());
        assert!(c.exclude("/private-logs").is_err());
        assert!(c.exclude("/private").is_ok()); // Component, not string prefix.
        c.max_files = 0;
        assert!(c.validate().is_err());
        c.max_files = 20;
        assert!(c.validate().is_err());
        c.max_file_bytes = 65536;
        assert!(c.validate().is_ok());
        c.max_file_bytes = u64::MAX;
        assert!(c.validate().is_err());
    }
    #[test]
    fn level_filtering_does_not_evaluate_secrets_or_the_legacy_expression() {
        let (d, a, b) = local(Level::Error);
        let secret = "password cookie private-key token sentinel";
        route_to(Some(&d), Level::Debug, "debug_event", None, None, || {
            panic!("{secret}")
        });
        assert!(a.try_recv().is_err());
        assert!(b.try_recv().is_err());
        route_to(
            Some(&d),
            Level::Error,
            "delivery_failed",
            Some(7),
            Some(2),
            || panic!("{secret}"),
        );
        let event = a.try_recv().unwrap();
        let file = b.try_recv().unwrap();
        assert!(event.line(true).starts_with("<3>"));
        assert!(!file.line(false).starts_with('<'));
        for line in [event.line(true), file.line(false)] {
            assert!(!line.contains(secret));
            assert!(!line.contains("cookie"));
            assert!(line.contains("job=7 file=2"));
            assert!(line.len() <= 1024);
        }
        for (level, prefix) in [
            (Level::Warn, "<4>"),
            (Level::Info, "<6>"),
            (Level::Debug, "<7>"),
        ] {
            assert!(
                Event {
                    level,
                    code: "event",
                    count: 1,
                    job: None,
                    file: None,
                    detail: None,
                }
                .line(true)
                .starts_with(prefix)
            );
        }
        assert!(std::mem::size_of::<Event>() <= 512);
    }
    #[test]
    fn enabled_info_payload_failure_keeps_operation_and_errno_without_secret_text() {
        let (d, journal, file) = local(Level::Info);
        // The validated payload worker diagnostic, as emitted by failure_diagnostic.
        let diagnostic = "payload_copy_write errno=28";
        route_detailed_to(
            Some(&d),
            Level::Info,
            "payload_failure",
            Some(14),
            Some(2),
            || Detail::from_diagnostic(diagnostic),
            || panic!("legacy output must not run"),
        );
        for line in [
            journal.try_recv().unwrap().line(true),
            file.try_recv().unwrap().line(false),
        ] {
            assert!(line.contains("level=info"));
            assert!(
                line.contains("operation=\"payload_copy_write errno=28\""),
                "{line}"
            );
            assert!(line.contains("errno=28"));
            assert!(line.contains("job=14 file=2"));
            assert!(line.len() <= 1024);
        }
        let escaped = Event {
            level: Level::Info,
            code: "bounded_operation",
            count: 1,
            job: Some(14),
            file: Some(2),
            detail: Detail::from_diagnostic(&"\"".repeat(240)),
        }
        .line(false);
        assert!(escaped.len() <= 1024);
        assert_eq!(escaped.matches('\n').count(), 1);
        let secret = "password=sentinel token cookie /private/key.pem";
        let error = std::io::Error::other(secret);
        let safe = Detail::error(&error);
        assert_eq!(safe.text(), "io_error");
        assert!(!safe.text().contains(secret));
        let boxed: Box<dyn std::error::Error> = secret.into();
        assert_eq!(Detail::error(boxed.as_ref()).text(), "blocked_or_uncertain");
        for invalid in ["injected\nline", "tab\t", "non-ascii é", &"x".repeat(241)] {
            assert!(Detail::from_diagnostic(invalid).is_none());
        }
        route_detailed_to(
            Some(&d),
            Level::Debug,
            "filtered",
            None,
            None,
            || panic!("suppressed detail evaluated"),
            || panic!("legacy evaluated"),
        );
        let mut original = false;
        route_detailed_to(
            None,
            Level::Info,
            "off",
            None,
            None,
            || panic!("OFF detail evaluated"),
            || original = true,
        );
        assert!(original);
    }
    #[test]
    fn periodic_summaries_report_queue_limiter_coalescing_and_eviction_deltas() {
        let (d, _a, _b) = local(Level::Info);
        for id in 0..300 {
            d.emit(Level::Info, "by_job", Some(id), None);
        }
        d.emit(Level::Info, "by_job", Some(299), None);
        {
            let _locked = d.limiter.lock().unwrap();
            d.emit(Level::Info, "contended", None, None);
        }
        d.stderr.counters.dropped.store(7, Ordering::Relaxed);
        let mut reported = [0; 4];
        let mut summary = Vec::new();
        let mut write = |e: Event| {
            summary.push((e.code, e.count));
            Ok(())
        };
        report_losses(&d.stderr.counters, &mut reported, &mut write).unwrap();
        // A second unchanged snapshot must not repeat any count.
        report_losses(&d.stderr.counters, &mut reported, &mut write).unwrap();
        assert_eq!(
            summary,
            vec![
                ("logging_queue_dropped", 7),
                ("logging_limiter_contended", 1),
                ("logging_coalesced", 1),
                ("logging_limiter_evicted", 44)
            ]
        );
    }
    #[test]
    fn off_executes_only_the_original_bytes() {
        let mut bytes = Vec::new();
        route_to(None, Level::Info, "never_new_output", None, None, || {
            bytes.extend_from_slice(b"Ready on localhost\n")
        });
        assert_eq!(bytes, b"Ready on localhost\n");
        let c = Logging {
            file: Some("/nonexistent-private-logs/file".into()),
            ..Logging::default()
        };
        assert!(start(&c).is_none()); // No thread, queue, lock or path I/O.
    }
    #[test]
    fn full_channel_counts_loss_without_waiting_and_limiter_is_bounded() {
        let (sink, receiver) = sink();
        let event = Event {
            level: Level::Info,
            code: "bounded",
            count: 1,
            job: None,
            file: None,
            detail: None,
        };
        for _ in 0..CAPACITY {
            sink.send(event);
        }
        let producer = sink.clone();
        let (done, completed) = mpsc::channel();
        let handle = thread::spawn(move || {
            for _ in 0..10000 {
                producer.send(event);
            }
            let _ = done.send(());
        });
        let result = completed.recv_timeout(Duration::from_secs(2));
        let queued = receiver.try_iter().count();
        drop(receiver); // Unblock even a regressed blocking sender.
        handle.join().unwrap();
        assert!(result.is_ok(), "producer waited for a full queue");
        assert_eq!(sink.counters.dropped.load(Ordering::Relaxed), 10000);
        assert_eq!(queued, CAPACITY);
        let (d, _a, _b) = local(Level::Info);
        for id in 0..300 {
            d.emit(Level::Info, "by_job", Some(id), None);
        }
        assert_eq!(d.limiter.lock().unwrap().len(), 256);
        d.emit(Level::Info, "by_job", Some(299), None);
        assert_eq!(d.stderr.counters.coalesced.load(Ordering::Relaxed), 1);
    }
    #[test]
    fn stuck_writer_has_one_total_shutdown_budget_and_does_not_fail_producers() {
        let (sink, rx) = sink();
        let counters = sink.counters.clone();
        let quit = Arc::new(AtomicBool::new(false));
        let stop = quit.clone();
        let (entered, waiting) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let handle = thread::spawn(move || {
            run_sink(rx, counters, stop, Level::Info, |_| {
                entered.send(()).unwrap();
                blocked.recv().unwrap();
                Ok(())
            });
            done.send(()).unwrap();
        });
        sink.send(Event {
            level: Level::Info,
            code: "blocked",
            count: 1,
            job: None,
            file: None,
            detail: None,
        });
        waiting.recv_timeout(Duration::from_secs(1)).unwrap();
        let mut handles = vec![handle];
        let start = Instant::now();
        shutdown(&quit, &mut handles);
        let elapsed = start.elapsed();
        // 250ms implementation budget, with scheduler tolerance for the test host.
        release.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
        assert!(handles.is_empty());
    }
    #[test]
    fn writer_panic_is_recorded_without_propagating_to_the_caller() {
        let counters = Counters::default();
        guarded(&counters, || panic!("injected diagnostic writer fault"));
        assert_eq!(counters.errors.load(Ordering::Relaxed), 1);
    }
    #[test]
    fn write_failure_closes_only_its_sink() {
        let (file, rx) = sink();
        let quit = Arc::new(AtomicBool::new(false));
        let counters = file.counters.clone();
        file.send(Event {
            level: Level::Error,
            code: "io_error",
            count: 1,
            job: None,
            file: None,
            detail: None,
        });
        run_sink(rx, counters.clone(), quit, Level::Error, |_| Err(()));
        assert_eq!(counters.errors.load(Ordering::Relaxed), 1);
        file.send(Event {
            level: Level::Error,
            code: "still_running",
            count: 1,
            job: None,
            file: None,
            detail: None,
        });
        assert_eq!(counters.dropped.load(Ordering::Relaxed), 1);
    }
}
