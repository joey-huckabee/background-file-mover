//! Production-profile recovery and inspection; fault-cut matrix lives alongside it.
use super::*;
use mover_store::allocations::{AllocationPhase, AllocationReceipt};

pub(super) fn inspect(f: &Fixture, after: &str, limit: &str) -> std::process::Output {
    Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .args(["--inspect-allocations"])
        .arg(f.root.join("config.json"))
        .args(["--after", after, "--limit", limit])
        .output()
        .unwrap()
}
fn pending(f: &Fixture, phase: &str) -> mover_store::allocations::AllocationRecord {
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let guard = enrolled_claim_guard(f, &store);
    let observation = child_reply(
        &guard,
        &guard,
        "--internal-claim-worker",
        &json!({
            "operation":"observe","version":1,"job_id":1,"file_index":0,
            "root_path":f.root.join("source"),"source_name":"current/data","expected_size":null
        }),
    );
    let prepared = prepare_child_allocation(&store, &guard, &observation);
    let record = if phase == "absent" {
        prepared
    } else {
        let allocated = child_reply(
            &guard,
            &guard,
            "--internal-claim-worker",
            &child_allocation_assignment(&prepared),
        );
        assert!(allocated["error"].is_null());
        if phase == "unreceipted" {
            prepared
        } else {
            let receipt =
                AllocationReceipt::decode(allocated["allocation_receipt"].as_str().unwrap())
                    .unwrap();
            store
                .receipt_claim_allocation(&prepared, receipt, |_| Ok(()))
                .unwrap()
        }
    };
    drop(guard);
    drop(store);
    f.retire_test_epoch();
    record
}
#[test]
fn pending_allocation_inspection_is_paged_offline_and_has_no_effect_authority() {
    if isolation::run(concat!(
        "allocation_recovery::",
        "pending_allocation_inspection_is_paged_offline_and_has_no_effect_authority"
    )) {
        return;
    }
    let mut f = Fixture::new(300);
    assert_eq!(f.post(&f.input("inspect-pending", json!(["data"]))).0, 409);
    f.stop();
    f.write("data", b"unclaimed original");
    let record = pending(&f, "unreceipted");
    let before = std::fs::metadata(f.root.join("source/.file-mover/1-0")).unwrap();
    let output = inspect(&f, "0", "1");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["allocations"].as_array().unwrap().len(), 1);
    assert_eq!(value["allocations"][0]["allocation_id"], record.id);
    assert_eq!(value["allocations"][0]["phase"], "Prepared");
    assert_eq!(value["allocations"][0]["positive_receipt"], false);
    assert_eq!(value["read_only"], true);
    assert_eq!(value["payload_filesystem_inspected"], false);
    assert_eq!(value["reconciliation_applied"], false);
    assert!(!text.contains(&record.authorization.worker_epoch));
    assert!(!text.contains(&record.authorization.scope_pin));
    assert!(inspect(&f, &record.id.to_string(), "1").status.success());
    for (after, limit) in [("-1", "1"), ("0", "0"), ("0", "65")] {
        assert!(!inspect(&f, after, limit).status.success());
    }
    use std::os::unix::fs::MetadataExt;
    assert_eq!(
        std::fs::metadata(f.root.join("source/.file-mover/1-0"))
            .unwrap()
            .ino(),
        before.ino()
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"unclaimed original"
    );
    claim_allocations::start_fenced(&mut f);
    f.start();
    assert!(
        !inspect(&f, "0", "1").status.success(),
        "active owner must exclude offline reader"
    );
    f.stop();
}
#[test]
fn cold_source_recovery_repeats_only_absent_creates_or_positive_receipts() {
    if isolation::run(concat!(
        "allocation_recovery::",
        "cold_source_recovery_repeats_only_absent_creates_or_positive_receipts"
    )) {
        return;
    }
    for phase in ["absent", "receipted"] {
        let mut f = Fixture::new(300);
        provision_destination(&f);
        let input = f.input(phase, json!(["data"]));
        assert_eq!(f.post(&input).0, 409);
        f.stop();
        f.write("data", b"recoverable original");
        let record = pending(&f, phase);
        assert!(matches!(
            record.phase,
            AllocationPhase::Prepared | AllocationPhase::Receipted
        ));
        let inode = record.receipt.as_ref().map(|r| r.object.inode);
        f.start();
        assert_eq!(f.post(&input).0, 202);
        wait_manifest(&f, "1");
        f.write("data", b"producer reused original name");
        assert_eq!(f.post(&input).0, 202);
        f.stop();
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let attached = store.claim_allocation(1, 0).unwrap().unwrap();
        assert_eq!(attached.id, record.id);
        assert_eq!(attached.authorization, record.authorization);
        assert_eq!(attached.observation, record.observation);
        assert_eq!(attached.phase, AllocationPhase::Attached);
        if let Some(inode) = inode {
            assert_eq!(attached.receipt.unwrap().object.inode, inode);
        }
        assert!(store.pending_allocation_objects(0, 64).unwrap().is_empty());
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"producer reused original name"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"recoverable original"
        );
    }
}
#[test]
fn cold_recovery_never_adopts_changed_missing_nonempty_or_unreceipted_objects() {
    if isolation::run(concat!(
        "allocation_recovery::",
        "cold_recovery_never_adopts_changed_missing_nonempty_or_unreceipted_objects"
    )) {
        return;
    }
    for fault in [
        "unreceipted",
        "nonempty",
        "missing",
        "mode",
        "replaced",
        "source",
    ] {
        let mut f = Fixture::new(300);
        assert_eq!(f.post(&f.input(fault, json!(["data"]))).0, 409);
        f.stop();
        f.write("data", b"preserve original");
        let record = pending(
            &f,
            if fault == "unreceipted" {
                fault
            } else {
                "receipted"
            },
        );
        let area = f.root.join("source/.file-mover/1-0");
        match fault {
            "nonempty" => std::fs::write(area.join("unknown"), b"preserve foreign").unwrap(),
            "missing" => std::fs::remove_dir(&area).unwrap(),
            "mode" => {
                std::fs::set_permissions(&area, std::fs::Permissions::from_mode(0o750)).unwrap()
            }
            "replaced" => {
                std::fs::rename(&area, f.root.join("displaced-area")).unwrap();
                std::fs::create_dir(&area).unwrap();
                std::fs::set_permissions(&area, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            "source" => f.write("data", b"changed producer input"),
            _ => (),
        }
        claim_allocations::start_fenced(&mut f);
        f.start();
        let refusal = f.post(&f.input(fault, json!(["data"])));
        assert_eq!(refusal.0, 409);
        assert_eq!(refusal.1["error"], "recording_blocked");
        f.stop();
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(store.claim_allocation(1, 0).unwrap().unwrap(), record);
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        assert!(!area.join("data").exists());
        if fault == "nonempty" {
            assert_eq!(
                std::fs::read(area.join("unknown")).unwrap(),
                b"preserve foreign"
            );
        }
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            if fault == "source" {
                b"changed producer input".as_slice()
            } else {
                b"preserve original".as_slice()
            }
        );
    }
}

#[test]
fn recovered_claim_still_obeys_current_cancel_deadline_size_and_capacity() {
    if isolation::run(concat!(
        "allocation_recovery::",
        "recovered_claim_still_obeys_current_cancel_deadline_size_and_capacity"
    )) {
        return;
    }
    for policy in ["cancel", "deadline", "size", "capacity"] {
        let mut f = Fixture::new(300);
        assert_eq!(f.post(&f.input(policy, json!(["data"]))).0, 409);
        f.stop();
        f.write("data", b"keep original");
        let original = pending(&f, "absent");
        match policy {
            "size" => f.set_config("check_expected_sizes", json!(true)),
            "capacity" => f.set_config("max_retained_bytes", json!(1)),
            _ => {
                let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
                if policy == "cancel" {
                    store.admin_cancel(1, "operator", 1).unwrap();
                } else {
                    assert!(!store.claim_admissible(1, || i64::MAX).unwrap());
                }
            }
        }
        f.start();
        let snapshot = status(&f, "1").1;
        assert!(
            snapshot["details"]["last_problem"]["diagnostic"]
                .as_str()
                .is_some_and(|s| s.starts_with("allocation ")),
            "{policy}: {snapshot}"
        );
        assert!(!f.root.join("source/.file-mover/1-0").exists());
        f.stop();
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(store.claim_allocation(1, 0).unwrap(), Some(original));
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"keep original"
        );
    }
}

#[test]
fn interrupted_cold_create_never_fabricates_a_receipt_or_releases_custody_early() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    if isolation::run(concat!(
        "allocation_recovery::",
        "interrupted_cold_create_never_fabricates_a_receipt_or_releases_custody_early"
    )) {
        return;
    }
    for (point, present) in [
        ("allocation_recovery_before_create", false),
        ("claim_allocation_created", true),
        ("claim_allocation_synced", true),
    ] {
        let mut f = Fixture::new(300);
        let input = f.input(point, json!(["data"]));
        assert_eq!(f.post(&input).0, 409);
        f.stop();
        f.write("data", b"preserve cold original");
        let record = pending(&f, "absent");
        let directory = f.root.join("cold-create-pause");
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let child = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg(f.root.join("config.json"))
            .env("FILE_MOVER_QUALIFICATION_PAUSE", point)
            .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &directory)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut child = isolation::OwnedChild::new(child);
        let until = Instant::now() + Duration::from_secs(30);
        while !directory.join("ready").exists() {
            assert!(
                Instant::now() < until,
                "cold-create boundary not reached: {point}"
            );
            assert!(child.try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(20));
        }
        let marker = std::fs::read_to_string(directory.join("ready")).unwrap();
        let worker: u32 = marker.split_whitespace().next().unwrap().parse().unwrap();
        let proc = std::fs::read_to_string(format!("/proc/{worker}/status")).unwrap();
        let parent: u32 = proc
            .lines()
            .find_map(|s| s.strip_prefix("PPid:"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(parent, child.id());
        assert!(
            mover_fs::InstanceGuard::for_database(
                f.root.join("state/jobs.sqlite").to_str().unwrap()
            )
            .is_err()
        );
        assert_eq!(f.root.join("source/.file-mover/1-0").exists(), present);
        assert!(
            Command::new("kill")
                .args(["-KILL", &worker.to_string()])
                .status()
                .unwrap()
                .success()
        );
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        wait_worker_exited(worker);
        let excluded = mover_fs::InstanceGuard::for_database(
            f.root.join("state/jobs.sqlite").to_str().unwrap(),
        )
        .unwrap();
        excluded.prepare_workers().unwrap();
        let state = mover_store::StateInspection::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(
            state.pending_allocation_objects(0, 64).unwrap(),
            vec![record]
        );
        drop(state);
        drop(excluded);
        f.retire_test_epoch();
        if present {
            claim_allocations::start_fenced(&mut f);
        } else {
            f.start();
            assert_eq!(f.post(&input).0, 202);
            wait_status(&f, "1", 30, |v| v["source_paths_released"] == true);
            f.stop();
        }
        if present {
            assert_eq!(
                std::fs::read(f.root.join("source/current/data")).unwrap(),
                b"preserve cold original"
            );
        }
    }
}

#[test]
fn retiring_claim_metadata_does_not_require_the_original_source_to_still_exist() {
    if isolation::run(concat!(
        "allocation_recovery::",
        "retiring_claim_metadata_does_not_require_the_original_source_to_still_exist"
    )) {
        return;
    }
    for source in ["missing", "changed"] {
        for area_state in ["absent", "present", "renamed"] {
            let mut f = Fixture::new(300);
            assert_eq!(f.post(&f.input("retiring-source", json!(["data"]))).0, 409);
            f.stop();
            f.write("data", b"original not handed off");
            let receipted = pending(&f, "receipted");
            let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
            let retiring = store
                .retire_claim_allocation(&receipted, |_| Ok(()))
                .unwrap();
            // Prevent new claims after the metadata-only retirement proof.
            store.admin_cancel(1, "operator", 1).unwrap();
            drop(store);
            let area = f.root.join("source/.file-mover/1-0");
            let renamed = f.root.join("source/.file-mover/renamed-retiring-area");
            match area_state {
                "absent" => std::fs::remove_dir(&area).unwrap(),
                "renamed" => std::fs::rename(&area, &renamed).unwrap(),
                _ => (),
            }
            let original = f.root.join("source/current/data");
            if source == "missing" {
                std::fs::remove_file(&original).unwrap();
            } else {
                std::fs::write(&original, b"producer replacement").unwrap();
            }
            f.start();
            f.stop();
            let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
            assert!(store.claim_intent(1, 0).unwrap().is_none());
            if area_state == "absent" {
                assert!(store.claim_allocation(1, 0).unwrap().is_none());
                assert!(!store.allocation_fenced(1).unwrap());
            } else {
                assert_eq!(store.claim_allocation(1, 0).unwrap(), Some(retiring));
                assert!(store.allocation_fenced(1).unwrap());
            }
            assert_eq!(area.exists(), area_state == "present");
            assert_eq!(renamed.exists(), area_state == "renamed");
            if source == "changed" {
                assert_eq!(std::fs::read(&original).unwrap(), b"producer replacement");
            } else {
                assert!(!original.exists());
            }
        }
    }
}

#[test]
fn startup_claim_attach_refusals_fence_only_the_affected_job() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    if isolation::run(
        "allocation_recovery::startup_claim_attach_refusals_fence_only_the_affected_job",
    ) {
        return;
    }
    for refusal in ["object", "permit"] {
        let mut f = Fixture::new(300);
        provision_destination(&f);
        assert_eq!(f.post(&f.input("pending-attach", json!(["data"]))).0, 409);
        f.stop();
        f.write("data", b"preserved original");
        let record = pending(&f, "receipted");
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command.env("FILE_MOVER_QUALIFICATION_RECOVERED_CLAIM_REFUSAL", refusal);
        f.start_command(command);
        let (code, job) = status(&f, "1");
        assert_eq!(code, 200);
        assert_eq!(job["details"]["condition"], "ReviewRequired");
        assert_eq!(job["source_paths_released"], false);
        let reason = if refusal == "object" {
            "current claim attach source object fenced"
        } else {
            "current claim attach source permit missing"
        };
        assert!(
            job["details"]["last_problem"]["diagnostic"]
                .as_str()
                .unwrap()
                .contains(reason)
        );

        f.write("other", b"unrelated job");
        let (code, accepted) = f.post(&f.input("unrelated-attach", json!(["other"])));
        assert_eq!(code, 202);
        wait_manifest(&f, accepted["job_id"].as_str().unwrap());
        f.stop();
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(s.claim_allocation(1, 0).unwrap(), Some(record));
        assert!(s.claim_intent(1, 0).unwrap().is_none());
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"preserved original"
        );
    }
}
