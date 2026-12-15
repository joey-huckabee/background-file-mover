//! Failure-only signal-stop diagnostics. No service policy or wait-bound change.
use super::load_diagnostics::Diagnostics;
use std::{
    io::Read,
    os::{
        fd::AsRawFd,
        unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    },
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
pub(super) fn failure(
    child: &mut Child,
    requested: &str,
    status: ExitStatus,
    diagnostics: Option<&Diagnostics>,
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
    format!(
        "signal stop failed: pid={} requested={requested} status={status} code={:?} \
         signal={:?} core_dumped={} service_alive=false stderr_source={source} \
         stderr_tail_sanitized={}",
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
    let report = failure(&mut child, "-TERM", status, None);
    assert!(report.contains("requested=-TERM"));
    assert!(report.contains("code=Some(1)") && report.contains("signal=None"));
    assert!(report.contains("stderr_source=eof"));
    assert!(report.contains("delivery_retry_persist_failed"));
    assert!(!report.contains("CANARY") && !report.contains("credential"));
}
