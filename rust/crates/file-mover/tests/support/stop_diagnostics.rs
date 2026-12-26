//! Failure-only signal-stop diagnostics. No service policy or wait-bound change.
use super::load_diagnostics::Diagnostics;
use std::{
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            process::ExitStatusExt,
        },
    },
    path::{Component, Path},
    process::{Child, ExitStatus},
};
/// User-approved test thresholds, independent of the daemon's shutdown budget.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StopWait {
    Wait,
    Slow,
    Hang,
}
#[derive(Default)]
pub(super) struct StopDeadlines {
    warned: bool,
}
impl StopDeadlines {
    pub(super) fn observe(&mut self, elapsed: std::time::Duration) -> StopWait {
        if elapsed >= std::time::Duration::from_secs(30) {
            return StopWait::Hang;
        }
        if !self.warned && elapsed >= std::time::Duration::from_secs(5) {
            self.warned = true;
            return StopWait::Slow;
        }
        StopWait::Wait
    }
}
fn pressure_numbers(text: &str) -> Option<String> {
    let mut result = Vec::new();
    for line in text.lines() {
        let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
        let [kind, a, b, c, d] = fields.as_slice() else {
            return None;
        };
        if !["some", "full"].contains(kind) || result.iter().any(|(key, _)| key == kind) {
            return None;
        }
        let mut values = Vec::new();
        for (field, key) in [a, b, c, d]
            .into_iter()
            .zip(["avg10", "avg60", "avg300", "total"])
        {
            let value = field.strip_prefix(&format!("{key}="))?;
            if value.is_empty() || value.len() > 20 {
                return None;
            }
            if key == "total" {
                value.parse::<u64>().ok()?;
            } else {
                if !value.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                    return None;
                }
                let number = value.parse::<f64>().ok()?;
                if !number.is_finite() {
                    return None;
                }
            }
            values.push(format!("{kind}_{key}={value}"));
        }
        result.push((*kind, values.join(" ")));
    }
    if result.len() != 2 {
        return None;
    }
    Some(
        result
            .into_iter()
            .map(|(_, values)| values)
            .collect::<Vec<_>>()
            .join(" "),
    )
}
pub(super) fn io_pressure() -> String {
    small_proc(Path::new("/proc/pressure/io"), 4096)
        .ok()
        .and_then(|text| pressure_numbers(&text))
        .unwrap_or_else(|| "unavailable".into())
}
#[test]
fn stop_thresholds_warn_once_at_five_and_fail_only_at_thirty() {
    use std::time::Duration;
    let mut deadlines = StopDeadlines::default();
    for (ms, expected) in [
        (4999, StopWait::Wait),
        (5000, StopWait::Slow),
        (6000, StopWait::Wait),
        (29999, StopWait::Wait),
        (30000, StopWait::Hang),
    ] {
        assert_eq!(deadlines.observe(Duration::from_millis(ms)), expected);
    }
}
#[test]
fn pressure_sample_accepts_only_fixed_numeric_fields() {
    let sample = "some avg10=1.23 avg60=0.00 avg300=0.10 total=123\n\
                  full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n";
    assert!(pressure_numbers(sample).unwrap().contains("some_total=123"));
    for bad in [
        sample.replace("1.23", "CANARY"),
        sample.replace("1.23", "NaN"),
        sample.replace("total=123", "path=/secret"),
        sample.replace("full", "some"),
    ] {
        assert!(pressure_numbers(&bad).is_none());
    }
}
const TAIL: usize = 8192;
const READS: usize = 16;
// Fixed source vocabulary only: never print arbitrary error strings, paths,
// request JSON, credentials or environment values from service stderr.
const REASONS: &[&str] = &[
    "cancellation_settlement_failed",
    "claim_thread_exited",
    "claim_thread_panicked",
    "claim_thread_start_failed",
    "control_listener_failed",
    "delivery_capacity_persist_failed",
    "delivery_deferral_persist_failed",
    "delivery_discovery_failed",
    "delivery_eligibility_failed",
    "delivery_problem_persist_failed",
    "delivery_retry_persist_failed",
    "delivery_thread_panicked",
    "delivery_thread_start_failed",
    "destination_cleanup_discovery_failed",
    "destination_cleanup_eligibility_failed",
    "destination_cleanup_persist_failed",
    "destination_refusal_persist_failed",
    "instance_guard_invalid",
    "observation_thread_panicked",
    "reader_connection_unhealthy",
    "reader_monitor_panicked",
    "reader_thread_panicked",
    "retained_deletion_discovery_failed",
    "retained_deletion_persist_failed",
    "service_failed",
    "source_cleanup_discovery_failed",
    "source_cleanup_eligibility_failed",
    "source_cleanup_persist_failed",
    "source_space_exited_before_readiness",
    "source_space_sequence_exhausted",
    "source_space_thread_panicked",
    "startup_failed",
    "startup_supervisor_disconnected",
    "tls_executor_failed",
    "watchdog_progress_incomplete",
    "watchdog_registration_failed",
    "worker_exited_before_readiness",
];
// Closed program/kernel vocabulary; unknown values are marked, never echoed.
const THREAD_NAMES: &[&str] = &[
    "unavailable",
    "file-mover",
    "qualification-d",
    "qualification-r",
    "mover-sqlite",
    "mover-read-moni",
    "mover-read-0",
    "mover-read-1",
    "mover-read-2",
    "mover-read-3",
    "mover-read-4",
    "mover-read-5",
    "mover-read-6",
    "mover-read-7",
    "mover-status",
    "mover-local-cla",
    "mover-local-del",
    "mover-delivery-",
    "mover-source-sp",
    "mover-source-bo",
    "mover-lifecycle",
    "mover-account",
    "mover-notify",
    "mover-log-stder",
    "mover-log-file",
    "mover-tls-loade",
    "mover-tls-ipc",
    "mover-tls-execu",
    "admin-verifier",
    "lab-signal",
    "tokio-runtime-w",
];
const KERNEL_WAITS: &[&str] = &[
    "unavailable",
    "0",
    "do_epoll_wait",
    "ep_poll",
    "futex_do_wait",
    "futex_wait_queue_me",
    "futex_wait_queue",
    "futex_wait",
    "futex_wait_multiple",
    "do_futex",
    "hrtimer_nanosleep",
    "do_nanosleep",
    "pipe_read",
    "pipe_write",
    "wait_woken",
    "do_wait",
    "kernel_wait4",
    "wait_for_completion",
    "wait_for_completion_killable",
    "wait_for_completion_io",
    "wait_for_completion_state",
    "bit_wait",
    "bit_wait_io",
    "folio_wait_bit_common",
    "filemap_fdatawait_range",
    "io_schedule",
    "schedule",
    "schedule_timeout",
    "schedule_hrtimeout_range_clock",
    "jbd2_log_wait_commit",
    "jbd2_complete_transaction",
    "wait_on_page_bit_common",
    "wait_on_page_bit",
    "wait_on_buffer",
    "__wait_on_buffer",
    "balance_dirty_pages",
    "balance_dirty_pages_ratelimited",
    "nfs_wait_bit_killable",
    "nfs_wait_on_request",
    "nfs_wait_on_seqid",
    "rpc_wait_bit_killable",
    "rpc_wait_for_completion_task",
    "xprt_wait_for_buffer_space",
    "__skb_wait_for_more_packets",
    "unix_stream_read_generic",
    "unix_stream_data_wait",
    "inet_csk_accept",
    "do_sys_poll",
    "poll_schedule_timeout",
    "do_select",
    "sk_wait_data",
];
const SHUTDOWN_STAGES: &[&str] = &[
    "connections",
    "tls_executor",
    "password_verifier",
    "account_control",
    "admin_ingress",
    "endpoints",
    "native_ingress",
    "worker_drop",
    "worker_drain",
    "readers",
    "claim_queue_stop",
    "status_join",
    "claim_join",
    "delivery_joins",
    "worker_fields",
    "done",
    "exit",
];
fn gone(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(3)
}
fn task_state(stat: &str) -> Option<&str> {
    let state = stat.rsplit_once(") ")?.1.split_ascii_whitespace().next()?;
    (state.len() == 1 && "RSDZTtXxKWPI".contains(state)).then_some(state)
}
fn thread_line(tid: u32, comm: &str, state: &str, wchan: &str) -> String {
    let comm = if THREAD_NAMES.contains(&comm) {
        comm
    } else {
        "[redacted]"
    };
    let wchan = if KERNEL_WAITS.contains(&wchan) {
        wchan
    } else {
        "[redacted]"
    };
    format!("stop_thread tid={tid} comm={comm} state={state} wchan={wchan}")
}
fn fixed_line(line: &str) -> Option<String> {
    let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
    match fields.as_slice() {
        ["file-mover:", "shutdown_stage", stage, elapsed] => {
            let stage = stage.strip_prefix("stage=")?;
            let elapsed = elapsed.strip_prefix("elapsed_ms=")?;
            if !SHUTDOWN_STAGES.contains(&stage) || elapsed.len() > 20 {
                return None;
            }
            let elapsed = elapsed.parse::<u64>().ok()?;
            Some(format!(
                "file-mover: shutdown_stage stage={stage} elapsed_ms={elapsed}"
            ))
        }
        [
            "file-mover:",
            "stop_signal_received",
            "signal=SIGINT" | "signal=SIGTERM",
        ] => Some(fields.join(" ")),
        ["stop_thread", tid, comm, state, wchan] => {
            let tid = tid.strip_prefix("tid=")?;
            if tid.len() > 10 {
                return None;
            }
            let state = state.strip_prefix("state=")?;
            if state != "unavailable" && (state.len() != 1 || !"RSDZTtXxKWPI".contains(state)) {
                return None;
            }
            Some(thread_line(
                tid.parse().ok()?,
                comm.strip_prefix("comm=")?,
                state,
                wchan.strip_prefix("wchan=")?,
            ))
        }
        _ => None,
    }
}
pub(super) fn shutdown_receipt(line: &str) -> bool {
    (line.starts_with("file-mover: shutdown_stage ")
        || line.starts_with("file-mover: stop_signal_received "))
        && fixed_line(line).as_deref() == Some(line)
}
fn small_proc(path: &Path, cap: usize) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    String::from_utf8(bytes).map_err(|_| std::io::ErrorKind::InvalidData.into())
}
fn snapshot_tasks(root: &Path) -> String {
    snapshot_tasks_with_budget(root, std::time::Duration::from_millis(100))
}
fn snapshot_tasks_with_budget(root: &Path, budget: std::time::Duration) -> String {
    const THREADS: usize = 64;
    let started = std::time::Instant::now();
    let mut tids = Vec::new();
    let mut errors = 0;
    let mut vanished = 0;
    let mut truncated = false;
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            return format!(
                "stop_threads unavailable={}",
                if gone(&e) { "gone" } else { "read_error" }
            );
        }
    };
    for (index, entry) in entries.take(257).enumerate() {
        if index == 256 {
            truncated = true;
            break;
        }
        match entry {
            Ok(entry) => {
                if let Some(tid) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    tids.push(tid);
                }
            }
            Err(e) if gone(&e) => vanished += 1,
            Err(_) => errors += 1,
        }
    }
    tids.sort_unstable();
    if tids.len() > THREADS {
        truncated = true;
        tids.truncate(THREADS);
    }
    let mut output = String::new();
    for tid in tids {
        if started.elapsed() >= budget {
            truncated = true;
            break;
        }
        let task = root.join(tid.to_string());
        let row = (|| -> std::io::Result<String> {
            let mut field = |name: &str, cap| -> std::io::Result<Option<String>> {
                match small_proc(&task.join(name), cap) {
                    Ok(value) => Ok(Some(value)),
                    Err(e) if gone(&e) => Err(e),
                    Err(_) => {
                        errors += 1;
                        Ok(None)
                    }
                }
            };
            let comm = field("comm", 64)?;
            let stat = field("stat", 4096)?;
            let wchan = field("wchan", 256)?;
            let state = match stat.as_deref().map(task_state) {
                Some(Some(state)) => state,
                Some(None) => {
                    errors += 1;
                    "unavailable"
                }
                None => "unavailable",
            };
            Ok(thread_line(
                tid,
                comm.as_deref()
                    .unwrap_or("unavailable")
                    .trim_end_matches('\n'),
                state,
                wchan
                    .as_deref()
                    .unwrap_or("unavailable")
                    .trim_end_matches('\n'),
            ))
        })();
        match row {
            Ok(row) => {
                if output.len() + row.len() + 2 > 8192 {
                    truncated = true;
                    break;
                }
                if !output.is_empty() {
                    output.push_str("; ");
                }
                output.push_str(&row);
            }
            Err(e) if gone(&e) => vanished += 1,
            Err(_) => errors += 1,
        }
    }
    format!(
        "stop_threads=[{output}] truncated={truncated} vanished={vanished} \
        errors={errors} capture_ms={}",
        started.elapsed().as_millis()
    )
}
/// Deadline-only, before SIGKILL. Reads no environ, cmdline, stacks or payload.
pub(super) fn thread_snapshot(pid: u32) -> String {
    snapshot_tasks(&std::path::PathBuf::from(format!("/proc/{pid}/task")))
}

fn excerpt(bytes: &[u8]) -> String {
    let bytes = &bytes[bytes.len().saturating_sub(TAIL)..];
    let text = String::from_utf8_lossy(bytes);
    let words = [
        "file-mover",
        "service",
        "failure",
        "preserve",
        "state",
        "and",
        "inspect",
        "Delivery",
        "delivery",
        "problem",
        "record",
        "failed",
        "retry",
        "persistence",
        "requires",
        "reconciliation",
        "destination",
        "binding",
        "refused",
        "worker",
        "thread",
        "panicked",
        "at",
        "SQLite",
        "I/O",
        "database",
        "is",
        "locked",
        "busy",
        "WorkerStopped",
        "AllocationRecoveryRequired",
        "CorruptState",
        "InvalidContext",
        "errno=5",
        "errno=17",
        "errno=28",
        "staging_allocation_sync",
        "staging_directory_sync",
        "manifest_allocation_sync",
        "stopped",
        "cancelled",
        "store",
        "owner",
        "command",
        "timed",
        "out",
        "ShutdownIncomplete",
        "shutdown",
        "incomplete",
        "restart",
        "blocked",
    ];
    let mut lines = text.lines().rev().take(32).collect::<Vec<_>>();
    lines.reverse();
    let mut output = String::new();
    for line in lines {
        if !output.is_empty() {
            output.push_str("; ");
        }
        if let Some(line) = fixed_line(line) {
            output.push_str(&line);
            continue;
        }
        for word in line.split_ascii_whitespace().take(40) {
            let word = word.trim_matches(|c: char| {
                !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '/' | '=')
            });
            output.push_str(if words.contains(&word) || REASONS.contains(&word) {
                word
            } else {
                "[redacted]"
            });
            output.push(' ');
        }
    }
    // Keep the most recent evidence if redaction expands the bounded tail.
    let excess = output.len().saturating_sub(4096);
    output.drain(..excess); // Output is ASCII vocabulary only.
    output
}
fn read_tail(reader: &mut impl Read) -> (Vec<u8>, &'static str) {
    let mut tail = Vec::new();
    let mut bytes = [0; 4096];
    // No unbounded EOF wait: caller makes the pipe nonblocking. A descendant
    // retaining stderr cannot stall a test already observing service exit.
    for _ in 0..READS {
        match reader.read(&mut bytes) {
            Ok(0) => return (tail, "eof"),
            Ok(n) => {
                tail.extend_from_slice(&bytes[..n]);
                let excess = tail.len().saturating_sub(TAIL);
                tail.drain(..excess);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return (tail, "would_block"),
            Err(_) => return (tail, "read_error"),
        }
    }
    (tail, "read_cap_65536")
}
const RAW_MARKER: &str = ".raw-stop-stderr-captured";

fn raw_tail(
    root: &Path,
    directory: Option<&std::ffi::OsStr>,
    ci: bool,
    pid: u32,
    bytes: &[u8],
) -> std::io::Result<bool> {
    let Some(directory) = directory.filter(|_| !ci) else {
        return Ok(false);
    };
    let directory = Path::new(directory);
    let mut parts = directory.components();
    if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
        return Err(std::io::Error::other(
            "private capture directory must be one relative name",
        ));
    }
    let owner = std::fs::symlink_metadata(root)?;
    if !owner.is_dir() || owner.mode() & 0o077 != 0 {
        return Err(std::io::Error::other("private fixture root required"));
    }
    let path = root.join(directory);
    match std::fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_dir() || metadata.uid() != owner.uid() || metadata.mode() & 0o077 != 0 {
        return Err(std::io::Error::other("private capture directory refused"));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path.join(format!("stop-{pid}.stderr")))?;
    file.write_all(&bytes[bytes.len().saturating_sub(TAIL)..])?;
    file.sync_all()?;
    std::fs::File::open(&path)?.sync_all()?;
    let marker = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(RAW_MARKER))?;
    marker.sync_all()?;
    std::fs::File::open(root)?.sync_all()?;
    Ok(true)
}

pub(super) fn preserve_raw_fixture(root: &Path) -> bool {
    std::fs::symlink_metadata(root.join(RAW_MARKER)).is_ok_and(|m| m.is_file())
}

pub(super) fn failure(
    child: &mut Child,
    requested: &str,
    status: ExitStatus,
    diagnostics: Option<&Diagnostics>,
    root: Option<&Path>,
) -> String {
    let (bytes, source) = if let Some(diagnostics) = diagnostics {
        diagnostics.finish();
        (
            diagnostics.captured_text().into_bytes(),
            "bounded_diagnostic_capture",
        )
    } else if let Some(stderr) = child.stderr.take() {
        // Linux O_NONBLOCK on both supported x86_64/aarch64 ABIs. Reopen
        // our held pipe FD through /proc with independent file flags, using
        // std only (no new dependency, unsafe code or blocking EOF wait).
        const O_NONBLOCK: i32 = 0o4000;
        match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(format!("/proc/self/fd/{}", stderr.as_raw_fd()))
        {
            Ok(mut reader) => read_tail(&mut reader),
            Err(_) => (Vec::new(), "nonblocking_setup_failed"),
        }
    } else {
        (Vec::new(), "stderr_already_consumed")
    };
    let raw = root.map_or("disabled", |root| {
        let directory = std::env::var_os("FILE_MOVER_TEST_RAW_STDERR_DIR");
        let ci = std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some();
        match raw_tail(root, directory.as_deref(), ci, child.id(), &bytes) {
            Ok(true) => "written_private_fixture_preserved",
            Ok(false) => "disabled",
            Err(_) => "refused_or_failed",
        }
    });
    format!(
        "signal stop failed: pid={} requested={requested} status={status} code={:?} \
         signal={:?} core_dumped={} service_alive=false stderr_source={source} \
         raw_stderr_capture={raw} stderr_tail_sanitized={}",
        child.id(),
        status.code(),
        status.signal(),
        status.core_dumped(),
        excerpt(&bytes)
    )
}

#[test]
fn signal_stop_excerpt_keeps_failure_reason_but_never_echoes_private_values() {
    let mut bytes = vec![b'x'; TAIL * 2];
    bytes.extend_from_slice(b"\nDelivery 99 problem record failed: SQLite: database is locked\n");
    bytes.extend_from_slice(b"file-mover: service failure: delivery_problem_persist_failed; ");
    bytes.extend_from_slice(
        b"preserve state and inspect /private/credential CANARY {\"secret\":17}",
    );
    let text = excerpt(&bytes);
    assert!(text.contains("delivery_problem_persist_failed"));
    assert!(text.contains("database is locked"));
    assert!(!text.contains("CANARY") && !text.contains("credential") && !text.contains("secret"));
    assert!(text.len() <= 4096);
}
#[test]
fn signal_stop_tail_read_has_a_byte_cap_and_never_waits_for_descendant_eof() {
    let (bytes, source) = read_tail(&mut std::io::repeat(b'x'));
    assert_eq!(bytes.len(), TAIL);
    assert_eq!(source, "read_cap_65536");
    let (mut reader, _held_writer) = std::os::unix::net::UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    assert_eq!(read_tail(&mut reader), (Vec::new(), "would_block"));
}

#[test]
fn signal_stop_report_includes_observed_code_and_sanitized_pipe_tail() {
    let mut child = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            concat!(
                "printf 'file-mover: service failure: delivery_retry_persist_failed; ",
                "/private/credential CANARY' >&2; exit 1"
            ),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let status = child.wait().unwrap();
    let report = failure(&mut child, "-TERM", status, None, None);
    assert!(report.contains("requested=-TERM"));
    assert!(report.contains("code=Some(1)") && report.contains("signal=None"));
    assert!(report.contains("stderr_source=eof"));
    assert!(report.contains("delivery_retry_persist_failed"));
    assert!(!report.contains("CANARY") && !report.contains("credential"));
}

#[test]
fn raw_stop_tail_is_private_opt_in_bounded_and_refuses_unsafe_paths() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("raw-stop-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!raw_tail(&root, None, false, 1, b"CANARY").unwrap());
    assert!(!raw_tail(&root, Some("private".as_ref()), true, 1, b"CANARY").unwrap());
    for dir in ["..", "/tmp", "a/b"] {
        assert!(raw_tail(&root, Some(dir.as_ref()), false, 1, b"CANARY").is_err());
    }
    std::os::unix::fs::symlink("/tmp", root.join("linked")).unwrap();
    assert!(raw_tail(&root, Some("linked".as_ref()), false, 1, b"CANARY").is_err());
    let mut bytes = vec![b'x'; TAIL * 2];
    bytes.extend_from_slice(b"CANARY");
    assert!(raw_tail(&root, Some("private".as_ref()), false, 1, &bytes).unwrap());
    let file = root.join("private/stop-1.stderr");
    assert_eq!(std::fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    let saved = std::fs::read(&file).unwrap();
    assert_eq!(saved, bytes[bytes.len() - TAIL..]);
    assert!(preserve_raw_fixture(&root));
    assert!(!excerpt(&saved).contains("CANARY"));
    assert!(raw_tail(&root, Some("private".as_ref()), false, 1, b"replacement").is_err());
    assert_eq!(std::fs::read(file).unwrap(), saved);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stop_trace_sanitizer_keeps_only_fixed_receipts_and_kernel_thread_fields() {
    let input = concat!(
        "file-mover: stop_signal_received signal=SIGTERM\n",
        "file-mover: stop_signal_received signal=SIGINT\n",
        "file-mover: shutdown_stage stage=claim_join elapsed_ms=4999\n",
        "stop_thread tid=71 comm=mover-sqlite state=D wchan=jbd2_log_wait_commit\n",
        "file-mover: shutdown_stage stage=CANARY elapsed_ms=5\n",
        "file-mover: shutdown_stage stage=readers elapsed_ms=/private/token\n",
        "stop_thread tid=72 comm=CANARY state=S wchan=secret_payload\n",
    );
    assert!(shutdown_receipt(
        "file-mover: shutdown_stage stage=readers elapsed_ms=0"
    ));
    assert!(shutdown_receipt(
        "file-mover: shutdown_stage stage=exit elapsed_ms=5000"
    ));
    assert_eq!(
        fixed_line("stop_thread tid=1 comm=unavailable state=unavailable wchan=unavailable"),
        Some("stop_thread tid=1 comm=unavailable state=unavailable wchan=unavailable".into())
    );
    assert!(!shutdown_receipt(
        "file-mover: shutdown_stage stage=readers elapsed_ms=0 CANARY"
    ));
    let output = excerpt(input.as_bytes());
    assert!(output.contains("stop_signal_received signal=SIGTERM"));
    assert!(output.contains("stop_signal_received signal=SIGINT"));
    assert!(output.contains("stage=claim_join elapsed_ms=4999"));
    assert!(output.contains("tid=71 comm=mover-sqlite state=D wchan=jbd2_log_wait_commit"));
    assert!(output.contains("tid=72 comm=[redacted] state=S wchan=[redacted]"));
    for secret in ["CANARY", "/private", "token", "secret_payload"] {
        assert!(!output.contains(secret), "leaked {secret}");
    }
}

#[test]
fn stop_thread_snapshot_is_bounded_sanitized_and_ignores_vanished_tasks() {
    let root = std::env::temp_dir().join(format!("stop-proc-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for tid in 1..=66 {
        let task = root.join(tid.to_string());
        std::fs::create_dir(&task).unwrap();
        if tid == 2 {
            continue;
        } // Gone between enumeration and reading comm.
        std::fs::write(
            task.join("comm"),
            if tid == 3 { "CANARY" } else { "mover-sqlite\n" },
        )
        .unwrap();
        // The embedded comm (including closing parentheses) must never echo.
        std::fs::write(
            task.join("stat"),
            format!("{tid} (CANARY ) nested)) D 1 2 3\n"),
        )
        .unwrap();
        std::fs::write(
            task.join("wchan"),
            if tid == 3 {
                "/private/payload"
            } else {
                "jbd2_log_wait_commit\n"
            },
        )
        .unwrap();
    }
    // An unreadable proc field must not hide the other fields of the task.
    std::fs::remove_file(root.join("4/wchan")).unwrap();
    std::fs::create_dir(root.join("4/wchan")).unwrap();
    std::fs::write(root.join("5/stat"), "invalid CANARY").unwrap();
    // Fixture-I/O scheduling must not make the vocabulary/cap assertions flaky.
    let snapshot = snapshot_tasks_with_budget(&root, std::time::Duration::MAX);
    assert!(snapshot.contains("tid=4 comm=mover-sqlite state=D wchan=unavailable"));
    assert!(snapshot.contains("tid=5 comm=mover-sqlite state=unavailable"));
    assert!(snapshot.contains("errors=2 "));
    assert!(snapshot.contains("comm=mover-sqlite state=D wchan=jbd2_log_wait_commit"));
    assert!(snapshot.contains("tid=3 comm=[redacted] state=D wchan=[redacted]"));
    assert!(snapshot.contains("truncated=true") && snapshot.contains("vanished=1"));
    assert!(!snapshot.contains("CANARY") && !snapshot.contains("private"));
    assert!(snapshot.len() < 8400);
    assert!(gone(&std::io::Error::from_raw_os_error(2)));
    assert!(gone(&std::io::Error::from_raw_os_error(3)));
    assert!(!gone(&std::io::Error::from_raw_os_error(5)));
    let zero = snapshot_tasks_with_budget(&root, std::time::Duration::ZERO);
    assert!(zero.contains("stop_threads=[] truncated=true"));
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(snapshot_tasks(&root), "stop_threads unavailable=gone");
}
