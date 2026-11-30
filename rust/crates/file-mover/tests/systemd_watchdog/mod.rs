//! Real service, fake manager, shortened negotiated interval. No candidate unit.
use super::*;
use std::os::unix::net::UnixDatagram;

// Default 120/30/60 remains unchanged; 8/2/4 makes these finite protocol tests.
const INTERVAL: u64 = 8;
struct Running {
    fixture: Fixture,
    socket: UnixDatagram,
    rendezvous: std::path::PathBuf,
    request: Option<std::thread::JoinHandle<(u16, Value)>>,
}
impl Running {
    fn start(point: &str) -> Self {
        Self::start_with_file_concurrency(point, 1)
    }
    fn start_with_file_concurrency(point: &str, concurrency: usize) -> Self {
        let mut fixture = Fixture::uninitialized(300);
        fixture.set_config("delivery_file_concurrency", json!(concurrency));
        assert!(
            initialize_source(&fixture.root.join("config.json"))
                .status
                .success()
        );
        provision_destination(&fixture);
        let rendezvous = fixture.root.join("watchdog-pause");
        std::fs::create_dir(&rendezvous).unwrap();
        std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
        let endpoint = fixture.root.join("notify.sock");
        let socket = UnixDatagram::bind(&endpoint).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command
            .env("NOTIFY_SOCKET", endpoint)
            .env("WATCHDOG_USEC", (INTERVAL * 1_000_000).to_string())
            .env_remove("WATCHDOG_PID")
            .env("FILE_MOVER_QUALIFICATION_PAUSE", point)
            .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
        fixture.start_command(command);
        let running = Self {
            fixture,
            socket,
            rendezvous,
            request: None,
        };
        assert_eq!(
            running.next(Duration::from_secs(5)),
            b"READY=1\nSTATUS=Ready"
        );
        running.heartbeat(); // Positive control before injecting a fault.
        running
    }
    fn next(&self, budget: Duration) -> Vec<u8> {
        let until = Instant::now() + budget;
        loop {
            if let Some(bytes) = self.poll() {
                return bytes;
            }
            assert!(Instant::now() < until, "missing watchdog datagram");
        }
    }
    fn poll(&self) -> Option<Vec<u8>> {
        let mut bytes = [0; 256];
        match self.socket.recv(&mut bytes) {
            Ok(size) => Some(bytes[..size].to_vec()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                None
            }
            Err(e) => panic!("fake manager receive failed: {e}"),
        }
    }
    fn heartbeat(&self) {
        let until = Instant::now() + Duration::from_secs(INTERVAL);
        loop {
            let bytes = self.next(until.saturating_duration_since(Instant::now()));
            if bytes == b"WATCHDOG=1" {
                return;
            }
            assert!(
                bytes.starts_with(b"STATUS="),
                "unexpected datagram: {bytes:?}"
            );
            assert!(Instant::now() < until);
        }
    }
    fn paused(&self, point: &str) {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(marker) = std::fs::read_to_string(self.rendezvous.join("ready"))
                && marker.split_whitespace().nth(1) == Some(point)
            {
                return;
            }
            assert!(
                Instant::now() < until,
                "{point} never reached its real loop/child pause"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn release(&mut self) {
        std::fs::write(self.rendezvous.join("go"), b"").unwrap();
        if let Some(request) = self.request.take() {
            let (code, body) = request.join().unwrap();
            assert!(matches!(code, 409 | 503), "{code}: {body}");
            assert!(
                body["error"] == "source_file_missing" || body["error"] == "handoff_pending",
                "{body}"
            );
        }
    }
    fn stop(&mut self) {
        self.fixture.stop();
        loop {
            let bytes = self.next(Duration::from_secs(5));
            if bytes == b"STOPPING=1\nSTATUS=Stopping" {
                break;
            }
            assert!(bytes.starts_with(b"STATUS=") || bytes == b"WATCHDOG=1");
        }
        assert!(self.poll().is_none(), "heartbeat followed STOPPING");
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        // Always release before joining a request or stopping the owned service.
        let _ = std::fs::write(self.rendezvous.join("go"), b"");
        if let Some(request) = self.request.take() {
            let _ = request.join();
        }
        if self.fixture.child.is_some() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.fixture.stop()));
        }
    }
}
fn prerequisite() -> bool {
    if cfg!(feature = "nfs-qualification") {
        true
    } else {
        eprintln!(
            "SKIP_FIXTURE: watchdog injected-pause regression needs nfs-qualification executable"
        );
        false
    }
}
fn frozen_component(point: &str) {
    if !prerequisite() {
        return;
    }
    let mut running = Running::start(point);
    std::fs::write(running.rendezvous.join("arm"), b"").unwrap();
    if point == "watchdog_writer" {
        let address = running.fixture.address;
        let input = running.fixture.input("watchdog-missing", json!(["absent"]));
        running.request = Some(std::thread::spawn(move || {
            exchange(address, &post_bytes(&input))
        }));
    }
    running.paused(point);
    // Observe the aggregate's stale decision rather than sleeping away an
    // unknown backlog, then require silence for longer than one heartbeat.
    let until = Instant::now() + Duration::from_secs(INTERVAL);
    loop {
        let bytes = running.next(until.saturating_duration_since(Instant::now()));
        if bytes == b"STATUS=Critical loop progress stale" {
            break;
        }
        assert_eq!(bytes, b"WATCHDOG=1");
        assert!(Instant::now() < until);
    }
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        assert!(running.poll().is_none(), "frozen loop still fed watchdog");
    }
    running.release();
    running.heartbeat(); // Recovery, not a service stop or permanently poisoned owner.
    assert_eq!(
        running
            .fixture
            .raw(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .0,
        200
    );
    running.stop();
}
#[test]
fn hung_claim_loop_withholds_watchdog_until_actual_recovery() {
    frozen_component("watchdog_claim_loop");
}
#[test]
fn stalled_writer_withholds_watchdog_until_actual_recovery() {
    frozen_component("watchdog_writer");
}
#[test]
fn long_copy_child_wait_keeps_watchdog_live_and_reports_degraded() {
    long_copy(1);
}
#[test]
fn parallel_multi_file_copy_wait_keeps_watchdog_live_and_reports_degraded() {
    long_copy(2);
}
fn long_copy(concurrency: usize) {
    if !prerequisite() {
        return;
    }
    let mut running = Running::start_with_file_concurrency("copy_chunk", concurrency);
    running.fixture.write("long-copy", &vec![b'x'; 1024 * 1024]);
    let files = if concurrency > 1 {
        // Only the nonempty file reaches copy_chunk, so two children cannot
        // collide creating the rendezvous's exclusive ready marker. The empty
        // sibling must publish while that child is still paused, proving the
        // job actually entered parallel delivery before checking heartbeats.
        running.fixture.write("parallel-empty", b"");
        json!(["long-copy", "parallel-empty"])
    } else {
        json!(["long-copy"])
    };
    let input = running.fixture.input("watchdog-copy", files);
    let (code, reply) = post_unbusy(&running.fixture, &input);
    assert_eq!(code, 202, "{reply}");
    let id = reply["job_id"].as_str().unwrap().to_owned();
    running.paused("copy_chunk");
    if concurrency > 1 {
        wait_status(&running.fixture, &id, 20, |body| {
            body["details"]["files"].as_array().is_some_and(|files| {
                files.len() == 2
                    && files.iter().any(|file| {
                        file["name"] == "parallel-empty" && file["phase"] == "Published"
                    })
            })
        });
        assert!(!running.rendezvous.join("go").exists());
    }
    let until = Instant::now() + Duration::from_secs(INTERVAL + 2);
    let mut pings = Vec::new();
    let mut degraded = false;
    while Instant::now() < until {
        if let Some(bytes) = running.poll() {
            match bytes.as_slice() {
                b"WATCHDOG=1" => pings.push(Instant::now()),
                b"STATUS=Supervised operation pending; supervisor live" => degraded = true,
                _ => panic!("live child wait unexpectedly unhealthy: {bytes:?}"),
            }
        }
    }
    assert!(degraded, "long supervised storage wait was not reported");
    assert!(pings.len() >= 3, "long copy suppressed heartbeats");
    assert!(pings.last().unwrap().duration_since(pings[0]) >= Duration::from_secs(INTERVAL / 2));
    assert!(!running.rendezvous.join("go").exists());
    assert_ne!(status(&running.fixture, &id).1["state"], "Committed");
    running.release();
    wait_status(&running.fixture, &id, 20, |body| {
        body["state"] == "Committed"
    });
    running.stop();
}
