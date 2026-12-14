//! Opt-in diagnostics for the sustained-load fixture only. No runtime changes.
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "load_timeline.rs"]
mod timeline;
pub(super) use timeline::Phase as LoadPhase;

const STDERR_LIMIT: usize = 1024 * 1024;
const RESPONSE_LIMIT: u64 = 1024 * 1024;
#[derive(Default)]
struct Tail {
    bytes: VecDeque<u8>,
    omitted: usize,
    scan_tail: Vec<u8>,
    utf8_tail: Vec<u8>,
    invalid_utf8: bool,
    panicked: bool,
    retry_budget: bool,
    eof: bool,
    error: Option<String>,
}
impl Tail {
    fn append(&mut self, bytes: &[u8]) {
        // Preserve the original audit over the WHOLE stream, including markers
        // split across reads or evicted from the bounded diagnostic tail.
        let mut utf8 = std::mem::take(&mut self.utf8_tail);
        utf8.extend_from_slice(bytes);
        if let Err(error) = std::str::from_utf8(&utf8) {
            if error.error_len().is_none() {
                self.utf8_tail = utf8[error.valid_up_to()..].to_vec();
            } else {
                self.invalid_utf8 = true;
            }
        }
        let mut scan = std::mem::take(&mut self.scan_tail);
        scan.extend_from_slice(bytes);
        self.panicked |= scan.windows(b"panicked".len()).any(|w| w == b"panicked");
        self.retry_budget |= scan
            .windows(b"retry pass used".len())
            .any(|w| w == b"retry pass used");
        self.scan_tail = scan[scan.len().saturating_sub(14)..].to_vec();
        self.bytes.extend(bytes);
        let excess = self.bytes.len().saturating_sub(STDERR_LIMIT);
        self.bytes.drain(..excess);
        self.omitted += excess;
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes.iter().copied().collect::<Vec<_>>()).into_owned()
    }
}
const ATTEMPT_LIMIT: usize = 1024;
#[derive(Clone)]
struct AttemptRow {
    recording: String,
    began: Instant,
    sent: Option<Instant>,
    unix_millis: Option<u128>,
    http: Option<u16>,
    error: Option<String>,
    retry_after_seconds: Option<u64>,
    finished: Option<Instant>,
}
#[derive(Default)]
struct Attempts {
    rows: VecDeque<AttemptRow>,
    omitted: usize,
}
pub(super) struct Attempt<'a> {
    owner: &'a Diagnostics,
    row: Option<AttemptRow>,
}
impl Attempt<'_> {
    pub(super) fn sent(&mut self) {
        let row = self.row.as_mut().unwrap();
        row.sent = Some(Instant::now());
        row.unix_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis());
    }
    pub(super) fn complete(mut self, code: u16, body: &Value) {
        let row = self.row.as_mut().unwrap();
        row.http = Some(code);
        row.error = body["error"].as_str().map(|code| {
            if code.len() <= 64
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                code.to_owned()
            } else {
                "invalid_error_code".to_owned()
            }
        });
        row.retry_after_seconds = body["retry_after_seconds"].as_u64();
    }
}
impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if let Some(mut row) = self.row.take() {
            row.finished = Some(Instant::now());
            let mut attempts = self
                .owner
                .attempts
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if attempts.rows.len() == ATTEMPT_LIMIT {
                attempts.rows.pop_front();
                attempts.omitted += 1;
            }
            attempts.rows.push_back(row);
        }
    }
}
const PROGRESS_LIMIT: usize = 256;
const PROGRESS_ROW_BYTES: usize = 4096;
#[derive(Default)]
struct Progress {
    rows: VecDeque<Value>,
    omitted: usize,
}

struct Reader {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}
pub(super) struct Diagnostics {
    address: SocketAddr,
    maximum_job: u64,
    tail: Arc<Mutex<Tail>>,
    reader: Mutex<Option<Reader>>,
    requests: Mutex<BTreeMap<String, String>>,
    statuses: Mutex<BTreeMap<u64, Value>>,
    reported: Mutex<BTreeSet<String>>,
    attempts: Mutex<Attempts>,
    progress: Mutex<Progress>,
    timeline: Mutex<timeline::Timeline>,
    began: Instant,
}
impl Diagnostics {
    pub(super) fn new(address: SocketAddr, maximum_job: u64) -> Arc<Self> {
        Arc::new(Self {
            address,
            maximum_job,
            tail: Arc::new(Mutex::new(Tail::default())),
            reader: Mutex::new(None),
            requests: Mutex::new(BTreeMap::new()),
            statuses: Mutex::new(BTreeMap::new()),
            reported: Mutex::new(BTreeSet::new()),
            attempts: Mutex::new(Attempts::default()),
            progress: Mutex::new(Progress::default()),
            timeline: Mutex::new(timeline::Timeline::default()),
            began: Instant::now(),
        })
    }
    pub(super) fn load_window(
        &self,
        start: Instant,
        end: Instant,
        first_missing: Instant,
        settle: Duration,
        logging_off: bool,
    ) -> LoadWindowEnd<'_> {
        self.timeline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin(start, end, first_missing, settle, logging_off);
        LoadWindowEnd(self)
    }
    pub(super) fn load_event(
        &self,
        phase: LoadPhase,
        at: Instant,
        job: Option<u64>,
        file: Option<usize>,
    ) {
        self.timeline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(phase, at, job, file);
    }
    fn print_load_timeline(&self) {
        let timeline = self
            .timeline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(Instant::now());
        let Some((summary, events)) = timeline else {
            return;
        };
        eprintln!("SUSTAINED_FAILURE load_timeline {summary}");
        for event in events {
            eprintln!("SUSTAINED_FAILURE load_event {event}");
        }
        let tail = self.tail.lock().unwrap_or_else(|e| e.into_inner());
        let (events, omitted) = timeline::service_events(&tail.text());
        eprintln!(
            concat!(
                "SUSTAINED_FAILURE existing_service_events={} omitted_events={} ",
                "stderr_omitted_bytes={} source=already_captured_logs_only; ",
                "may include pre-load events, correlate unix timestamps; ",
                "missing/lossy logs do not prove no pass"
            ),
            events.len(),
            omitted,
            tail.omitted
        );
        for event in events {
            eprintln!("SUSTAINED_FAILURE service_event {event}");
        }
    }

    /// Test-side memory only. Callers reuse status responses already fetched by
    /// the load monitor; no extra service requests, logging or sleeps.
    pub(super) fn progress(&self, value: Value) {
        let mut row = serde_json::json!({"after_ms":self.began.elapsed().as_millis(),
            "unix_millis":SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d|d.as_millis()),"sample":value});
        if row.to_string().len() > PROGRESS_ROW_BYTES {
            row = serde_json::json!({"after_ms":self.began.elapsed().as_millis(),"sample":"oversized diagnostic row omitted"});
        }
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        if progress.rows.len() == PROGRESS_LIMIT {
            progress.rows.pop_front();
            progress.omitted += 1;
        }
        progress.rows.push_back(row);
    }

    /// Bounded read-only /proc sample from the test process, never from the
    /// service's claim path. Thread CPU ticks include earlier startup work.
    pub(super) fn progress_threads(&self, pid: u32, load_elapsed: Duration) {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            return;
        };
        let mut rows = Vec::new();
        for task in tasks.filter_map(Result::ok).take(32) {
            let Ok(tid) = task.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let read = |field: &str, limit: u64| -> io::Result<String> {
                let mut text = String::new();
                std::fs::File::open(task.path().join(field))?
                    .take(limit)
                    .read_to_string(&mut text)?;
                Ok(text)
            };
            let Ok(comm) = read("comm", 64) else {
                continue;
            };
            let comm = comm.trim();
            if tid != pid
                && comm != "mover-sqlite"
                && comm != "mover-status"
                && !comm.starts_with("mover-local-cla")
                && !comm.starts_with("mover-read-")
            {
                continue;
            }
            let Ok(stat) = read("stat", 1024) else {
                continue;
            };
            let Some((_, fields)) = stat.rsplit_once(')') else {
                continue;
            };
            let fields: Vec<_> = fields.split_whitespace().collect();
            rows.push(
                serde_json::json!({"tid":tid,"comm":comm,"state":fields.first(),
                "utime_ticks":fields.get(11),"stime_ticks":fields.get(12),
                "wchan":read("wchan",128).ok().map(|s|s.trim().to_owned())}),
            );
        }
        self.progress(serde_json::json!({"kind":"thread-progress","pid":pid,
            "load_ms":load_elapsed.as_millis(),"threads":rows,
            "scope":"read-only /proc; no environ, cmdline, signals or stacks"}));
    }

    fn print_progress(&self) {
        let progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        eprintln!(
            "SUSTAINED_FAILURE progress_rows={} omitted={} row_limit={PROGRESS_ROW_BYTES} count_limit={PROGRESS_LIMIT}",
            progress.rows.len(),
            progress.omitted
        );
        for row in &progress.rows {
            eprintln!("SUSTAINED_FAILURE progress {row}");
        }
    }

    /// Only the confirmation client records attempts. No server logging, file
    /// writes or network requests are added, and hot background senders skip it.
    pub(super) fn attempt(&self, input: &Value) -> Attempt<'_> {
        Attempt {
            owner: self,
            row: Some(AttemptRow {
                recording: input["recording_id"]
                    .as_str()
                    .filter(|id| {
                        id.len() <= 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                    })
                    .unwrap_or("invalid_recording_id")
                    .to_owned(),
                began: Instant::now(),
                sent: None,
                unix_millis: None,
                http: None,
                error: None,
                retry_after_seconds: None,
                finished: None,
            }),
        }
    }
    fn print_attempts(&self) {
        let (rows, omitted) = {
            let attempts = self.attempts.lock().unwrap_or_else(|p| p.into_inner());
            (attempts.rows.clone(), attempts.omitted)
        };
        eprintln!(
            "SUSTAINED_FAILURE confirmation_attempts={} omitted_attempts={omitted} limit={ATTEMPT_LIMIT}",
            rows.len()
        );
        for row in rows {
            let finished = row.finished.unwrap_or_else(Instant::now);
            eprintln!(
                "SUSTAINED_FAILURE reask recording_id={} send_unix_millis={:?} send_after_ms={:?} http={:?} error={:?} retry_after_seconds={:?} latency_ms={:?} client_slot_wait_ms={} outcome={}",
                row.recording,
                row.unix_millis,
                row.sent
                    .map(|t| t.saturating_duration_since(self.began).as_millis()),
                row.http,
                row.error,
                row.retry_after_seconds,
                row.sent
                    .map(|t| finished.saturating_duration_since(t).as_millis()),
                row.sent
                    .unwrap_or(finished)
                    .saturating_duration_since(row.began)
                    .as_millis(),
                if row.http.is_some() {
                    "reply"
                } else if row.sent.is_some() {
                    "transport_or_parse_failure"
                } else {
                    "client_slot_deadline_or_cancel"
                },
            );
        }
    }
    pub(super) fn stderr(&self) -> Stdio {
        Stdio::from(self.captured_fd())
    }
    fn captured_fd(&self) -> OwnedFd {
        // A socketpair supplies stdlib read timeouts: no fcntl/dependency or
        // indefinitely blocked pipe-reader join if a descendant retains stderr.
        let (mut read, write) = UnixStream::pair().unwrap();
        read.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let tail = self.tail.clone();
        self.tail.lock().unwrap().eof = false;
        let handle = thread::Builder::new()
            .name("sustained-load-stderr".into())
            .spawn(move || {
                let mut bytes = [0; 4096];
                let mut stopping_at = None;
                loop {
                    if stopping.load(Ordering::Acquire) {
                        let since = stopping_at.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_secs(1) {
                            break;
                        }
                    }
                    match read.read(&mut bytes) {
                        Ok(0) => {
                            tail.lock().unwrap().eof = true;
                            break;
                        }
                        Ok(n) => tail.lock().unwrap().append(&bytes[..n]),
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock
                                    | io::ErrorKind::TimedOut
                                    | io::ErrorKind::Interrupted
                            ) => {}
                        Err(e) => {
                            tail.lock().unwrap().error = Some(e.to_string());
                            break;
                        }
                    }
                }
            })
            .unwrap();
        *self.reader.lock().unwrap() = Some(Reader { stop, handle });
        write.into()
    }
    pub(super) fn finish(&self) {
        let reader = self.reader.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(reader) = reader {
            reader.stop.store(true, Ordering::Release);
            let _ = reader.handle.join();
        }
    }
    pub(super) fn captured_text(&self) -> String {
        self.tail.lock().unwrap_or_else(|e| e.into_inner()).text()
    }
    pub(super) fn audit_stderr(&self) -> io::Result<String> {
        self.finish();
        let tail = self.tail.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &tail.error {
            return Err(io::Error::other(error.clone()));
        }
        if !tail.eof {
            return Err(io::Error::other("captured stderr did not reach EOF"));
        }
        if tail.invalid_utf8 || !tail.utf8_tail.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "service stderr was not UTF-8",
            ));
        }
        let mut text = tail.text();
        if tail.panicked {
            text.push_str("\n[whole-stream audit: panicked]\n");
        }
        if tail.retry_budget {
            text.push_str("\n[whole-stream audit: retry pass used]\n");
        }
        Ok(text)
    }
    pub(super) fn request(&self, input: &Value) {
        let thread = format!("{:?}", thread::current().id());
        let recording = input["recording_id"]
            .as_str()
            .unwrap_or("<missing recording_id>");
        // One entry per test/sender thread (seven), updated once per ready()
        // call, never once per service_busy retry.
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread, recording.to_owned());
    }
    pub(super) fn remember(&self, id: &str, status: &Value) {
        if let Ok(id) = id.parse::<u64>()
            && (1..=self.maximum_job).contains(&id)
        {
            self.statuses
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, status.clone());
        }
    }
    pub(super) fn on_panic(self: &Arc<Self>) -> PanicReport {
        PanicReport(self.clone())
    }
    fn print_stderr(&self) {
        let tail = self.tail.lock().unwrap_or_else(|e| e.into_inner());
        eprintln!(
            "SUSTAINED_FAILURE service stderr so far (tail limit={STDERR_LIMIT}, omitted_bytes={}, eof={}, reader_error={:?}):\n{}",
            tail.omitted,
            tail.eof,
            tail.error,
            tail.text()
        );
    }
    pub(super) fn report(&self, reason: &str) {
        // A bad reply is printed before panic; its unwind guard must not
        // duplicate it. Other failing threads still get their own snapshot.
        let thread = format!("{:?}", thread::current().id());
        if !self
            .reported
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread)
        {
            return;
        }
        eprintln!(
            "SUSTAINED_FAILURE {reason}; last recording_id by thread: {:?}",
            self.requests.lock().unwrap_or_else(|e| e.into_inner())
        );
        // Attempts are always retained in memory, even with server logging OFF.
        self.print_attempts();
        self.print_load_timeline();
        self.print_progress();
        // Print logs first, even if the service has exited or status is stuck.
        self.print_stderr();
        let target = self
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&format!("{:?}", thread::current().id()))
            .cloned();
        for (id, status) in self
            .statuses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            eprintln!(
                "SUSTAINED_FAILURE cached job_id={id} recording_id={} full_status={status}",
                status["details"]["recording_id"]
            );
        }
        // A producer error need not disclose job_id. This fresh fixture has at
        // most 29 jobs: enumerate its bounded ID range, without a resend or
        // writable Store open. Keep the entire status JSON, including problems,
        // missing files and per-file claim/transfer phases, without projection.
        let until = Instant::now() + Duration::from_secs(5);
        for id in 1..=self.maximum_job {
            if Instant::now() >= until {
                eprintln!("SUSTAINED_FAILURE status deadline reached before job_id={id}");
                break;
            }
            match diagnostic_status(self.address, id, until) {
                Ok((code, body)) => {
                    if code == 200 {
                        self.remember(&id.to_string(), &body);
                    }
                    if target
                        .as_deref()
                        .is_some_and(|uuid| body["details"]["recording_id"].as_str() == Some(uuid))
                    {
                        eprintln!(
                            "SUSTAINED_FAILURE target recording_id={} resolved_job_id={id}",
                            body["details"]["recording_id"]
                        );
                    }
                    eprintln!(
                        "SUSTAINED_FAILURE GET job_id={id} recording_id={} http={code} full_status={body}",
                        body["details"]["recording_id"]
                    );
                }
                Err(e) => eprintln!("SUSTAINED_FAILURE GET job_id={id} unavailable: {e}"),
            }
        }
        self.print_stderr();
    }
}
impl Drop for Diagnostics {
    fn drop(&mut self) {
        self.finish();
    }
}
/// Records an early window exit on unwind before Fixture prints diagnostics.
pub(super) struct LoadWindowEnd<'a>(&'a Diagnostics);
impl Drop for LoadWindowEnd<'_> {
    fn drop(&mut self) {
        self.0
            .load_event(LoadPhase::WindowExit, Instant::now(), None, None);
    }
}
pub(super) struct PanicReport(Arc<Diagnostics>);
impl Drop for PanicReport {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.report("test/sender panic (before service teardown)");
        }
    }
}
fn diagnostic_status(address: SocketAddr, id: u64, until: Instant) -> io::Result<(u16, Value)> {
    let timeout = until
        .saturating_duration_since(Instant::now())
        .min(Duration::from_millis(250));
    if timeout.is_zero() {
        return Err(io::Error::other("diagnostic deadline"));
    }
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(
        stream,
        "GET /api/v2/jobs/{id} HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )?;
    let mut raw = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        if Instant::now() >= until {
            return Err(io::Error::other("diagnostic deadline"));
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if raw.len() as u64 + n as u64 > RESPONSE_LIMIT {
            return Err(io::Error::other("status response too large"));
        }
        raw.extend_from_slice(&chunk[..n]);
    }
    let split = raw
        .windows(4)
        .position(|s| s == b"\r\n\r\n")
        .ok_or_else(|| io::Error::other("invalid status framing"))?;
    let head = std::str::from_utf8(&raw[..split]).map_err(io::Error::other)?;
    let code = head
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| io::Error::other("missing status code"))?
        .parse()
        .map_err(io::Error::other)?;
    let body = serde_json::from_slice(&raw[split + 4..]).map_err(io::Error::other)?;
    Ok((code, body))
}

#[test]
fn stderr_tail_is_bounded_and_preserves_evicted_split_audit_markers() {
    let mut tail = Tail::default();
    tail.append(b"panic");
    tail.append(b"ked retry pass us");
    tail.append(b"ed");
    tail.append(&vec![b'x'; STDERR_LIMIT]);
    assert_eq!(tail.bytes.len(), STDERR_LIMIT);
    assert!(tail.omitted > 0);
    assert!(tail.panicked && tail.retry_budget);
    assert!(!tail.text().contains("panicked"));
    tail.append(&[0xc3]);
    tail.append(&[0xa9]); // A valid character split across reads.
    assert!(!tail.invalid_utf8 && tail.utf8_tail.is_empty());
    tail.append(&[0xff]);
    assert!(tail.invalid_utf8);
}
#[test]
fn stderr_reader_drains_before_join_and_preserves_capture_across_service_runs() {
    let diagnostics = Diagnostics::new("127.0.0.1:1".parse().unwrap(), 1);
    for text in [b"first\n".as_slice(), b"second\n"] {
        let fd = diagnostics.captured_fd();
        let mut writer = std::fs::File::from(fd);
        writer.write_all(text).unwrap();
        drop(writer);
        diagnostics.finish();
    }
    assert_eq!(diagnostics.audit_stderr().unwrap(), "first\nsecond\n");
}

#[test]
fn status_capture_preserves_the_full_json_body() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let body = serde_json::json!({"job_id":"3","details":{
        "recording_id":"fixture-uuid","problem":{"errno":28},
        "missing":[{"file_id":"0"}],"claims":[{"complete":false}],
        "transfers":[{"phase":"Intent"}],"extra":"must not be projected away"}});
    let expected = body.clone();
    let server = thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(2);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < until, "diagnostic client did not connect");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("diagnostic listener: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
            assert!(request.len() <= 1024);
        }
        assert!(request.starts_with(b"GET /api/v2/jobs/3 HTTP/1.1"));
        let body = body.to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let response = diagnostic_status(address, 3, Instant::now() + Duration::from_secs(2));
    server.join().unwrap();
    assert_eq!(response.unwrap(), (200, expected));
}
#[test]
fn retained_stderr_descriptor_does_not_prevent_reader_exit_or_pass_a_partial_audit() {
    let diagnostics = Diagnostics::new("127.0.0.1:1".parse().unwrap(), 1);
    let _still_open = diagnostics.captured_fd();
    let start = Instant::now();
    diagnostics.finish();
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(diagnostics.audit_stderr().is_err());
}

#[test]
fn confirmation_attempts_capture_send_reply_delay_and_incomplete_exchange() {
    let diagnostics = Diagnostics::new("127.0.0.1:1".parse().unwrap(), 1);
    let input = serde_json::json!({"recording_id":"2324adcf-e98e-846e-5d1f-26c4d9fbe474"});
    let mut attempt = diagnostics.attempt(&input);
    attempt.sent();
    attempt.complete(
        503,
        &serde_json::json!({"error":"service_busy","retry_after_seconds":1}),
    );
    let mut incomplete = diagnostics.attempt(&input);
    incomplete.sent();
    drop(incomplete);
    let attempts = diagnostics.attempts.lock().unwrap();
    assert_eq!(attempts.rows.len(), 2);
    let reply = &attempts.rows[0];
    assert_eq!(reply.http, Some(503));
    assert_eq!(reply.error.as_deref(), Some("service_busy"));
    assert_eq!(reply.retry_after_seconds, Some(1));
    assert!(reply.sent.is_some() && reply.unix_millis.is_some() && reply.finished.is_some());
    assert_eq!(attempts.rows[1].http, None);
    assert!(attempts.rows[1].sent.is_some() && attempts.rows[1].finished.is_some());
}
#[test]
fn confirmation_attempt_history_is_bounded_and_does_not_capture_raw_error_text() {
    let diagnostics = Diagnostics::new("127.0.0.1:1".parse().unwrap(), 1);
    for _ in 0..=ATTEMPT_LIMIT {
        diagnostics
            .attempt(&serde_json::json!({"recording_id":"fixture-uuid"}))
            .complete(
                503,
                &serde_json::json!({"error":"private path /credential/key"}),
            );
    }
    let attempts = diagnostics.attempts.lock().unwrap();
    assert_eq!(attempts.rows.len(), ATTEMPT_LIMIT);
    assert_eq!(attempts.omitted, 1);
    assert!(
        attempts
            .rows
            .iter()
            .all(|row| row.error.as_deref() == Some("invalid_error_code"))
    );
}

#[test]
fn progress_capture_is_bounded_and_oversized_values_are_not_printed() {
    let diagnostics = Diagnostics::new("127.0.0.1:1".parse().unwrap(), 1);
    for index in 0..PROGRESS_LIMIT + 5 {
        diagnostics.progress(serde_json::json!({"index":index}));
    }
    {
        let progress = diagnostics.progress.lock().unwrap();
        assert_eq!(progress.rows.len(), PROGRESS_LIMIT);
        assert_eq!(progress.omitted, 5);
        assert_eq!(progress.rows.front().unwrap()["sample"]["index"], 5);
    }
    diagnostics
        .progress(serde_json::json!({"arbitrary":"DO_NOT_PRINT".repeat(PROGRESS_ROW_BYTES)}));
    let progress = diagnostics.progress.lock().unwrap();
    assert_eq!(progress.rows.len(), PROGRESS_LIMIT);
    assert_eq!(progress.omitted, 6);
    assert!(
        !progress
            .rows
            .back()
            .unwrap()
            .to_string()
            .contains("DO_NOT_PRINT")
    );
}
