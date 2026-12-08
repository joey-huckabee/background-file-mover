use super::*;
use crate::control::Lifecycle;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    sync::{atomic::AtomicU64, mpsc},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!(
            "fm-notify-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn receive(socket: &UnixDatagram) -> Vec<u8> {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = [0; 256];
    let size = socket.recv(&mut bytes).unwrap();
    bytes[..size].to_vec()
}
fn empty(socket: &UnixDatagram) {
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let error = socket.recv(&mut [0; 256]).unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ));
}
fn lifecycle() -> Arc<Lifecycle> {
    Lifecycle::new(Arc::new(AtomicBool::new(false)), 60)
}
struct Release(Option<mpsc::SyncSender<()>>);
impl Release {
    fn go(&mut self) {
        let _ = self.0.take().unwrap().try_send(());
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.try_send(());
        }
    }
}

#[test]
fn pathname_ready_and_stop_are_exact_ordered_once_and_do_not_unlink_endpoint() {
    let f = Fixture::new();
    let path = f.0.join("notify.sock");
    let socket = UnixDatagram::bind(&path).unwrap();
    let lifecycle = lifecycle();
    let guard = lifecycle.notifications_to(Some(path.clone().into_os_string()));
    empty(&socket); // Registration/Starting alone is not READY.
    assert!(lifecycle.ready());
    assert_eq!(receive(&socket), READY_BYTES);
    assert!(lifecycle.ready()); // No duplicate successful READY.
    lifecycle.request_stop();
    assert!(!lifecycle.ready());
    assert_eq!(receive(&socket), STOP_BYTES);
    lifecycle.request_stop();
    lifecycle.request_failure("SECRET_PATH_OR_TOKEN_MUST_NOT_APPEAR");
    drop(guard);
    empty(&socket); // No duplicate STOPPING or arbitrary failure text.
    assert!(
        path.exists(),
        "notifier must never unlink a manager-owned name"
    );
}
#[test]
fn abstract_socket_and_pre_ready_failure_never_announce_ready() {
    let name = format!(
        "fm-notify-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let endpoint = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let socket = UnixDatagram::bind_addr(&endpoint).unwrap();
    let lifecycle = lifecycle();
    let guard = lifecycle.notifications_to(Some(format!("@{name}").into()));
    lifecycle.request_failure("SECRET_ERROR_MUST_NOT_APPEAR");
    assert!(!lifecycle.ready());
    assert_eq!(receive(&socket), FAILED_BYTES);
    drop(guard);
    empty(&socket);
}
#[test]
fn stop_before_ready_wins_even_if_sender_has_not_connected() {
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    let (entered, waiting) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let mut release = Release(Some(release));
    let mut first = true;
    let guard = Guard::spawn(move || {
        if first {
            first = false;
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        sender.try_clone()
    })
    .unwrap();
    guard.publisher.ready();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    guard.publisher.stopping(false, Instant::now(), 60);
    release.go();
    assert_eq!(receive(&receiver), STOP_BYTES);
    guard.publisher.ready();
    drop(guard);
    empty(&receiver);
}
#[test]
fn unset_and_invalid_addresses_do_not_start_a_notifier() {
    assert!(start(None, None).is_none());
    for bytes in [
        vec![],
        b"relative/SECRET".to_vec(),
        b"@".to_vec(),
        b"/".to_vec(),
        b"/SECRET\0tail".to_vec(),
        vec![b'a'; 109],
    ] {
        assert!(address(&OsString::from_vec(bytes)).is_err());
    }
    assert!(address(&OsString::from_vec(vec![b'@', 0xff])).is_ok());
    assert!(address(OsStr::new(&format!("@{}", "a".repeat(107)))).is_ok());
    assert!(address(OsStr::new(&format!("@{}", "a".repeat(108)))).is_err());
    assert!(address(OsStr::new(&format!("/{}", "a".repeat(106)))).is_ok());
    assert!(address(OsStr::new(&format!("/{}", "a".repeat(107)))).is_err());
    let life = lifecycle();
    let _none = life.notifications_to(None);
    assert!(life.ready());
    life.request_stop();
    assert!(life.result().is_ok());
}
#[test]
fn failed_send_does_not_fail_lifecycle_or_change_its_deadline() {
    let f = Fixture::new();
    let life = lifecycle();
    let guard = life.notifications_to(Some(f.0.join("absent.sock").into_os_string()));
    assert!(life.ready());
    life.request_stop();
    drop(guard);
    assert!(life.result().is_ok());
    assert!(!life.ready());
    assert!(!f.0.join("absent.sock").exists());
}
#[test]
fn a_full_datagram_receiver_never_blocks_the_sender_or_shutdown() {
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    let payload = [b'x'; 4096];
    let mut full = false;
    for _ in 0..4096 {
        match sender.send(&payload) {
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                full = true;
                break;
            }
            Err(error) => panic!("unexpected fixture socket error: {error}"),
        }
    }
    assert!(full, "fixture failed to fill its bounded datagram buffer");
    let guard = Guard::spawn(move || sender.try_clone()).unwrap();
    guard.publisher.ready();
    let started = Instant::now();
    drop(guard);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "nonblocking sender hung"
    );
    drop(receiver);
}
#[test]
fn stuck_auxiliary_connect_has_one_bounded_drain_and_no_custody() {
    let (sender, _receiver) = UnixDatagram::pair().unwrap();
    let (entered, waiting) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let mut release = Release(Some(release));
    let (done, finished) = mpsc::sync_channel(1);
    struct Done(mpsc::SyncSender<()>);
    impl Drop for Done {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let done = Done(done);
    let guard = Guard::spawn(move || {
        let _keep_until_actual_exit = &done;
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
        sender.try_clone()
    })
    .unwrap();
    guard.publisher.ready();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    let started = Instant::now();
    drop(guard);
    let elapsed = started.elapsed();
    // Scheduling slack, not a different production budget (which is 250 ms).
    assert!(
        elapsed < Duration::from_secs(1),
        "auxiliary shutdown took {elapsed:?}"
    );
    release.go();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
}
#[test]
fn child_commands_explicitly_remove_manager_notification_environment() {
    let mut command = Command::new("not-executed");
    for name in [
        "NOTIFY_SOCKET",
        "WATCHDOG_USEC",
        "WATCHDOG_PID",
        "FILE_MOVER_LAB_STARTUP_TIMINGS",
        "FILE_MOVER_QUALIFICATION_REACTOR_RENDEZVOUS",
    ] {
        command.env(name, "SECRET");
    }
    let command = child(command);
    for name in [
        "NOTIFY_SOCKET",
        "WATCHDOG_USEC",
        "WATCHDOG_PID",
        "FILE_MOVER_LAB_STARTUP_TIMINGS",
        "FILE_MOVER_QUALIFICATION_REACTOR_RENDEZVOUS",
    ] {
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == OsStr::new(name) && value.is_none())
        );
    }
}

#[test]
fn repeat_stop_keeps_the_original_notifier_drain_deadline() {
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    let guard = Guard::spawn(move || sender.try_clone()).unwrap();
    let first = Instant::now();
    guard.publisher.stopping(true, first, 60);
    guard
        .publisher
        .stopping(false, first + Duration::from_secs(30), 60);
    assert_eq!(
        guard.publisher.0.deadline.get(),
        Some(&(first + Duration::from_secs(60)))
    );
    assert_eq!(guard.publisher.0.phase.load(Ordering::Acquire), FAILED);
    assert_eq!(receive(&receiver), FAILED_BYTES);
    drop(guard);
    empty(&receiver);
}

#[test]
fn pre_ready_cleanup_defers_stopping_until_the_startup_failure_is_recorded() {
    let f = Fixture::new();
    let path = f.0.join("notify.sock");
    let socket = UnixDatagram::bind(&path).unwrap();
    let life = lifecycle();
    let guard = life.notifications_to(Some(path.into_os_string()));
    life.request_stop(); // An intermediate startup constructor's cleanup.
    empty(&socket);
    life.service_finished(true);
    assert_eq!(receive(&socket), FAILED_BYTES);
    drop(guard);
    empty(&socket);
}

#[test]
fn watchdog_requires_actual_owner_progress_and_never_follows_stopping() {
    use crate::watchdog::{Key, Timing};
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    let timing = Timing {
        interval: Duration::from_secs(4),
        heartbeat: Duration::from_secs(1),
        freshness: Duration::from_secs(2),
    };
    let guard = Guard::spawn_profile(move || sender.try_clone(), Some(timing)).unwrap();
    let registry = &guard.publisher.0.watch.as_ref().unwrap().registry;
    registry.test_keys(&[Key::Writer]);
    let owner = registry.register(Key::Writer).unwrap();
    owner.tick();
    assert!(registry.seal());
    guard.publisher.ready();
    assert_eq!(receive(&receiver), READY_BYTES);
    // Healthy positive control. The test owns this real component capability;
    // the notifier has only the probe and cannot keep it fresh itself.
    owner.tick();
    assert_eq!(receive(&receiver), b"WATCHDOG=1");
    // Let the same owner freeze, retaining it (not merely retiring a component).
    let until = Instant::now() + Duration::from_secs(7);
    loop {
        let bytes = receive(&receiver);
        if bytes == b"STATUS=Critical loop progress stale" {
            break;
        }
        assert_eq!(bytes, b"WATCHDOG=1");
        assert!(
            Instant::now() < until,
            "stale owner did not withhold heartbeat"
        );
    }
    receiver
        .set_read_timeout(Some(Duration::from_millis(2500)))
        .unwrap();
    let error = receiver.recv(&mut [0; 256]).unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ));
    // Actual owner recovery permits feeding again.
    owner.tick();
    let until = Instant::now() + Duration::from_secs(7);
    loop {
        let bytes = receive(&receiver);
        if bytes == b"WATCHDOG=1" {
            break;
        }
        assert_eq!(bytes, b"STATUS=Ready");
        owner.tick();
        assert!(Instant::now() < until);
    }
    guard.publisher.stopping(false, Instant::now(), 60);
    // A previously queued heartbeat may precede STOPPING, never follow it.
    while receive(&receiver) != STOP_BYTES {
        owner.tick();
    }
    owner.tick();
    drop(guard);
    empty(&receiver);
}

#[test]
fn lab_startup_timing_has_only_fixed_phase_and_numeric_microseconds() {
    assert_eq!(
        startup_timing_line(StartupPhase::DaemonPreflight, Duration::from_micros(456)),
        "file-mover: lab_startup_timing daemon_preflight_us=456"
    );
    assert_eq!(
        startup_timing_line(StartupPhase::WriterValidation, Duration::from_micros(123)),
        "file-mover: lab_startup_timing writer_full_validation_us=123"
    );
    assert_eq!(
        startup_timing_line(StartupPhase::ReadPool, Duration::ZERO),
        "file-mover: lab_startup_timing reader_pool_open_us=0"
    );
}
