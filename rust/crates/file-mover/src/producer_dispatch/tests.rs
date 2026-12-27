use super::*;
use mover_core::{DeliveryPolicy, FileSpec, Submission};
use mover_store::AcceptanceContext;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture {
    handle: Option<Handle>,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "producer-dispatch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let store = Arc::new(Store::open(root.join("jobs.sqlite")).unwrap());
        let handle = Handle::new(store, Lifecycle::new(Arc::new(AtomicBool::new(false)), 5));
        Self {
            handle: Some(handle),
            root,
        }
    }
    fn handle(&self) -> Handle {
        self.handle.as_ref().unwrap().clone()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.handle.take();
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}
fn input(name: &str) -> (Submission, AcceptanceContext) {
    (
        Submission::new(
            "recorder",
            name,
            "/source/current",
            vec![FileSpec::new("data", None).unwrap()],
        )
        .unwrap(),
        AcceptanceContext {
            source_root_id: "source".into(),
            source_root_path: "/source".into(),
            source_relative_directory: "current".into(),
            destination_path: "/destination".into(),
            destination_binding: None,
            policy: DeliveryPolicy {
                destination_id: "destination".into(),
                group_by_generator: true,
                delete_source_after_commit: false,
            },
            missing_retry_seconds: 300,
        },
    )
}
fn enqueue(handle: &Handle, name: &str) -> Pending {
    let (s, c) = input(name);
    let (reply, result) = oneshot::channel();
    handle
        .enqueue(
            (s, c, reply, None),
            result,
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap()
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
#[test]
fn expiry_wakes_without_idle_claim_thread_and_never_accepts_a_job() {
    let f = Fixture::new();
    let handle = f.handle();
    let _first = enqueue(&handle, "active");
    let active = handle.poll().unwrap();
    let (s, c) = input("expired");
    let response =
        runtime().block_on(handle.submit(s, c, None, Instant::now() + Duration::from_millis(30)));
    assert_eq!(response.error, Some("service_busy"));
    assert!(crate::producer_retry_after(&response));
    assert_http_retry_hint(&response, Some(1));
    assert_eq!(handle.0.queue.lock().unwrap().waiting(), 0);
    assert!(handle.poll().is_none());
    assert_eq!(handle.1.job_count().unwrap(), 0);
    handle.finish(&active.ticket);
}
#[test]
fn disconnected_waiter_is_retired_but_disconnected_started_work_retains_slot() {
    let f = Fixture::new();
    let handle = f.handle();
    let waiting = enqueue(&handle, "cancel-before-start");
    let ticket = waiting.ticket.clone();
    drop(waiting);
    assert_eq!(ticket.phase(), Phase::Cancelled);
    assert!(handle.poll().is_none());
    let caller = enqueue(&handle, "lost-reply");
    let active = handle.poll().unwrap();
    drop(caller);
    assert_eq!(active.ticket.phase(), Phase::Started);
    let _next = enqueue(&handle, "next");
    assert!(handle.poll().is_none());
    handle.finish(&active.ticket);
    assert!(handle.poll().is_some());
}
#[test]
fn stop_barrier_drains_waiters_and_prevents_dequeue() {
    let f = Fixture::new();
    let handle = f.handle();
    let mut waiting = enqueue(&handle, "stopped");
    handle.0.lifecycle.request_stop();
    assert!(handle.poll().is_none());
    assert_eq!(waiting.ticket.phase(), Phase::Stopping);
    assert_eq!(
        runtime().block_on(&mut waiting.reply).unwrap().error,
        Some("service_stopping")
    );
    assert_eq!(handle.1.job_count().unwrap(), 0);
}
#[test]
fn unexpected_consumer_exit_fails_closed_and_notifies_waiters() {
    let f = Fixture::new();
    let handle = f.handle();
    let mut waiting = enqueue(&handle, "owner-exit");
    drop(handle.exit_guard());
    assert!(handle.0.lifecycle.stop.load(Ordering::Acquire));
    assert_eq!(
        runtime().block_on(&mut waiting.reply).unwrap().error,
        Some("service_stopping")
    );
}
#[test]
fn full_queue_has_no_overflow_waiters_or_store_admission() {
    let f = Fixture::new();
    let handle = f.handle();
    let _waiters: Vec<_> = (0..5)
        .map(|n| enqueue(&handle, &format!("waiting-{n}")))
        .collect();
    let (s, c) = input("overflow");
    let response =
        runtime().block_on(handle.submit(s, c, None, Instant::now() + Duration::from_secs(10)));
    assert_eq!(response.error, Some("service_busy"));
    assert_http_retry_hint(&response, Some(1));
    assert_eq!(handle.0.queue.lock().unwrap().waiting(), 5);
    assert_eq!(handle.1.job_count().unwrap(), 0);
}

// Serialize replies produced by the actual full/expired dispatch paths above,
// not just hand-built busy() values. Exercise the HTTP writer over a real socket.
fn assert_http_retry_hint(reply: &Response, delay: Option<u64>) {
    use std::io::Read;
    let runtime = runtime();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (server, _) = listener.accept().unwrap();
    server.set_nonblocking(true).unwrap();
    runtime.block_on(async {
        let stream = tokio::net::TcpStream::from_std(server).unwrap();
        let mut stream = crate::ingress::Stream::Tcp(stream);
        crate::write_response(
            &mut stream,
            reply,
            Some("550e8400-e29b-41d4-a716-446655440000".into()),
            true,
        )
        .await;
    });
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    let end = bytes.windows(4).position(|b| b == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&bytes[..end]).unwrap();
    assert!(head.starts_with("HTTP/1.1 503 "), "{head}");
    let hints: Vec<_> = head
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("retry-after")
                .then(|| value.trim())
        })
        .collect();
    let body: serde_json::Value = serde_json::from_slice(&bytes[end + 4..]).unwrap();
    assert_eq!(body["error"], reply.error.unwrap());
    assert_eq!(body["retry_after_seconds"], serde_json::json!(delay));
    if let Some(delay) = delay {
        assert_eq!(hints.len(), 1, "exactly one Retry-After header");
        assert_eq!(hints[0].parse::<u64>().unwrap(), delay);
    } else {
        assert!(hints.is_empty());
    }
    assert_eq!(body["retryable"], true);
    assert_eq!(body["source_paths_released"], false);
    assert_eq!(body.as_object().unwrap().len(), 5);
}
#[test]
fn producer_busy_http_has_matching_delay_and_pending_keeps_unknown_timing() {
    assert_http_retry_hint(&busy(), Some(1));
    assert_http_retry_hint(&pending(), None);
}

#[test]
fn started_timeout_reports_pending_and_keeps_slot_until_worker_exit() {
    let f = Fixture::new();
    let handle = f.handle();
    let caller = enqueue(&handle, "slow-started");
    // Establish Started before arming a short caller deadline. No scheduler-speed
    // assumption or race against an auxiliary thread is needed for this test.
    let active = handle.poll().unwrap();
    let response = runtime().block_on(caller.wait(Instant::now() + Duration::from_millis(20)));
    assert_eq!(active.ticket.phase(), Phase::Started);
    assert_eq!(response.error, Some("handoff_pending"));
    assert!(handle.poll().is_none());
    handle.finish(&active.ticket);
    assert_eq!(handle.1.job_count().unwrap(), 0);
}

#[test]
fn writer_ready_hint_applies_one_replay_credit_without_authorizing_a_reply() {
    let f = Fixture::new();
    let handle = f.handle();
    let (submission, context) = input("ready");
    // Synthetic Store facts only: this unit test exercises classification, not
    // filesystem custody. A real 202 still requires process/validate_handoff.
    let accepted = handle.1.accept(&submission, &context).unwrap();
    let identity = mover_core::ObjectIdentity {
        birth_time: None,
        device: 1,
        inode: 2,
        uid: 1000,
        size: 3,
        modified_seconds: 1,
        modified_nanos: 0,
        links: 1,
    };
    let intent = mover_core::ClaimIntent {
        job_id: accepted.job_id,
        file_index: 0,
        root_path: context.source_root_path.clone(),
        // Claim names are relative to root_path, not absolute source paths.
        source_name: format!(
            "{}/{}",
            context.source_relative_directory,
            submission.files()[0].relative_path()
        ),
        private_name: format!("{}-0", accepted.job_id),
        root: identity.clone(),
        parent: identity.clone(),
        area: identity.clone(),
        source: identity,
    };
    handle.1.begin_claim(&intent).unwrap();
    handle.1.finish_claim(&intent).unwrap();
    let _active = enqueue(&handle, "active");
    let active = handle.poll().unwrap();
    let _normal = enqueue(&handle, "normal");
    let mut replay_caller = enqueue(&handle, "ready");
    handle.1.job_count().unwrap(); // Writer barrier after classification callback.
    handle.finish(&active.ticket);
    let replay = handle.poll().unwrap();
    assert_eq!(replay.payload.0.submission_id(), "ready");
    assert!(
        matches!(
            replay_caller.reply.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ),
        "a scheduling hint must not send a receipt"
    );
    handle.finish(&replay.ticket);
    let _later_replay = enqueue(&handle, "ready");
    handle.1.job_count().unwrap();
    let normal = handle.poll().unwrap();
    assert_eq!(normal.payload.0.submission_id(), "normal");
    handle.finish(&normal.ticket);
    assert_eq!(handle.1.job_count().unwrap(), 1);
}

#[test]
fn elapsed_timer_wait_returns_to_retry_loop_even_with_a_full_producer_queue() {
    let f = Fixture::new();
    let handle = f.handle();
    let waiters: Vec<_> = (0..5)
        .map(|n| enqueue(&handle, &format!("waiting-{n}")))
        .collect();
    // Deterministic timer deadline already reached: the old next() dequeues a
    // producer first, so this assertion fails without the deadline-before-poll fix.
    assert!(handle.next(Duration::ZERO).is_none());
    assert_eq!(handle.0.queue.lock().unwrap().waiting(), 5);
    assert!(waiters.iter().all(|w| w.ticket.phase() == Phase::Queued));
    // After the caller services its due pass, a producer must still get a turn.
    let active = handle.poll().unwrap();
    assert_eq!(active.payload.0.submission_id(), "waiting-0");
    handle.finish(&active.ticket);
}

#[test]
fn timer_deadline_is_rechecked_inside_queue_lock_before_selection() {
    let f = Fixture::new();
    let handle = f.handle();
    let waiting = enqueue(&handle, "ready-at-deadline");
    // Also exercise the check inside selection, not just next()'s outer check.
    assert!(handle.poll_before(Some(Instant::now())).is_none());
    assert_eq!(waiting.ticket.phase(), Phase::Queued);
    let active = handle.poll().unwrap();
    handle.finish(&active.ticket);
}
