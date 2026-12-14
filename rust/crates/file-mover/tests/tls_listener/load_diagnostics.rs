//! Bounded scalar-only failure diagnostics; no output on successful test runs.
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::{Error, Write},
    path::Path,
    process::Output,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Serialize)]
struct Row {
    wave: usize,
    index: usize,
    tls_version: &'static str,
    phase: &'static str,
    outcome: &'static str,
    error_kind: Option<String>,
    http_status: Option<u16>,
    elapsed_ms: u128,
    #[serde(skip)]
    began: Instant,
}

pub(super) struct Attempt(Arc<Mutex<Row>>);
impl Attempt {
    pub fn phase(&mut self, phase: &'static str) {
        let mut row = self.0.lock().unwrap_or_else(|p| p.into_inner());
        row.phase = phase;
        row.elapsed_ms = row.began.elapsed().as_millis();
    }
    pub fn io_error(&mut self, error: &Error, handshaking: bool) {
        let mut row = self.0.lock().unwrap_or_else(|p| p.into_inner());
        // write_all also performs the implicit handshake. Do not add another
        // round trip just to measure it; classify a write failure from rustls.
        if row.phase == "handshake" && !handshaking {
            row.phase = "write";
        }
        row.error_kind = Some(format!("{:?}", error.kind()));
        row.outcome = "io_error";
        row.elapsed_ms = row.began.elapsed().as_millis();
    }
    pub fn complete(&mut self, status: Option<u16>) {
        let mut row = self.0.lock().unwrap_or_else(|p| p.into_inner());
        row.http_status = status;
        row.outcome = if status.is_some() {
            "http"
        } else {
            "no_http_response"
        };
        if status.is_none() {
            row.error_kind = Some("NoHttpResponse".into());
        }
        row.elapsed_ms = row.began.elapsed().as_millis();
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {
        let mut row = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if row.outcome == "pending" {
            row.outcome = if std::thread::panicking() {
                "panic"
            } else {
                "unfinished"
            };
            row.error_kind = Some("SetupOrUnfinishedAttempt".into());
            row.elapsed_ms = row.began.elapsed().as_millis();
        }
    }
}

#[derive(Default)]
pub(super) struct FailureLog {
    rows: Vec<Arc<Mutex<Row>>>,
}
impl FailureLog {
    pub fn attempt(&mut self, wave: usize, index: usize, tls_version: &'static str) -> Attempt {
        // Four six-client waves plus the two body-limit clients: fixed budget.
        assert!(self.rows.len() < 26);
        let row = Arc::new(Mutex::new(Row {
            wave,
            index,
            tls_version,
            phase: "setup",
            outcome: "pending",
            error_kind: None,
            http_status: None,
            elapsed_ms: 0,
            began: Instant::now(),
        }));
        self.rows.push(Arc::clone(&row));
        Attempt(row)
    }
}
impl Drop for FailureLog {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let mut stderr = std::io::stderr();
        let _ = writeln!(
            stderr,
            "MIXED_TLS_FAILURE server_admission_counters=not_exposed_by_existing_operator_api"
        );
        for row in &self.rows {
            let mut row = row.lock().unwrap_or_else(|p| p.into_inner());
            if row.outcome == "pending" {
                row.elapsed_ms = row.began.elapsed().as_millis();
            }
            if let Ok(text) = serde_json::to_string(&*row) {
                let _ = writeln!(stderr, "MIXED_TLS_FAILURE {text}");
            }
        }
    }
}

fn stop_excerpt(bytes: &[u8], root: &Path) -> String {
    const INPUT_LIMIT: usize = 4096;
    const OUTPUT_LIMIT: usize = 512;
    let bounded = &bytes[..bytes.len().min(INPUT_LIMIT)];
    if let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(bounded) {
        // Control output is a Snapshot. Never echo arbitrary JSON values,
        // message strings, instance IDs, paths or unrecognized fields.
        let mut safe = serde_json::Map::new();
        if let Some(Value::String(phase)) = object.get("phase") {
            let phase = match phase.as_str() {
                "Starting" | "Running" | "Stopping" | "Stopped" | "ShutdownIncomplete" => {
                    phase.as_str()
                }
                _ => "[redacted]",
            };
            safe.insert("phase".into(), json!(phase));
        }
        for key in ["version", "shutdown_wait_seconds", "shutdown_remaining_ms"] {
            if let Some(number) = object.get(key).and_then(Value::as_u64) {
                safe.insert(key.into(), json!(number));
            }
        }
        if let Some(workers) = object.get("workers").and_then(Value::as_array) {
            safe.insert("worker_count".into(), json!(workers.len()));
        }
        if let Some(message) = object.get("message") {
            safe.insert("message_present".into(), json!(!message.is_null()));
        }
        let mut text = Value::Object(safe).to_string();
        text.truncate(OUTPUT_LIMIT);
        return text;
    }
    // A vocabulary projection is deliberately lossy: an arbitrary error
    // string may contain credentials, not just paths with recognizable names.
    let root = root.to_string_lossy();
    let mut words = Vec::new();
    for token in String::from_utf8_lossy(bounded).split_whitespace().take(64) {
        let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/');
        let word = if token == root.as_ref()
            || token
                .strip_prefix(root.as_ref())
                .is_some_and(|rest| rest.starts_with('/'))
        {
            "<fixture>"
        } else {
            match token.to_ascii_lowercase().as_str() {
                "file-mover" => "file-mover",
                "control" => "control",
                "command" => "command",
                "service" => "service",
                "failure" => "failure",
                "error" => "error",
                "socket" => "socket",
                "connection" => "connection",
                "refused" => "refused",
                "reset" => "reset",
                "peer" => "peer",
                "timed" => "timed",
                "out" => "out",
                "no" => "no",
                "such" => "such",
                "file" => "file",
                "or" => "or",
                "directory" => "directory",
                "permission" => "permission",
                "denied" => "denied",
                "shutdown" => "shutdown",
                "incomplete" => "incomplete",
                "restart" => "restart",
                "blocked" => "blocked",
                _ => "[redacted]",
            }
        };
        words.push(word);
    }
    let mut text = words.join(" ");
    text.truncate(OUTPUT_LIMIT);
    text
}

pub(super) fn stop_failure(
    output: &Output,
    root: &Path,
    service_alive: Option<bool>,
    probe_error_kind: Option<String>,
) -> String {
    json!({
        "command_exit_status": output.status.to_string(),
        "command_exit_code": output.status.code(),
        "service_alive": service_alive,
        "service_probe_error_kind": probe_error_kind,
        "stdout_bytes": output.stdout.len(),
        "stderr_bytes": output.stderr.len(),
        "stdout_excerpt": stop_excerpt(&output.stdout, root),
        "stderr_excerpt": stop_excerpt(&output.stderr, root),
        "stdout_truncated": output.stdout.len() > 4096,
        "stderr_truncated": output.stderr.len() > 4096,
    })
    .to_string()
}

#[test]
fn stop_failure_excerpts_preserve_status_without_secrets_or_external_paths() {
    use std::os::unix::process::ExitStatusExt;
    let output = Output {
        status: std::process::ExitStatus::from_raw(2 << 8),
        stdout: serde_json::to_vec(&json!({
            "phase": "ShutdownIncomplete", "shutdown_remaining_ms": 0,
            "workers": [1, 2], "message": "PRIVATE_PASSWORD /etc/shadow",
            "cookie": "PRIVATE_COOKIE", "key": "/tmp/native-other/credentials/key"
        }))
        .unwrap(),
        stderr: b"file-mover: connection refused /tmp/native-test/operator/api.sock \
            /tmp/native-testing/SECRET /etc/shadow PRIVATE_PASSWORD\x1b"
            .to_vec(),
    };
    let text = stop_failure(&output, Path::new("/tmp/native-test"), Some(true), None);
    for secret in ["PRIVATE", "/etc", "/tmp", "credentials", "SECRET", "\u{1b}"] {
        assert!(!text.contains(secret));
    }
    let record: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(record["command_exit_code"], 2);
    assert_eq!(record["service_alive"], true);
    assert!(
        record["stdout_excerpt"]
            .as_str()
            .unwrap()
            .contains("ShutdownIncomplete")
    );
    assert!(
        record["stderr_excerpt"]
            .as_str()
            .unwrap()
            .contains("<fixture>")
    );
}

#[test]
fn stop_failure_unknown_or_large_output_is_redacted_and_bounded() {
    let raw = b"PRIVATE_VALUE ".repeat(1000);
    let text = stop_excerpt(&raw, Path::new("/tmp/native-test"));
    assert!(text.len() <= 512);
    assert!(!text.contains("PRIVATE_VALUE"));
    let text = stop_excerpt(
        b"{\"phase\":\"PRIVATE_PHASE\"}",
        Path::new("/tmp/native-test"),
    );
    assert!(!text.contains("PRIVATE_PHASE"));
    assert_eq!(stop_excerpt(&[], Path::new("/tmp/native-test")), "");
}

#[test]
fn error_diagnostics_keep_kind_and_phase_without_private_error_text() {
    let mut log = FailureLog::default();
    let mut trace = log.attempt(2, 1, "TLS1.3");
    trace.phase("read");
    trace.io_error(
        &Error::new(
            std::io::ErrorKind::ConnectionReset,
            "PRIVATE_COOKIE_AND_BODY",
        ),
        false,
    );
    let row = trace.0.lock().unwrap();
    let text = serde_json::to_string(&*row).unwrap();
    assert!(!text.contains("PRIVATE_COOKIE_AND_BODY"));
    assert_eq!(row.phase, "read");
    assert_eq!(row.error_kind.as_deref(), Some("ConnectionReset"));
    assert_eq!((row.wave, row.index, row.tls_version), (2, 1, "TLS1.3"));
}

#[test]
fn implicit_handshake_errors_distinguish_handshake_from_application_write() {
    for handshaking in [true, false] {
        let mut log = FailureLog::default();
        let mut trace = log.attempt(0, 0, "TLS1.2");
        trace.phase("handshake");
        trace.io_error(
            &Error::from(std::io::ErrorKind::ConnectionReset),
            handshaking,
        );
        assert_eq!(
            trace.0.lock().unwrap().phase,
            if handshaking { "handshake" } else { "write" }
        );
    }
}
