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
// The old all-daemon refusal is replaced by an authoritative per-job fence.
// Also prove that the rest of the service can still make a new handoff.
pub(super) fn start_fenced(f: &mut Fixture) {
    assert!(f.child.is_none(), "inspect the stopped invocation only");
    let previous_problem = {
        let store = mover_store::Store::open_read_only(f.root.join("state/jobs.sqlite")).unwrap();
        assert!(store.allocation_fenced(1).unwrap());
        store.status(1).unwrap().unwrap().problem
    };
    f.start();
    let reviewed = wait_status(f, "1", 30, |v| {
        v["details"]["condition"] == "ReviewRequired"
    });
    let problem = &reviewed["details"]["last_problem"];
    f.write("independent", b"unrelated job must progress");
    let reply = f.post(&f.input("independent-fence-control", json!(["independent"])));
    assert_eq!(reply.0, 202);
    assert_eq!(reply.1["job_id"], "2");
    wait_status(f, "2", 30, |v| v["source_paths_released"] == true);
    if f.root
        .join("destination/.file-mover/destination-binding.json")
        .exists()
    {
        // Do not stop an unrelated delivery midway through a fresh allocation
        // and accidentally manufacture a second, legitimate pending fence.
        wait_manifest(f, "2");
    }
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let current_problem = store.status(1).unwrap().unwrap().problem;
    let pending = store.pending_allocations_for_job(1, 0, 64).unwrap();
    assert!(
        !pending.is_empty() && pending.len() < 64,
        "complete small fixture page"
    );
    assert!(store.allocation_fenced(1).unwrap());
    assert!(!store.allocation_fenced(2).unwrap());
    assert!(matches!(
        store.get_for_effect(1),
        Err(mover_store::StoreError::AllocationRecoveryRequired)
    ));
    assert!(store.get_for_effect(2).unwrap().is_some());
    drop(store);
    // Only surviving fenced units count: startup may resolve other units. P1
    // groups use their first intent's start, matching reconciliation order.
    let database = mover_store::StateInspection::open(f.root.join("state/jobs.sqlite")).unwrap();
    let preserved = previous_problem.as_ref().filter(|previous| {
        if previous.diagnostic.starts_with("allocation ") {
            return pending.iter().any(|unit| {
                (unit.first_id()..=unit.last_id()).any(|id| {
                    previous
                        .diagnostic
                        .starts_with(&format!("allocation {id}: "))
                        && previous.diagnostic.ends_with("; preserve objects")
                })
            });
        }
        pending.iter().all(|unit| {
            let began = database
                .allocation_problem_started_at(unit.first_id())
                .unwrap();
            began.is_some_and(|at| previous.recorded_at >= at)
        })
    });
    if let Some(previous) = preserved {
        // Preserve an associated native problem or the first allocation fence,
        // never an unrelated stale problem. The journal proves the effect gate.
        assert_eq!(problem["diagnostic"], previous.diagnostic, "{reviewed}");
        assert_eq!(problem["recorded_at"], previous.recorded_at, "{reviewed}");
        assert_eq!(
            problem["file_id"],
            json!(previous.file_index.map(|index| index.to_string())),
            "{reviewed}"
        );
        let stage = match previous.stage {
            mover_store::ProblemStage::Claim => "claim",
            mover_store::ProblemStage::Delivery => "delivery",
        };
        assert_eq!(problem["stage"], stage, "{reviewed}");
    } else {
        assert!(
            problem["diagnostic"]
                .as_str()
                .is_some_and(|text| text.starts_with("allocation ")),
            "missing first allocation-fence diagnostic: {reviewed}"
        );
    }
    assert_eq!(
        problem["diagnostic"],
        current_problem.as_ref().unwrap().diagnostic
    );
    if let Some(previous) = preserved {
        assert_eq!(current_problem.as_ref(), Some(previous));
    }
}
#[test]
fn claim_allocation_crashes_preserve_original_and_fence_uncertain_creation() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (point, created, recoverable) in [
        ("claim_allocation_before_prepare", false, true),
        ("claim_allocation_prepare_before_commit", false, true),
        ("claim_allocation_prepare_after_commit", false, true),
        ("claim_allocation_prepared", false, true),
        ("claim_allocation_created", true, false),
        ("claim_allocation_synced", true, false),
        ("claim_allocation_before_receipt", true, false),
        ("claim_allocation_receipt_before_commit", true, false),
        ("claim_allocation_receipt_after_commit", true, true),
        ("claim_allocation_attach_before_commit", true, false),
        ("claim_allocation_attach_after_commit", true, true),
        ("claim_allocation_receipted", true, true),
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
            if created {
                let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
                let row = store.claim_allocation(1, 0).unwrap().unwrap();
                assert_eq!(
                    row.phase,
                    mover_store::allocations::AllocationPhase::Attached,
                    "{point}: receipt and normal intent must have committed together"
                );
                assert_eq!(
                    store.claim_intent(1, 0).unwrap(),
                    Some((row.intent().unwrap(), false))
                );
            }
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
            start_fenced(&mut f);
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
        if pending && present {
            start_fenced(&mut f);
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
        start_fenced(&mut f);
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
    start_fenced(&mut f);
}

#[test]
fn claim_allocation_attach_refusal_keeps_the_producer_error_code_after_retirement() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (fault, code, error) in [
        ("cancelled", 409, "recording_cancelled"),
        ("capacity", 503, "retention_capacity"),
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        f.write("data", b"unclaimed original");
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command.env("FILE_MOVER_QUALIFICATION_CLAIM_ATTACH_REFUSAL", fault);
        f.start_command(command);
        let reply = f.post(&f.input(fault, json!(["data"])));
        assert_eq!(reply.0, code);
        assert_eq!(reply.1["error"], error);
        f.stop();
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert!(store.claim_allocation(1, 0).unwrap().is_none());
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        assert!(!f.root.join("source/.file-mover/1-0").exists());
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"unclaimed original"
        );
    }
}

#[test]
fn missing_retiring_allocation_is_uncertain_and_never_forgotten() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for rename in [false, true] {
        let mut f = Fixture::new(300);
        f.stop();
        f.write("data", b"unclaimed original");
        let directory = f.root.join("allocation-pause");
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let resume = Resume(directory);
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command
            .env("FILE_MOVER_QUALIFICATION_CLAIM_ATTACH_REFUSAL", "capacity")
            .env(
                "FILE_MOVER_QUALIFICATION_PAUSE",
                "claim_allocation_retiring",
            )
            .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &resume.0);
        f.start_command(command);
        let body = post_bytes(&f.input("missing-retiring", json!(["data"])));
        let address = f.address;
        let sender = std::thread::spawn(move || exchange(address, &body));
        wait_pause(&resume.0);
        let area = f.root.join("source/.file-mover/1-0");
        let renamed = f.root.join("source/.file-mover/renamed-area");
        if rename {
            std::fs::rename(&area, &renamed).unwrap();
        } else {
            std::fs::remove_dir(&area).unwrap();
        }
        std::fs::write(resume.0.join("go"), b"").unwrap();
        // Wait for the actual Release attempt to return, rather than stopping
        // before it could exercise the negative lookup.
        let reply = sender.join().unwrap();
        assert_eq!(reply.0, 409);
        assert_eq!(reply.1["error"], "recording_blocked");
        f.stop();
        // Live negative lookup never retires the row. Reopening the metadata
        // is safe; only the next guarded cold-start pass may prove local absence.
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(
            store.claim_allocation(1, 0).unwrap().unwrap().phase,
            mover_store::allocations::AllocationPhase::Retiring
        );
        drop(store);
        assert_eq!(renamed.is_dir(), rename);
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"unclaimed original"
        );
        if rename {
            start_fenced(&mut f);
        } else {
            f.start();
            f.stop();
            let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
            assert!(store.claim_allocation(1, 0).unwrap().is_none());
        }
    }
}

#[test]
fn release_child_negative_lookup_keeps_the_exact_retiring_row() {
    if isolation::run(
        "claim_allocations::release_child_negative_lookup_keeps_the_exact_retiring_row",
    ) {
        return;
    }
    for rename in [false, true] {
        let mut f = Fixture::new(300);
        assert_eq!(f.post(&f.input("release-negative", json!(["data"]))).0, 409);
        f.stop();
        f.write("data", b"unclaimed original");
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let guard = enrolled_claim_guard(&f, &store);
        let observed = child_reply(
            &guard,
            &guard,
            "--internal-claim-worker",
            &json!({
                "operation":"observe", "version":1, "job_id":1, "file_index":0,
                "root_path":f.root.join("source"), "source_name":"current/data",
                "expected_size":null,
            }),
        );
        let prepared = prepare_child_allocation(&store, &guard, &observed);
        let allocated = child_reply(
            &guard,
            &guard,
            "--internal-claim-worker",
            &child_allocation_assignment(&prepared),
        );
        let receipt = mover_store::allocations::AllocationReceipt::decode(
            allocated["allocation_receipt"].as_str().unwrap(),
        )
        .unwrap();
        let receipted = store
            .receipt_claim_allocation(&prepared, receipt, |_| Ok(()))
            .unwrap();
        let retiring = store
            .retire_claim_allocation(&receipted, |_| Ok(()))
            .unwrap();
        let area = f.root.join("source/.file-mover/1-0");
        let renamed = f.root.join("source/.file-mover/renamed-area");
        if rename {
            std::fs::rename(&area, &renamed).unwrap();
        } else {
            std::fs::remove_dir(&area).unwrap();
        }
        let mut assignment = child_allocation_assignment(&retiring);
        assignment["operation"] = json!("release");
        assignment["allocation"]["receipt"] =
            json!(retiring.receipt.as_ref().unwrap().encode().unwrap());
        let refused = child_reply(&guard, &guard, "--internal-claim-worker", &assignment);
        assert_eq!(refused["error"], "blocked");
        assert!(refused["claim"].is_null());
        assert_eq!(store.claim_allocation(1, 0).unwrap(), Some(retiring));
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        assert_eq!(renamed.is_dir(), rename);
        drop(guard);
        drop(store);
        f.retire_test_epoch(); // All direct children have exited; test-only epoch.
        if rename {
            start_fenced(&mut f);
        } else {
            f.start();
            f.stop();
            let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
            assert!(store.claim_allocation(1, 0).unwrap().is_none());
        }
    }
}
