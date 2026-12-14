//! Bounded scalar-only failure diagnostics; no output on successful test runs.
use serde::Serialize;
use std::{
    io::{Error, Write},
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
