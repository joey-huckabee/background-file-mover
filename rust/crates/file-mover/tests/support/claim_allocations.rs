//! Real child/coordinator crash cells; only disposable fixture data is touched.
use super::*;
struct Resume(PathBuf);
impl Drop for Resume {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("go"), b"");
    }
}
fn wait_pause(directory: &std::path::Path) {
    let until = Instant::now() + Duration::from_secs(30);
    while !directory.join("ready").exists() {
        assert!(
            Instant::now() < until,
            "claim allocation boundary not reached"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn wait_exclusion(f: &Fixture) {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match mover_fs::InstanceGuard::for_database(
            f.root.join("state/jobs.sqlite").to_str().unwrap(),
        ) {
            Ok(guard) => {
                // Read-only, under exclusion; never open a second writer alongside the daemon.
                let state =
                    mover_store::StateInspection::open(f.root.join("state/jobs.sqlite")).unwrap();
                assert_eq!(state.summary().retained_jobs, 1);
                drop(state);
                drop(guard);
                return;
            }
            Err(_) => {
                assert!(
                    Instant::now() < until,
                    "old claim child did not relinquish custody"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
fn paused(f: &mut Fixture, point: &str, expired: bool) -> Resume {
    let directory = f.root.join("allocation-pause");
    std::fs::create_dir(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", point)
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &directory);
    if expired {
        command.env("FILE_MOVER_QUALIFICATION_CLAIM_ATTACH_EXPIRED", "1");
    }
    f.start_command(command);
    Resume(directory)
}
fn crash(f: &mut Fixture, resume: &Resume) {
    let mut child = isolation::OwnedChild::new(f.child.take().unwrap());
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    std::fs::write(resume.0.join("go"), b"").unwrap();
    wait_exclusion(f);
}
#[test]
fn claim_allocation_crashes_preserve_original_and_fence_uncertain_creation() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (point, created, recoverable) in [
        ("claim_allocation_before_prepare", false, true),
        ("claim_allocation_prepare_before_commit", false, true),
        ("claim_allocation_prepare_after_commit", false, false),
        ("claim_allocation_prepared", false, false),
        ("claim_allocation_created", true, false),
        ("claim_allocation_synced", true, false),
        ("claim_allocation_before_receipt", true, false),
        ("claim_allocation_receipt_before_commit", true, false),
        ("claim_allocation_receipt_after_commit", true, false),
        ("claim_allocation_attach_before_commit", true, false),
        ("claim_allocation_attach_after_commit", true, true),
        ("claim_allocation_receipted", true, false),
        ("claim_allocation_attached", true, true),
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("data", b"original allocation payload");
        let resume = paused(&mut f, point, false);
        let input = f.input(point, json!(["data"]));
        let bytes = post_bytes(&input);
        let address = f.address;
        let sender = std::thread::spawn(move || {
            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
            socket.write_all(&bytes).unwrap();
            let mut reply = Vec::new();
            let _ = socket.take(4096).read_to_end(&mut reply);
            reply // Coordinator death interrupts the reply; never an early 202.
        });
        wait_pause(&resume.0);
        crash(&mut f, &resume);
        let reply = sender.join().unwrap();
        assert!(!reply.starts_with(b"HTTP/1.1 202 "), "early 202 at {point}");
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"original allocation payload",
            "{point}"
        );
        assert_eq!(
            f.root.join("source/.file-mover/1-0").exists(),
            created,
            "{point}"
        );
        if recoverable {
            f.start();
            assert_eq!(f.post(&input).0, 202);
            wait_status(&f, "1", 30, |v| v["source_paths_released"] == true);
            f.write("data", b"producer reused name");
            assert_eq!(f.post(&input).0, 202);
            assert_eq!(
                std::fs::read(f.root.join("source/current/data")).unwrap(),
                b"producer reused name"
            );
            assert_eq!(
                std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
                b"original allocation payload"
            );
            f.stop();
        } else {
            let refusal = refused_start(&f.root.join("config.json"));
            assert!(
                refusal.contains("AllocationRecoveryRequired"),
                "{point}: {refusal}"
            );
            assert_eq!(
                std::fs::read(f.root.join("source/current/data")).unwrap(),
                b"original allocation payload"
            );
        }
    }
}
#[test]
fn retiring_claim_allocation_survives_crash_on_both_sides_of_rmdir() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (point, present, pending) in [
        ("claim_allocation_retiring", true, true),
        ("claim_allocation_retiring_before_commit", true, true),
        ("claim_allocation_retiring_after_commit", true, true),
        ("claim_allocation_removed", false, true),
        ("claim_allocation_released", false, true),
        ("claim_allocation_retired", false, false),
        ("claim_allocation_retirement_before_commit", false, true),
        ("claim_allocation_retirement_after_commit", false, false),
    ] {
        let mut f = Fixture::new(300);
        let input = f.input(point, json!(["data"]));
        assert_eq!(f.post(&input).1["error"], "source_file_missing");
        f.stop();
        f.set_config("missing_file_settle_seconds", json!(1));
        let resume = paused(&mut f, point, true);
        f.write("data", b"unclaimed source");
        wait_pause(&resume.0);
        crash(&mut f, &resume);
        assert_eq!(
            f.root.join("source/.file-mover/1-0").exists(),
            present,
            "{point}"
        );
        if pending {
            let refusal = refused_start(&f.root.join("config.json"));
            assert!(
                refusal.contains("AllocationRecoveryRequired"),
                "{point}: {refusal}"
            );
        } else {
            f.start();
            assert_eq!(status(&f, "1").1["details"]["missing"][0]["blocked"], true);
            f.stop();
        }
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"unclaimed source"
        );
    }
}
#[test]
fn claim_allocation_sync_failure_keeps_prepared_and_production_ignores_the_fault() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.write("data", b"original");
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command.env("FILE_MOVER_QUALIFICATION_CLAIM_SYNC_FAILURE", "1");
    f.start_command(command);
    let result = f.post(&f.input("allocation-sync", json!(["data"])));
    assert_eq!(result.0 == 202, !cfg!(feature = "nfs-qualification"));
    f.stop();
    if cfg!(feature = "nfs-qualification") {
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"original"
        );
        assert!(f.root.join("source/.file-mover/1-0").is_dir());
        assert!(
            std::fs::read_dir(f.root.join("source/.file-mover/1-0"))
                .unwrap()
                .next()
                .is_none()
        );
        assert!(refused_start(&f.root.join("config.json")).contains("AllocationRecoveryRequired"));
    }
}

#[test]
fn foreign_allocation_content_is_never_adopted_or_removed() {
    let mut f = Fixture::new(300);
    f.stop();
    let area = f.root.join("source/.file-mover/1-0");
    std::fs::create_dir(&area).unwrap();
    std::fs::set_permissions(&area, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(area.join("unknown"), b"foreign allocation content").unwrap();
    f.write("data", b"unclaimed original");
    f.start();
    let input = f.input("foreign-allocation", json!(["data"]));
    assert_ne!(f.post(&input).0, 202);
    assert_ne!(f.post(&input).0, 202); // The pending journal also fences a re-ask.
    f.stop();
    assert_eq!(
        std::fs::read(area.join("unknown")).unwrap(),
        b"foreign allocation content"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"unclaimed original"
    );
    assert!(refused_start(&f.root.join("config.json")).contains("AllocationRecoveryRequired"));
}
