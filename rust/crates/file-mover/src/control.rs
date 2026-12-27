//! Local lifecycle IPC, independent of SQLite, transfer mounts and the executor.
use mover_fs::{InstanceGuard, InstanceOwnership, instance_ownership};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SOCKET: &str = "control.sock";
const IO_WAIT: Duration = Duration::from_millis(500);

/// Actual signal receipts only; operator requests do not fabricate a signal.
#[derive(Clone, Copy)]
pub enum StopSignal {
    Interrupt,
    Terminate,
}
impl StopSignal {
    fn name(self) -> &'static str {
        match self {
            Self::Interrupt => "SIGINT",
            Self::Terminate => "SIGTERM",
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum ShutdownStage {
    Connections,
    TlsExecutor,
    PasswordVerifier,
    AccountControl,
    AdminIngress,
    Endpoints,
    NativeIngress,
    WorkerDrop,
    WorkerDrain,
    Readers,
    ClaimQueueStop,
    StatusJoin,
    ClaimJoin,
    DeliveryJoins,
    WorkerFields,
    Done,
    Exit,
}
impl ShutdownStage {
    fn name(self) -> &'static str {
        match self {
            Self::Connections => "connections",
            Self::TlsExecutor => "tls_executor",
            Self::PasswordVerifier => "password_verifier",
            Self::AccountControl => "account_control",
            Self::AdminIngress => "admin_ingress",
            Self::Endpoints => "endpoints",
            Self::NativeIngress => "native_ingress",
            Self::WorkerDrop => "worker_drop",
            Self::WorkerDrain => "worker_drain",
            Self::Readers => "readers",
            Self::ClaimQueueStop => "claim_queue_stop",
            Self::StatusJoin => "status_join",
            Self::ClaimJoin => "claim_join",
            Self::DeliveryJoins => "delivery_joins",
            Self::WorkerFields => "worker_fields",
            Self::Done => "done",
            Self::Exit => "exit",
        }
    }
}
fn stage_line(stage: ShutdownStage, first: Instant, now: Instant) -> String {
    let elapsed = now
        .saturating_duration_since(first)
        .as_millis()
        .min(u128::from(u64::MAX));
    format!(
        "file-mover: shutdown_stage stage={} elapsed_ms={elapsed}",
        stage.name()
    )
}
fn trace_line(line: &str) {
    // Diagnostics must not turn teardown into an error exit on a broken pipe.
    let line = format!("{line}\n");
    let _ = mover_fs::log_file::try_write_diagnostic_stderr(line.as_bytes());
}

pub struct Lifecycle {
    pub(crate) stop: Arc<AtomicBool>,
    requested_shutdown: AtomicBool,
    wait: u32,
    state: Mutex<State>,
}
struct State {
    first_stop: Option<Instant>,
    phase: &'static str,
    failure: Option<&'static str>,
    notify: Option<crate::systemd_notify::Publisher>,
    ready: bool,
}
/// Auxiliary notifier lifetime; no instance/custody ownership.
#[must_use = "keep the notifier alive through service shutdown"]
pub struct Notifications {
    _guard: Option<crate::systemd_notify::Guard>,
}
impl Lifecycle {
    pub fn new(stop: Arc<AtomicBool>, wait: u32) -> Arc<Self> {
        Arc::new(Self {
            stop,
            requested_shutdown: AtomicBool::new(false),
            wait,
            state: Mutex::new(State {
                first_stop: None,
                phase: "Starting",
                failure: None,
                notify: None,
                ready: false,
            }),
        })
    }
    /// Signal/operator intent, distinct from internal teardown of a failed start.
    pub fn request_shutdown(&self) {
        self.requested_shutdown.store(true, Ordering::Release);
        self.request_stop();
    }
    /// Preserve the original stop deadline before emitting a fixed receipt.
    pub fn signal_stop_received(&self, signal: StopSignal) {
        self.request_shutdown();
        trace_line(&format!(
            "file-mover: stop_signal_received signal={}",
            signal.name()
        ));
    }
    /// Final daemon return boundary, after runtime and notification teardown.
    pub fn shutdown_exit(&self) {
        self.shutdown_stage(ShutdownStage::Exit);
    }
    pub(crate) fn shutdown_stage(&self, stage: ShutdownStage) {
        let first = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .first_stop;
        if let Some(first) = first {
            trace_line(&stage_line(stage, first, Instant::now()));
        }
    }
    pub(crate) fn startup_error(&self, error: String) -> Result<()> {
        if self.requested_shutdown.load(Ordering::Acquire) {
            self.result()
        } else {
            self.request_failure("startup_failed");
            Err(error.into())
        }
    }
    pub fn request_stop(&self) {
        let mut state = self.state.lock().expect("lifecycle state");
        state.first_stop.get_or_insert_with(Instant::now);
        state.phase = "Draining";
        self.stop.store(true, Ordering::Relaxed);
        if let Some(notify) = &state.notify
            && (state.ready
                || state.failure.is_some()
                || self.requested_shutdown.load(Ordering::Acquire))
        {
            notify.stopping(
                state.failure.is_some(),
                state.first_stop.unwrap(),
                self.wait,
            );
        }
    }
    /// First failure and first shutdown deadline survive subsequent stop/drop.
    /// Reasons are constant nonsecret stage codes, never raw errors or paths.
    pub(crate) fn request_failure(&self, reason: &'static str) {
        let mut state = self.state.lock().expect("lifecycle state");
        state.failure.get_or_insert(reason);
        state.first_stop.get_or_insert_with(Instant::now);
        state.phase = "Draining";
        self.stop.store(true, Ordering::Relaxed);
        if let Some(notify) = &state.notify {
            notify.stopping(true, state.first_stop.unwrap(), self.wait);
        }
    }
    /// Called only for the daemon invocation, before runtime/worker threads.
    pub fn notifications_from_environment(&self) -> Notifications {
        let endpoint = std::env::var_os("NOTIFY_SOCKET");
        let timing = if endpoint.is_some() {
            match crate::watchdog::Timing::parse(
                std::env::var_os("WATCHDOG_USEC").as_deref(),
                std::env::var_os("WATCHDOG_PID").as_deref(),
                std::process::id(),
            ) {
                Ok(timing) => timing,
                Err(()) => {
                    crate::logging::diagnostic_line!(
                        Warn,
                        "systemd_watchdog_configuration_invalid",
                        None,
                        None,
                        eprintln!(
                            "file-mover: invalid systemd watchdog configuration; heartbeat disabled"
                        )
                    );
                    None
                }
            }
        } else {
            None
        };
        self.notifications_with(endpoint, timing)
    }
    #[cfg(test)]
    pub(crate) fn notifications_to(&self, endpoint: Option<std::ffi::OsString>) -> Notifications {
        self.notifications_with(endpoint, None)
    }
    pub(crate) fn notifications_with(
        &self,
        endpoint: Option<std::ffi::OsString>,
        timing: Option<crate::watchdog::Timing>,
    ) -> Notifications {
        let guard = crate::systemd_notify::start(endpoint, timing);
        let mut state = self.state.lock().expect("lifecycle state");
        assert!(state.notify.is_none(), "one daemon notifier");
        if let Some(guard) = &guard {
            if let Some(start) = state.first_stop
                && (state.ready
                    || state.failure.is_some()
                    || self.requested_shutdown.load(Ordering::Acquire))
            {
                guard
                    .publisher
                    .stopping(state.failure.is_some(), start, self.wait);
            }
            state.notify = Some(guard.publisher.clone());
        }
        Notifications { _guard: guard }
    }
    pub(crate) fn startup_timing(
        &self,
        phase: crate::systemd_notify::StartupPhase,
        elapsed: Duration,
    ) {
        // No output in normal service/CLI use. This read-only lab switch
        // changes no validation, admission, timeout or custody behavior.
        let enabled = self.state.lock().expect("lifecycle state").notify.is_some()
            && std::env::var_os("FILE_MOVER_LAB_STARTUP_TIMINGS").as_deref()
                == Some(std::ffi::OsStr::new("1"));
        if enabled {
            eprintln!(
                "{}",
                crate::systemd_notify::startup_timing_line(phase, elapsed)
            );
        }
    }
    pub(crate) fn configure_progress(&self, config: &crate::Config) -> Result<()> {
        let notify = self.state.lock().expect("lifecycle state").notify.clone();
        if let Some(notify) = notify
            && !notify.configure(config)
        {
            return Err("watchdog progress configuration failed".into());
        }
        Ok(())
    }
    pub(crate) fn progress(
        &self,
        key: crate::watchdog::Key,
    ) -> Option<mover_store::liveness::Progress> {
        let notify = self.state.lock().expect("lifecycle state").notify.clone()?;
        match notify.progress(key) {
            Ok(progress) => progress,
            Err(()) => {
                self.request_failure("watchdog_registration_failed");
                None
            }
        }
    }
    /// Preserve errors that occur before Worker exists as well as later failures.
    pub fn service_finished(&self, failed: bool) {
        if failed {
            self.request_failure("service_failed");
        } else {
            self.request_stop();
        }
    }
    /// Caller has activated listeners and received all worker-ready acknowledgements.
    pub(crate) fn ready(&self) -> bool {
        let mut state = self.state.lock().expect("lifecycle state");
        if state.first_stop.is_some() || self.stop.load(Ordering::Relaxed) {
            return false;
        }
        if let Some(notify) = &state.notify
            && !notify.seal()
        {
            drop(state);
            self.request_failure("watchdog_progress_incomplete");
            return false;
        }
        state.phase = "Running";
        state.ready = true;
        if let Some(notify) = &state.notify {
            notify.ready();
        }
        true
    }
    pub(crate) fn result(&self) -> Result<()> {
        match self.state.lock().expect("lifecycle state").failure {
            Some(reason) => {
                Err(format!("service failure: {reason}; preserve state and inspect").into())
            }
            None => Ok(()),
        }
    }
    pub(crate) fn phase(&self, phase: &'static str) {
        let mut state = self.state.lock().expect("lifecycle state");
        if state.first_stop.is_none() {
            state.phase = phase;
        }
    }
    /// Serialize policy activation with the first stop request; never perform I/O here.
    pub(crate) fn while_running<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        let state = self.state.lock().expect("lifecycle state");
        if state.first_stop.is_some() || self.stop.load(Ordering::Relaxed) {
            None
        } else {
            Some(f())
        }
    }
    fn snapshot(&self, identity: &str) -> Snapshot {
        if self.stop.load(Ordering::Relaxed) {
            self.request_stop();
        }
        let state = self.state.lock().expect("lifecycle state");
        let remaining = state
            .first_stop
            .map(|start| Duration::from_secs(self.wait.into()).saturating_sub(start.elapsed()));
        let expired = remaining.is_some_and(|v| v.as_millis() == 0);
        Snapshot {
            version: 1,
            instance_id: Some(identity.into()),
            coordinator_pid: Some(std::process::id()),
            phase: if expired {
                "ShutdownIncomplete"
            } else {
                state.phase
            }
            .into(),
            shutdown_wait_seconds: Some(self.wait),
            shutdown_remaining_ms: remaining.map(|v| v.as_millis() as u64),
            workers: children(),
            message: match state.failure {
                Some(reason) => Some(format!(
                    "service failure: {reason}{}",
                    if expired {
                        "; shutdown incomplete; restart blocked"
                    } else {
                        ""
                    }
                )),
                None => expired.then(|| "shutdown incomplete; restart blocked".into()),
            },
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    command: String,
    instance_id: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    version: u32,
    pub instance_id: Option<String>,
    pub coordinator_pid: Option<u32>,
    pub phase: String,
    pub shutdown_wait_seconds: Option<u32>,
    pub shutdown_remaining_ms: Option<u64>,
    pub workers: Vec<u32>,
    pub message: Option<String>,
}
impl Snapshot {
    fn failed(&self) -> bool {
        self.message
            .as_deref()
            .is_some_and(|m| m.starts_with("service failure: "))
    }

    fn local(phase: &str, message: Option<&str>) -> Self {
        Self {
            version: 1,
            instance_id: None,
            coordinator_pid: None,
            phase: phase.into(),
            shutdown_wait_seconds: None,
            shutdown_remaining_ms: None,
            workers: vec![],
            message: message.map(Into::into),
        }
    }
}
fn socket_path(database: &str) -> Result<PathBuf> {
    Ok(Path::new(database)
        .parent()
        .ok_or("local state parent required")?
        .join(SOCKET))
}
pub(crate) fn socket_identity(path: &Path) -> Result<(u64, u64)> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.file_type().is_socket() || m.mode() & 0o7777 != 0o600 || m.nlink() != 1 {
        return Err("unsafe local control endpoint; preserve state".into());
    }
    // Parent/guard ownership is validated separately; socket must have that owner.
    if m.uid() != std::fs::metadata(path.parent().ok_or("local state parent required")?)?.uid() {
        return Err("foreign local control endpoint".into());
    }
    Ok((m.dev(), m.ino()))
}
/// This process's local instance identity (`pid:start`), as reported by status.
pub(crate) fn local_identity() -> Option<String> {
    process_stamp(std::process::id()).map(|s| s.0)
}
fn process_stamp(pid: u32) -> Option<(String, bool)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parsed_stamp(pid, &text)
}
fn parsed_stamp(pid: u32, text: &str) -> Option<(String, bool)> {
    let (_, fields) = text.rsplit_once(") ")?;
    let mut fields = fields.split_whitespace();
    let state = fields.next()?;
    let start = fields.nth(18)?; // field 22, after state (field 3).
    Some((format!("{pid}:{start}"), state == "Z" || state == "X"))
}
fn children() -> Vec<u32> {
    let mut ids = Vec::new();
    if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
        for task in tasks.take(128).flatten() {
            if let Ok(text) = std::fs::read_to_string(task.path().join("children")) {
                for pid in text
                    .split_whitespace()
                    .take(64)
                    .filter_map(|v| v.parse().ok())
                {
                    if ids.len() < 64 {
                        ids.push(pid);
                    }
                }
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}
fn require_control_peer(uid: u32) -> Result<()> {
    if uid != mover_fs::effective_uid() {
        return Err("control peer refused".into());
    }
    Ok(())
}
pub(crate) struct Server {
    pub(crate) lifecycle: Arc<Lifecycle>,
    quit: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    path: PathBuf,
    socket: (u64, u64),
    guard: Arc<InstanceGuard>,
}
impl Server {
    pub(crate) fn start(guard: Arc<InstanceGuard>, lifecycle: Arc<Lifecycle>) -> Result<Self> {
        guard.validate()?;
        let path = Path::new(guard.state_directory()).join(SOCKET);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {
                socket_identity(&path)?;
                std::fs::remove_file(&path)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let socket = socket_identity(&path)?;
        listener.set_nonblocking(true)?;
        let identity = process_stamp(std::process::id())
            .ok_or("local process identity unavailable")?
            .0;
        let quit = Arc::new(AtomicBool::new(false));
        let thread_quit = quit.clone();
        let thread_state = lifecycle.clone();
        let thread_guard = guard.clone();
        let progress = lifecycle.progress(crate::watchdog::Key::Control);
        let thread = std::thread::Builder::new()
            .name("mover-lifecycle".into())
            .spawn(move || {
                mover_store::liveness::install(progress);
                let mut accept_warnings = crate::accept_policy::Warnings::default();
                while !thread_quit.load(Ordering::Relaxed) {
                    mover_store::liveness::pulse();
                    if thread_state.stop.load(Ordering::Relaxed) {
                        thread_state.request_stop();
                    }
                    let accepted = listener.accept();
                    if let Err(error) = &accepted {
                        accept_warnings.report(error, "control");
                    }
                    match crate::accept_policy::classify(
                        accepted,
                        thread_quit.load(Ordering::Acquire),
                    ) {
                        Ok(Some((mut stream, _))) => {
                            let result = (|| -> Result<()> {
                                // The private socket mode is not a peer identity proof.
                                require_control_peer(mover_fs::socket_peer_uid(&stream)?)?;
                                stream.set_read_timeout(Some(Duration::from_millis(100)))?;
                                stream.set_write_timeout(Some(Duration::from_millis(100)))?;
                                let mut bytes = Vec::new();
                                (&mut stream).take(257).read_to_end(&mut bytes)?;
                                if bytes.len() > 256 {
                                    return Err("control request too large".into());
                                }
                                let r: Request = serde_json::from_slice(&bytes)?;
                                if r.version != 1
                                    || !["status", "stop"].contains(&r.command.as_str())
                                    || r.instance_id.as_ref().is_some_and(|v| v != &identity)
                                {
                                    return Err(
                                        "invalid control request or instance changed".into()
                                    );
                                }
                                thread_guard.validate()?;
                                if r.command == "stop" {
                                    thread_state.request_shutdown();
                                }
                                let snapshot = thread_state.snapshot(&identity);
                                stream.write_all(&serde_json::to_vec(&snapshot)?)?;
                                Ok(())
                            })();
                            if result.is_err() {
                                let _ = stream.shutdown(std::net::Shutdown::Both);
                            }
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                        Err(_) => {
                            thread_state.request_failure("control_listener_failed");
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            lifecycle,
            quit,
            thread: Some(thread),
            path,
            socket,
            guard,
        })
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if self.guard.validate().is_ok() && socket_identity(&self.path).ok() == Some(self.socket) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
fn valid_snapshot(s: &Snapshot) -> bool {
    let Some(wait) = s.shutdown_wait_seconds.filter(|v| (1..=3600).contains(v)) else {
        return false;
    };
    let Some(pid) = s.coordinator_pid.filter(|v| *v > 0) else {
        return false;
    };
    let Some(id) = s.instance_id.as_deref().filter(|v| v.len() <= 64) else {
        return false;
    };
    let Some((owner, start)) = id.split_once(':') else {
        return false;
    };
    if owner.parse::<u32>().ok() != Some(pid)
        || start.parse::<u64>().is_err()
        || s.workers.len() > 64
        || s.workers.contains(&0)
    {
        return false;
    }
    match s.phase.as_str() {
        "Starting" | "Running" => s.shutdown_remaining_ms.is_none(),
        "Draining" => s
            .shutdown_remaining_ms
            .is_some_and(|v| v > 0 && v <= u64::from(wait) * 1000),
        "ShutdownIncomplete" => s.shutdown_remaining_ms == Some(0),
        _ => false,
    }
}
async fn exchange(path: &Path, command: &str, expected: Option<&str>) -> Result<Snapshot> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    tokio::time::timeout(IO_WAIT, async {
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        let bytes = serde_json::to_vec(&Request {
            version: 1,
            command: command.into(),
            instance_id: expected.map(Into::into),
        })?;
        stream.write_all(&bytes).await?;
        stream.shutdown().await?;
        let mut bytes = Vec::new();
        stream.take(4097).read_to_end(&mut bytes).await?;
        if bytes.len() > 4096 {
            return Err("control response too large".into());
        }
        let s: Snapshot = serde_json::from_slice(&bytes)?;
        if s.version != 1
            || !valid_snapshot(&s)
            || expected.is_some_and(|v| s.instance_id.as_deref() != Some(v))
        {
            return Err("control instance changed".into());
        }
        Ok(s)
    })
    .await
    .map_err(|_| "local controller unavailable or timed out")?
}
fn unserved(database: &str) -> Result<(Snapshot, bool)> {
    match instance_ownership(database)? {
        InstanceOwnership::Free | InstanceOwnership::Absent => {
            Ok((Snapshot::local("NoActiveOwner", None), true))
        }
        InstanceOwnership::Held => Ok((
            Snapshot::local(
                "OwnerUnavailable",
                Some("shutdown incomplete; restart blocked"),
            ),
            false,
        )),
    }
}
/// Bounded local observation/control. No source, destination or SQLite access.
pub async fn command(database: &str, stop: bool) -> Result<(Snapshot, bool)> {
    // Validates local state/guard without creating files before connecting.
    let ownership = instance_ownership(database)?;
    let path = socket_path(database)?;
    if ownership != InstanceOwnership::Held {
        return unserved(database);
    }
    let guard_path = Path::new(database)
        .parent()
        .ok_or("local state parent required")?
        .join(mover_fs::INSTANCE_LOCK);
    let metadata = std::fs::symlink_metadata(&guard_path)?;
    let guard_identity = (metadata.dev(), metadata.ino());
    if !path.try_exists()? {
        return Ok((
            Snapshot::local(
                "OwnerUnavailable",
                Some("shutdown incomplete; restart blocked"),
            ),
            false,
        ));
    }
    socket_identity(&path)?;
    let sent = Instant::now();
    let initial = match exchange(&path, if stop { "stop" } else { "status" }, None).await {
        Ok(s) => s,
        Err(_) => {
            return Ok((
                Snapshot::local(
                    "OwnerUnavailable",
                    Some("shutdown incomplete; restart blocked"),
                ),
                false,
            ));
        }
    };
    if !stop {
        let ok = initial.phase != "ShutdownIncomplete" && !initial.failed();
        return Ok((initial, ok));
    }
    let identity = initial
        .instance_id
        .clone()
        .ok_or("missing control identity")?;
    let pid = initial.coordinator_pid.ok_or("missing coordinator PID")?;
    let budget = initial
        .shutdown_remaining_ms
        .ok_or("missing shutdown deadline")?;
    // Subtract the whole first exchange conservatively, never extending the daemon deadline.
    let deadline = sent + Duration::from_millis(budget);
    let mut latest = initial;
    loop {
        if Instant::now() >= deadline {
            latest.phase = "ShutdownIncomplete".into();
            latest.shutdown_remaining_ms = Some(0);
            if !latest.failed() {
                latest.message = Some("shutdown incomplete; restart blocked".into());
            }
            return Ok((latest, false));
        }
        let alive = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(text) => {
                let (stamp, exited) =
                    parsed_stamp(pid, &text).ok_or("cannot establish coordinator exit")?;
                stamp == identity && !exited
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        let metadata = std::fs::symlink_metadata(&guard_path)?;
        if (metadata.dev(), metadata.ino()) != guard_identity {
            return Err("instance guard identity changed; preserve state".into());
        }
        let free = instance_ownership(database)? == InstanceOwnership::Free;
        if !alive && free {
            latest.phase = "Stopped".into();
            latest.shutdown_remaining_ms = Some(0);
            latest.workers.clear();
            let success = !latest.failed();
            if success {
                latest.message = None;
            }
            return Ok((latest, success));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Ok(Ok(s)) = tokio::time::timeout(
            remaining.min(IO_WAIT),
            exchange(&path, "status", Some(&identity)),
        )
        .await
        {
            latest = s;
        } // A lost endpoint is never exit proof.
        let remaining = deadline.saturating_duration_since(Instant::now());
        tokio::time::sleep(remaining.min(Duration::from_millis(50))).await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn control_socket_requires_the_service_peer_uid() {
        let (peer, _) = std::os::unix::net::UnixStream::pair().unwrap();
        let uid = mover_fs::socket_peer_uid(&peer).unwrap();
        assert_eq!(uid, mover_fs::effective_uid());
        super::require_control_peer(uid).unwrap();
        let other = if uid == 0 { 1 } else { 0 };
        assert_eq!(
            super::require_control_peer(other)
                .expect_err("foreign UID must be refused")
                .to_string(),
            "control peer refused"
        );
    }
    use super::*;
    #[test]
    fn controller_rejects_unbounded_deadlines_unknown_phases_and_foreign_process_shapes() {
        let l = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        let id = process_stamp(std::process::id()).unwrap().0;
        let mut s = l.snapshot(&id);
        assert!(valid_snapshot(&s));
        s.shutdown_wait_seconds = Some(3601);
        assert!(!valid_snapshot(&s));
        s.shutdown_wait_seconds = Some(60);
        s.phase = "Draining".into();
        s.shutdown_remaining_ms = Some(u64::MAX);
        assert!(!valid_snapshot(&s));
        s.shutdown_remaining_ms = Some(60000);
        assert!(valid_snapshot(&s));
        s.phase = "Unknown".into();
        assert!(!valid_snapshot(&s));
        s.phase = "ShutdownIncomplete".into();
        s.shutdown_remaining_ms = Some(0);
        assert!(valid_snapshot(&s));
        s.instance_id = Some("foreign".into());
        assert!(!valid_snapshot(&s));
        s.instance_id = Some(id);
        s.workers = vec![1; 65];
        assert!(!valid_snapshot(&s));
    }
    #[test]
    fn first_monotonic_deadline_survives_repeat_requests_and_phase_changes() {
        let l = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        l.request_stop();
        let first = l.state.lock().unwrap().first_stop;
        l.request_stop();
        l.phase("Running");
        assert_eq!(l.state.lock().unwrap().first_stop, first);
        assert_eq!(l.snapshot("test").phase, "Draining");
        l.state.lock().unwrap().first_stop = Some(Instant::now() - Duration::from_secs(61));
        let s = l.snapshot("test");
        assert_eq!(s.phase, "ShutdownIncomplete");
        assert_eq!(s.shutdown_remaining_ms, Some(0));
        assert!(process_stamp(std::process::id()).is_some());
    }
    #[test]
    fn error_stop_preserves_first_reason_and_deadline_through_clean_stop() {
        let lifecycle = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        lifecycle.request_failure("cancellation_settlement_failed");
        let first = lifecycle.state.lock().unwrap().first_stop;
        lifecycle.request_stop();
        lifecycle.request_failure("later_error");
        assert_eq!(lifecycle.state.lock().unwrap().first_stop, first);
        let snapshot = lifecycle.snapshot("test");
        assert!(snapshot.failed());
        assert_eq!(
            snapshot.message.as_deref(),
            Some("service failure: cancellation_settlement_failed")
        );
        assert!(lifecycle.result().is_err());
        lifecycle.state.lock().unwrap().first_stop = Some(Instant::now() - Duration::from_secs(61));
        let expired = lifecycle.snapshot("test");
        assert_eq!(expired.phase, "ShutdownIncomplete");
        assert!(expired.failed());
        assert!(
            expired
                .message
                .unwrap()
                .contains("cancellation_settlement_failed")
        );
        let clean = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        clean.request_stop();
        assert!(!clean.snapshot("test").failed());
        assert!(clean.result().is_ok());
    }
    #[test]
    fn cleanup_stop_cannot_hide_a_startup_error_but_requested_cancel_can_be_clean() {
        let failed = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        failed.request_stop(); // Constructor cleanup, not operator intent.
        assert!(
            failed
                .startup_error("reader startup failed".into())
                .is_err()
        );
        assert!(failed.result().is_err());
        let cancelled = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        cancelled.request_shutdown();
        cancelled.request_stop(); // Cleanup cannot reset the first deadline.
        assert!(cancelled.startup_error("startup cancelled".into()).is_ok());
        cancelled.request_failure("real_failure");
        assert!(cancelled.startup_error("startup cancelled".into()).is_err());
    }
    #[test]
    fn shutdown_trace_is_fixed_and_uses_the_original_stop_instant() {
        let lifecycle = Lifecycle::new(Arc::new(AtomicBool::new(false)), 60);
        lifecycle.request_shutdown();
        let first = lifecycle.state.lock().unwrap().first_stop.unwrap();
        lifecycle.request_stop();
        lifecycle.signal_stop_received(StopSignal::Terminate);
        lifecycle.signal_stop_received(StopSignal::Interrupt);
        assert_eq!(lifecycle.state.lock().unwrap().first_stop, Some(first));
        assert_eq!(
            stage_line(
                ShutdownStage::Readers,
                first,
                first + Duration::from_millis(42)
            ),
            "file-mover: shutdown_stage stage=readers elapsed_ms=42"
        );
        assert_eq!(StopSignal::Interrupt.name(), "SIGINT");
        assert_eq!(StopSignal::Terminate.name(), "SIGTERM");
        assert!(lifecycle.result().is_ok());
    }
}
