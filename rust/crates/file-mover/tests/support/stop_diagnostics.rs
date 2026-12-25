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
    let mut lines = text.lines().rev().take(12).collect::<Vec<_>>();
    lines.reverse();
    let mut output = String::new();
    for line in lines {
        if !output.is_empty() {
            output.push_str("; ");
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
    output.truncate(output.len().min(4096)); // Output is ASCII vocabulary only.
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
