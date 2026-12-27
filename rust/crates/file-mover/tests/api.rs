#[path = "support/allocation_recovery.rs"]
mod allocation_recovery;

#[path = "support/destination_allocations.rs"]
mod destination_allocations;

#[path = "support/claim_allocations.rs"]
mod claim_allocations;

#[path = "support/cleanup_leftovers.rs"]
mod cleanup_leftovers;

#[path = "support/json_corpus.rs"]
mod json_corpus;

#[path = "support/config_preflight.rs"]
mod config_preflight;

#[path = "support/startup_preflight.rs"]
mod startup_preflight;

mod isolation {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test-support/isolation.rs"
    ));
}
use serde_json::{Value, json};
#[path = "support/account_cli.rs"]
mod account_tests;
#[path = "support/load_diagnostics.rs"]
mod load_diagnostics;
#[path = "support/producer_clients.rs"]
mod producer_clients;
#[path = "support/stop_diagnostics.rs"]
mod stop_diagnostics;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

// A successful signal command is not an exit acknowledgement. Crash-cut callers
// kill/reap the coordinator first, then observe worker exit before fresh exclusion.
fn worker_stat_is_zombie(stat: &str) -> bool {
    let (_, fields) = stat.rsplit_once(") ").expect("worker stat framing");
    fields.split_whitespace().next().expect("worker stat state") == "Z"
}
#[test]
fn worker_exit_parser_handles_parentheses_in_comm_without_accepting_live_states() {
    assert!(worker_stat_is_zombie("42 (worker ) name) Z 1 2 3"));
    for state in ["R", "S", "D", "T"] {
        assert!(!worker_stat_is_zombie(&format!(
            "42 (worker ) name) {state} 1 2 3"
        )));
    }
}
fn worker_stat_read_was_exit(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(3)
}
#[test]
fn worker_exit_observer_accepts_esrch_but_keeps_other_io_errors_strict() {
    for errno in [2, 3] {
        assert!(worker_stat_read_was_exit(
            &std::io::Error::from_raw_os_error(errno)
        ));
    }
    for errno in [5, 13, 24] {
        assert!(!worker_stat_read_was_exit(
            &std::io::Error::from_raw_os_error(errno)
        ));
    }
}
fn wait_worker_exited(pid: u32) {
    let path = format!("/proc/{pid}/stat");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match std::fs::read_to_string(&path) {
            Err(e) if worker_stat_read_was_exit(&e) => return,
            Err(e) => panic!("worker PID {pid} observation failed: {e}"),
            Ok(stat) if worker_stat_is_zombie(&stat) => return,
            Ok(_) => (),
        }
        assert!(
            Instant::now() < deadline,
            "worker PID {pid} still running after 30s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn signal_stop_after_delivery_result_does_not_persist_failure_or_problem() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for signal in ["-INT", "-TERM"] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("data", b"preserved stop-time payload");
        let pause = f.root.join("delivery-result-stop");
        std::fs::create_dir(&pause).unwrap();
        std::fs::set_permissions(&pause, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command
            .env(
                "FILE_MOVER_QUALIFICATION_PAUSE",
                "delivery_error_before_persist",
            )
            .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &pause)
            .env(
                "FILE_MOVER_QUALIFICATION_PAYLOAD_FAULT",
                "payload_copy_write",
            );
        f.start_command(command);
        assert_eq!(f.post(&f.input("stop-result", json!(["data"]))).0, 202);
        let end = Instant::now() + Duration::from_secs(30);
        while !pause.join("ready").exists() {
            assert!(Instant::now() < end, "post-delivery boundary not reached");
            assert!(f.child.as_mut().unwrap().try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(20));
        }
        let db = f.root.join("state/jobs.sqlite");
        let observed_db = db.clone();
        let monitor = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let end = Instant::now() + Duration::from_secs(3);
            let mut stopped = false;
            while Instant::now() < end {
                if let Ok((snapshot, _)) = runtime.block_on(file_mover::control::command(
                    observed_db.to_str().unwrap(),
                    false,
                )) && snapshot.phase == "Draining"
                {
                    stopped = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            // Always release the fixture boundary, even on failed observation.
            let _ = std::fs::write(pause.join("go"), b"");
            stopped
        });
        f.stop_with_signal(signal); // exit 0; 5 s warning, 30 s hang.
        assert!(
            monitor.join().unwrap(),
            "stop not observed before releasing delivery"
        );
        let store = mover_store::Store::open(db).unwrap();
        let state = store.status(1).unwrap().unwrap();
        assert!(state.problem.is_none(), "stop wrote a delivery problem");
        assert!(
            state.delivery.is_none(),
            "stop changed failure/backoff accounting"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"preserved stop-time payload"
        );
    }
}

#[test]
fn pending_capacity_retry_survives_restart_and_recovers_without_operator_resume() {
    let mut f = Fixture::uninitialized(300);
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    provision_destination(&f);
    f.write("data", b"original recording");
    f.start_with_payload_fault(Some("payload_copy_write"));
    assert_eq!(
        f.post(&f.input("capacity-recovery", json!(["data"]))).0,
        202
    );
    f.write("data", b"producer reused path");
    if cfg!(feature = "nfs-qualification") {
        let until = Instant::now() + Duration::from_secs(15);
        let pending = loop {
            let (_, current) = status(&f, "1");
            if current["details"]["delivery_retry"]["failures"] == 1 {
                break current;
            }
            assert!(Instant::now() < until, "{current}");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(pending["details"]["condition"], "Retrying");
        assert_eq!(
            pending["details"]["delivery_retry"]["code"],
            "destination_capacity_requires_review"
        );
        assert_eq!(pending["details"]["files"][0]["attempt"], 1);
        assert!(pending["details"]["latest_resume"].is_null());
        let partial = f.destination("1", ".staging/1.part");
        let before = std::fs::read(&partial).unwrap();
        f.stop();
        f.start(); // Capacity fault removed; persisted deadline must still gate dispatch.
        assert_eq!(status(&f, "1").1, pending);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(status(&f, "1").1, pending);
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let (_, current) = status(&f, "1");
            assert_ne!(current["details"]["condition"], "ReviewRequired");
            if current["state"] == "Committed" {
                assert_eq!(current["details"]["files"][0]["attempt"], 2);
                assert_eq!(
                    current["details"]["delivery_retry"],
                    pending["details"]["delivery_retry"]
                );
                assert!(current["details"]["latest_resume"].is_null());
                break;
            }
            assert!(Instant::now() < until, "{current}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(std::fs::read(partial).unwrap(), before);
    }
    wait_manifest(&f, "1");
    assert_eq!(
        std::fs::read(f.destination("1", "data")).unwrap(),
        b"original recording"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"original recording"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer reused path"
    );
    f.stop();
}
#[test]
fn effect_diagnostics_preserve_uncertain_allocations_manifest_review_and_recovery() {
    // Allocation sync can leave an unreceipted object: never promise auto-repair.
    for (fault, recoverable, committed_name) in [
        ("staging_allocate", false, false),
        ("staging_allocation_sync", false, false),
        ("staging_allocation_directory_sync", false, false),
        ("manifest_allocate", true, false),
        ("manifest_allocation_sync", false, false),
        ("manifest_staging_sync", false, false),
        ("manifest_truncate", true, false),
        ("manifest_seek", true, false),
        ("manifest_write", true, false),
        ("manifest_writable", true, false),
        ("manifest_readonly", true, false),
        ("manifest_file_sync", true, false),
        ("manifest_read", true, false),
        ("manifest_directory_sync", true, true),
    ] {
        let mut f = Fixture::uninitialized(300);
        assert!(
            initialize_source(&f.root.join("config.json"))
                .status
                .success()
        );
        provision_destination(&f);
        f.write("data", b"private recording contents");
        f.start_with_faults(None, Some(fault));
        assert_eq!(f.post(&f.input(fault, json!(["data"]))).0, 202);
        f.write("data", b"producer reused path");
        if cfg!(feature = "nfs-qualification") {
            let deadline = Instant::now() + Duration::from_secs(45);
            let reviewed = loop {
                assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
                let (_, current) = status(&f, "1");
                assert_eq!(current["state"], "Claimed");
                if current["details"]["condition"] == "ReviewRequired" {
                    break current;
                }
                assert!(Instant::now() < deadline, "{fault}: {current}");
                std::thread::sleep(Duration::from_millis(50));
            };
            assert_eq!(reviewed["details"]["delivery_retry"]["failures"], 3);
            assert_eq!(
                reviewed["details"]["delivery_retry"]["code"],
                "delivery_requires_review"
            );
            let committed = f.destination("1", "COMMITTED.json");
            assert_eq!(committed.exists(), committed_name, "{fault}");
            if committed_name {
                let manifest: Value =
                    serde_json::from_slice(&std::fs::read(&committed).unwrap()).unwrap();
                assert_eq!(manifest["job_id"], "1");
                assert_eq!(
                    std::fs::read(f.destination("1", "data")).unwrap(),
                    b"private recording contents"
                );
            }
            let mut stderr = f.child.as_mut().unwrap().stderr.take().unwrap();
            f.stop();
            let mut log = String::new();
            stderr.read_to_string(&mut log).unwrap();
            let errno = 5;
            assert!(
                log.contains(&format!("{fault} errno={errno};")),
                "{fault}: missing native error diagnostic: {log}"
            );
            assert!(log.contains("preserve source/state"), "{fault}: {log}");
            assert!(!log.contains("private recording contents"), "{fault}");
            assert!(!log.contains(f.root.to_str().unwrap()), "{fault}");
            if !recoverable {
                // Batched staging leaves a whole P1 group unreceipted even
                // when this member's create never ran. Preserve that group;
                // planned earlier children are not durable ownership proof.
                claim_allocations::start_fenced(&mut f);
                assert_eq!(committed.exists(), committed_name);
                assert_eq!(
                    std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
                    b"private recording contents"
                );
                assert_eq!(
                    std::fs::read(f.root.join("source/current/data")).unwrap(),
                    b"producer reused path"
                );
                continue;
            }
            // Removing the fixture fault does not itself clear review.
            f.start();
            assert_eq!(status(&f, "1").1, reviewed);
            assert_eq!(committed.exists(), committed_name);
            assert_eq!(
                std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
                b"private recording contents"
            );
            assert_eq!(
                std::fs::read(f.root.join("source/current/data")).unwrap(),
                b"producer reused path"
            );
            assert_eq!(resume(&f, "1", &resume_body(0)).0, 200);
            assert_eq!(
                resume(&f, "1", &resume_body(0)).1["details"]["replay"],
                true
            );
        }
        wait_manifest(&f, "1");
        assert_eq!(
            std::fs::read(f.destination("1", "data")).unwrap(),
            b"private recording contents"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"private recording contents"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"producer reused path"
        );
        f.stop();
    }
}

#[test]
fn payload_diagnostics_preserve_review_resume_and_production_ignores_faults() {
    for (fault, phase) in [
        ("payload_source_read", "Intent"),
        ("payload_copy_write", "Intent"),
        ("payload_copy_file_sync", "Intent"),
        ("payload_copy_directory_sync", "Intent"),
        ("payload_verification_read", "Copied"),
        ("payload_publication_file_sync", "PublishIntent"),
        ("payload_publication_staging_sync", "PublishIntent"),
        ("payload_publication_directory_sync", "PublishIntent"),
    ] {
        let mut f = Fixture::uninitialized(300);
        assert!(
            initialize_source(&f.root.join("config.json"))
                .status
                .success()
        );
        provision_destination(&f);
        f.write("data", b"private recording contents");
        f.start_with_payload_fault(Some(fault));
        assert_eq!(f.post(&f.input(fault, json!(["data"]))).0, 202);
        f.write("data", b"producer reused path");
        if cfg!(feature = "nfs-qualification") {
            let deadline = Instant::now() + Duration::from_secs(150);
            let reviewed = loop {
                assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
                let (_, current) = status(&f, "1");
                assert_eq!(current["state"], "Claimed");
                assert!(!f.destination("1", "COMMITTED.json").exists());
                if current["details"]["condition"] == "ReviewRequired" {
                    break current;
                }
                assert!(Instant::now() < deadline, "{fault}: {current}");
                std::thread::sleep(Duration::from_millis(50));
            };
            assert_eq!(reviewed["details"]["delivery_retry"]["failures"], 3);
            assert_eq!(
                reviewed["details"]["delivery_retry"]["code"],
                if fault == "payload_copy_write" {
                    "destination_capacity_requires_review"
                } else {
                    "delivery_requires_review"
                }
            );
            assert_eq!(reviewed["details"]["files"][0]["transfer_phase"], phase);
            let published = f.destination("1", "data");
            assert_eq!(published.exists(), phase == "PublishIntent");
            if published.exists() {
                assert_eq!(
                    std::fs::read(published).unwrap(),
                    b"private recording contents"
                );
            }
            let mut stderr = f.child.as_mut().unwrap().stderr.take().unwrap();
            f.stop();
            let mut log = String::new();
            stderr.read_to_string(&mut log).unwrap();
            let errno = if fault == "payload_copy_write" { 28 } else { 5 };
            assert!(log.contains(&format!("{fault} errno={errno};")), "{log}");
            assert!(log.contains("preserve source/state"), "{log}");
            assert!(!log.contains("private recording contents"));
            assert!(!log.contains(f.root.to_str().unwrap()));
            // Removing the fixture fault does not itself clear review.
            f.start();
            assert_eq!(status(&f, "1").1, reviewed);
            assert!(!f.destination("1", "COMMITTED.json").exists());
            assert_eq!(resume(&f, "1", &resume_body(0)).0, 200);
            assert_eq!(
                resume(&f, "1", &resume_body(0)).1["details"]["replay"],
                true
            );
        }
        wait_manifest(&f, "1");
        assert_eq!(
            std::fs::read(f.destination("1", "data")).unwrap(),
            b"private recording contents"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"private recording contents"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"producer reused path"
        );
        f.stop();
    }
}

#[test]
fn enrollment_io_failures_preserve_prepared_state_and_production_ignores_controls() {
    for fault in [
        "short_write",
        "interrupted_write",
        "write_zero",
        "write_enospc",
        "write_eio",
        "file_sync",
        "directory_sync",
    ] {
        let mut f = Fixture::uninitialized(300);
        f.write("data", b"producer input must remain untouched");
        let config = f.root.join("config.json");
        let result = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg("--initialize-source")
            .arg(&config)
            .env("FILE_MOVER_QUALIFICATION_ENROLLMENT_FAULT", fault)
            .output()
            .unwrap();
        let failed = cfg!(feature = "nfs-qualification")
            && !["short_write", "interrupted_write"].contains(&fault);
        assert_eq!(result.status.success(), !failed, "{fault}: {result:?}");
        let receipt = f.root.join("source/.file-mover/source-enrollment.json");
        let bytes = std::fs::read(&receipt).unwrap();
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let ownership = store.source_ownership().unwrap().unwrap();
        assert_eq!(ownership.object.is_none(), failed);
        assert_eq!(store.job_count().unwrap(), 0);
        drop(store);
        if failed {
            let error = String::from_utf8(result.stderr).unwrap();
            assert!(error.contains("create_receipt"), "{error}");
            assert!(
                error.contains("preserve original state and source for review"),
                "{error}"
            );
            let stage = match fault {
                "file_sync" => "enrollment_file_sync errno=5",
                "directory_sync" => "enrollment_directory_sync errno=5",
                "write_enospc" => "enrollment_write errno=28",
                "write_eio" => "enrollment_write errno=5",
                _ => "enrollment write returned zero",
            };
            assert!(error.contains(stage), "{error}");
            if fault.starts_with("write_") {
                assert_eq!(bytes.len(), 7);
                assert!(ownership.receipt.as_bytes().starts_with(&bytes));
            } else {
                assert_eq!(bytes, ownership.receipt.as_bytes());
            }
            assert!(refused_start(&config).contains("enrollment pending"));
            assert!(!initialize_source(&config).status.success());
            assert_eq!(std::fs::read(&receipt).unwrap(), bytes);
        } else {
            assert_eq!(bytes, ownership.receipt.as_bytes());
            f.start();
            f.stop();
        }
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"producer input must remain untouched"
        );
    }
}

#[test]
fn missing_enrollment_receipt_reports_verification_stage_without_repair() {
    let mut f = Fixture::new(300);
    f.stop();
    let receipt = f.root.join("source/.file-mover/source-enrollment.json");
    std::fs::remove_file(&receipt).unwrap();
    let output = initialize_source(&f.root.join("config.json"));
    assert!(!output.status.success());
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("verify_receipt"), "{log}");
    assert!(
        log.contains("preserve original state and source for review"),
        "{log}"
    );
    assert!(!receipt.exists());
}

fn initialize_source(config: &std::path::Path) -> std::process::Output {
    Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--initialize-source")
        .arg(config)
        .output()
        .unwrap()
}
#[test]
fn explicit_source_enrollment_is_required_and_matching_restart_keeps_the_pair() {
    let mut f = Fixture::uninitialized(300);
    let config = f.root.join("config.json");
    assert!(refused_start(&config).contains("SourceEnrollmentRequired"));
    let receipt = f.root.join("source/.file-mover/source-enrollment.json");
    assert!(!receipt.exists());
    assert!(initialize_source(&config).status.success());
    let bytes = std::fs::read(&receipt).unwrap();
    f.start();
    f.write("data", b"first enrolled recording");
    let body = f.input("paired", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    assert!(initialize_source(&config).status.success());
    assert_eq!(std::fs::read(&receipt).unwrap(), bytes);
    f.start();
    assert_eq!(f.post(&body).0, 202);
    f.stop();
}
#[test]
fn fresh_database_cannot_adopt_enrolled_source_after_clean_release() {
    let mut f = Fixture::new(300);
    f.write("data", b"private old state payload");
    assert_eq!(f.post(&f.input("old-state", json!(["data"]))).0, 202);
    f.stop();
    let receipt = f.root.join("source/.file-mover/source-enrollment.json");
    let saved = std::fs::read(&receipt).unwrap();
    let path = f.root.join("config.json");
    let original = std::fs::read(&path).unwrap();
    let mut config: Value = serde_json::from_slice(&original).unwrap();
    let fresh = f.root.join("fresh-state");
    std::fs::create_dir(&fresh).unwrap();
    std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o700)).unwrap();
    config["state_database"] = json!(fresh.join("jobs.sqlite"));
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    assert!(refused_start(&path).contains("SourceEnrollmentRequired"));
    assert!(!initialize_source(&path).status.success());
    assert_eq!(std::fs::read(&receipt).unwrap(), saved);
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"private old state payload"
    );
    std::fs::write(&path, original).unwrap();
    f.start();
    f.stop();
}
#[test]
fn missing_unsafe_or_replaced_active_receipt_is_never_repaired() {
    for case in [
        "missing",
        "foreign",
        "permissions",
        "symlink",
        "hardlink",
        "replacement",
        "oversized",
        "fifo",
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        let receipt = f.root.join("source/.file-mover/source-enrollment.json");
        let bytes = std::fs::read(&receipt).unwrap();
        let backup = f.root.join("receipt-backup");
        match case {
            "missing" => std::fs::remove_file(&receipt).unwrap(),
            "foreign" => {
                std::fs::set_permissions(&receipt, std::fs::Permissions::from_mode(0o600)).unwrap();
                std::fs::write(&receipt, b"{}").unwrap();
            }
            "permissions" => {
                std::fs::set_permissions(&receipt, std::fs::Permissions::from_mode(0o600)).unwrap()
            }
            "symlink" => {
                std::fs::rename(&receipt, &backup).unwrap();
                std::os::unix::fs::symlink(&backup, &receipt).unwrap();
            }
            "hardlink" => std::fs::hard_link(&receipt, &backup).unwrap(),
            "replacement" => {
                std::fs::rename(&receipt, &backup).unwrap();
                std::fs::write(&receipt, &bytes).unwrap();
                std::fs::set_permissions(&receipt, std::fs::Permissions::from_mode(0o400)).unwrap();
            }
            "oversized" => {
                std::fs::set_permissions(&receipt, std::fs::Permissions::from_mode(0o600)).unwrap();
                std::fs::write(&receipt, vec![b'x'; 8193]).unwrap();
            }
            "fifo" => {
                std::fs::remove_file(&receipt).unwrap();
                assert!(
                    Command::new("mkfifo")
                        .arg(&receipt)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            _ => unreachable!(),
        }
        refused_start(&f.root.join("config.json"));
        assert!(
            !initialize_source(&f.root.join("config.json"))
                .status
                .success(),
            "{case}"
        );
        if case == "missing" {
            assert!(!receipt.exists());
        }
    }
}
#[test]
fn prepared_enrollment_retries_only_without_an_ambiguous_root_receipt() {
    for created in [false, true] {
        let mut f = Fixture::uninitialized(300);
        let config = f.root.join("config.json");
        let source = f.root.join("source");
        let guard =
            mover_fs::LocalClaimLock::acquire_bound(source.to_str().unwrap(), &binding()).unwrap();
        let auth = guard.source_authorization().unwrap();
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let receipt = mover_fs::EnrollmentReceipt::new(store.instance_id().unwrap(), auth).encode();
        store
            .prepare_source_ownership(
                source.to_str().unwrap(),
                &auth.binding.encode(),
                &auth.observation,
                &receipt,
            )
            .unwrap();
        if created {
            mover_fs::create_source_enrollment(source.to_str().unwrap(), auth, &receipt).unwrap();
        }
        drop(store);
        drop(guard);
        assert!(refused_start(&config).contains("enrollment pending"));
        let initialized = initialize_source(&config);
        assert_eq!(initialized.status.success(), !created, "{initialized:?}");
        if !created {
            f.start();
            f.stop();
        } else {
            assert!(refused_start(&config).contains("enrollment pending"));
        }
    }
}
#[test]
fn source_enrollment_refuses_legacy_namespace_and_existing_local_enrollment() {
    for local in [false, true] {
        let f = Fixture::uninitialized(300);
        if local {
            let source = f.root.join("source");
            let guard =
                mover_fs::LocalClaimLock::acquire_bound(source.to_str().unwrap(), &binding())
                    .unwrap();
            let auth = guard.source_authorization().unwrap();
            mover_store::Store::open(f.root.join("state/jobs.sqlite"))
                .unwrap()
                .enroll_source(
                    source.to_str().unwrap(),
                    &binding().encode(),
                    &auth.observation,
                )
                .unwrap();
        } else {
            std::fs::create_dir(f.root.join("source/.file-mover/1-0")).unwrap();
        }
        assert!(
            !initialize_source(&f.root.join("config.json"))
                .status
                .success()
        );
        assert!(
            !f.root
                .join("source/.file-mover/source-enrollment.json")
                .exists()
        );
    }
}
#[test]
fn active_source_receipt_replacement_blocks_live_claim() {
    let mut f = Fixture::new(300);
    f.write("data", b"producer data");
    let receipt = f.root.join("source/.file-mover/source-enrollment.json");
    let bytes = std::fs::read(&receipt).unwrap();
    std::fs::rename(&receipt, f.root.join("original-receipt")).unwrap();
    std::fs::write(&receipt, bytes).unwrap();
    std::fs::set_permissions(&receipt, std::fs::Permissions::from_mode(0o400)).unwrap();
    let (status, body) = f.post(&f.input("changed-enrollment", json!(["data"])));
    assert_eq!(status, 409);
    assert_eq!(body["source_paths_released"], false);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer data"
    );
    f.stop();
}
#[test]
fn missing_or_unsafe_source_lock_refuses_before_sqlite_and_never_repairs_it() {
    use std::os::unix::fs::symlink;
    for case in [
        "missing",
        "permissions",
        "symlink",
        "hardlink",
        "content",
        "fifo",
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        let source = f.root.join("source");
        let lock = source.join(".file-mover/coordinator.lock");
        match case {
            "missing" => std::fs::remove_file(&lock).unwrap(),
            "permissions" => {
                std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o644)).unwrap()
            }
            "symlink" => {
                let backup = f.root.join("lock-backup");
                std::fs::rename(&lock, &backup).unwrap();
                symlink(backup, &lock).unwrap();
            }
            "hardlink" => std::fs::hard_link(&lock, f.root.join("lock-alias")).unwrap(),
            "content" => std::fs::write(&lock, b"not a lease").unwrap(),
            "fifo" => {
                std::fs::remove_file(&lock).unwrap();
                assert!(
                    Command::new("mkfifo")
                        .arg(&lock)
                        .status()
                        .unwrap()
                        .success()
                );
                std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            _ => unreachable!(),
        }
        let fresh = f.root.join("fresh-state");
        std::fs::create_dir(&fresh).unwrap();
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = f.root.join("config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["state_database"] = json!(fresh.join("jobs.sqlite"));
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        let output = initialize_source(&path);
        assert!(!output.status.success(), "{case}: {output:?}");
        let log = String::from_utf8_lossy(&output.stderr);
        // Exercise bootstrap refusal, not the new missing-state startup refusal.
        assert!(!log.contains("SourceEnrollmentRequired"), "{case}: {log}");
        assert!(!log.contains("UnsupportedSchema"), "{case}: {log}");
        assert!(!fresh.join("jobs.sqlite").exists());
        if case == "missing" {
            assert!(!lock.exists());
        }
    }
}
#[test]
fn old_binding_versions_cannot_start_the_enrollment_protocol() {
    let mut f = Fixture::new(300);
    f.stop();
    let path = f.root.join("config.json");
    let original: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (role, version) in [
        ("source_binding", 1),
        ("source_binding", 2),
        ("destination_binding", 1),
        ("destination_binding", 2),
    ] {
        let mut config = original.clone();
        config[role]["version"] = json!(version);
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(refused_start(&path).contains("invalid"));
    }
}
#[test]
fn replaced_source_lock_cannot_rebind_and_original_custody_can_restart() {
    let mut f = Fixture::new(300);
    f.write("data", b"retained recording");
    let body = f.input("lock-restart", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    let root = f.root.join("source");
    let lock = root.join(".file-mover/coordinator.lock");
    let original = f.root.join("original-lock");
    std::fs::rename(&lock, &original).unwrap();
    provision_lock(&root);
    assert!(refused_start(&f.root.join("config.json")).contains("SourceRootChanged"));
    assert_eq!(
        std::fs::read(root.join(".file-mover/1-0/data")).unwrap(),
        b"retained recording"
    );
    std::fs::remove_file(&lock).unwrap();
    std::fs::rename(original, lock).unwrap();
    f.start();
    assert_eq!(f.post(&body).0, 202);
    f.stop();
}
#[test]
fn live_source_lock_replacement_blocks_claim_without_releasing_paths() {
    let mut f = Fixture::new(300);
    f.write("data", b"producer still owns this");
    let source = f.root.join("source");
    std::fs::rename(
        source.join(".file-mover/coordinator.lock"),
        f.root.join("held-lock"),
    )
    .unwrap();
    provision_lock(&source);
    let (code, reply) = f.post(&f.input("lock-changed", json!(["data"])));
    assert_eq!(code, 409);
    assert_eq!(reply["source_paths_released"], false);
    assert_eq!(
        std::fs::read(source.join("current/data")).unwrap(),
        b"producer still owns this"
    );
    assert!(!source.join(".file-mover/1-0").exists());
    f.stop();
}
#[test]
fn claim_worker_rejects_directory_and_readonly_lock_descriptors() {
    if isolation::run("claim_worker_rejects_directory_and_readonly_lock_descriptors") {
        return;
    }
    use std::os::fd::AsFd;
    let mut f = Fixture::new(300);
    f.stop();
    f.write("data", b"untouched");
    for relative in [".file-mover", ".file-mover/coordinator.lock"] {
        let descriptor = std::fs::File::open(f.root.join("source").join(relative)).unwrap();
        let (mut channel, worker) = std::os::unix::net::UnixStream::pair().unwrap();
        let instance = mover_fs::InstanceGuard::for_database(
            f.root.join("state/jobs.sqlite").to_str().unwrap(),
        )
        .unwrap();
        instance.prepare_workers().unwrap();
        let mut child = isolation::OwnedChild::new(
            Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
                .arg("--internal-claim-worker")
                .stdin(Stdio::from(
                    descriptor.as_fd().try_clone_to_owned().unwrap(),
                ))
                .stdout(Stdio::from(descriptor))
                .stderr(Stdio::from(std::os::fd::OwnedFd::from(worker)))
                .spawn()
                .unwrap(),
        );
        channel
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        instance.send(&mut channel).unwrap();
        let assignment = json!({"assignment":{"operation":"observe","version":1,"job_id":1,"file_index":0,"root_path":f.root.join("source"),"source_name":"current/data","expected_size":null},"source_authorization":null});
        channel
            .write_all(&serde_json::to_vec(&assignment).unwrap())
            .unwrap();
        channel.shutdown(std::net::Shutdown::Write).unwrap();
        let mut response = Vec::new();
        channel.read_to_end(&mut response).unwrap();
        assert!(child.wait().unwrap().success());
        let response: Value = serde_json::from_slice(&response).unwrap();
        assert!(response["error"].is_string());
        assert!(response["claim"].is_null());
        assert!(!f.root.join("source/.file-mover/1-0").exists());
    }
}
#[test]
fn delivery_worker_refuses_replaced_destination_lock_before_payload() {
    if isolation::run("delivery_worker_refuses_replaced_destination_lock_before_payload") {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"retained");
    assert_eq!(f.post(&f.input("lock-session", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let guard = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let t = prepare_transfer_bound(&store, 1).unwrap();
    let claim = store.claim_intent(1, 0).unwrap().unwrap().0;
    let (mut child, mut channel) = effect_child(&guard, &guard, "--internal-delivery-worker");
    let opened = session_authorized_reply(
        &mut channel,
        1,
        json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination"),"destination_binding":destination_binding(),"destination_observation":store.destination_observation(1).unwrap()}),
        guard.source_authorization(),
    );
    assert!(opened["error"].is_null());
    let destination = f.root.join("destination");
    std::fs::rename(
        destination.join(".file-mover/coordinator.lock"),
        f.root.join("held-destination-lock"),
    )
    .unwrap();
    provision_lock(&destination);
    let refused = session_authorized_reply(
        &mut channel,
        2,
        json!({"operation":"payload","assignment":payload_assignment(&t,&claim)}),
        guard.source_authorization(),
    );
    assert_eq!(refused["error"], "destination_binding_refused");
    assert!(refused["transfer"].is_null());
    drop(channel);
    assert!(child.wait().unwrap().success());
    assert_eq!(
        std::fs::metadata(f.destination("1", ".staging/1.part"))
            .unwrap()
            .len(),
        0
    );
}
fn binding() -> mover_fs::SourceBinding {
    serde_json::from_value(
        json!({"version":3,"coordinator_id":"test-owner","root_id":"local-source",
        "endpoint_id":"test-local","marker_id":"test-marker","filesystem":"local","role":"source"}),
    )
    .unwrap()
}
fn destination_binding() -> mover_fs::DestinationBinding {
    serde_json::from_value(json!({"version":3,"coordinator_id":"test-owner","root_id":"configured-local",
        "endpoint_id":"test-local-destination","marker_id":"test-destination-marker","filesystem":"local","role":"destination"})).unwrap()
}
fn provision_lock(root: &std::path::Path) {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(".file-mover/coordinator.lock"))
        .unwrap();
}
fn provision_destination_marker(root: &std::path::Path) {
    let marker = root.join(".file-mover/destination-binding.json");
    std::fs::write(&marker, destination_binding().encode()).unwrap();
    std::fs::set_permissions(marker, std::fs::Permissions::from_mode(0o600)).unwrap();
}
fn provision_binding(root: &std::path::Path) {
    let marker = root.join(".file-mover/source-binding.json");
    std::fs::write(&marker, binding().encode()).unwrap();
    std::fs::set_permissions(marker, std::fs::Permissions::from_mode(0o600)).unwrap();
}
fn refused_start(config: &std::path::Path) -> String {
    let output = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg(config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let log = format!(
        "{}{}",
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap()
    );
    assert!(!log.contains("Ready on"), "{log}");
    log
}
#[test]
fn source_marker_and_filesystem_failures_precede_sqlite() {
    let mut f = Fixture::new(300);
    f.stop();
    let source = f.root.join("source");
    let marker = source.join(".file-mover/source-binding.json");
    let fresh = f.root.join("fresh-state");
    std::fs::create_dir(&fresh).unwrap();
    std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config_path = f.root.join("config.json");
    let original: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    let backup = f.root.join("marker-backup");
    std::fs::write(&backup, binding().encode()).unwrap();
    std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600)).unwrap();
    for case in [
        "missing",
        "foreign",
        "filesystem",
        "permissions",
        "symlink",
        "hardlink",
        "oversized",
        "invalid",
    ] {
        let _ = std::fs::remove_file(&marker);
        let alias = f.root.join("marker-alias");
        let _ = std::fs::remove_file(&alias);
        provision_binding(&source);
        let mut config = original.clone();
        config["state_database"] = json!(fresh.join("jobs.sqlite"));
        match case {
            "missing" => std::fs::remove_file(&marker).unwrap(),
            "foreign" => {
                let mut b = binding();
                b.coordinator_id = "foreign-owner".into();
                std::fs::write(&marker, b.encode()).unwrap();
            }
            "filesystem" => {
                let mut b = binding();
                b.filesystem = mover_fs::SourceFilesystem::Nfs;
                config["source_binding"] = json!(b);
                std::fs::write(&marker, b.encode()).unwrap();
            }
            "permissions" => {
                std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o644)).unwrap()
            }
            "symlink" => {
                std::fs::remove_file(&marker).unwrap();
                std::os::unix::fs::symlink(&backup, &marker).unwrap();
            }
            "hardlink" => std::fs::hard_link(&marker, &alias).unwrap(),
            "oversized" => std::fs::write(&marker, vec![b'x'; 4097]).unwrap(),
            "invalid" => std::fs::write(&marker, b"{}").unwrap(),
            _ => unreachable!(),
        }
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let output = initialize_source(&config_path);
        assert!(!output.status.success(), "{case}: {output:?}");
        let log = String::from_utf8_lossy(&output.stderr);
        // Exercise bootstrap refusal, not the new missing-state startup refusal.
        assert!(!log.contains("SourceEnrollmentRequired"), "{case}: {log}");
        assert!(!log.contains("UnsupportedSchema"), "{case}: {log}");
        assert!(!fresh.join("jobs.sqlite").exists(), "{case}");
    }
}
#[test]
fn source_marker_replacement_blocks_restart_without_rebinding_or_losing_claims() {
    let mut f = Fixture::new(300);
    f.write("data", b"retained");
    let input = f.input("binding-restart", json!(["data"]));
    assert_eq!(f.post(&input).0, 202);
    f.write("data", b"next recording");
    f.stop();
    let marker = f.root.join("source/.file-mover/source-binding.json");
    let held = f.root.join("original-marker");
    std::fs::rename(&marker, &held).unwrap();
    provision_binding(&f.root.join("source"));
    let log = refused_start(&f.root.join("config.json"));
    assert!(log.contains("SourceRootChanged"), "{log}");
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"retained"
    );
    std::fs::remove_file(&marker).unwrap();
    std::fs::rename(&held, &marker).unwrap();
    f.start();
    assert_eq!(f.post(&input).0, 202);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"next recording"
    );
}
#[test]
fn marker_change_during_runtime_blocks_claim_before_source_movement() {
    let f = Fixture::new(300);
    f.write("data", b"untouched");
    let mut b = binding();
    b.marker_id = "changed".into();
    std::fs::write(
        f.root.join("source/.file-mover/source-binding.json"),
        b.encode(),
    )
    .unwrap();
    let (code, reply) = f.post(&f.input("changed-binding", json!(["data"])));
    assert_eq!(code, 409);
    assert_eq!(reply["source_paths_released"], false);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"untouched"
    );
    assert!(!f.root.join("source/.file-mover/1-0/data").exists());
}
#[test]
fn replacement_root_with_original_marker_cannot_rebind_existing_state() {
    let mut f = Fixture::new(300);
    f.write("data", b"original source");
    f.stop();
    let source = f.root.join("source");
    let original = f.root.join("original-source");
    std::fs::rename(&source, &original).unwrap();
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(source.join(".file-mover")).unwrap();
    for path in [&source, &source.join(".file-mover")] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    provision_lock(&source);
    let marker = ".file-mover/source-binding.json";
    std::fs::rename(original.join(marker), source.join(marker)).unwrap();
    assert!(refused_start(&f.root.join("config.json")).contains("SourceRootChanged"));
    assert_eq!(
        std::fs::read(original.join("current/data")).unwrap(),
        b"original source"
    );
    std::fs::rename(source.join(marker), original.join(marker)).unwrap();
    std::fs::remove_file(source.join(".file-mover/coordinator.lock")).unwrap();
    std::fs::remove_dir(source.join(".file-mover")).unwrap();
    std::fs::remove_dir(&source).unwrap();
    std::fs::rename(&original, &source).unwrap();
    f.start();
}
#[test]
fn source_binding_is_required_and_strictly_validated() {
    let base = json!({"bind":"127.0.0.1:0","generator_id":"g","source_root":"/source","destination_root":"/destination","destination_binding":destination_binding(),"state_database":"/state/jobs.sqlite"});
    assert!(serde_json::from_value::<file_mover::Config>(base.clone()).is_err());
    for field in ["coordinator_id", "root_id", "endpoint_id", "marker_id"] {
        let mut value = base.clone();
        value["source_binding"] = json!(binding());
        value["source_binding"][field] = json!("../wrong");
        assert!(
            serde_json::from_value::<file_mover::Config>(value)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    for (field, bad) in [
        ("filesystem", json!("auto")),
        ("role", json!("destination")),
        ("extra", json!(true)),
    ] {
        let mut value = base.clone();
        value["source_binding"] = json!(binding());
        value["source_binding"][field] = bad;
        assert!(serde_json::from_value::<file_mover::Config>(value).is_err());
    }
}
#[test]
fn populated_unenrolled_state_refuses_service_startup_and_preserves_source() {
    let mut f = Fixture::new(300);
    f.stop();
    f.write("data", b"legacy source");
    let state = f.root.join("legacy-state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = state.join("jobs.sqlite");
    let store = mover_store::Store::open(&path).unwrap();
    let submission = mover_core::Submission::new(
        "recorder",
        "legacy",
        f.root.join("source/current").to_str().unwrap(),
        vec![mover_core::FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let context = mover_store::AcceptanceContext {
        source_root_id: "local-source".into(),
        source_root_path: f.root.join("source").to_str().unwrap().into(),
        source_relative_directory: "current".into(),
        destination_path: f.root.join("destination").to_str().unwrap().into(),
        destination_binding: None,
        missing_retry_seconds: 300,
        policy: mover_core::DeliveryPolicy {
            destination_id: "configured-local".into(),
            group_by_generator: false,
            delete_source_after_commit: false,
        },
    };
    let job = store.accept(&submission, &context).unwrap();
    drop(store);
    let config_path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["state_database"] = json!(path);
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    assert!(refused_start(&config_path).contains("SourceEnrollmentRequired"));
    let store = mover_store::Store::open(&path).unwrap();
    assert_eq!(
        store.get(job.job_id).unwrap().unwrap().recording,
        job.recording
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"legacy source"
    );
}
#[test]
fn startup_preflight_refusals_preserve_pairing_enrollment_and_job_policy_precedence() {
    for (scenario, expected) in [
        ("unenrolled", "SourceEnrollmentRequired"),
        ("bad-pairing", "invalid source binding"),
        ("unenrolled-manifest", "CorruptState"),
        ("bad-pairing-manifest", "invalid source binding"),
        ("destination-first", "DestinationEnrollmentRequired"),
        ("legacy-first", "UnsupportedIdentity"),
    ] {
        let f = Fixture::uninitialized(300);
        f.write("data-0", b"original zero");
        f.write("data-1", b"original one");
        let path = f.root.join("state/jobs.sqlite");
        let store = mover_store::Store::open(&path).unwrap();
        if !scenario.starts_with("unenrolled") {
            let mut source = binding();
            if scenario.starts_with("bad-pairing") {
                source.version = 99;
            }
            store
                .enroll_source(
                    f.root.join("source").to_str().unwrap(),
                    &source.encode(),
                    "observed",
                )
                .unwrap();
        }
        for index in 0..2 {
            let destination_present = match scenario {
                "destination-first" => index == 1,
                "legacy-first" => index == 0,
                _ => false,
            };
            let input = mover_core::Submission::new(
                "recorder",
                format!("precedence-{index}"),
                f.root.join("source/current").to_str().unwrap(),
                vec![mover_core::FileSpec::new(format!("data-{index}"), None).unwrap()],
            )
            .unwrap();
            let context = mover_store::AcceptanceContext {
                source_root_id: "local-source".into(),
                source_root_path: f.root.join("source").to_str().unwrap().into(),
                source_relative_directory: "current".into(),
                destination_path: f.root.join("destination").to_str().unwrap().into(),
                destination_binding: destination_present.then(|| destination_binding().encode()),
                missing_retry_seconds: 300,
                policy: mover_core::DeliveryPolicy {
                    destination_id: "configured-local".into(),
                    group_by_generator: false,
                    delete_source_after_commit: false,
                },
            };
            let job = store.accept(&input, &context).unwrap();
            if index == 0 && scenario.ends_with("manifest") {
                // Synthetic historical receipts only: no filesystem effect.
                // The manifest has valid store framing but invalid JSON, so
                // typed store validation succeeds and manifest inspection fails.
                let object = mover_core::ObjectIdentity {
                    birth_time: None,
                    device: 1,
                    inode: 2,
                    uid: 1000,
                    size: 13,
                    modified_seconds: 0,
                    modified_nanos: 0,
                    links: 1,
                };
                let intent = mover_core::ClaimIntent {
                    job_id: job.job_id,
                    file_index: 0,
                    root_path: context.source_root_path.clone(),
                    source_name: "current/data-0".into(),
                    private_name: format!("{}-0", job.job_id),
                    root: object.clone(),
                    parent: object.clone(),
                    area: object.clone(),
                    source: object.clone(),
                };
                store.begin_claim(&intent).unwrap();
                store.finish_claim(&intent).unwrap();
                let mut transfer = mover_core::Transfer {
                    job_id: job.job_id,
                    file_index: 0,
                    recording_directory: job.job_id.to_string(),
                    attempt: 1,
                    destination_root: context.destination_path.clone(),
                    relative_name: "data-0".into(),
                    root: object.clone(),
                    area: object.clone(),
                    parent: object.clone(),
                    staging_directory: object.clone(),
                    stage: mover_core::ObjectIdentity { size: 0, ..object },
                    sha256: None,
                    phase: mover_core::TransferPhase::Intent,
                };
                store.save_transfer(&transfer).unwrap();
                transfer.stage.size = 13;
                transfer.sha256 = Some("a".repeat(64));
                for phase in [
                    mover_core::TransferPhase::Copied,
                    mover_core::TransferPhase::Verified,
                    mover_core::TransferPhase::PublishIntent,
                    mover_core::TransferPhase::Published,
                ] {
                    transfer.phase = phase;
                    store.save_transfer(&transfer).unwrap();
                }
                store
                    .save_manifest(&mover_core::ManifestRecord {
                        job_id: job.job_id,
                        bytes: "not-json".into(),
                        sha256: "a".repeat(64),
                        phase: 0,
                        object: None,
                    })
                    .unwrap();
            }
        }
        drop(store); // Never run a second writer alongside the daemon.
        let log = refused_start(&f.root.join("config.json"));
        assert!(log.contains(expected), "scenario={scenario}: {log}");
        assert_eq!(
            std::fs::read(f.root.join("source/current/data-0")).unwrap(),
            b"original zero"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/data-1")).unwrap(),
            b"original one"
        );
    }
}

#[test]
fn executable_identifies_its_compiled_filesystem_capability() {
    let result = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--check-platform")
        .output()
        .unwrap();
    assert!(result.status.success());
    let mode = if mover_fs::nfs_qualification_enabled() {
        "nfs-qualification"
    } else {
        "production"
    };
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .contains(&format!("build={mode}"))
    );
}
#[test]
fn stopped_startup_exits_cleanly_without_source_or_database_access() {
    let mut f = Fixture::new(300);
    f.stop();
    let source = f.root.join("absent-source");
    let database = f.root.join("absent-state/jobs.sqlite");
    let config: file_mover::Config = serde_json::from_value(json!({
        "bind":"127.0.0.1:0","generator_id":"recorder","source_root":source,
        "source_binding":binding(),"destination_binding":destination_binding(),
        "destination_root":f.root.join("destination"),"state_database":database
    }))
    .unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            file_mover::serve(
                listener,
                config,
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            )
            .await
            .unwrap();
        });
    assert!(!source.exists());
    assert!(!database.exists());
}
fn bootstrap_child(
    f: &Fixture,
    body: &Value,
) -> (isolation::OwnedChild, std::os::unix::net::UnixStream) {
    let mut body = body.clone();
    body["source_binding"] = json!(binding());
    let (mut channel, worker) = std::os::unix::net::UnixStream::pair().unwrap();
    let guard =
        mover_fs::InstanceGuard::for_database(f.root.join("state/jobs.sqlite").to_str().unwrap())
            .unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    guard.prepare_workers().unwrap();
    let child = isolation::OwnedChild::new(
        Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg("--internal-bootstrap-worker")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(std::os::fd::OwnedFd::from(worker)))
            .spawn()
            .unwrap(),
    );
    guard.send(&mut channel).unwrap();
    channel
        .write_all(&serde_json::to_vec(&body).unwrap())
        .unwrap();
    channel.shutdown(std::net::Shutdown::Write).unwrap();
    (child, channel)
}
#[test]
fn bootstrap_transfers_the_locked_description_without_reopening_source() {
    if isolation::run("bootstrap_transfers_the_locked_description_without_reopening_source") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    let path = f.root.join("source").to_str().unwrap().to_owned();
    let (mut child, channel) = bootstrap_child(&f, &json!({"version":1,"source_root":path}));
    let mut receiver = mover_fs::BootstrapReceiver::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    let lock = loop {
        if let Some(lock) = receiver
            .poll_bound(&channel, &path, Some(&binding()))
            .unwrap()
        {
            break lock;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(child.wait().unwrap().success());
    lock.validate().unwrap();
    assert!(mover_fs::LocalClaimLock::acquire(&path).is_err());
    let inherited = lock.inherit().unwrap();
    drop(lock);
    assert!(mover_fs::LocalClaimLock::acquire(&path).is_err());
    drop(inherited);
    assert!(mover_fs::LocalClaimLock::acquire(&path).is_ok());
}
#[test]
fn bootstrap_rejects_wrong_scope_and_invalid_requests() {
    if isolation::run("bootstrap_rejects_wrong_scope_and_invalid_requests") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    let path = f.root.join("source").to_str().unwrap().to_owned();
    for body in [
        json!({"version":2,"source_root":path}),
        json!({"version":1,"source_root":path,"unexpected":true}),
        json!({"version":1,"source_root":"x".repeat(17000)}),
    ] {
        let (mut child, channel) = bootstrap_child(&f, &body);
        assert!(!child.wait().unwrap().success());
        let mut receiver = mover_fs::BootstrapReceiver::default();
        loop {
            match receiver.poll_bound(&channel, &path, Some(&binding())) {
                Err(_) => break,
                Ok(None) => {}
                Ok(Some(_)) => panic!("invalid bootstrap received custody"),
            }
        }
    }
    let (mut child, channel) = bootstrap_child(&f, &json!({"version":1,"source_root":path}));
    assert!(child.wait().unwrap().success());
    let mut receiver = mover_fs::BootstrapReceiver::default();
    loop {
        match receiver.poll_bound(&channel, "/another/source", Some(&binding())) {
            Err(_) => break,
            Ok(None) => {}
            Ok(Some(_)) => panic!("wrong scope received custody"),
        }
    }
    drop(receiver);
    drop(channel);
    assert!(mover_fs::LocalClaimLock::acquire(&path).is_ok());
}
#[test]
fn startup_contention_never_announces_readiness_or_opens_sqlite() {
    let mut f = Fixture::new(300);
    f.stop();
    let _held = mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let fresh = f.root.join("fresh-state");
    std::fs::create_dir(&fresh).unwrap();
    std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config_path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["state_database"] = json!(fresh.join("jobs.sqlite"));
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let output = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg(config_path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("Ready on")
    );
    assert!(!fresh.join("jobs.sqlite").exists());
}
#[test]
fn delivery_session_large_manifest_returns_metadata_only_receipts() {
    let mut f = Fixture::new(300);
    f.write("data", b"large manifest");
    assert_eq!(f.post(&f.input("large-manifest", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let t = prepare_transfer_bound(&store, 1).unwrap();
    let t = mover_fs::copy_stage(&store, &t).unwrap();
    let t = mover_fs::verify_stage(&store, &t).unwrap();
    let t = mover_fs::authorize_publication(&store, &t).unwrap();
    let t = mover_fs::publish_stage(&store, &t).unwrap();
    let c = store.claim_intent(1, 0).unwrap().unwrap().0;
    let mut m = mover_fs::expected_manifest(&store, 1).unwrap();
    // Keep identical valid v2 metadata while exercising the full document bound.
    let end = m.bytes.pop().unwrap();
    assert_eq!(end, '}');
    m.bytes.push_str(&" ".repeat(40000));
    m.bytes.push('}');
    assert!(m.bytes.len() > 32768 && m.bytes.len() < 131072);
    assert!(serde_json::from_str::<Value>(&m.bytes).is_ok());
    let hash_input = f.root.join("hash-input");
    std::fs::write(&hash_input, m.bytes.as_bytes()).unwrap();
    let digest = Command::new("sha256sum").arg(&hash_input).output().unwrap();
    assert!(digest.status.success());
    m.sha256 = String::from_utf8(digest.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .into();
    store.save_manifest(&m).unwrap();
    let (mut child, mut channel) = effect_child(&source, &source, "--internal-delivery-worker");
    assert!(session_reply(&mut channel,1,json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination")}))["error"].is_null());
    for phase in 1..=4 {
        let r = session_reply(
            &mut channel,
            phase + 1,
            json!({"operation":"manifest","assignment":payload_assignment(&t,&c),"manifest":{"job_id":m.job_id,"bytes":m.bytes,"sha256":m.sha256,"phase":m.phase,"object":m.object.as_ref().map(mover_core::ObjectIdentity::encode)}}),
        );
        assert!(r["error"].is_null());
        assert!(r["manifest"].get("bytes").is_none());
        assert!(serde_json::to_vec(&r).unwrap().len() < 2048);
        assert_eq!(r["manifest"]["phase"], phase);
        assert_eq!(r["manifest"]["sha256"], m.sha256);
        m.phase = phase as i64;
        m.object = Some(
            mover_core::ObjectIdentity::decode(r["manifest"]["object"].as_str().unwrap()).unwrap(),
        );
        store.save_manifest(&m).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(f.destination("1", "COMMITTED.json")).unwrap(),
        m.bytes
    );
    channel.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(child.wait().unwrap().success());
}
fn session_reply(
    channel: &mut std::os::unix::net::UnixStream,
    sequence: u64,
    command: Value,
) -> Value {
    session_authorized_reply(channel, sequence, command, None)
}
fn session_authorized_reply(
    channel: &mut std::os::unix::net::UnixStream,
    sequence: u64,
    command: Value,
    authorization: Option<&mover_fs::SourceAuthorization>,
) -> Value {
    let bytes = serde_json::to_vec(&json!({"version":2,"sequence":sequence,"command":command,"source_authorization":authorization})).unwrap();
    channel
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    channel.write_all(&bytes).unwrap();
    let mut header = [0; 4];
    channel.read_exact(&mut header).unwrap();
    let size = u32::from_be_bytes(header) as usize;
    assert!(size <= 32768);
    let mut bytes = vec![0; size];
    channel.read_exact(&mut bytes).unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["version"], 2);
    assert_eq!(reply["sequence"], sequence);
    reply
}
#[test]
fn delivery_session_validates_the_copy_buffer_it_is_given() {
    if isolation::run("delivery_session_validates_the_copy_buffer_it_is_given") {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"buffer checked");
    assert_eq!(f.post(&f.input("session-buffer", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let guard = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    for (bytes, accepted) in [
        (Some(65536), true),
        (None, true),
        (Some(1000), false),
        (Some((64 << 20) + 4096), false),
    ] {
        let (mut child, mut channel) = effect_child(&guard, &guard, "--internal-delivery-worker");
        let opened = session_authorized_reply(
            &mut channel,
            1,
            json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination"),"destination_binding":destination_binding(),"copy_buffer_bytes":bytes}),
            guard.source_authorization(),
        );
        assert_eq!(opened["error"].is_null(), accepted, "{bytes:?}: {opened}");
        if !accepted {
            // A refused Open ends the session.
            assert!(child.wait().unwrap().success());
        } else {
            channel.shutdown(std::net::Shutdown::Write).unwrap();
            assert!(child.wait().unwrap().success());
        }
    }
}
#[test]
fn small_copy_buffer_delivers_identical_files() {
    let mut f = Fixture::new(300);
    f.stop();
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["copy_buffer_bytes"] = json!(65536);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    provision_destination(&f);
    f.start();
    // Not a multiple of the buffer: the last chunk is partial.
    let data: Vec<u8> = (0..(3 << 20) + 12345).map(|i| (i % 251) as u8).collect();
    f.write("data", &data);
    let reply = post_until_accepted(&f, &f.input("small-buffer", json!(["data"])));
    let id = reply["job_id"].as_str().unwrap().to_owned();
    wait_manifest(&f, &id);
    assert_eq!(std::fs::read(f.destination(&id, "data")).unwrap(), data);
    f.stop();
}
#[test]
fn delivery_session_checks_source_binding_and_rejects_authorization_downgrade() {
    if isolation::run("delivery_session_checks_source_binding_and_rejects_authorization_downgrade")
    {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"source retained");
    assert_eq!(f.post(&f.input("session-binding", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let guard = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let t = prepare_transfer_bound(&store, 1).unwrap();
    let claim = store.claim_intent(1, 0).unwrap().unwrap().0;
    let command = json!({"operation":"payload","assignment":payload_assignment(&t,&claim)});
    for downgrade in [true, false] {
        let (mut child, mut channel) = effect_child(&guard, &guard, "--internal-delivery-worker");
        let opened = session_authorized_reply(
            &mut channel,
            1,
            json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination"),"destination_binding":destination_binding()}),
            guard.source_authorization(),
        );
        assert!(opened["error"].is_null());
        if !downgrade {
            let mut changed = binding();
            changed.marker_id = "changed".into();
            std::fs::write(
                f.root.join("source/.file-mover/source-binding.json"),
                changed.encode(),
            )
            .unwrap();
        }
        let refused = session_authorized_reply(
            &mut channel,
            2,
            command.clone(),
            if downgrade {
                None
            } else {
                guard.source_authorization()
            },
        );
        assert!(refused["error"].is_string());
        assert!(refused["transfer"].is_null());
        // A blocked reply terminates the session. Never reuse that assignment.
        drop(channel);
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(
        std::fs::metadata(f.destination("1", ".staging/1.part"))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"source retained"
    );
}
#[test]
fn source_removal_requires_the_full_set_verified_in_the_same_session() {
    if isolation::run("source_removal_requires_the_full_set_verified_in_the_same_session") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.start();
    f.write("data", b"held copy");
    f.write("more", b"second file");
    assert_eq!(
        f.post(&f.input("verify-session", json!(["data", "more"])))
            .0,
        202
    );
    wait_manifest(&f, "1");
    f.stop();
    let guard = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let m = store.manifest(1).unwrap().unwrap();
    let assignment = |i: usize| {
        let t = store.transfer(1, i).unwrap().unwrap();
        let claim = store.claim_intent(1, i).unwrap().unwrap().0;
        payload_assignment(&t, &claim)
    };
    let manifest = json!({"operation":"verify_manifest","anchor":assignment(0),"manifest":{
        "job_id":m.job_id,"bytes":m.bytes,"sha256":m.sha256,"phase":m.phase,
        "object":m.object.as_ref().map(mover_core::ObjectIdentity::encode)}});
    let check = |i: usize| json!({"operation":"verify_final","assignment":assignment(i)});
    let remove = |files: usize| json!({"operation":"remove_source","assignment":assignment(0),"files":files});
    let held = f.root.join("source/.file-mover/1-0/data");
    // Each run: the steps sent in one session; true = removal must succeed.
    for (steps, removes) in [
        (vec![remove(2)], false),
        (vec![manifest.clone(), remove(2)], false),
        (vec![check(0), remove(2)], false),
        // The caller's count never decides: file 1 is still unverified.
        (vec![manifest.clone(), check(0), remove(1)], false),
        (vec![manifest.clone(), check(0), remove(2)], false),
        // Out of order.
        (vec![manifest.clone(), check(1)], false),
        (vec![manifest.clone(), check(0), check(1), remove(2)], true),
    ] {
        let (mut child, mut channel) = effect_child(&guard, &guard, "--internal-delivery-worker");
        let opened = session_authorized_reply(
            &mut channel,
            1,
            json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination"),"destination_binding":destination_binding()}),
            guard.source_authorization(),
        );
        assert!(opened["error"].is_null(), "{opened}");
        let mut last = Value::Null;
        for (i, step) in steps.iter().enumerate() {
            last = session_authorized_reply(
                &mut channel,
                i as u64 + 2,
                step.clone(),
                guard.source_authorization(),
            );
            if last["error"].is_string() {
                break; // A refused step ends the session.
            }
        }
        drop(channel);
        assert!(child.wait().unwrap().success());
        assert_eq!(last["error"].is_null(), removes, "{steps:?}: {last}");
        assert_eq!(held.exists(), !removes, "{steps:?}");
    }
    // The delivered recording is untouched throughout.
    assert_eq!(
        std::fs::read(f.destination("1", "data")).unwrap(),
        b"held copy"
    );
    assert_eq!(
        std::fs::read(f.destination("1", "more")).unwrap(),
        b"second file"
    );
}
fn transfer_from_wire(t: &Value) -> mover_core::Transfer {
    let object = |i: usize| {
        mover_core::ObjectIdentity::decode(t["transfer_objects"][i].as_str().unwrap()).unwrap()
    };
    mover_core::Transfer {
        job_id: t["job_id"].as_i64().unwrap(),
        recording_directory: t["recording_directory"].as_str().unwrap().into(),
        file_index: t["file_index"].as_u64().unwrap() as usize,
        attempt: t["attempt"].as_i64().unwrap(),
        destination_root: t["destination_root"].as_str().unwrap().into(),
        relative_name: t["relative_name"].as_str().unwrap().into(),
        root: object(0),
        area: object(1),
        parent: object(2),
        staging_directory: object(3),
        stage: object(4),
        sha256: t["sha256"].as_str().map(str::to_owned),
        phase: mover_core::TransferPhase::decode(t["phase"].as_i64().unwrap()).unwrap(),
    }
}
#[test]
fn delivery_session_allocates_restarts_and_commits_manifest_between_parent_receipts() {
    if isolation::run(
        "delivery_session_allocates_restarts_and_commits_manifest_between_parent_receipts",
    ) {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"abcdefgh");
    assert_eq!(f.post(&f.input("session", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let c = store.claim_intent(1, 0).unwrap().unwrap().0;
    let (mut child, mut channel) = effect_child(&source, &source, "--internal-delivery-worker");
    let opened = session_reply(
        &mut channel,
        1,
        json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination"),"destination_binding":destination_binding()}),
    );
    assert!(opened["error"].is_null());
    assert!(
        mover_fs::LocalClaimLock::acquire(f.root.join("destination").to_str().unwrap()).is_err()
    );
    let mut template = mover_core::Transfer {
        job_id: 1,
        recording_directory: f.recording_directory("1"),
        file_index: 0,
        attempt: 1,
        destination_root: f.root.join("destination").to_str().unwrap().into(),
        relative_name: "data".into(),
        root: c.root.clone(),
        area: c.root.clone(),
        parent: c.root.clone(),
        staging_directory: c.root.clone(),
        stage: c.root.clone(),
        sha256: None,
        phase: mover_core::TransferPhase::Intent,
    };
    let r = session_reply(
        &mut channel,
        2,
        json!({"operation":"prepare","assignment":payload_assignment(&template,&c)}),
    );
    assert!(r["error"].is_null());
    template = transfer_from_wire(&r["transfer"]);
    assert!(store.transfer(1, 0).unwrap().is_none());
    store.save_transfer(&template).unwrap();
    std::fs::write(f.destination("1", ".staging/1.part"), b"partial").unwrap();
    let r = session_reply(
        &mut channel,
        3,
        json!({"operation":"restart","assignment":payload_assignment(&template,&c)}),
    );
    assert!(r["error"].is_null());
    let t = transfer_from_wire(&r["transfer"]);
    assert_eq!(t.attempt, 2);
    assert_eq!(store.transfer(1, 0).unwrap(), Some(template));
    assert_eq!(
        std::fs::read(f.destination("1", ".staging/1.part")).unwrap(),
        b"partial"
    );
    store.save_transfer(&t).unwrap();
    let mut t = t;
    let mut seq = 4;
    for expected in [
        mover_core::TransferPhase::Copied,
        mover_core::TransferPhase::Verified,
        mover_core::TransferPhase::Published,
    ] {
        if expected == mover_core::TransferPhase::Published {
            t = mover_fs::authorize_publication(&store, &t).unwrap();
        }
        let r = session_reply(
            &mut channel,
            seq,
            json!({"operation":"payload","assignment":payload_assignment(&t,&c)}),
        );
        seq += 1;
        assert!(r["error"].is_null());
        let next = transfer_from_wire(&r["transfer"]);
        assert_eq!(next.phase, expected);
        assert_eq!(store.transfer(1, 0).unwrap(), Some(t));
        store.save_transfer(&next).unwrap();
        t = next;
    }
    let r = session_reply(
        &mut channel,
        seq,
        json!({"operation":"custody","assignment":payload_assignment(&t,&c)}),
    );
    seq += 1;
    assert_eq!(transfer_from_wire(&r["transfer"]), t);
    let mut m = mover_fs::expected_manifest(&store, 1).unwrap();
    store.save_manifest(&m).unwrap();
    for expected in [1, 2, 3, 4, 4] {
        let body = json!({"operation":"manifest","assignment":payload_assignment(&t,&c),"manifest":{"job_id":m.job_id,"bytes":m.bytes,"sha256":m.sha256,"phase":m.phase,"object":m.object.as_ref().map(mover_core::ObjectIdentity::encode)}});
        let r = session_reply(&mut channel, seq, body);
        seq += 1;
        assert!(r["error"].is_null());
        assert_eq!(store.manifest(1).unwrap(), Some(m.clone()));
        assert_eq!(r["manifest"]["phase"], expected);
        m.phase = expected;
        m.object = Some(
            mover_core::ObjectIdentity::decode(r["manifest"]["object"].as_str().unwrap()).unwrap(),
        );
        store.save_manifest(&m).unwrap();
    }
    assert!(store.get(1).unwrap().unwrap().recording.is_committed());
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
    channel.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(
        mover_fs::LocalClaimLock::acquire(f.root.join("destination").to_str().unwrap()).is_ok()
    );
}
#[test]
fn delivery_session_keeps_both_locks_after_parent_closes_and_rejects_stale_sequence_or_version() {
    if isolation::run(
        "delivery_session_keeps_both_locks_after_parent_closes_and_rejects_stale_sequence_or_version",
    ) {
        return;
    }
    for version in [2, 1] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        let source =
            mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
        let (mut child, mut channel) = effect_child(&source, &source, "--internal-delivery-worker");
        let command = json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination")});
        assert!(session_reply(&mut channel, 1, command.clone())["error"].is_null());
        drop(source);
        for path in ["source", "destination"] {
            assert!(
                mover_fs::LocalClaimLock::acquire(f.root.join(path).to_str().unwrap()).is_err()
            );
        }
        let bytes = serde_json::to_vec(
            &json!({"version":version,"sequence":if version == 2 {1} else {2},"command":command}),
        )
        .unwrap();
        channel
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        channel.write_all(&bytes).unwrap();
        assert!(!child.wait().unwrap().success());
        drop(channel);
        for path in ["source", "destination"] {
            assert!(mover_fs::LocalClaimLock::acquire(f.root.join(path).to_str().unwrap()).is_ok());
        }
        assert!(!f.destination("1", "").exists());
    }
}

#[test]
fn delivery_session_refuses_oversized_frame_before_any_allocation() {
    if isolation::run("delivery_session_refuses_oversized_frame_before_any_allocation") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let (mut child, mut channel) = effect_child(&source, &source, "--internal-delivery-worker");
    channel.write_all(&393217_u32.to_be_bytes()).unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(!f.destination("1", "").exists());
}
fn payload_child(
    source: &mover_fs::LocalClaimLock,
    destination: &mover_fs::LocalClaimLock,
) -> (isolation::OwnedChild, std::os::unix::net::UnixStream) {
    effect_child(source, destination, "--internal-payload-worker")
}
fn effect_child(
    source: &mover_fs::LocalClaimLock,
    destination: &mover_fs::LocalClaimLock,
    mode: &str,
) -> (isolation::OwnedChild, std::os::unix::net::UnixStream) {
    let (mut channel, worker) = std::os::unix::net::UnixStream::pair().unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let database = std::path::Path::new(source.source_path())
        .parent()
        .unwrap()
        .join("state/jobs.sqlite");
    // Durable allocation fixtures retain the parent's exact worker epoch.
    // Other direct-child fixtures still acquire their own disposable instance.
    let instance = source.instance().cloned().unwrap_or_else(|_| {
        std::sync::Arc::new(
            mover_fs::InstanceGuard::for_database(database.to_str().unwrap()).unwrap(),
        )
    });
    instance.prepare_workers().unwrap();
    let child = isolation::OwnedChild::new(
        Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg(mode)
            .stdin(Stdio::from(source.inherit().unwrap()))
            .stdout(Stdio::from(destination.inherit().unwrap()))
            .stderr(Stdio::from(std::os::fd::OwnedFd::from(worker)))
            .spawn()
            .unwrap(),
    );
    instance.send(&mut channel).unwrap();
    if mode == "--internal-delivery-worker" {
        // As the coordinator does: the advisory progress channel follows the
        // instance proof. Unread here; the child never waits on it.
        let (_coordinator, child_end) = mover_fs::progress_pair().unwrap();
        mover_fs::send_progress_channel(&channel, &child_end).unwrap();
    }
    (child, channel)
}
fn child_reply(
    source: &mover_fs::LocalClaimLock,
    destination: &mover_fs::LocalClaimLock,
    mode: &str,
    body: &Value,
) -> Value {
    let body = if mode == "--internal-claim-worker" {
        json!({"assignment":body,"source_authorization":source.source_authorization()})
    } else {
        body.clone()
    };
    let (mut child, mut channel) = effect_child(source, destination, mode);
    channel
        .write_all(&serde_json::to_vec(&body).unwrap())
        .unwrap();
    channel.shutdown(std::net::Shutdown::Write).unwrap();
    // stderr carries both the response and fatal child diagnostics. Drain it
    // before wait so a failed child cannot block on a full channel.
    const REPLY_LIMIT: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    let read = channel.take(REPLY_LIMIT + 1).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > REPLY_LIMIT as usize {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    assert!(
        status.success() && read.is_ok() && bytes.len() <= REPLY_LIMIT as usize,
        "{mode}: status={status}, read={:?}, bytes={}, stderr={}",
        read.as_ref().err().map(std::io::Error::kind),
        bytes.len(),
        child_stderr_excerpt(&bytes),
    );
    serde_json::from_slice(&bytes).unwrap()
}
// Never echo protocol JSON, paths, field values or arbitrary error strings.
// Retain only fixed diagnostic vocabulary from bounded fatal stderr lines.
fn child_stderr_excerpt(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]);
    let allowed = [
        "file-mover",
        "missing",
        "field",
        "unknown",
        "allocation",
        "authorization",
        "observation",
        "claim",
        "instance",
        "worker",
        "epoch",
        "required",
        "invalid",
        "assignment",
        "version",
        "outcome",
        "uncertain",
        "refused",
        "error",
        "JSON",
        "line",
        "column",
        "source",
        "binding",
        "mismatch",
        "enrollment",
    ];
    text.lines()
        .filter(|line| line.starts_with("file-mover:"))
        .take(4)
        .map(|line| {
            line.split_whitespace()
                .take(40)
                .map(|word| {
                    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
                    if allowed.contains(&word) {
                        word
                    } else {
                        "[redacted]"
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("; ")
}
#[test]
fn child_stderr_diagnostic_is_bounded_and_does_not_echo_private_values() {
    let text =
        b"{\"secret\":\"CANARY\"}\nfile-mover: missing field `allocation` /private/key CANARY";
    let excerpt = child_stderr_excerpt(text);
    assert!(excerpt.contains("missing field allocation"));
    assert!(!excerpt.contains("CANARY"));
    assert!(!excerpt.contains("/private"));
    assert!(!excerpt.contains("secret"));
    assert!(child_stderr_excerpt(&vec![b'x'; 4096]).is_empty());
}
fn claim_from_wire(c: &Value) -> mover_core::ClaimIntent {
    let object =
        |i: usize| mover_core::ObjectIdentity::decode(c["objects"][i].as_str().unwrap()).unwrap();
    mover_core::ClaimIntent {
        job_id: c["job_id"].as_i64().unwrap(),
        file_index: c["file_index"].as_u64().unwrap() as usize,
        root_path: c["root_path"].as_str().unwrap().into(),
        source_name: c["source_name"].as_str().unwrap().into(),
        private_name: c["private_name"].as_str().unwrap().into(),
        root: object(0),
        parent: object(1),
        area: object(2),
        source: object(3),
    }
}
fn enrolled_claim_guard(f: &Fixture, store: &mover_store::Store) -> mover_fs::LocalClaimLock {
    let instance = std::sync::Arc::new(
        mover_fs::InstanceGuard::for_database(f.root.join("state/jobs.sqlite").to_str().unwrap())
            .unwrap(),
    );
    instance.prepare_workers().unwrap();
    let mut guard = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    let ownership = store.source_ownership().unwrap().unwrap();
    guard
        .attach_enrollment(mover_fs::EnrollmentAuthorization {
            receipt: ownership.receipt,
            object: ownership.object.unwrap(),
        })
        .unwrap();
    guard.attach_instance(instance).unwrap();
    guard
}
fn prepare_child_allocation(
    store: &mover_store::Store,
    guard: &mover_fs::LocalClaimLock,
    observed: &Value,
) -> mover_store::allocations::ClaimAllocation {
    use mover_store::allocations::{
        AllocationAuthorization, AllocationKind, AllocationObservation,
    };
    let source = guard.source_authorization().unwrap();
    let receipt: mover_fs::EnrollmentReceipt =
        serde_json::from_str(&source.enrollment.as_ref().unwrap().receipt).unwrap();
    receipt.validate(source).unwrap();
    let claim = claim_from_wire(&observed["claim"]);
    let authorization = AllocationAuthorization {
        instance_id: receipt.state_instance_id,
        worker_epoch: guard.instance().unwrap().worker_epoch().unwrap(),
        binding: source.binding.encode(),
        scope_pin: source.observation.clone(),
    };
    let observation = AllocationObservation {
        kind: AllocationKind::Claim,
        job_id: claim.job_id,
        file_index: claim.file_index as i64,
        attempt: 0,
        root_path: claim.root_path,
        relative_path: format!(".file-mover/{}", claim.private_name),
        root: claim.root,
        parent: claim.parent,
        namespace: claim.area,
        directory_modes: serde_json::from_value(observed["directory_modes"].clone()).unwrap(),
        source_name: Some(claim.source_name),
        source: Some(claim.source),
        expected_size: None,
        size_policy_enabled: false,
    };
    store
        .prepare_claim_allocation(authorization, observation, false, || 0, |_| Ok(()))
        .unwrap()
        .unwrap()
}
fn child_allocation_assignment(record: &mover_store::allocations::ClaimAllocation) -> Value {
    json!({"operation":"allocate", "version":1, "allocation":{
        "id":record.id,
        "authorization":record.authorization.encode().unwrap(),
        "observation":record.observation.encode().unwrap(),
        "receipt":null,
    }})
}
#[test]
fn claim_children_preserve_intent_receipt_order_and_reconcile_lost_reply() {
    if isolation::run("claim_children_preserve_intent_receipt_order_and_reconcile_lost_reply") {
        return;
    }
    let mut f = Fixture::new(300);
    let input = f.input("child-claim", json!(["data"]));
    assert_eq!(f.post(&input).0, 409);
    f.stop();
    f.write("data", b"claim data");
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let guard = enrolled_claim_guard(&f, &store);
    let observed = child_reply(
        &guard,
        &guard,
        "--internal-claim-worker",
        &json!({"operation":"observe","version":1,"job_id":1,"file_index":0,"root_path":f.root.join("source"),"source_name":"current/data","expected_size":null}),
    );
    assert!(observed["error"].is_null());
    assert_eq!(
        observed["claim"]["objects"][3]
            .as_str()
            .map(mover_core::ObjectIdentity::decode)
            .unwrap()
            .unwrap()
            .size,
        10
    );
    assert!(store.claim_intent(1, 0).unwrap().is_none());
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    let prepared = prepare_child_allocation(&store, &guard, &observed);
    assert_eq!(
        store.claim_allocation(1, 0).unwrap(),
        Some(prepared.clone())
    );
    assert_eq!(
        prepared.phase,
        mover_store::allocations::AllocationPhase::Prepared
    );
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    let allocated = child_reply(
        &guard,
        &guard,
        "--internal-claim-worker",
        &child_allocation_assignment(&prepared),
    );
    assert!(allocated["error"].is_null());
    let intent = claim_from_wire(&allocated["claim"]);
    let receipt = mover_store::allocations::AllocationReceipt::decode(
        allocated["allocation_receipt"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(receipt.allocation_id, prepared.id);
    assert_eq!(receipt.object, intent.area);
    let receipted = store
        .receipt_claim_allocation(&prepared, receipt, |_| Ok(()))
        .unwrap();
    assert_eq!(
        receipted.phase,
        mover_store::allocations::AllocationPhase::Receipted
    );
    assert_eq!(
        store.claim_allocation(1, 0).unwrap(),
        Some(receipted.clone())
    );
    assert!(store.claim_intent(1, 0).unwrap().is_none());
    assert!(f.root.join("source/current/data").exists());
    assert!(
        store
            .attach_claim_allocation(&receipted, false, || 0, |_| Ok(()))
            .unwrap()
    );
    assert_eq!(
        store.claim_allocation(1, 0).unwrap().unwrap().phase,
        mover_store::allocations::AllocationPhase::Attached
    );
    assert_eq!(
        store.claim_intent(1, 0).unwrap(),
        Some((intent.clone(), false))
    );
    assert!(f.root.join("source/current/data").exists());
    let body = json!({"operation":"apply","version":1,"claim":allocated["claim"]});
    let first = child_reply(&guard, &guard, "--internal-claim-worker", &body);
    assert_eq!(claim_from_wire(&first["claim"]), intent);
    assert_eq!(
        store.claim_intent(1, 0).unwrap(),
        Some((intent.clone(), false))
    );
    assert!(!f.root.join("source/current/data").exists());
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"claim data"
    );
    // Discard the first result without an applied database receipt, then reconcile.
    let replay = child_reply(&guard, &guard, "--internal-claim-worker", &body);
    assert_eq!(claim_from_wire(&replay["claim"]), intent);
    store.finish_claim(&intent).unwrap();
    drop(guard);
    drop(store);
    f.write("data", b"producer reuse");
    f.start();
    assert_eq!(f.post(&input).0, 202);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer reuse"
    );
}
#[test]
fn claim_child_reports_missing_and_refuses_changed_observation_before_allocation() {
    if isolation::run(
        "claim_child_reports_missing_and_refuses_changed_observation_before_allocation",
    ) {
        return;
    }
    let mut f = Fixture::new(300);
    assert_eq!(
        f.post(&f.input("changed-observation", json!(["data"]))).0,
        409
    );
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let guard = enrolled_claim_guard(&f, &store);
    let body = json!({"operation":"observe","version":1,"job_id":1,"file_index":0,"root_path":f.root.join("source"),"source_name":"current/data","expected_size":null});
    let missing = child_reply(&guard, &guard, "--internal-claim-worker", &body);
    assert_eq!(missing["error"], "missing_source");
    f.write("data", b"old");
    let observed = child_reply(&guard, &guard, "--internal-claim-worker", &body);
    assert!(observed["error"].is_null());
    let prepared = prepare_child_allocation(&store, &guard, &observed);
    f.write("data", b"changed size");
    let refused = child_reply(
        &guard,
        &guard,
        "--internal-claim-worker",
        &child_allocation_assignment(&prepared),
    );
    assert_eq!(refused["error"], "observation_changed");
    assert_eq!(refused["no_allocation_created"], true);
    assert!(refused["allocation_receipt"].is_null());
    assert!(store.claim_intent(1, 0).unwrap().is_none());
    assert_eq!(
        store.claim_allocation(1, 0).unwrap(),
        Some(prepared.clone())
    );
    // child_reply has proved successful child exit, not merely received a reply.
    store
        .finish_claim_allocation_retirement(
            &prepared,
            mover_store::allocations::ClaimAllocationRetirement::NoCreate,
            |_| Ok(()),
        )
        .unwrap();
    assert!(store.claim_allocation(1, 0).unwrap().is_none());
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"changed size"
    );
}
#[test]
fn publication_child_reconciles_file_and_manifest_effects_without_database_receipts() {
    if isolation::run(
        "publication_child_reconciles_file_and_manifest_effects_without_database_receipts",
    ) {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"publication");
    assert_eq!(f.post(&f.input("publish-child", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let destination =
        mover_fs::LocalClaimLock::acquire(f.root.join("destination").to_str().unwrap()).unwrap();
    let t = prepare_transfer_bound(&store, 1).unwrap();
    let t = mover_fs::copy_stage(&store, &t).unwrap();
    let t = mover_fs::verify_stage(&store, &t).unwrap();
    let mut t = mover_fs::authorize_publication(&store, &t).unwrap();
    let claim = store.claim_intent(1, 0).unwrap().unwrap().0;
    for _ in 0..2 {
        let r = child_reply(
            &source,
            &destination,
            "--internal-payload-worker",
            &payload_assignment(&t, &claim),
        );
        assert_eq!(r["phase"], 4);
        assert_eq!(r["stage"], t.stage.encode());
        assert_eq!(store.transfer(1, 0).unwrap(), Some(t.clone()));
        assert_eq!(
            std::fs::read(f.destination("1", "data")).unwrap(),
            b"publication"
        );
        assert!(!f.destination("1", ".staging/1.part").exists());
    }
    t.phase = mover_core::TransferPhase::Published;
    store.save_transfer(&t).unwrap();
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        mover_fs::commit_manifest_with_checkpoints(&store, 1, |point| {
            if point == "authorized" {
                panic!("before manifest publication");
            }
        })
        .unwrap();
    }));
    assert!(interrupted.is_err());
    let m = store.manifest(1).unwrap().unwrap();
    assert_eq!(m.phase, 3);
    let mut body = payload_assignment(&t, &claim);
    body["manifest"] = json!({"job_id":m.job_id,"bytes":m.bytes,"sha256":m.sha256,"phase":m.phase,"object":m.object.as_ref().unwrap().encode()});
    for _ in 0..2 {
        let r = child_reply(&source, &destination, "--internal-payload-worker", &body);
        assert_eq!(r["phase"], 4);
        assert_eq!(r["sha256"], m.sha256);
        assert_eq!(store.manifest(1).unwrap(), Some(m.clone()));
        assert!(!store.get(1).unwrap().unwrap().recording.is_committed());
        assert_eq!(
            std::fs::read_to_string(f.destination("1", "COMMITTED.json")).unwrap(),
            m.bytes
        );
    }
    let mut committed = m;
    committed.phase = 4;
    store.save_manifest(&committed).unwrap();
    assert!(store.get(1).unwrap().unwrap().recording.is_committed());
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
}
fn payload_assignment(t: &mover_core::Transfer, c: &mover_core::ClaimIntent) -> Value {
    json!({"version":2,"recording_directory":t.recording_directory,"job_id":t.job_id,"file_index":t.file_index,"attempt":t.attempt,"phase":t.phase as i64,
        "destination_root":t.destination_root,"relative_name":t.relative_name,
        "transfer_objects":[t.root.encode(),t.area.encode(),t.parent.encode(),t.staging_directory.encode(),t.stage.encode()],
        "sha256":t.sha256,"source_root":c.root_path,"source_name":c.source_name,"private_name":c.private_name,
        "claim_objects":[c.root.encode(),c.parent.encode(),c.area.encode(),c.source.encode()]})
}
#[test]
fn payload_children_copy_verify_without_database_access_or_publication() {
    if isolation::run("payload_children_copy_verify_without_database_access_or_publication") {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"child payload");
    assert_eq!(f.post(&f.input("payload", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let destination =
        mover_fs::LocalClaimLock::acquire(f.root.join("destination").to_str().unwrap()).unwrap();
    let mut transfer = prepare_transfer_bound(&store, 1).unwrap();
    let (claim, done) = store.claim_intent(1, 0).unwrap().unwrap();
    assert!(done);
    for phase in [
        mover_core::TransferPhase::Copied,
        mover_core::TransferPhase::Verified,
    ] {
        let before = transfer.clone();
        let (mut child, mut channel) = payload_child(&source, &destination);
        channel
            .write_all(&serde_json::to_vec(&payload_assignment(&transfer, &claim)).unwrap())
            .unwrap();
        channel.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(child.wait().unwrap().success());
        let mut bytes = Vec::new();
        channel.read_to_end(&mut bytes).unwrap();
        let receipt: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(receipt["phase"], phase as i64);
        assert_eq!(receipt["job_id"], 1);
        assert_eq!(receipt["attempt"], before.attempt);
        assert_eq!(store.transfer(1, 0).unwrap(), Some(before));
        transfer.phase = phase;
        transfer.stage =
            mover_core::ObjectIdentity::decode(receipt["stage"].as_str().unwrap()).unwrap();
        transfer.sha256 = Some(receipt["sha256"].as_str().unwrap().to_owned());
        store.save_transfer(&transfer).unwrap();
        assert!(!f.destination("1", "data").exists());
        assert!(!f.destination("1", "COMMITTED.json").exists());
    }
    assert_eq!(
        std::fs::read(f.destination("1", ".staging/1.part")).unwrap(),
        b"child payload"
    );
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
}
#[test]
fn live_payload_child_retains_both_locks_after_parent_descriptors_close() {
    if isolation::run("live_payload_child_retains_both_locks_after_parent_descriptors_close") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    let source_path = f.root.join("source");
    let destination_path = f.root.join("destination");
    let source = mover_fs::LocalClaimLock::acquire(source_path.to_str().unwrap()).unwrap();
    let destination =
        mover_fs::LocalClaimLock::acquire(destination_path.to_str().unwrap()).unwrap();
    let (mut child, channel) = payload_child(&source, &destination);
    drop(source);
    drop(destination);
    assert!(mover_fs::LocalClaimLock::acquire(source_path.to_str().unwrap()).is_err());
    assert!(mover_fs::LocalClaimLock::acquire(destination_path.to_str().unwrap()).is_err());
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    drop(channel);
    assert!(mover_fs::LocalClaimLock::acquire(source_path.to_str().unwrap()).is_ok());
    assert!(mover_fs::LocalClaimLock::acquire(destination_path.to_str().unwrap()).is_ok());
}
#[test]
fn malformed_payload_assignments_preserve_stage_and_source() {
    if isolation::run("malformed_payload_assignments_preserve_stage_and_source") {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"protected");
    assert_eq!(f.post(&f.input("invalid-payload", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    let destination =
        mover_fs::LocalClaimLock::acquire(f.root.join("destination").to_str().unwrap()).unwrap();
    let transfer = prepare_transfer_bound(&store, 1).unwrap();
    let claim = store.claim_intent(1, 0).unwrap().unwrap().0;
    for body in [
        b"{}".to_vec(),
        vec![b'x'; 32769],
        {
            let mut input = payload_assignment(&transfer, &claim);
            input["phase"] = json!(3);
            serde_json::to_vec(&input).unwrap()
        },
        {
            let mut input = payload_assignment(&transfer, &claim);
            input["private_name"] = json!("../foreign");
            serde_json::to_vec(&input).unwrap()
        },
    ] {
        let (mut child, mut channel) = payload_child(&source, &destination);
        channel.write_all(&body).unwrap();
        channel.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(!child.wait().unwrap().success());
        assert_eq!(store.transfer(1, 0).unwrap(), Some(transfer.clone()));
        assert_eq!(
            std::fs::metadata(f.destination("1", ".staging/1.part"))
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"protected"
        );
    }
}
fn fixture_uuid(label: &str) -> String {
    if let Ok(uuid) = mover_core::RecordingId::parse(label) {
        return uuid.to_string();
    }
    let mut value = 0x6c62272e07bb014262b821756295c58d_u128;
    for b in label.bytes() {
        value = (value ^ u128::from(b)).wrapping_mul(0x1000000000000000000013b);
    }
    mover_core::RecordingId::from_bytes(value.to_be_bytes()).to_string()
}
fn assert_accepted(reply: &Value, uuid: &str) {
    let id = reply["job_id"].as_str().expect("positive decimal job ID");
    assert!(
        id.parse::<i64>()
            .is_ok_and(|n| n > 0 && n.to_string() == id)
    );
    assert_eq!(
        reply,
        &json!({"job_id":id,"recording_id":uuid.to_ascii_lowercase(),
        "accepted":true,"source_paths_released":true})
    );
}
fn assert_producer_error(reply: &Value) {
    let object = reply.as_object().expect("producer error object");
    assert_eq!(object.len(), 5, "{reply}");
    for key in [
        "recording_id",
        "error",
        "retryable",
        "retry_after_seconds",
        "source_paths_released",
    ] {
        assert!(object.contains_key(key), "{reply}");
    }
    assert!(reply["error"].is_string() && reply["retryable"].is_boolean());
    assert_eq!(reply["source_paths_released"], false);
    assert!(
        reply["retry_after_seconds"].is_null()
            || reply["retry_after_seconds"]
                .as_u64()
                .is_some_and(|n| (1..=2147483647).contains(&n))
    );
    if let Some(id) = reply["recording_id"].as_str() {
        assert_eq!(mover_core::RecordingId::parse(id).unwrap().to_string(), id);
    } else {
        assert!(reply["recording_id"].is_null());
    }
}
// Match a listening socket inode to this exact child, never another fixture's
// health response. Linux /proc is already required by the API custody fixtures.
fn port_has_live_file_mover(address: SocketAddr) -> std::io::Result<bool> {
    let gone = |e: &std::io::Error| {
        e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(3)
    };
    let tcp = std::fs::read_to_string("/proc/self/net/tcp")?;
    let sockets = tcp
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() < 10 || fields[3] != "0A" {
                return None;
            }
            let (ip, port) = fields[1].split_once(':')?;
            (ip == "0100007F" && u16::from_str_radix(port, 16).ok() == Some(address.port()))
                .then(|| format!("socket:[{}]", fields[9]))
        })
        .collect::<std::collections::BTreeSet<_>>();
    if sockets.is_empty() {
        return Ok(false);
    }
    for entry in std::fs::read_dir("/proc")? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(e),
        };
        if entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
            .is_none()
        {
            continue;
        }
        let comm = match std::fs::read_to_string(entry.path().join("comm")) {
            Ok(comm) => comm,
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(e),
        };
        if !comm.trim_end().starts_with("file-mover") {
            continue;
        }
        let fds = match std::fs::read_dir(entry.path().join("fd")) {
            Ok(fds) => fds,
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(e),
        };
        for fd in fds {
            let path = match fd {
                Ok(fd) => match std::fs::read_link(fd.path()) {
                    Ok(path) => path,
                    Err(e) if gone(&e) => continue,
                    Err(e) => return Err(e),
                },
                Err(e) if gone(&e) => continue,
                Err(e) => return Err(e),
            };
            if path.to_str().is_some_and(|p| sockets.contains(p)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn fixture_owns_listener(pid: u32, address: SocketAddr) -> bool {
    let Ok(tcp) = std::fs::read_to_string(format!("/proc/{pid}/net/tcp")) else {
        return false;
    };
    let listener = tcp.lines().skip(1).find_map(|line| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 10 || fields[3] != "0A" {
            return None;
        }
        let (ip, port) = fields[1].split_once(':')?;
        (ip == "0100007F" && u16::from_str_radix(port, 16).ok() == Some(address.port()))
            .then(|| format!("socket:[{}]", fields[9]))
    });
    let Some(listener) = listener else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    entries.flatten().any(|entry| {
        std::fs::read_link(entry.path())
            .is_ok_and(|path| path.as_os_str() == std::ffi::OsStr::new(&listener))
    })
}
#[test]
fn fixture_port_collision_reselects_without_accepting_foreign_health() {
    let mut f = Fixture::uninitialized(300);
    let initialized = initialize_source(&f.root.join("config.json"));
    assert!(initialized.status.success());
    let foreign = TcpListener::bind(f.address).unwrap();
    assert!(fixture_owns_listener(std::process::id(), f.address));
    let old = f.address;
    f.allow_port_retry = true;
    f.start();
    assert_ne!(f.address, old);
    assert!(!fixture_owns_listener(f.child.as_ref().unwrap().id(), old));
    assert!(fixture_owns_listener(
        f.child.as_ref().unwrap().id(),
        f.address
    ));
    assert_eq!(foreign.local_addr().unwrap(), old);
    f.stop();
}
#[test]
fn port_reselection_detects_a_live_file_mover_listener() {
    let mut f = Fixture::uninitialized(300);
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    let binary = f.root.join("file-mover");
    std::fs::copy(
        std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap(),
        &binary,
    )
    .unwrap();
    f.start_command(Command::new(binary));
    assert!(port_has_live_file_mover(f.address).unwrap());
    let mut candidate = Fixture::uninitialized(300);
    candidate.address = f.address;
    let config_path = candidate.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["bind"] = json!(f.address.to_string());
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    assert!(initialize_source(&config_path).status.success());
    candidate.allow_port_retry = true;
    let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| candidate.start()))
        .expect_err("live mover listener must refuse reselection");
    let message = refusal
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| refusal.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(message.contains("port reselection refused: live file-mover owns old listener"));
    assert_eq!(candidate.address, f.address);
    assert!(f.child.as_mut().unwrap().try_wait().unwrap().is_none());
    f.stop();
    assert!(!port_has_live_file_mover(f.address).unwrap());
}
struct Fixture {
    root: PathBuf,
    address: SocketAddr,
    child: Option<Child>,
    destinations: RefCell<BTreeMap<String, String>>,
    diagnostics: Option<std::sync::Arc<load_diagnostics::Diagnostics>>,
    allow_port_retry: bool,
}
impl Fixture {
    fn new(window: u32) -> Self {
        Self::new_inner(window, None)
    }
    fn new_diagnosed(window: u32, maximum_job: u64) -> Self {
        Self::new_inner(window, Some(maximum_job))
    }
    fn new_inner(window: u32, maximum_job: Option<u64>) -> Self {
        let mut f = Self::uninitialized(window);
        f.diagnostics =
            maximum_job.map(|maximum| load_diagnostics::Diagnostics::new(f.address, maximum));
        let initialized = initialize_source(&f.root.join("config.json"));
        assert!(initialized.status.success(), "{initialized:?}");
        f.allow_port_retry = f.diagnostics.is_none();
        f.start();
        f.allow_port_retry = false;
        f
    }
    fn uninitialized(window: u32) -> Self {
        let root = loop {
            let p = std::env::temp_dir().join(format!(
                "file-mover-api-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&p) {
                Ok(()) => break p,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        for path in [
            root.clone(),
            root.join("source"),
            root.join("source/.file-mover"),
            root.join("source/current"),
            root.join("source/current/sub"),
            root.join("state"),
        ] {
            if path != root {
                std::fs::create_dir(&path).unwrap();
            }
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        provision_lock(&root.join("source"));
        provision_binding(&root.join("source"));
        std::fs::write(root.join("config.json"),serde_json::to_vec(&json!({"bind":address.to_string(),"generator_id":"recorder","check_expected_sizes":false,"source_root":root.join("source"),"source_binding":binding(),"destination_binding":destination_binding(),"destination_root":root.join("destination"),"state_database":root.join("state/jobs.sqlite"),"missing_file_retry_window_seconds":window})).unwrap()).unwrap();
        Self {
            root,
            address,
            child: None,
            destinations: RefCell::new(BTreeMap::new()),
            diagnostics: None,
            allow_port_retry: false,
        }
    }
    fn start(&mut self) {
        self.start_with_payload_fault(None);
    }
    fn start_with_payload_fault(&mut self, fault: Option<&str>) {
        self.start_with_faults(fault, None);
    }
    fn start_with_faults(&mut self, fault: Option<&str>, effect_fault: Option<&str>) {
        let mut command = Command::new(
            std::env::var("FILE_MOVER_TEST_EXECUTABLE")
                .expect("SLES gate provides audited service binary"),
        );
        if let Some(fault) = fault {
            command.env("FILE_MOVER_QUALIFICATION_PAYLOAD_FAULT", fault);
        }
        if let Some(fault) = effect_fault {
            command.env("FILE_MOVER_QUALIFICATION_EFFECT_FAULT", fault);
        }
        self.start_command(command);
    }
    fn retire_test_epoch(&self) {
        // Direct internal-worker tests temporarily use this long-lived test
        // process as their coordinator. Retire only that synthetic fixture epoch
        // after reacquisition proves every other group member has exited. Real
        // service epochs (different PIDs) are never cleared by the harness.
        let epoch = self.root.join("state/workers.json");
        if let Ok(bytes) = std::fs::read(&epoch)
            && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            && value["group"].as_u64() == Some(u64::from(std::process::id()))
        {
            let _instance = mover_fs::InstanceGuard::for_database(
                self.root.join("state/jobs.sqlite").to_str().unwrap(),
            )
            .expect("direct test workers must exit before retiring their synthetic epoch");
            std::fs::remove_file(&epoch).unwrap();
            std::fs::File::open(self.root.join("state"))
                .unwrap()
                .sync_all()
                .unwrap();
        }
    }
    fn start_command(&mut self, mut command: Command) {
        self.retire_test_epoch();
        command.arg(self.root.join("config.json"));
        let mut attempts = 0;
        'spawn: loop {
            attempts += 1;
            let stderr = self
                .diagnostics
                .as_ref()
                .map_or_else(Stdio::piped, |d| d.stderr());
            self.child = Some(
                command
                    .stdout(Stdio::null())
                    .stderr(stderr)
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if (!self.allow_port_retry
                    || fixture_owns_listener(self.child.as_ref().unwrap().id(), self.address))
                    && let Ok(mut stream) =
                        TcpStream::connect_timeout(&self.address, Duration::from_millis(100))
                {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    stream
                        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
                        .unwrap();
                    let mut response = String::new();
                    if stream.read_to_string(&mut response).is_ok()
                        && response.starts_with("HTTP/1.1 200 ")
                    {
                        return;
                    }
                }
                if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                    let stderr = if let Some(diagnostics) = &self.diagnostics {
                        diagnostics.finish();
                        diagnostics.captured_text()
                    } else {
                        let mut stderr = String::new();
                        self.child
                            .as_mut()
                            .unwrap()
                            .stderr
                            .take()
                            .unwrap()
                            .read_to_string(&mut stderr)
                            .unwrap();
                        stderr
                    };
                    if self.allow_port_retry
                        && self.diagnostics.is_none()
                        && attempts < 8
                        && status.code() == Some(1)
                        && stderr
                            .lines()
                            .any(|line| line == "file-mover: Address already in use (os error 98)")
                    {
                        let path = self.root.join("config.json");
                        let mut config: Value =
                            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                        // This narrow retry is for the plain loopback fixture only.
                        if config.get("native_ingress").is_none_or(Value::is_null)
                            && config.get("admin_ingress").is_none_or(Value::is_null)
                        {
                            assert!(
                                !port_has_live_file_mover(self.address)
                                    .expect("cannot verify old listener ownership"),
                                "port reselection refused: live file-mover owns old listener"
                            );
                            self.child.take(); // Already reaped; no resource teardown or state edit.
                            self.address = TcpListener::bind("127.0.0.1:0")
                                .unwrap()
                                .local_addr()
                                .unwrap();
                            config["bind"] = json!(self.address.to_string());
                            std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
                            let _ = writeln!(
                                std::io::stderr(),
                                "file-mover-test: port_reselected attempts={attempts}"
                            );
                            continue 'spawn;
                        }
                    }
                    panic!("startup {status}: {stderr}");
                }
                assert!(Instant::now() < deadline, "startup timeout");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    #[track_caller]
    fn stop(&mut self) {
        let requested = if NEXT.load(Ordering::Relaxed).is_multiple_of(2) {
            "-INT"
        } else {
            "-TERM"
        };
        self.stop_with_signal(requested);
    }
    #[track_caller]
    fn stop_with_signal(&mut self, requested: &str) {
        let mut child = self.child.take().unwrap();
        let sent = Command::new("/bin/kill")
            .args([requested, &child.id().to_string()])
            .status()
            .unwrap();
        assert!(
            sent.success(),
            "signal sender failed: pid={} requested={requested} status={sent}",
            child.id()
        );
        let stop_started = Instant::now();
        let mut deadlines = stop_diagnostics::StopDeadlines::default();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(
                    status.success(),
                    "{}",
                    stop_diagnostics::failure(
                        &mut child,
                        requested,
                        status,
                        self.diagnostics.as_deref(),
                        Some(&self.root)
                    )
                );
                break;
            }
            let stop_wait = deadlines.observe(stop_started.elapsed());
            if stop_wait == stop_diagnostics::StopWait::Slow {
                let threads = stop_diagnostics::thread_snapshot(child.id());
                let pressure = stop_diagnostics::io_pressure();
                isolation::slow_stop::emit(&format!(
                    "file-mover-test: slow_stop threshold_s=5 pid={} \
                    elapsed_ms={} {threads} io_pressure=[{pressure}]",
                    child.id(),
                    stop_started.elapsed().as_millis()
                ));
            }
            if stop_wait == stop_diagnostics::StopWait::Hang {
                let threads = stop_diagnostics::thread_snapshot(child.id());
                let pressure = stop_diagnostics::io_pressure();
                if let Err(error) = child.kill() {
                    // A child may exit during the bounded snapshot. Reap that
                    // exit too; do not lose evidence to a kill(ESRCH) unwrap.
                    assert!(
                        error.raw_os_error() == Some(3),
                        "graceful shutdown timeout: {threads}; kill failed: {:?}",
                        error.kind()
                    );
                }
                let status = child.wait().unwrap();
                panic!(
                    "graceful shutdown timeout: hang_deadline_s=30 {threads}; io_pressure=[{pressure}]; {}",
                    stop_diagnostics::failure(
                        &mut child,
                        requested,
                        status,
                        self.diagnostics.as_deref(),
                        Some(&self.root)
                    )
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.finish();
        }
    }
    fn input(&self, label: &str, files: Value) -> Value {
        // Labels are harness conveniences only; HTTP always carries the direct
        // UUID/string-list wire. No request adapter exists in the service.
        let entries = files.as_array().expect("fixture file list");
        let paths: Vec<&str> = entries
            .iter()
            .map(|f| {
                f.as_str()
                    .or_else(|| f["name"].as_str())
                    .expect("fixture path")
            })
            .collect();
        let mut body = json!({"generator_id":"recorder","recording_id":fixture_uuid(label),
            "source_directory":self.root.join("source/current"),"files": &paths});
        if entries.iter().any(|f| f.get("size_bytes").is_some()) {
            let sizes: serde_json::Map<String, Value> = entries
                .iter()
                .zip(paths.iter())
                .map(|(file, path)| {
                    let size = file
                        .get("size_bytes")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| {
                            std::fs::metadata(self.root.join("source/current").join(path))
                                .expect("complete fixture size map")
                                .len()
                        });
                    ((*path).to_owned(), json!(size.to_string()))
                })
                .collect();
            body["expected_sizes_bytes"] = Value::Object(sizes);
        }
        body
    }
    fn recording_directory(&self, id: &str) -> String {
        if let Some(directory) = self.destinations.borrow().get(id) {
            return directory.clone();
        }
        let directory = if self.child.is_some() {
            let (code, job) = status(self, id);
            if code == 200 {
                // New UUID and legacy identities are explicit, separate fields.
                job["details"]["recording_id"]
                    .as_str()
                    .map_or_else(|| id.to_owned(), str::to_owned)
            } else {
                id.to_owned()
            }
        } else {
            mover_store::Store::open_read_only(self.root.join("state/jobs.sqlite"))
                .unwrap()
                .get(id.parse().unwrap())
                .unwrap()
                .map_or_else(
                    || id.to_owned(),
                    |job| job.recording.submission().destination_component(job.job_id),
                )
        };
        if directory != id {
            self.destinations
                .borrow_mut()
                .insert(id.to_owned(), directory.clone());
        }
        directory
    }
    fn destination(&self, id: &str, relative: &str) -> PathBuf {
        self.root
            .join("destination")
            .join(self.recording_directory(id))
            .join(relative)
    }
    fn set_config(&self, key: &str, value: Value) {
        assert!(
            self.child.is_none(),
            "startup policy changes require a stopped service"
        );
        let path = self.root.join("config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config[key] = value;
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    }
    fn set_move_mode(&self, enabled: bool) {
        assert!(
            self.child.is_none(),
            "startup policy changes require a stopped service"
        );
        let path = self.root.join("config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["delete_source_after_commit"] = json!(enabled);
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    }
    fn set_size_check(&self, enabled: bool) {
        assert!(
            self.child.is_none(),
            "startup policy changes require a stopped service"
        );
        let path = self.root.join("config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["check_expected_sizes"] = json!(enabled);
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    }
    fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.root.join("source/current").join(name), bytes).unwrap();
    }
    fn raw(&self, bytes: &[u8]) -> (u16, Value) {
        exchange(self.address, bytes)
    }
    fn post(&self, body: &Value) -> (u16, Value) {
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.request(body);
        }
        let reply = self.raw(&post_bytes(body));
        if reply.0 == 202 {
            assert_accepted(&reply.1, body["recording_id"].as_str().unwrap());
            self.destinations.borrow_mut().insert(
                reply.1["job_id"].as_str().unwrap().to_owned(),
                reply.1["recording_id"].as_str().unwrap().to_owned(),
            );
        } else {
            assert_producer_error(&reply.1);
        }
        reply
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Some(diagnostics) = &self.diagnostics
        {
            diagnostics.report("test panic before fixture cleanup");
        }
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.finish();
        }
        if !stop_diagnostics::preserve_raw_fixture(&self.root) {
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }
}
fn post_bytes(body: &Value) -> Vec<u8> {
    post_text(&serde_json::to_string(body).unwrap())
}
fn post_text(body: &str) -> Vec<u8> {
    format!("POST /api/v2/jobs HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).into_bytes()
}
fn exchange(address: SocketAddr, bytes: &[u8]) -> (u16, Value) {
    let mut s = TcpStream::connect(address).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    s.write_all(bytes).unwrap();
    let mut response = String::new();
    s.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.contains("Connection: close"));
    let declared: usize = head
        .lines()
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(declared, body.len());
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap(),
    )
}
#[test]
fn actual_executable_handoff_restart_replay_and_reused_paths() {
    let mut f = Fixture::new(300);
    f.write("sub/data", b"payload");
    f.write("empty", b"");
    let body = f.input(
        "first",
        json!([{"name":"sub/data"},{"name":"empty","size_bytes":0}]),
    );
    let (status, response) = f.post(&body);
    assert_eq!(status, 202);
    assert_eq!(response["accepted"], true);
    assert_eq!(response["source_paths_released"], true);
    assert!(f.root.join("source/current/sub").is_dir());
    assert!(!f.root.join("source/current/sub/data").exists());
    f.write("sub/data", b"new");
    f.stop();
    f.start();
    let (status, replay) = f.post(&body);
    assert_eq!(status, 202);
    assert_eq!(replay["job_id"], response["job_id"]);
    assert_eq!(
        std::fs::read(f.root.join("source/current/sub/data")).unwrap(),
        b"new"
    );
    let mut conflict = body.clone();
    conflict["files"] = json!(["sub/data"]);
    conflict
        .as_object_mut()
        .unwrap()
        .remove("expected_sizes_bytes");
    assert_eq!(f.post(&conflict).0, 409);
    assert_eq!(f.post(&f.input("next", json!(["sub/data"]))).0, 202);
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert_eq!(store.job_count().unwrap(), 2);
}
#[test]
fn malformed_json_scope_and_http_framing_never_claim() {
    let mut f = Fixture::new(300);
    f.write("data", b"unchanged");
    let body = f.input("valid", json!(["data"]));
    for change in ["destination_root", "unexpected"] {
        let mut b = body.clone();
        b[change] = json!("forbidden");
        assert_eq!(f.post(&b).0, 400);
    }
    let mut b = body.clone();
    b["generator_id"] = json!("other");
    assert_eq!(f.post(&b).0, 403);
    b = body.clone();
    b["source_directory"] = json!(format!("{}-outside", f.root.join("source").display()));
    assert_eq!(f.post(&b).0, 403);
    for private in [
        ".file-mover/1-0",
        "nested/.control",
        ".staging",
        "COMMITTED.json",
    ] {
        let mut private_request = body.clone();
        private_request["source_directory"] = json!(f.root.join("source").join(private));
        let refusal = f.post(&private_request);
        assert_eq!(refusal.0, 403);
        assert_eq!(refusal.1["error"], "source_outside_scope");
        assert_eq!(refusal.1["retryable"], false);
    }
    for file in [
        json!("../data"),
        json!({"name":"data","size_bytes":null}),
        json!({"name":"data","size_bytes":1.0}),
        json!({"name":"data","size_bytes":-1}),
    ] {
        let mut b = body.clone();
        b["files"] = json!([file]);
        assert_eq!(f.post(&b).0, 400);
    }
    assert_eq!(
        f.raw(&post_text(
            "{\"generator_id\":\"recorder\",\"generator_id\":\"recorder\"}"
        ))
        .0,
        400
    );
    for (request, status) in [
        (
            "POST /api/v2/jobs HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\ncontent-length: 2\r\n\r\n{}",
            400,
        ),
        (
            "POST /api/v2/jobs HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n",
            400,
        ),
        (
            "POST /api/v2/jobs HTTP/1.1\r\nHost: h\r\nContent-Length: 65537\r\n\r\n",
            413,
        ),
        (
            "POST /api/v2/jobs HTTP/1.1\r\nHost: h\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{}",
            415,
        ),
        ("GET /api/v2/jobs HTTP/1.1\r\nHost: h\r\n\r\n", 405),
        ("GET /other HTTP/1.1\r\nHost: h\r\n\r\n", 404),
    ] {
        assert_eq!(f.raw(request.as_bytes()).0, status);
    }
    assert!(f.root.join("source/current/data").exists());
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert_eq!(store.job_count().unwrap(), 0);
}
#[test]
fn partial_claim_missing_retry_and_persisted_expiry() {
    let mut f = Fixture::new(300);
    f.write("first", b"retained");
    let input = f.input("partial", json!(["first", "missing"]));
    let (status, pending) = f.post(&input);
    assert_eq!(status, 409);
    assert_eq!(pending["error"], "source_file_missing");
    assert_eq!(pending["retryable"], true);
    assert_eq!(pending["source_paths_released"], false);
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
    f.stop();
    f.start();
    f.write("missing", b"arrived");
    let (status, ready) = f.post(&input);
    assert_eq!(status, 202);
    assert_eq!(ready["job_id"], "1");
    assert_eq!(pending["recording_id"], ready["recording_id"]);
    f.stop();
    let mut expired = Fixture::new(0);
    let body = expired.input("late", json!(["missing"]));
    let (status, blocked) = expired.post(&body);
    assert_eq!(status, 409);
    assert_eq!(blocked["retryable"], false);
    expired.stop();
    expired.start();
    expired.write("missing", b"late file");
    assert_eq!(expired.post(&body).0, 409);
    assert!(expired.root.join("source/current/missing").exists());
    expired.stop();
}
#[test]
fn slow_client_does_not_block_health_and_concurrent_replays_are_bounded() {
    let mut f = Fixture::new(300);
    let _slow = TcpStream::connect(f.address).unwrap();
    assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
    f.write("data", b"once");
    let bytes = post_bytes(&f.input("concurrent", json!(["data"])));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let bytes = bytes.clone();
            let address = f.address;
            std::thread::spawn(move || exchange(address, &bytes))
        })
        .collect();
    let replies: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(replies.iter().any(|r| r.0 == 202));
    assert!(replies.iter().all(|r| matches!(r.0, 202 | 503)));
    assert_eq!(f.raw(&bytes).0, 202);
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert_eq!(store.job_count().unwrap(), 1);
}
fn configure_logging_measurement(f: &Fixture) -> String {
    let level = std::env::var("FILE_MOVER_TEST_LOGGING_LEVEL").unwrap_or_else(|_| "off".into());
    assert!(
        ["off", "info", "debug"].contains(&level.as_str()),
        "invalid measurement log level"
    );
    if level != "off" {
        let directory = f.root.join("logs");
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        f.set_config(
            "logging",
            json!({"enabled":true,"level":level,"file":directory.join("service.log")}),
        );
    }
    level
}

#[test]
#[ignore = "fixed-work logging performance comparison; run OFF/info/debug explicitly"]
fn logging_fixed_work_delivery_benchmark() {
    let mut f = Fixture::uninitialized(300);
    let level = configure_logging_measurement(&f);
    f.set_config("delivery_concurrency", json!(4));
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    provision_destination(&f);
    let bytes = vec![b'x'; 1024 * 1024];
    for n in 0..8 {
        f.write(&format!("benchmark-{n}"), &bytes);
    }
    f.start();
    let started = Instant::now();
    let mut jobs = Vec::new();
    for n in 0..8 {
        let name = format!("benchmark-{n}");
        let (code, reply) = post_unbusy(&f, &f.input(&name, json!([name.as_str()])));
        assert_eq!(code, 202, "{reply}");
        jobs.push(reply["job_id"].as_str().unwrap().to_owned());
    }
    for (n, id) in jobs.iter().enumerate() {
        wait_manifest(&f, id);
        assert_eq!(
            std::fs::read(f.destination(id, &format!("benchmark-{n}"))).unwrap(),
            bytes
        );
    }
    let seconds = started.elapsed().as_secs_f64();
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert_eq!(store.job_count().unwrap(), 8);
    for id in jobs {
        let status = store.status(id.parse().unwrap()).unwrap().unwrap();
        assert!(status.job.recording.is_committed());
        assert!(status.delivery.is_none());
    }
    eprintln!(
        "LOGGING_DELIVERY level={level} jobs=8 bytes={} elapsed_seconds={seconds:.6} bytes_per_second={:.3}",
        8 * bytes.len(),
        (8 * bytes.len()) as f64 / seconds
    );
}

#[test]
fn enabled_logging_keeps_secrets_out_of_private_leveled_files_and_refuses_root_overlap() {
    let mut f = Fixture::uninitialized(300);
    let directory = f.root.join("logs");
    std::fs::create_dir(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    f.set_config(
        "logging",
        json!({"enabled":true,"level":"debug","file":directory.join("service.log")}),
    );
    let mut c: file_mover::Config =
        serde_json::from_slice(&std::fs::read(f.root.join("config.json")).unwrap()).unwrap();
    assert!(c.validate().is_ok());
    for root in [
        c.source_root.clone(),
        c.destination_root.clone(),
        f.root.join("state").to_str().unwrap().into(),
    ] {
        c.logging.file = Some(format!("{root}/logs/service.log"));
        assert!(c.validate().is_err());
    }
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    provision_destination(&f);
    f.write(
        "private-name-sentinel",
        b"password cookie token key-bytes-sentinel",
    );
    f.start();
    let (code, reply) = post_unbusy(
        &f,
        &f.input("logging-private", json!(["private-name-sentinel"])),
    );
    assert_eq!(code, 202, "{reply}");
    let id = reply["job_id"].as_str().unwrap();
    wait_manifest(&f, id);
    f.stop();
    let text = std::fs::read_to_string(directory.join("service.log")).unwrap();
    assert!(text.contains("level=info code=service_ready"), "{text}");
    assert!(text.contains("code=delivery_started"));
    assert!(text.contains("code=delivery_completed"));
    assert!(!text.contains("private-name-sentinel"));
    assert!(!text.contains("key-bytes-sentinel"));
    assert!(!text.contains("password"));
    assert!(!text.contains("cookie"));
    assert!(text.lines().all(|line| line.len() <= 1024));
}

// Linux /proc comm_show may return ESRCH (3) after the task exits, even
// when opening the comm entry succeeded. Do not swallow unrelated I/O errors.
fn vanished_proc_task(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(3)
}
#[test]
fn proc_task_vanish_filter_accepts_only_not_found_or_esrch() {
    for errno in [2, 3] {
        assert!(vanished_proc_task(&std::io::Error::from_raw_os_error(
            errno
        )));
    }
    for errno in [5, 13, 24] {
        assert!(!vanished_proc_task(&std::io::Error::from_raw_os_error(
            errno
        )));
    }
}

#[test]
fn logging_off_preserves_exact_readiness_and_stderr_without_logger_resources() {
    let mut f = Fixture::uninitialized(300);
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    let mut captured = Vec::new();
    for explicit_off in [false, true] {
        if explicit_off {
            f.set_config(
                "logging",
                json!({"enabled":false,"level":"off",
                "file":f.root.join("never-created-logs/service.log")}),
            );
        }
        let c: file_mover::Config =
            serde_json::from_slice(&std::fs::read(f.root.join("config.json")).unwrap()).unwrap();
        f.child = Some(
            Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
                .env_remove("NOTIFY_SOCKET")
                .env_remove("WATCHDOG_USEC")
                .env_remove("WATCHDOG_PID")
                .arg(f.root.join("config.json"))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(mut stream) =
                TcpStream::connect_timeout(&f.address, Duration::from_millis(100))
            {
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                stream
                    .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    .unwrap();
                let mut response = String::new();
                if stream.read_to_string(&mut response).is_ok()
                    && response.starts_with("HTTP/1.1 200 ")
                {
                    break;
                }
            }
            assert!(
                f.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "OFF startup exited"
            );
            assert!(Instant::now() < deadline, "OFF readiness timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
        for task in
            std::fs::read_dir(format!("/proc/{}/task", f.child.as_ref().unwrap().id())).unwrap()
        {
            let task = match task {
                Ok(task) => task,
                Err(e) if vanished_proc_task(&e) => continue,
                Err(e) => panic!("read task entry: {e}"),
            };
            let comm = match std::fs::read_to_string(task.path().join("comm")) {
                Ok(comm) => comm,
                Err(e) if vanished_proc_task(&e) => continue,
                Err(e) => panic!("read task comm: {e}"),
            };
            assert!(!comm.starts_with("mover-log-"), "OFF started {comm}");
            assert!(
                !comm.starts_with("mover-notify"),
                "unset NOTIFY_SOCKET started {comm}"
            );
        }
        let exited = f.child.as_mut().unwrap().try_wait().unwrap();
        assert!(
            exited.is_none(),
            "OFF service exited during task inspection: {exited:?}"
        );
        let mut stdout = f.child.as_mut().unwrap().stdout.take().unwrap();
        let mut stderr = f.child.as_mut().unwrap().stderr.take().unwrap();
        f.stop();
        let mut out = Vec::new();
        let mut err = Vec::new();
        stdout.read_to_end(&mut out).unwrap();
        stderr.read_to_end(&mut err).unwrap();
        assert_eq!(out, format!("Ready on {}\n", f.address).as_bytes());
        let mut expected = String::new();
        if cfg!(feature = "nfs-qualification") {
            expected.push_str(
                "NFS QUALIFICATION BUILD: isolated testing only; not approved for deployment\n",
            );
        }
        expected.push_str(&format!(
            "Source-space admission policy: {}\n",
            serde_json::to_string(&c.source_space_admission).unwrap()
        ));
        let text = String::from_utf8(err).unwrap();
        let receipts = text
            .lines()
            .filter(|line| stop_diagnostics::shutdown_receipt(line))
            .collect::<Vec<_>>();
        let stages = receipts
            .iter()
            .filter_map(|line| {
                line.strip_prefix("file-mover: shutdown_stage stage=")
                    .and_then(|rest| rest.split_once(" elapsed_ms=").map(|(stage, _)| stage))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            stages,
            vec![
                "connections",
                "tls_executor",
                "password_verifier",
                "account_control",
                "admin_ingress",
                "endpoints",
                "native_ingress",
                "worker_drop",
                "worker_drain",
                "readers",
                "claim_queue_stop",
                "status_join",
                "claim_join",
                "delivery_joins",
                "worker_fields",
                "done",
                "exit",
            ]
        );
        assert_eq!(
            receipts
                .iter()
                .filter(|line| line.starts_with("file-mover: stop_signal_received signal="))
                .count(),
            1
        );
        // Only the explicitly added, validated records vary in elapsed time.
        // Everything else retains the original byte-for-byte OFF contract.
        let err = text
            .split_inclusive('\n')
            .filter(|line| !stop_diagnostics::shutdown_receipt(line.trim_end_matches('\n')))
            .collect::<String>()
            .into_bytes();
        assert_eq!(err, expected.as_bytes());
        assert!(!f.root.join("never-created-logs").exists());
        captured.push((out, err));
    }
    assert_eq!(captured[0], captured[1]);
}

#[test]
fn unsafe_startup_configuration_is_rejected() {
    let c = file_mover::Config {
        database_readers: 2,
        logging: Default::default(),
        protected_ingress: None,
        native_ingress: None,
        admin_ingress: None,
        check_expected_sizes: false,
        delete_source_after_commit: false,
        bind: "0.0.0.0:8080".parse().unwrap(),
        generator_id: "g".into(),
        source_root: "/source".into(),
        source_binding: binding(),
        destination_binding: destination_binding(),
        destination_root: "/dest".into(),
        state_database: "/state/db".into(),
        missing_file_retry_window_seconds: 300,
        missing_file_settle_seconds: 5,
        max_retained_jobs: 64,
        max_retained_bytes: 1024 * 1024 * 1024 * 1024,
        source_space_admission: Default::default(),
        shutdown_wait_seconds: 60,
        delivery_concurrency: 1,
        delivery_file_concurrency: 1,
        copy_buffer_bytes: 1024 * 1024,
    };
    assert!(c.validate().is_err());
    let mut c = c;
    c.bind = "127.0.0.1:8080".parse().unwrap();
    assert!(c.validate().is_ok());
    c.state_database = "/source/db".into();
    assert!(c.validate().is_err());
    c.state_database = "/state/db".into();
    for (concurrency, ok) in [(0, false), (1, true), (8, true), (9, false)] {
        c.delivery_concurrency = concurrency;
        assert_eq!(
            c.validate().is_ok(),
            ok,
            "delivery_concurrency {concurrency}"
        );
    }
    c.delivery_concurrency = 1;
    for (concurrency, ok) in [(0, false), (1, true), (8, true), (9, false)] {
        c.delivery_file_concurrency = concurrency;
        assert_eq!(
            c.validate().is_ok(),
            ok,
            "delivery_file_concurrency {concurrency}"
        );
    }
    c.delivery_file_concurrency = 1;
    for (bytes, ok) in [
        (0, false),
        (60 * 1024, false),
        (64 * 1024, true),
        (64 * 1024 + 512, false),
        (1 << 20, true),
        (64 << 20, true),
        ((64 << 20) + 4096, false),
    ] {
        c.copy_buffer_bytes = bytes;
        assert_eq!(c.validate().is_ok(), ok, "copy_buffer_bytes {bytes}");
    }
}
#[test]
fn two_delivery_jobs_overlap_at_the_copy_pause() {
    if !cfg!(feature = "nfs-qualification") {
        eprintln!("SKIP: delivery overlap rendezvous requires nfs-qualification");
        return;
    }
    struct PausedService {
        fixture: Fixture,
        rendezvous: PathBuf,
    }
    impl Drop for PausedService {
        fn drop(&mut self) {
            // Release children before fixture teardown even when an assertion
            // unwinds. Stop only this owned service, never scan/kill other PIDs.
            let _ = std::fs::write(self.rendezvous.join("go"), b"");
            if self.fixture.child.is_some()
                && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.fixture.stop();
                }))
                .is_err()
            {
                eprintln!("delivery overlap cleanup could not stop its service cleanly");
            }
        }
    }
    fn paused_pid(path: &std::path::Path) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(marker) = std::fs::read_to_string(path) {
                let fields: Vec<_> = marker.split_whitespace().collect();
                if fields.len() == 2
                    && fields[1] == "copy_chunk"
                    && let Ok(pid) = fields[0].parse::<u32>()
                {
                    return pid;
                }
            }
            assert!(
                Instant::now() < deadline,
                "delivery did not reach copy_chunk"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    let f = Fixture::uninitialized(300);
    f.set_config("delivery_concurrency", json!(2));
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    provision_destination(&f);
    let rendezvous = f.root.join("overlapping-copy");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut owned = PausedService {
        fixture: f,
        rendezvous: rendezvous.clone(),
    };
    let f = &mut owned.fixture;
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "copy_chunk")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    let mut jobs = Vec::new();
    let mut pids = Vec::new();
    for n in 0..2 {
        let name = format!("overlap-{n}");
        f.write(&name, format!("independent payload {n}").as_bytes());
        let submission = f.input(&name, json!([name.as_str()]));
        let (code, response) = post_unbusy(f, &submission);
        assert_eq!(code, 202, "{response}");
        assert!(handed_off(&response), "{response}");
        jobs.push(response["job_id"].as_str().unwrap().to_owned());
        pids.push(paused_pid(&rendezvous.join("ready")));
        // Delivery owns ActiveJobs, but only source removal may exclude replay.
        // This must finish before the paused delivery is allowed to continue.
        let (replay_code, replay) = f.post(&submission);
        assert_eq!(replay_code, 202, "replay during delivery: {replay}");
        assert_eq!(replay["job_id"], response["job_id"]);
        assert!(!rendezvous.join("go").exists());
        if n == 0 {
            // The first child keeps its directory FD and waits for go. Moving
            // its marker lets a second child use the existing exclusive marker
            // protocol without releasing the first or changing runtime hooks.
            std::fs::rename(rendezvous.join("ready"), rendezvous.join("first-ready")).unwrap();
        }
    }
    assert_ne!(jobs[0], jobs[1]);
    assert_ne!(
        pids[0], pids[1],
        "two distinct delivery children must be paused"
    );
    assert!(!rendezvous.join("go").exists());
    let (ok, lifecycle) = local_status(f);
    assert!(ok, "{lifecycle}");
    assert_eq!(lifecycle["phase"], "Running");
    let workers = lifecycle["workers"].as_array().unwrap();
    for pid in &pids {
        assert!(
            workers
                .iter()
                .any(|value| value.as_u64() == Some(u64::from(*pid))),
            "paused child {pid} is not an owned live worker: {lifecycle}"
        );
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        assert!(
            cmdline
                .split(|byte| *byte == 0)
                .any(|arg| arg == b"--internal-delivery-worker")
        );
    }
    // Each separate job has copied bytes but cannot have persisted a copy
    // receipt or published. Both owned child PIDs are live before either go.
    for (n, id) in jobs.iter().enumerate() {
        let (code, current) = status(f, id);
        assert_eq!(code, 200, "{current}");
        assert_eq!(current["details"]["files"][0]["transfer_phase"], "Intent");
        assert_eq!(
            std::fs::read(f.destination(id, ".staging/1.part")).unwrap(),
            format!("independent payload {n}").as_bytes()
        );
        assert!(!f.destination(id, &format!("overlap-{n}")).exists());
        assert!(!f.destination(id, "COMMITTED.json").exists());
    }
    std::fs::write(rendezvous.join("go"), b"").unwrap();
    for (n, id) in jobs.iter().enumerate() {
        wait_manifest(f, id); // Includes the applied Committed receipt before stop.
        assert_eq!(
            std::fs::read(f.destination(id, &format!("overlap-{n}"))).unwrap(),
            format!("independent payload {n}").as_bytes()
        );
    }
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    for id in &jobs {
        let current = store.status(id.parse().unwrap()).unwrap().unwrap();
        assert!(current.job.recording.is_committed());
        assert!(
            current.delivery.is_none(),
            "unexpected delivery failure/deferral"
        );
        assert_eq!(current.transfers.len(), 1);
        assert_eq!(current.transfers[0].as_ref().unwrap().attempt, 1);
    }
}

#[test]
fn parallel_delivery_commits_every_job_exactly_once() {
    let mut f = Fixture::new(300);
    f.stop();
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["delivery_concurrency"] = json!(4);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    f.start();
    provision_destination(&f);
    // Four delivery worker threads (thread names are cut to 15 bytes).
    let pid = f.child.as_ref().unwrap().id();
    let workers = std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .filter(|t| {
            let comm = std::fs::read_to_string(t.as_ref().unwrap().path().join("comm")).unwrap();
            comm.trim_end() == "mover-local-del"
        })
        .count();
    assert_eq!(workers, 4);
    let mut jobs = Vec::new();
    for n in 0..6 {
        let (a, b) = (format!("j{n}-a"), format!("j{n}-b"));
        f.write(&a, format!("first {n}").as_bytes());
        f.write(&b, format!("second {n}").as_bytes());
        let (status, response) = f.post(&f.input(&format!("parallel-{n}"), json!([a, b])));
        assert_eq!(status, 202, "{response}");
        jobs.push(response["job_id"].as_str().unwrap().to_owned());
    }
    for (n, id) in jobs.iter().enumerate() {
        let manifest = wait_manifest(&f, id);
        assert_eq!(manifest["files"].as_array().unwrap().len(), 2);
        assert_eq!(
            std::fs::read(f.destination(id, &format!("j{n}-a"))).unwrap(),
            format!("first {n}").as_bytes()
        );
        assert_eq!(
            std::fs::read(f.destination(id, &format!("j{n}-b"))).unwrap(),
            format!("second {n}").as_bytes()
        );
    }
    f.stop();
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    for id in &jobs {
        let id: i64 = id.parse().unwrap();
        let job = s.status(id).unwrap().unwrap();
        assert!(job.job.recording.is_committed());
        // One attempt per file: no job was delivered twice.
        for t in &job.transfers {
            assert_eq!(t.as_ref().unwrap().attempt, 1);
        }
    }
}

#[test]
fn protected_operator_state_overlap_refuses_before_endpoints_or_state_creation() {
    let f = Fixture::uninitialized(300);
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let producer = f.root.join("producer/producer.sock");
    for name in ["jobs.sqlite-journal", "workers.next", "operator.sock"] {
        let operator = f.root.join("state").join(name);
        config["protected_ingress"] = json!({"producer_socket":producer,"operator_socket":operator,
            "proxy_uid":2001,"proxy_gid":2001});
        assert!(
            serde_json::from_value::<file_mover::Config>(config.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        let output = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg(&path)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("ingress parents/custody scopes must be separate")
        );
        assert!(!producer.exists());
        assert!(!operator.exists());
        assert!(!f.root.join("state/instance.lock").exists());
        assert!(!f.root.join("state/jobs.sqlite").exists());
        assert!(
            !f.root
                .join("source/.file-mover/source-enrollment.json")
                .exists()
        );
    }
}

#[test]
fn protected_ingress_preflight_preserves_sqlite_and_retained_payloads() {
    let mut f = Fixture::uninitialized(300);
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    provision_destination(&f);
    f.write("data", b"retained payload");
    f.start();
    assert_eq!(f.post(&f.input("retained-scope", json!(["data"]))).0, 202);
    wait_manifest(&f, "1");
    let manifest = f.destination("1", "COMMITTED.json");
    let original = std::fs::read(&manifest).unwrap();
    f.stop();
    let producer_parent = f.root.join("producer");
    let operator_parent = f.root.join("operator");
    std::fs::create_dir(&producer_parent).unwrap();
    std::fs::create_dir(&operator_parent).unwrap();
    std::fs::set_permissions(&producer_parent, std::fs::Permissions::from_mode(0o750)).unwrap();
    std::fs::set_permissions(&operator_parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    let producer = producer_parent.join("in.sock");
    let operator = operator_parent.join("in.sock");
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["protected_ingress"] = json!({"producer_socket":producer,"operator_socket":operator,
        "proxy_uid":2001,"proxy_gid":mover_fs::ingress::local_user_ids().1});
    let refuse = |config: &Value| {
        std::fs::write(&path, serde_json::to_vec(config).unwrap()).unwrap();
        let mut child = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .arg(&path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("unsafe ingress did not refuse");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        output
    };
    let sqlite_files = || -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(f.root.join("state"))
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.file_name().to_str().unwrap().starts_with("jobs.sqlite"))
            .map(|e| {
                (
                    e.file_name().to_str().unwrap().into(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    };
    std::fs::write(&producer, b"foreign endpoint").unwrap();
    let before = sqlite_files();
    let output = refuse(&config);
    assert!(String::from_utf8_lossy(&output.stderr).contains("ingress endpoint exists"));
    assert_eq!(sqlite_files(), before);
    assert_eq!(std::fs::read(&producer).unwrap(), b"foreign endpoint");
    assert!(!operator.exists());
    std::fs::remove_file(&producer).unwrap(); // Only our explicit fixture file.
    let retained_operator = f.root.join("destination/operator.sock");
    config["destination_root"] = json!(f.root.join("different-destination"));
    config["protected_ingress"]["operator_socket"] = json!(retained_operator);
    assert!(
        serde_json::from_value::<file_mover::Config>(config.clone())
            .unwrap()
            .validate()
            .is_ok()
    );
    let output = refuse(&config);
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("ingress endpoint overlaps retained payload scope")
    );
    assert!(!producer.exists());
    assert!(!retained_operator.exists());
    assert_eq!(std::fs::read(manifest).unwrap(), original);
    assert_eq!(
        std::fs::read(f.destination("1", "data")).unwrap(),
        b"retained payload"
    );
}

#[test]
fn lost_response_retry_finds_one_durable_job() {
    let mut f = Fixture::new(300);
    f.write("data", b"retained");
    let body = f.input("lost-response", json!(["data"]));
    let mut stream = TcpStream::connect(f.address).unwrap();
    stream.write_all(&post_bytes(&body)).unwrap();
    drop(stream);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !f.root.join("source/.file-mover/1-0/data").exists() {
        assert!(
            Instant::now() < deadline,
            "disconnected request must finish claiming"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert_eq!(store.job_count().unwrap(), 1);
}

#[test]
fn actual_transfer_command_publishes_but_retains_claimed_source() {
    let mut f = Fixture::new(300);
    f.write("sub/data", b"abc");
    let (status, response) = f.post(&f.input("copy", json!(["sub/data"])));
    assert_eq!(status, 202);
    f.stop();
    f.write("sub/data", b"new recording");
    for p in [
        f.root.join("destination"),
        f.root.join("destination/.file-mover"),
    ] {
        std::fs::create_dir(&p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    provision_lock(&f.root.join("destination"));
    provision_destination_marker(&f.root.join("destination"));
    let output = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--transfer-one")
        .arg(f.root.join("config.json"))
        .arg(response["job_id"].as_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["state"], "Published");
    assert_eq!(result["source_retained"], true);
    assert_eq!(result["committed"], false);
    assert_eq!(
        result["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        std::fs::read(f.destination("1", "sub/data")).unwrap(),
        b"abc"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"abc"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/sub/data")).unwrap(),
        b"new recording"
    );
}

fn provision_destination(f: &Fixture) {
    for p in [
        f.root.join("destination"),
        f.root.join("destination/.file-mover"),
    ] {
        std::fs::create_dir(&p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    provision_lock(&f.root.join("destination"));
    provision_destination_marker(&f.root.join("destination"));
}
fn status(f: &Fixture, id: &str) -> (u16, Value) {
    let reply = f.raw(format!("GET /api/v2/jobs/{id} HTTP/1.1\r\nHost: h\r\n\r\n").as_bytes());
    if reply.0 == 200
        && let Some(diagnostics) = &f.diagnostics
    {
        diagnostics.remember(id, &reply.1);
    }
    reply
}
fn retention(f: &Fixture, id: Option<&str>) -> (u16, Value) {
    let path = id.map_or_else(
        || "/api/v2/retention".to_owned(),
        |id| format!("/api/v2/jobs/{id}/retention"),
    );
    f.raw(format!("GET {path} HTTP/1.1\r\nHost: h\r\n\r\n").as_bytes())
}
#[test]
fn retention_api_reports_admission_headroom_and_committed_retained_sources() {
    let mut f = Fixture::new(300);
    let (code, r) = retention(&f, None);
    assert_eq!(code, 200);
    assert_eq!(r["details"]["retained_jobs"], 0);
    assert_eq!(r["details"]["global_headroom"]["new_job_slots"], 64);
    let body = f.input("accounting", json!(["data", "late"]));
    f.write("data", b"abc");
    assert_eq!(f.post(&body).0, 409);
    let (_, r) = retention(&f, Some("1"));
    assert_eq!(r["details"]["source_reserved_bytes"], "3");
    assert_eq!(r["details"]["unmeasured_files"], 1);
    assert_eq!(r["details"]["confirmed_claims"], 1);
    assert!(r["details"]["global_headroom"].is_null());
    f.write("late", b"xy");
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    provision_destination(&f);
    f.start();
    wait_manifest(&f, "1");
    f.stop();
    f.start();
    let (_, r) = retention(&f, None);
    assert_eq!(r["details"]["source_reserved_bytes"], "5");
    assert_eq!(r["details"]["destination_reserved_bytes"], "5");
    assert_eq!(r["details"]["committed_jobs"], 1);
    assert_eq!(
        r["details"]["destination_attempts_by_phase"]["Published"],
        2
    );
    assert_eq!(
        r["details"]["global_headroom"]["source_bytes"],
        (1099511627776_u64 - 5).to_string()
    );
    assert_eq!(r["details"]["filesystem_inspected"], false);
    assert_eq!(r["details"]["automatic_reclamation_enabled"], false);
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
    assert_eq!(retention(&f, Some("999")).0, 404);
    assert_eq!(retention(&f, Some("01")).0, 400);
    assert_eq!(
        f.raw(b"POST /api/v2/retention HTTP/1.1\r\nHost: h\r\n\r\n")
            .0,
        405
    );
    assert_eq!(
        f.raw(b"GET /api/v2/retention HTTP/1.1\r\nHost: h\r\nContent-Length: 1\r\n\r\nx")
            .0,
        400
    );
    assert_eq!(
        f.raw(b"POST /api/v2/jobs/1/retention HTTP/1.1\r\nHost: h\r\n\r\n")
            .0,
        405
    );
}
#[test]
fn retention_api_charges_interrupted_attempts_and_does_not_claim_to_find_orphans() {
    let mut f = Fixture::new(300);
    f.write("data", b"abc");
    assert_eq!(
        f.post(&f.input("attempt-accounting", json!(["data"]))).0,
        202
    );
    f.stop();
    provision_destination(&f);
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let t = prepare_transfer_bound(&s, 1).unwrap();
        mover_fs::restart_transfer(&s, &t).unwrap();
        // Allocation without a receipt cannot be attributed by database accounting.
        std::fs::write(
            f.destination("1", ".staging/unreceipted.part"),
            b"unknown bytes",
        )
        .unwrap();
        for time in [100, 105, 110] {
            s.delivery_failed(1, time).unwrap();
        }
    }
    f.start();
    let (_, r) = retention(&f, Some("1"));
    assert_eq!(r["details"]["destination_reserved_bytes"], "6");
    assert_eq!(r["details"]["destination_attempts_by_phase"]["Intent"], 2);
    assert_eq!(r["details"]["unreceipted_allocations_accounted"], false);
    assert_eq!(
        std::fs::read(f.destination("1", ".staging/unreceipted.part")).unwrap(),
        b"unknown bytes"
    );
    assert_eq!(status(&f, "1").1["details"]["condition"], "ReviewRequired");
    assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
}
fn reset_body(epoch: u32, file: &str, seconds: u32) -> Value {
    json!({"command_id":format!("missing-{epoch}"),"expected_missing_review_epoch":epoch,"file_id":file,"retry_window_seconds":seconds,"reason":"Confirmed recorder has not reused the pending source paths"})
}
fn reset_bytes(body: &str) -> Vec<u8> {
    format!("POST /api/v2/jobs/1/reset-missing HTTP/1.1\r\nHost: h\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).into_bytes()
}
fn reset(f: &Fixture, body: &Value) -> (u16, Value) {
    f.raw(&reset_bytes(&body.to_string()))
}
#[test]
fn missing_reset_lost_response_survives_restart_and_partial_claims_complete() {
    let mut f = Fixture::new(0);
    f.write("data", b"abc");
    let submission = f.input("missing-reset", json!(["data", "late"]));
    assert_eq!(f.post(&submission).0, 409);
    assert_eq!(status(&f, "1").1["details"]["files"][0]["phase"], "Claimed");
    let body = reset_body(0, "1", 300);
    let mut stream = TcpStream::connect(f.address).unwrap();
    stream.write_all(&reset_bytes(&body.to_string())).unwrap();
    drop(stream);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if status(&f, "1").1["details"]["missing_review_epoch"] == 1 {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let (_, s) = status(&f, "1");
    let new_deadline = s["details"]["missing"][0]["deadline"].clone();
    assert_eq!(s["source_paths_released"], false);
    assert_eq!(s["details"]["latest_missing_reset"]["file_id"], "1");
    f.stop();
    f.start();
    let (code, r) = reset(&f, &body);
    assert_eq!(code, 200);
    assert_eq!(r["details"]["replay"], true);
    assert_eq!(r["source_paths_released"], false);
    assert_eq!(r["details"]["new_deadline"], new_deadline);
    assert_eq!(f.post(&submission).0, 409);
    assert_eq!(
        status(&f, "1").1["details"]["missing"][0]["deadline"],
        new_deadline
    );
    assert!(!f.root.join("source/current/data").exists());
    f.write("late", b"later");
    assert_eq!(f.post(&submission).0, 202);
    f.write("data", b"producer reuse");
    f.stop();
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert_eq!(
        s.get(1).unwrap().unwrap().recording.handoff(),
        mover_core::Handoff::Ready202
    );
    assert_eq!(s.status(1).unwrap().unwrap().missing_review_epoch, 1);
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"abc"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-1/data")).unwrap(),
        b"later"
    );
}
#[test]
fn missing_reset_expiry_requires_new_epoch_and_rejects_bad_requests() {
    let mut f = Fixture::new(0);
    let submission = f.input("expiry", json!(["absent"]));
    assert_eq!(f.post(&submission).0, 409);
    for file in ["01", "-1", "+0", "4294967296"] {
        assert_eq!(reset(&f, &reset_body(0, file, 10)).0, 400);
    }
    for seconds in [0, 86401] {
        assert_eq!(reset(&f, &reset_body(0, "0", seconds)).0, 400);
    }
    for body in [
        "{}",
        r#"{"command_id":"x","command_id":"y","file_id":"0","expected_missing_review_epoch":0,"retry_window_seconds":10,"reason":"fix"}"#,
        r#"{"command_id":"x","file_id":"0","expected_missing_review_epoch":0,"retry_window_seconds":10,"reason":"fix","extra":true}"#,
    ] {
        assert_eq!(f.raw(&reset_bytes(body)).0, 400);
    }
    assert_eq!(
        f.raw(b"GET /api/v2/jobs/1/reset-missing HTTP/1.1\r\nHost: h\r\n\r\n")
            .0,
        405
    );
    let body = reset_body(0, "0", 1);
    let (code, r) = reset(&f, &body);
    assert_eq!(code, 200);
    let deadline = r["details"]["new_deadline"].clone();
    let limit = Instant::now() + Duration::from_secs(4);
    loop {
        if status(&f, "1").1["details"]["condition"] == "ReviewRequired" {
            break;
        }
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(20));
    }
    // Expiry visibility need not have persisted blocked yet; reset/replay handles both.
    assert_eq!(reset(&f, &body).1["details"]["new_deadline"], deadline);
    assert_eq!(f.post(&submission).0, 409);
    let mut stale = body.clone();
    stale["command_id"] = json!("stale-new-command");
    assert_eq!(reset(&f, &stale).1["error"], "review_conflict");
    let mut conflict = body.clone();
    conflict["retry_window_seconds"] = json!(10);
    assert_eq!(reset(&f, &conflict).1["error"], "command_conflict");
    assert_eq!(reset(&f, &reset_body(1, "0", 300)).0, 200);
    f.stop();
    f.start();
    assert_eq!(f.post(&submission).0, 409);
    assert_eq!(status(&f, "1").1["details"]["missing_review_epoch"], 2);
}
#[test]
fn missing_reset_rejects_unexpired_claimed_and_committed_files() {
    let mut f = Fixture::new(300);
    let submission = f.input("unexpired", json!(["data"]));
    assert_eq!(f.post(&submission).0, 409);
    let (_, before) = status(&f, "1");
    assert_eq!(
        reset(&f, &reset_body(0, "0", 300)).1["error"],
        "review_conflict"
    );
    assert_eq!(status(&f, "1").1, before);
    f.write("data", b"abc");
    assert_eq!(f.post(&submission).0, 202);
    assert_eq!(reset(&f, &reset_body(0, "0", 300)).0, 409);
    f.stop();
    provision_destination(&f);
    f.start();
    wait_manifest(&f, "1");
    f.stop();
    f.start();
    assert_eq!(reset(&f, &reset_body(0, "0", 300)).0, 409);
    assert_eq!(status(&f, "1").1["details"]["missing_review_epoch"], 0);
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
}
fn resume_body(epoch: u32) -> Value {
    json!({"command_id":format!("resume-{epoch}"),"expected_review_epoch":epoch,"reason":"Inspected protected staging and destination"})
}
fn resume_bytes(id: &str, body: &str) -> Vec<u8> {
    format!("POST /api/v2/jobs/{id}/resume HTTP/1.1\r\nHost: h\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).into_bytes()
}
fn resume(f: &Fixture, id: &str, body: &Value) -> (u16, Value) {
    f.raw(&resume_bytes(id, &body.to_string()))
}
fn seed_review(f: &Fixture) {
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    for time in [100, 105, 110] {
        s.delivery_failed(1, time).unwrap();
    }
}
#[test]
fn operator_resume_keeps_collision_safe_and_reconciles_same_verified_attempt() {
    let mut f = Fixture::new(300);
    f.write("data", b"abc");
    assert_eq!(f.post(&f.input("resume", json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    f.write("data", b"producer reuse");
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let t = prepare_transfer_bound(&s, 1).unwrap();
        let t = mover_fs::copy_stage(&s, &t).unwrap();
        let t = mover_fs::verify_stage(&s, &t).unwrap();
        mover_fs::authorize_publication(&s, &t).unwrap();
    }
    let final_path = f.destination("1", "data");
    std::fs::write(&final_path, b"foreign recording").unwrap();
    seed_review(&f);
    f.start();
    assert_eq!(status(&f, "1").1["details"]["review_epoch"], 0);
    let (code, r) = resume(&f, "1", &resume_body(0));
    assert_eq!(code, 200);
    assert_eq!(r["details"]["replay"], false);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if status(&f, "1").1["details"]["delivery_retry"]["failures"] == 1 {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(std::fs::read(&final_path).unwrap(), b"foreign recording");
    assert!(!f.destination("1", "COMMITTED.json").exists());
    f.stop();
    seed_review(&f);
    f.start();
    // Replaying an earlier successful command does not unblock a newer review.
    assert_eq!(
        resume(&f, "1", &resume_body(0)).1["details"]["replay"],
        true
    );
    assert_eq!(status(&f, "1").1["details"]["condition"], "ReviewRequired");
    let mut stale = resume_body(0);
    stale["command_id"] = json!("different-stale");
    assert_eq!(resume(&f, "1", &stale).0, 409);
    f.stop();
    // Remove only this test's deliberately created foreign collision fixture.
    std::fs::remove_file(&final_path).unwrap();
    f.start();
    assert_eq!(resume(&f, "1", &resume_body(1)).0, 200);
    wait_manifest(&f, "1");
    f.stop();
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(s.get(1).unwrap().unwrap().recording.is_committed());
    assert_eq!(s.transfer(1, 0).unwrap().unwrap().attempt, 1);
    assert_eq!(s.status(1).unwrap().unwrap().review_epoch, 2);
    assert_eq!(std::fs::read(&final_path).unwrap(), b"abc");
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer reuse"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"abc"
    );
}
#[test]
fn operator_resume_lost_reply_survives_restart_and_invalid_requests_do_not_reset() {
    let mut f = Fixture::new(300);
    f.write("data", b"abc");
    assert_eq!(f.post(&f.input("resume-lost", json!(["data"]))).0, 202);
    assert_eq!(resume(&f, "1", &resume_body(0)).0, 409);
    assert_eq!(resume(&f, "999", &resume_body(0)).0, 404);
    let mut wrong_key = String::from_utf8(resume_bytes("1", &resume_body(0).to_string())).unwrap();
    wrong_key = wrong_key.replace("Host: h\r\n", "Host: h\r\nIdempotency-Key: different\r\n");
    assert_eq!(
        f.raw(wrong_key.as_bytes()).1["error"],
        "idempotency_key_conflict"
    );
    for body in [
        "{}",
        r#"{"command_id":"a","expected_review_epoch":0,"reason":"","extra":true}"#,
        r#"{"command_id":"a","command_id":"b","expected_review_epoch":0,"reason":"fix"}"#,
        r#"{"command_id":"a","expected_review_epoch":-1,"reason":"fix"}"#,
    ] {
        assert_eq!(f.raw(&resume_bytes("1", body)).0, 400);
    }
    f.stop();
    seed_review(&f);
    f.start();
    let mut stream = TcpStream::connect(f.address).unwrap();
    stream
        .write_all(&resume_bytes("1", &resume_body(0).to_string()))
        .unwrap();
    drop(stream);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if status(&f, "1").1["details"]["review_epoch"] == 1 {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    f.stop();
    f.start();
    let (code, r) = resume(&f, "1", &resume_body(0));
    assert_eq!(code, 200);
    assert_eq!(r["details"]["replay"], true);
    let (_, s) = status(&f, "1");
    assert_eq!(s["details"]["latest_resume"]["command_id"], "resume-0");
    assert_eq!(
        s["details"]["latest_resume"]["actor"],
        "trusted-loopback-operator"
    );
    let mut conflict = resume_body(0);
    conflict["reason"] = json!("changed reason");
    assert_eq!(resume(&f, "1", &conflict).1["error"], "command_conflict");
    f.stop();
}
#[test]
fn operator_resume_rejects_unclaimed_and_committed_jobs() {
    let mut f = Fixture::new(0);
    let body = f.input("not-claimed", json!(["missing"]));
    assert_eq!(f.post(&body).0, 409);
    let (_, before) = status(&f, "1");
    assert_eq!(
        resume(&f, "1", &resume_body(0)).1["error"],
        "review_conflict"
    );
    assert_eq!(status(&f, "1").1, before);
    assert_eq!(
        f.raw(b"GET /api/v2/jobs/1/resume HTTP/1.1\r\nHost: h\r\n\r\n")
            .0,
        405
    );
    assert_eq!(
        f.raw(b"POST /api/v2/jobs/1/resume HTTP/1.1\r\nHost: h\r\n\r\n")
            .0,
        415
    );
    provision_destination(&f);
    f.write("data", b"abc");
    assert_eq!(f.post(&f.input("complete", json!(["data"]))).0, 202);
    wait_manifest(&f, "2");
    f.stop();
    f.start();
    assert_eq!(status(&f, "2").1["state"], "Committed");
    assert_eq!(
        resume(&f, "2", &resume_body(0)).1["error"],
        "review_conflict"
    );
    assert_eq!(status(&f, "2").1["details"]["review_epoch"], 0);
    assert!(f.root.join("source/.file-mover/2-0/data").exists());
}
#[test]
fn operator_status_observes_partial_claims_outage_and_committed_restart() {
    let mut f = Fixture::new(300);
    f.write("data", b"abc");
    let body = f.input("status", json!(["data", "empty"]));
    assert_eq!(f.post(&body).0, 409);
    let (code, pending) = status(&f, "1");
    assert_eq!(code, 200);
    assert_eq!(pending["state"], "Accepted");
    assert_eq!(pending["source_paths_released"], false);
    assert_eq!(pending["details"]["files"][0]["size_bytes"], 3);
    assert_eq!(pending["details"]["files"][1]["phase"], "Pending");
    assert_eq!(pending["details"]["missing"].as_array().unwrap().len(), 1);
    f.write("empty", b"");
    assert_eq!(f.post(&body).0, 202);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (_, s) = status(&f, "1");
        if s["details"]["condition"] == "Retrying" {
            assert_eq!(
                s["details"]["delivery_retry"]["code"],
                "destination_unavailable"
            );
            assert_eq!(s["source_paths_released"], true);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    f.stop();
    provision_destination(&f);
    f.start();
    wait_manifest(&f, "1");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (_, s) = status(&f, "1");
        if s["state"] == "Committed" {
            assert_eq!(s["details"]["manifest_phase"], 4);
            assert_eq!(s["details"]["source_cleanup_enabled"], false);
            assert_eq!(s["details"]["files"][1]["size_bytes"], 0);
            assert_eq!(s["details"]["files"][0]["transfer_phase"], "Published");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    f.stop();
    f.start();
    assert_eq!(status(&f, "1").1["state"], "Committed");
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
}
#[test]
fn operator_status_rejects_invalid_routes_and_reports_review_without_reset() {
    let mut f = Fixture::new(0);
    assert_eq!(status(&f, "999").0, 404);
    for id in [
        "0",
        "-1",
        "01",
        "+1",
        "1?x=1",
        "1/files",
        "9223372036854775808",
    ] {
        assert_eq!(status(&f, id).0, 400, "{id}");
    }
    assert_eq!(
        f.raw(b"POST /api/v2/jobs/1 HTTP/1.1\r\nHost: h\r\n\r\n").0,
        405
    );
    assert_eq!(
        f.raw(b"GET /api/v2/jobs/1 HTTP/1.1\r\nHost: h\r\nContent-Length: 1\r\n\r\nx")
            .0,
        400
    );
    assert_eq!(f.post(&f.input("missing", json!(["absent"]))).0, 409);
    assert_eq!(status(&f, "1").1["details"]["condition"], "ReviewRequired");
    f.stop();
    f.start();
    let (_, s) = status(&f, "1");
    assert_eq!(s["details"]["condition"], "ReviewRequired");
    assert_eq!(s["source_paths_released"], false);
    assert_eq!(s["details"]["missing"][0]["blocked"], true);
}
fn manifest_status_summary(code: u16, job: &Value) -> String {
    fn label(value: &Value) -> &str {
        match value.as_str() {
            Some(
                value @ ("Accepted"
                | "Claimed"
                | "Claiming"
                | "Ready"
                | "Transferring"
                | "Committed"
                | "Cancelled"
                | "CancellationPending"
                | "CleanupPending"
                | "ReviewRequired"
                | "AwaitingClaims"
                | "Retrying"),
            ) => value,
            _ => "unavailable",
        }
    }
    format!(
        "http={code} state={} condition={}",
        label(&job["state"]),
        label(&job["details"]["condition"])
    )
}
// Failure-only probe: no new requests on the successful polling path. Never
// echo the response body or turn a late completion into a passing assertion.
fn manifest_timeout_probe(address: SocketAddr, id: &str) -> String {
    let probe = || -> std::io::Result<String> {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(250))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_millis(250)))?;
        stream
            .write_all(format!("GET /api/v2/jobs/{id} HTTP/1.1\r\nHost: h\r\n\r\n").as_bytes())?;
        let mut bytes = Vec::new();
        stream.take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Ok("probe=response_cap".into());
        }
        let text = String::from_utf8_lossy(&bytes);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            return Ok("probe=invalid_response".into());
        };
        let Some(code) = head
            .split_whitespace()
            .nth(1)
            .and_then(|v| v.parse::<u16>().ok())
        else {
            return Ok("probe=invalid_status".into());
        };
        let job = serde_json::from_str(body).unwrap_or(Value::Null);
        Ok(manifest_status_summary(code, &job))
    };
    probe().unwrap_or_else(|error| format!("probe_io={:?}", error.kind()))
}
#[test]
fn manifest_timeout_summary_never_echoes_payload_or_unknown_labels() {
    let summary = manifest_status_summary(
        200,
        &json!({"state":"Accepted", "details":{"condition":"AwaitingClaims","secret":"CANARY"}}),
    );
    assert_eq!(summary, "http=200 state=Accepted condition=AwaitingClaims");
    assert_eq!(
        manifest_status_summary(
            503,
            &json!({"state":"CANARY", "details":{"condition":"/private/path"}})
        ),
        "http=503 state=unavailable condition=unavailable"
    );
}
#[test]
fn manifest_timeout_probe_preserves_status_without_echoing_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            assert!(request.len() < 1024);
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        stream
            .write_all(
                b"HTTP/1.1 503 Unavailable\r\nConnection: close\r\n\r\n\
            {\"state\":\"CANARY\",\"details\":{\"condition\":\"/private/path\"}}",
            )
            .unwrap();
    });
    let diagnostic = manifest_timeout_probe(address, "1");
    server.join().unwrap();
    assert_eq!(
        diagnostic,
        "http=503 state=unavailable condition=unavailable"
    );
}
fn wait_manifest(f: &Fixture, id: &str) -> Value {
    let path = f.destination(id, "COMMITTED.json");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut last_status = "not_observed".to_owned();
    loop {
        if let Ok(bytes) = std::fs::read(&path) {
            // Consumer visibility can precede the coordinator's applied receipt.
            // Tests that stop/reopen the service must wait for both boundaries.
            let manifest = serde_json::from_slice(&bytes).unwrap();
            let (code, job) = status(f, id);
            last_status = manifest_status_summary(code, &job);
            if code == 200 && job["state"] == "Committed" {
                return manifest;
            }
        }
        if Instant::now() >= deadline {
            let committed_exists = path.try_exists().map_err(|error| error.kind());
            let at_timeout = manifest_timeout_probe(f.address, id);
            panic!(
                "background commitment timeout: last_status=[{last_status}] \
                at_timeout=[{at_timeout}] committed_json_exists={committed_exists:?}"
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn background_multi_file_delivery_commits_after_202_without_more_requests() {
    let mut f = Fixture::new(300);
    provision_destination(&f);
    f.write("sub/alpha", b"abc");
    f.write("sub/beta", b"other");
    f.write("empty", b"");
    let input = f.input(
        "automatic",
        json!([{"name":"sub/alpha"},{"name":"sub/beta"},{"name":"empty","size_bytes":0}]),
    );
    let (status, response) = f.post(&input);
    assert_eq!(status, 202);
    f.write("sub/alpha", b"producer reuse");
    let manifest = wait_manifest(&f, response["job_id"].as_str().unwrap());
    assert_eq!(manifest["files"].as_array().unwrap().len(), 3);
    assert_eq!(
        std::fs::read(f.destination("1", "sub/alpha")).unwrap(),
        b"abc"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/sub/alpha")).unwrap(),
        b"producer reuse"
    );
    assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
    f.stop();
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(s.get(1).unwrap().unwrap().recording.is_committed());
    for i in 0..3 {
        assert!(
            f.root
                .join(format!("source/.file-mover/1-{i}/data"))
                .exists()
        );
    }
}
#[test]
fn restart_discovers_claimed_delivery_and_keeps_original_destination() {
    let mut f = Fixture::new(300);
    f.write("data", b"persisted");
    let recording_id = "11111111-2222-3333-4444-555555555555";
    assert_eq!(f.post(&f.input(recording_id, json!(["data"]))).0, 202);
    f.stop();
    provision_destination(&f);
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["destination_root"] = json!(f.root.join("replacement"));
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    f.start();
    let manifest = wait_manifest(&f, "1");
    assert_eq!(manifest["version"], 2);
    assert_eq!(manifest["recording_id"], recording_id);
    assert!(manifest.get("submission_id").is_none());
    assert_eq!(manifest["files"][0]["size_bytes"], "9");
    assert!(
        !f.root
            .join("replacement")
            .join(f.recording_directory("1"))
            .exists()
    );
    f.stop();
    let output = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg("--transfer-one")
        .arg(f.root.join("config.json"))
        .arg("1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let state: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(state["committed"], true);
}
#[test]
fn retention_limits_refuse_new_work_without_false_release_or_orphan() {
    let mut f = Fixture::new(300);
    f.stop();
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["max_retained_jobs"] = json!(1);
    config["max_retained_bytes"] = json!(3);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    f.start();
    f.write("data", b"abcd");
    let body = f.input("limited", json!(["data"]));
    let (status, response) = f.post(&body);
    assert_eq!(status, 503);
    assert_eq!(response["error"], "retention_capacity");
    assert_eq!(response["source_paths_released"], false);
    assert!(f.root.join("source/current/data").exists());
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    f.stop();
    config["max_retained_bytes"] = json!(10);
    std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    f.start();
    assert_eq!(f.post(&body).0, 202);
    f.write("other", b"x");
    assert_eq!(f.post(&f.input("extra", json!(["other"]))).0, 503);
    assert_eq!(f.post(&body).0, 202);
    f.stop();
}

fn prepare_transfer_bound(
    store: &mover_store::Store,
    id: i64,
) -> Result<mover_core::Transfer, Box<dyn std::error::Error>> {
    let job = store.get(id)?.unwrap();
    let binding = destination_binding();
    let authorization =
        mover_fs::DestinationAuthorization::observe(&job.context.destination_path, &binding)?;
    store.pin_destination(id, &binding.encode(), &authorization.observation)?;
    mover_fs::prepare_transfer(store, id)
}
fn wait_delivery_failure(f: &Fixture) -> Value {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let s = status(f, "1").1;
        if s["details"]["delivery_retry"]["code"] == "destination_binding_requires_review" {
            return s;
        }
        assert!(Instant::now() < deadline, "{s}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn destination_binding_is_required_strict_and_coordinator_scoped() {
    let f = Fixture::new(300);
    let original: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("config.json")).unwrap()).unwrap();
    let mut missing = original.clone();
    missing
        .as_object_mut()
        .unwrap()
        .remove("destination_binding");
    assert!(serde_json::from_value::<file_mover::Config>(missing).is_err());
    for (field, bad) in [
        ("role", json!("source")),
        ("filesystem", json!("automatic")),
        ("unknown", json!(true)),
        ("version", json!(1)),
        ("root_id", json!("../escape")),
        ("coordinator_id", json!("another-owner")),
    ] {
        let mut value = original.clone();
        value["destination_binding"][field] = bad;
        assert!(
            serde_json::from_value::<file_mover::Config>(value)
                .map(|c| c.validate().is_err())
                .unwrap_or(true)
        );
    }
}
#[test]
fn destination_marker_custody_is_required_without_creating_or_adopting_markers() {
    use std::os::unix::fs::symlink;
    for case in [
        "missing",
        "mode",
        "symlink",
        "hardlink",
        "oversized",
        "malformed",
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        let marker = f
            .root
            .join("destination/.file-mover/destination-binding.json");
        match case {
            "missing" => std::fs::remove_file(&marker).unwrap(),
            "mode" => {
                std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o644)).unwrap()
            }
            "symlink" => {
                let backup = f.root.join("marker");
                std::fs::rename(&marker, &backup).unwrap();
                symlink(backup, &marker).unwrap();
            }
            "hardlink" => std::fs::hard_link(&marker, f.root.join("marker-alias")).unwrap(),
            "oversized" => std::fs::write(&marker, vec![b'x'; 4097]).unwrap(),
            "malformed" => std::fs::write(&marker, b"{}").unwrap(),
            _ => unreachable!(),
        }
        f.start();
        f.write("data", b"keep");
        assert_eq!(f.post(&f.input(case, json!(["data"]))).0, 202);
        wait_delivery_failure(&f);
        assert!(!f.destination("1", "").exists());
        if case == "missing" {
            assert!(!marker.exists());
        }
        f.stop();
    }
}
#[test]
fn populated_state_without_destination_policy_refuses_service_startup() {
    let mut f = Fixture::new(300);
    f.write("data", b"legacy retained");
    f.stop();
    let database = f.root.join("state/jobs.sqlite");
    let store = mover_store::Store::open(&database).unwrap();
    let submission = mover_core::Submission::new(
        "recorder",
        "legacy-destination",
        f.root.join("source/current").to_str().unwrap(),
        vec![mover_core::FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let context = mover_store::AcceptanceContext {
        source_root_id: "local-source".into(),
        source_root_path: f.root.join("source").to_str().unwrap().into(),
        source_relative_directory: "current".into(),
        destination_path: f.root.join("destination").to_str().unwrap().into(),
        destination_binding: None,
        missing_retry_seconds: 300,
        policy: mover_core::DeliveryPolicy {
            destination_id: "configured-local".into(),
            group_by_generator: false,
            delete_source_after_commit: false,
        },
    };
    store.accept(&submission, &context).unwrap();
    drop(store);
    assert!(refused_start(&f.root.join("config.json")).contains("DestinationEnrollmentRequired"));
    let store = mover_store::Store::open(database).unwrap();
    assert_eq!(store.job_count().unwrap(), 1);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"legacy retained"
    );
}
fn set_delivery_concurrency(f: &Fixture, n: u32) {
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["delivery_concurrency"] = json!(n);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
}
#[test]
fn adopted_destination_custody_requires_that_destinations_own_lock() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    let destination = f.root.join("destination");
    let destination = destination.to_str().unwrap();
    let held =
        mover_fs::LocalClaimLock::acquire_destination(destination, &destination_binding(), None)
            .unwrap();
    let pin = held
        .destination_authorization()
        .unwrap()
        .observation
        .clone();
    // Another mover cannot take the destination while it is held.
    assert!(
        mover_fs::LocalClaimLock::acquire_destination(destination, &destination_binding(), None)
            .is_err()
    );
    // A delivery child adopts the held description with its job's binding and pin.
    let adopted = mover_fs::LocalClaimLock::adopt_destination(
        destination,
        &destination_binding(),
        Some(&pin),
        held.inherit().unwrap().into(),
    )
    .unwrap();
    assert_eq!(
        adopted.destination_authorization().unwrap().observation,
        pin
    );
    // A different pin or binding is refused even with the right description.
    assert!(
        mover_fs::LocalClaimLock::adopt_destination(
            destination,
            &destination_binding(),
            Some("other-observation"),
            held.inherit().unwrap().into(),
        )
        .is_err()
    );
    let mut foreign = destination_binding();
    foreign.marker_id = "foreign".into();
    assert!(
        mover_fs::LocalClaimLock::adopt_destination(
            destination,
            &foreign,
            None,
            held.inherit().unwrap().into(),
        )
        .is_err()
    );
    // Any other lock description (here the source's) is not destination custody.
    let source =
        mover_fs::LocalClaimLock::acquire(f.root.join("source").to_str().unwrap()).unwrap();
    assert!(
        mover_fs::LocalClaimLock::adopt_destination(
            destination,
            &destination_binding(),
            None,
            source.inherit().unwrap().into(),
        )
        .is_err()
    );
}
#[test]
fn replaced_destination_lock_is_a_binding_review_then_custody_is_reacquired() {
    let mut f = Fixture::new(300);
    f.stop();
    set_delivery_concurrency(&f, 2);
    provision_destination(&f);
    f.start();
    f.write("one", b"first");
    let (code, first) = f.post(&f.input("replaced-lock-1", json!(["one"])));
    assert_eq!(code, 202);
    wait_manifest(&f, first["job_id"].as_str().unwrap());
    // The coordinator now holds shared custody. Replace the destination's named
    // coordinator lock: the held description no longer is that lock.
    let lock = f
        .root
        .join("destination/.file-mover")
        .join(mover_fs::COORDINATOR_LOCK);
    std::fs::remove_file(&lock).unwrap();
    std::fs::write(&lock, b"").unwrap();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600)).unwrap();
    f.write("two", b"second");
    assert_eq!(f.post(&f.input("replaced-lock-2", json!(["two"]))).0, 202);
    // An immediate destination-binding review, not a counted retry.
    let deadline = Instant::now() + Duration::from_secs(10);
    let s = loop {
        let s = status(&f, "2").1;
        if s["details"]["condition"] == "ReviewRequired" {
            break s;
        }
        assert!(Instant::now() < deadline, "{s}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(
        s["details"]["delivery_retry"]["code"], "destination_binding_requires_review",
        "{s}"
    );
    assert!(!f.destination("2", "").exists());
    // The drained custody is released and reacquired: later jobs deliver.
    f.write("three", b"third");
    let (code, third) = f.post(&f.input("replaced-lock-3", json!(["three"])));
    assert_eq!(code, 202);
    let id = third["job_id"].as_str().unwrap().to_owned();
    wait_manifest(&f, &id);
    assert_eq!(
        std::fs::read(f.destination(&id, "three")).unwrap(),
        b"third"
    );
    f.stop();
}
fn set_file_concurrency(f: &Fixture, n: u32) {
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["delivery_file_concurrency"] = json!(n);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
}
/// Submit like a real producer: resubmit the same recording while the
/// service answers a retryable 503 (for example a slow handoff under load).
fn post_until_accepted(f: &Fixture, body: &Value) -> Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (code, reply) = f.post(body);
        if code == 202 {
            return reply;
        }
        assert!(code == 503 && reply["retryable"] == true, "{code} {reply}");
        assert!(
            Instant::now() < deadline,
            "submission not accepted: {reply}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
/// Live delivery-worker children of the running service.
fn delivery_children(f: &Fixture) -> usize {
    delivery_children_of(f.child.as_ref().unwrap().id())
}
fn delivery_children_of(pid: u32) -> usize {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return 0;
    };
    let mut children = std::collections::BTreeSet::new();
    for task in tasks.flatten() {
        if let Ok(list) = std::fs::read_to_string(task.path().join("children")) {
            children.extend(list.split_whitespace().map(str::to_owned));
        }
    }
    children
        .iter()
        .filter(|c| {
            std::fs::read(format!("/proc/{c}/cmdline")).is_ok_and(|cmd| {
                String::from_utf8_lossy(&cmd).contains("--internal-delivery-worker")
            })
        })
        .count()
}
#[test]
fn parallel_files_of_one_job_commit_once_with_concurrent_children() {
    let mut f = Fixture::new(300);
    f.stop();
    set_file_concurrency(&f, 3);
    provision_destination(&f);
    f.start();
    let names: Vec<String> = (0..6).map(|i| format!("part-{i}")).collect();
    for (i, name) in names.iter().enumerate() {
        f.write(name, &vec![b'a' + i as u8; 16 << 20]);
    }
    let reply = post_until_accepted(&f, &f.input("parallel-files", json!(names)));
    let id = reply["job_id"].as_str().unwrap().to_owned();
    // Sample the service's children continuously while it delivers (its own
    // thread, so slow status requests under load cannot miss the overlap).
    let pid = f.child.as_ref().unwrap().id();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler = {
        let done = done.clone();
        std::thread::spawn(move || {
            let mut most = 0;
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                most = most.max(delivery_children_of(pid));
                std::thread::sleep(Duration::from_millis(2));
            }
            most
        })
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    while status(&f, &id).1["state"] != "Committed" {
        assert!(
            Instant::now() < deadline,
            "parallel files not committed in time"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let most = sampler.join().unwrap();
    let manifest = wait_manifest(&f, &id);
    assert_eq!(manifest["files"].as_array().unwrap().len(), 6);
    // The job's first session (anchor for the manifest) stays alive while the
    // file sessions run, so overlap of two file workers needs three children.
    assert!(
        most >= 3,
        "two file workers never ran at once (at most {most} delivery children, anchor included)"
    );
    for (i, name) in names.iter().enumerate() {
        assert_eq!(
            std::fs::read(f.destination(&id, name)).unwrap(),
            vec![b'a' + i as u8; 16 << 20]
        );
    }
    f.stop();
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let job = s.status(id.parse().unwrap()).unwrap().unwrap();
    assert!(job.job.recording.is_committed());
    for t in &job.transfers {
        assert_eq!(t.as_ref().unwrap().attempt, 1, "every file delivered once");
    }
}
#[test]
fn parallel_files_stop_together_and_record_the_failing_file() {
    let mut f = Fixture::new(300);
    f.stop();
    set_file_concurrency(&f, 3);
    f.start();
    let names: Vec<String> = (0..5).map(|i| format!("part-{i}")).collect();
    for name in &names {
        f.write(name, &vec![b'x'; 1 << 20]);
    }
    // Destination not provisioned yet: the job is claimed and waits.
    post_until_accepted(&f, &f.input("parallel-failure", json!(names)));
    std::thread::sleep(Duration::from_secs(1));
    f.stop();
    // File 2's held copy no longer matches its claim.
    let held = f.root.join("source/.file-mover/1-2/data");
    let mut bytes = std::fs::read(&held).unwrap();
    bytes.push(b'!');
    std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&held, bytes).unwrap();
    provision_destination(&f);
    f.start();
    let deadline = Instant::now() + Duration::from_secs(20);
    let s = loop {
        let s = status(&f, "1").1;
        // The problem record precedes the failure count; wait for both.
        if s["details"]["last_problem"]["file_id"].is_string()
            && s["details"]["delivery_retry"]["failures"].as_u64() >= Some(1)
        {
            break s;
        }
        assert!(Instant::now() < deadline, "{s}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(s["details"]["last_problem"]["file_id"], "2", "{s}");
    assert!(
        s["details"]["delivery_retry"]["failures"].as_u64().unwrap() >= 1,
        "{s}"
    );
    assert_ne!(s["state"], "Committed");
    // Every sibling stopped and every child was reaped with the attempt.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(delivery_children(&f), 0);
    f.stop();
}
#[test]
fn parallel_delivery_keeps_outage_deferral_and_foreign_marker_review() {
    let mut f = Fixture::new(300);
    f.stop();
    set_delivery_concurrency(&f, 2);
    f.start();
    // Destination not provisioned: deferred, never review, nothing allocated.
    f.write("data", b"waits for the destination");
    let body = f.input("parallel-outage", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    std::thread::sleep(Duration::from_secs(2));
    let s = status(&f, "1").1;
    // The same deferral as with one worker: a wait, never a counted failure.
    assert_eq!(s["details"]["condition"], "Retrying", "{s}");
    assert_eq!(
        s["details"]["delivery_retry"]["code"], "destination_unavailable",
        "{s}"
    );
    assert_eq!(s["details"]["delivery_retry"]["failures"], 0, "{s}");
    assert!(!f.destination("1", "").exists());
    // A foreign marker is still a binding refusal (review), not a deferral.
    f.stop();
    provision_destination(&f);
    let marker = f
        .root
        .join("destination/.file-mover/destination-binding.json");
    let mut foreign = destination_binding();
    foreign.marker_id = "foreign".into();
    std::fs::write(&marker, foreign.encode()).unwrap();
    f.start();
    wait_delivery_failure(&f);
    assert!(!f.destination("1", "").exists());
    f.stop();
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"waits for the destination"
    );
}
#[test]
fn unavailable_destination_claims_then_foreign_marker_requires_review_without_allocation() {
    let mut f = Fixture::new(300);
    f.write("data", b"custody retained");
    let body = f.input("destination-foreign", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(store.destination_observation(1).unwrap().is_none());
    drop(store);
    provision_destination(&f);
    let marker = f
        .root
        .join("destination/.file-mover/destination-binding.json");
    let mut foreign = destination_binding();
    foreign.marker_id = "foreign".into();
    std::fs::write(&marker, foreign.encode()).unwrap();
    f.start();
    let s = wait_delivery_failure(&f);
    assert!(s["source_paths_released"].as_bool().unwrap());
    assert!(!f.destination("1", "").exists());
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"custody retained"
    );
    provision_destination_marker(&f.root.join("destination"));
    f.start();
    assert_eq!(status(&f, "1").1["details"]["condition"], "ReviewRequired");
    assert!(!f.destination("1", "").exists());
    assert_eq!(resume(&f, "1", &resume_body(0)).0, 200);
    wait_manifest(&f, "1");
    f.stop();
}
#[test]
fn destination_declared_nfs_refuses_matching_marker_on_local_filesystem() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    let mut b = destination_binding();
    b.filesystem = mover_fs::SourceFilesystem::Nfs;
    b.nfs_mount = Some(mover_fs::NfsMountProfile {
        profile: mover_fs::MountProfile::Buffered,
        mountpoint: f.root.join("destination").to_str().unwrap().into(),
        source: "192.0.2.1:/expected".into(),
        addr: "192.0.2.1".into(),
    });
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["destination_binding"] = json!(b);
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    std::fs::write(
        f.root
            .join("destination/.file-mover/destination-binding.json"),
        b.encode(),
    )
    .unwrap();
    f.start();
    f.write("data", b"nfs expected");
    assert_eq!(f.post(&f.input("nfs-fallback", json!(["data"]))).0, 202);
    wait_delivery_failure(&f);
    assert!(!f.destination("1", "").exists());
    f.stop();
}
#[test]
fn destination_root_replacement_is_refused_before_first_allocation() {
    let mut f = Fixture::new(300);
    f.write("data", b"approved root");
    let body = f.input("destination-replaced", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    provision_destination(&f);
    let path = f.root.join("destination");
    let saved = f.root.join("approved-destination");
    {
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let lock = mover_fs::LocalClaimLock::acquire_destination(
            path.to_str().unwrap(),
            &destination_binding(),
            None,
        )
        .unwrap();
        store
            .pin_destination(
                1,
                &destination_binding().encode(),
                &lock.destination_authorization().unwrap().observation,
            )
            .unwrap();
    }
    std::fs::rename(&path, &saved).unwrap();
    provision_destination(&f);
    // Even preserve the original marker inode: the replacement root remains foreign.
    std::fs::remove_file(path.join(".file-mover/destination-binding.json")).unwrap();
    std::fs::rename(
        saved.join(".file-mover/destination-binding.json"),
        path.join(".file-mover/destination-binding.json"),
    )
    .unwrap();
    f.start();
    wait_delivery_failure(&f);
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    assert!(!path.join("1").exists());
    assert!(!saved.join("1").exists());
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"approved root"
    );
}
#[test]
fn delivery_session_rechecks_destination_marker_before_payload() {
    if isolation::run("delivery_session_rechecks_destination_marker_before_payload") {
        return;
    }
    let mut f = Fixture::new(300);
    f.write("data", b"retained");
    assert_eq!(
        f.post(&f.input("destination-session", json!(["data"]))).0,
        202
    );
    f.stop();
    provision_destination(&f);
    let guard = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let t = prepare_transfer_bound(&store, 1).unwrap();
    let claim = store.claim_intent(1, 0).unwrap().unwrap().0;
    let (mut child, mut channel) = effect_child(&guard, &guard, "--internal-delivery-worker");
    let opened = session_authorized_reply(
        &mut channel,
        1,
        json!({"operation":"open","job_id":1,"recording_directory":f.recording_directory("1"),"source_root":f.root.join("source"),"destination_root":f.root.join("destination"),"destination_binding":destination_binding(),"destination_observation":store.destination_observation(1).unwrap()}),
        guard.source_authorization(),
    );
    assert!(opened["error"].is_null());
    let mut changed = destination_binding();
    changed.marker_id = "changed".into();
    std::fs::write(
        f.root
            .join("destination/.file-mover/destination-binding.json"),
        changed.encode(),
    )
    .unwrap();
    let reply = session_authorized_reply(
        &mut channel,
        2,
        json!({"operation":"payload","assignment":payload_assignment(&t,&claim)}),
        guard.source_authorization(),
    );
    assert!(reply["error"].is_string());
    assert!(reply["transfer"].is_null());
    drop(channel);
    assert!(child.wait().unwrap().success());
    assert_eq!(
        std::fs::metadata(f.destination("1", ".staging/1.part"))
            .unwrap()
            .len(),
        0
    );
}

fn configure_space(f: &Fixture, policy: Value) {
    let path = f.root.join("config.json");
    let mut c: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    c["source_space_admission"] = policy;
    std::fs::write(path, serde_json::to_vec(&c).unwrap()).unwrap();
}
fn space_post_until(f: &Fixture, body: &Value, target: u16) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (code, r) = f.post(body);
        if code == target {
            return r;
        }
        assert_eq!(code, 503, "{r}");
        assert_eq!(r["error"], "source_space_unavailable", "{r}");
        assert!(Instant::now() < deadline, "{r}");
        std::thread::sleep(Duration::from_millis(30));
    }
}
#[test]
fn source_space_low_refuses_without_job_and_preserves_partial_replay_and_restart() {
    let mut f = Fixture::new(300);
    f.write("a", b"old");
    let partial = f.input("partial-space", json!(["a", "b"]));
    assert_eq!(f.post(&partial).1["error"], "source_file_missing");
    f.stop();
    configure_space(
        &f,
        json!({"enabled":true,"min_available_bytes":u64::MAX,"max_sample_age_seconds":1,"probe_timeout_seconds":1}),
    );
    f.start();
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["reason"],
        "not_sampled"
    );
    assert_eq!(f.post(&partial).1["error"], "source_file_missing");
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["reason"],
        "not_sampled"
    );
    let mut conflict = partial.clone();
    conflict["files"] = json!(["different"]);
    assert_eq!(f.post(&conflict).0, 409);
    f.write("new", b"pending");
    let body = f.input("new-space", json!(["new"]));
    let first = f.post(&body);
    assert_eq!(first.0, 503);
    assert!(
        ["source_space_low", "source_space_unavailable"]
            .contains(&first.1["error"].as_str().unwrap())
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let refused = loop {
        let (_, r) = f.post(&body);
        if r["error"] == "source_space_low" {
            break r;
        }
        assert!(Instant::now() < deadline, "{r}");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(refused["source_paths_released"], false);
    assert!(refused.get("job_id").is_none());
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["state"],
        "Low"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/new")).unwrap(),
        b"pending"
    );
    assert!(!f.root.join("source/.file-mover/2-0").exists());
    f.write("b", b"other");
    assert_eq!(f.post(&partial).0, 202);
    f.write("a", b"new recording");
    assert_eq!(f.post(&partial).0, 202);
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["reason"],
        "sample_expired"
    );
    f.stop();
    f.start();
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["reason"],
        "not_sampled"
    );
    assert_eq!(f.post(&partial).0, 202);
    // Threshold restoration requires a fresh sample, not a persisted permit.
    f.stop();
    configure_space(&f, json!({"enabled":true,"min_available_bytes":1}));
    f.start();
    assert_eq!(space_post_until(&f, &body, 202)["job_id"], "2");
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["state"],
        "Sufficient"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/a")).unwrap(),
        b"new recording"
    );
    f.stop();
    configure_space(&f, json!({"enabled":false,"min_available_bytes":u64::MAX}));
    f.start();
    f.write("off", b"off");
    assert_eq!(f.post(&f.input("off-space", json!(["off"]))).0, 202);
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["state"],
        "Disabled"
    );
    assert!(
        retention(&f, Some("1")).1["details"]
            .get("source_space_admission")
            .is_none()
    );
}
#[test]
fn enabled_source_space_native_sample_allows_nested_empty_delivery_without_double_charge() {
    let mut f = Fixture::new(300);
    f.stop();
    // Positive native admission/accounting spans a five-second admission retry
    // bound and ten-second delivery bound. Cache expiry has separate short-window
    // tests; do not assume the default five-second cache survives delivery.
    configure_space(
        &f,
        json!({"enabled":true,"min_available_bytes":1,"min_available_percent":1,"max_sample_age_seconds":30}),
    );
    provision_destination(&f);
    f.start();
    f.write("sub/data", b"native statistics");
    f.write("empty", b"");
    let body = f.input(
        "native-space",
        json!([{"name":"sub/data"},{"name":"empty","size_bytes":0}]),
    );
    assert_eq!(
        space_post_until(&f, &body, 202)["source_paths_released"],
        true
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while status(&f, "1").1["state"] != "Committed" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let (_, r) = retention(&f, None);
    assert_eq!(r["details"]["filesystem_inspected"], false);
    assert_eq!(
        r["details"]["source_space_admission"]["policy"]["max_sample_age_seconds"],
        30
    );
    assert_eq!(
        r["details"]["source_space_admission"]["state"],
        "Sufficient"
    );
    assert!(
        r["details"]["source_space_admission"]["sample_age_ms"]
            .as_u64()
            .unwrap()
            <= 30_000
    );
    assert!(
        r["details"]["source_space_admission"]["observed_available_bytes"]
            .as_str()
            .unwrap()
            .parse::<u128>()
            .unwrap()
            > 0
    );
    assert_eq!(r["details"]["source_reserved_bytes"], "17");
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
    assert_eq!(f.post(&body).0, 202);
}
#[test]
fn source_space_probe_faults_are_qualification_only_and_do_not_gate_existing_jobs() {
    let mut f = Fixture::new(300);
    f.write("existing", b"retained");
    let old = f.input("existing-space", json!(["existing"]));
    assert_eq!(f.post(&old).0, 202);
    f.stop();
    configure_space(&f, json!({"enabled":true,"min_available_bytes":1}));
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command.env("FILE_MOVER_QUALIFICATION_SOURCE_SPACE_FAULT", "unavailable");
    f.start_command(command);
    f.write("new", b"new");
    let body = f.input("fault-space", json!(["new"]));
    if cfg!(feature = "nfs-qualification") {
        for _ in 0..5 {
            let (code, r) = f.post(&body);
            assert_eq!(code, 503);
            assert_eq!(r["error"], "source_space_unavailable");
            std::thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
        assert_eq!(f.post(&old).0, 202);
        assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
    } else {
        assert_eq!(space_post_until(&f, &body, 202)["job_id"], "2");
    }
}
#[test]
fn source_space_probe_timeout_preserves_responsive_replay_and_custody() {
    let mut f = Fixture::new(300);
    f.write("existing", b"retained");
    let old = f.input("timeout-old", json!(["existing"]));
    assert_eq!(f.post(&old).0, 202);
    f.stop();
    configure_space(
        &f,
        json!({"enabled":true,"min_available_bytes":1,"probe_timeout_seconds":1,"max_sample_age_seconds":2}),
    );
    let rendezvous = f.root.join("space-pause");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "source_space_statistics")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    f.write("new", b"new");
    let body = f.input("timeout-new", json!(["new"]));
    let address = f.address;
    let bytes = post_bytes(&body);
    let pending = std::thread::spawn(move || exchange(address, &bytes));
    if cfg!(feature = "nfs-qualification") {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !rendezvous.join("ready").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let ready = std::fs::read_to_string(rendezvous.join("ready")).unwrap();
        let started = Instant::now();
        assert_eq!(f.post(&old).0, 202);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
        assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
        let (code, r) = pending.join().unwrap();
        assert_eq!(code, 503);
        assert_eq!(r["error"], "source_space_unavailable");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            retention(&f, None).1["details"]["source_space_admission"]["state"],
            "Unknown"
        );
        assert_eq!(
            std::fs::read_to_string(rendezvous.join("ready")).unwrap(),
            ready
        );
        assert_eq!(f.post(&old).0, 202);
    } else {
        assert_eq!(pending.join().unwrap().0, 202);
        assert!(!rendezvous.join("ready").exists());
    }
    f.stop();
}
#[test]
fn source_space_cold_and_expired_samples_do_not_require_fast_recorder_retries() {
    let mut f = Fixture::new(300);
    f.stop();
    configure_space(
        &f,
        json!({"enabled":true,"min_available_bytes":1,"max_sample_age_seconds":1,"probe_timeout_seconds":1}),
    );
    f.start();
    f.write("one", b"1");
    assert_eq!(f.post(&f.input("slow-retry-one", json!(["one"]))).0, 202);
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(
        retention(&f, None).1["details"]["source_space_admission"]["state"],
        "Unknown"
    );
    f.write("two", b"2");
    assert_eq!(f.post(&f.input("slow-retry-two", json!(["two"]))).0, 202);
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 2);
}

fn instance_refusal(mut command: Command) {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() > until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("duplicate instance failed to refuse promptly");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("local instance or surviving worker already owns state"),
        "{result:?}"
    );
}
#[test]
fn local_instance_refuses_all_effect_entry_points_before_bootstrap_or_sqlite() {
    let mut f = Fixture::new(300);
    let exe = std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap();
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("config.json")).unwrap()).unwrap();
    config["bind"] = json!("127.0.0.1:0");
    config["state_database"] = json!(f.root.join("state/not-created.sqlite"));
    config["source_root"] = json!(f.root.join("unavailable-source"));
    let path = f.root.join("duplicate.json");
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    for mode in [
        None,
        Some("--initialize-source"),
        Some("--transfer-one"),
        Some("--clear-history"),
    ] {
        let mut command = Command::new(&exe);
        if let Some(mode) = mode {
            command.arg(mode);
        }
        command.arg(&path);
        if mode == Some("--transfer-one") || mode == Some("--clear-history") {
            command.arg("1");
        }
        if mode == Some("--clear-history") {
            command.arg("--confirm");
        }
        instance_refusal(command);
        assert!(!f.root.join("state/not-created.sqlite").exists());
        assert!(!f.root.join("unavailable-source").exists());
    }
    assert_eq!(f.raw(b"GET /healthz HTTP/1.1\r\nHost: h\r\n\r\n").0, 200);
    f.stop();
    f.start();
    f.stop();
}
#[test]
fn every_worker_mode_retains_explicit_local_ownership_without_parent_holder() {
    if isolation::run("every_worker_mode_retains_explicit_local_ownership_without_parent_holder") {
        return;
    }
    use std::os::unix::net::UnixStream;
    let f = Fixture::uninitialized(300);
    let db = f.root.join("state/jobs.sqlite");
    let exe = std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap();
    for mode in [
        "bootstrap",
        "destination",
        "enrollment",
        "claim",
        "payload",
        "delivery",
        "source-space",
    ] {
        let guard = mover_fs::InstanceGuard::for_database(db.to_str().unwrap()).unwrap();
        let (mut channel, worker) = UnixStream::pair().unwrap();
        channel
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        channel
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        guard.prepare_workers().unwrap();
        let mut child = isolation::OwnedChild::new(
            Command::new(&exe)
                .arg(format!("--internal-{mode}-worker"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(std::os::fd::OwnedFd::from(worker)))
                .spawn()
                .unwrap(),
        );
        guard.send(&mut channel).unwrap(); // ACK proves child validation, not just a queued fd.
        drop(guard);
        assert!(child.try_wait().unwrap().is_none(), "{mode}");
        assert!(
            mover_fs::InstanceGuard::for_database(db.to_str().unwrap()).is_err(),
            "{mode}"
        );
        child.kill().unwrap();
        child.wait().unwrap();
        drop(channel);
        drop(mover_fs::InstanceGuard::for_database(db.to_str().unwrap()).unwrap());
        assert!(!db.exists());
        // Same internal mode without the descriptor prefix cannot reach effects.
        let (mut channel, worker) = UnixStream::pair().unwrap();
        let mut child = isolation::OwnedChild::new(
            Command::new(&exe)
                .arg(format!("--internal-{mode}-worker"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(std::os::fd::OwnedFd::from(worker)))
                .spawn()
                .unwrap(),
        );
        channel.write_all(b"I").unwrap();
        channel.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(!db.exists());
    }
}
#[test]
fn killed_coordinator_cannot_release_local_guard_held_by_paused_claim_worker() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    let mut f = Fixture::uninitialized(300);
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    provision_destination(&f);
    let rendezvous = f.root.join("instance-pause");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    f.write("data", b"original recording");
    let exe = std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap();
    let mut command = Command::new(&exe);
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "claim_apply")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    let body = f.input("surviving-worker", json!(["data"]));
    let bytes = serde_json::to_vec(&body).unwrap();
    let address = f.address;
    let pending = std::thread::spawn(move || {
        let mut s = TcpStream::connect(address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        write!(s,"POST /api/v2/jobs HTTP/1.1\r\nHost: h\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",bytes.len()).unwrap();
        s.write_all(&bytes).unwrap();
        let mut reply = String::new();
        let _ = s.read_to_string(&mut reply);
        reply
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !rendezvous.join("ready").exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let ready = std::fs::read_to_string(rendezvous.join("ready")).unwrap();
    let worker = ready.split_whitespace().next().unwrap();
    assert!(worker.bytes().all(|b| b.is_ascii_digit()));
    let mut parent = f.child.take().unwrap();
    parent.kill().unwrap();
    parent.wait().unwrap();
    assert!(!pending.join().unwrap().starts_with("HTTP/1.1 202"));
    let mut duplicate = Command::new(&exe);
    duplicate.arg(f.root.join("config.json"));
    instance_refusal(duplicate);
    assert!(
        Command::new("/bin/kill")
            .args(["-KILL", worker])
            .status()
            .unwrap()
            .success()
    );
    let db = f.root.join("state/jobs.sqlite");
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        match mover_fs::InstanceGuard::for_database(db.to_str().unwrap()) {
            Ok(g) => {
                drop(g);
                break;
            }
            Err(_) => {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    f.start();
    assert_eq!(f.post(&body).0, 202);
    wait_manifest(&f, "1");
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"original recording"
    );
    f.stop();
}

fn control_child(f: &Fixture, mode: &str) -> Child {
    Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg(mode)
        .arg(f.root.join("config.json"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
fn control_result(mut child: Child, seconds: u64) -> (bool, Value) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("unbounded lifecycle controller");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    let value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    (out.status.success(), value)
}
fn local_status(f: &Fixture) -> (bool, Value) {
    control_result(control_child(f, "--status"), 3)
}
fn shutdown_config(f: &Fixture, value: Value) {
    let path = f.root.join("config.json");
    let mut c: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    c["shutdown_wait_seconds"] = value;
    std::fs::write(&path, serde_json::to_vec(&c).unwrap()).unwrap();
}
#[test]
fn shutdown_setting_defaults_to_sixty_and_rejects_unbounded_or_noninteger_values() {
    let f = Fixture::uninitialized(300);
    let base: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("config.json")).unwrap()).unwrap();
    let c: file_mover::Config = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(c.shutdown_wait_seconds, 60);
    for value in [json!(1), json!(3600)] {
        let mut c = base.clone();
        c["shutdown_wait_seconds"] = value;
        assert!(
            serde_json::from_value::<file_mover::Config>(c)
                .unwrap()
                .validate()
                .is_ok()
        );
    }
    for value in [
        json!(0),
        json!(3601),
        json!(-1),
        json!(1.5),
        json!("60"),
        Value::Null,
        json!(true),
        json!(4294967296_u64),
    ] {
        let mut c = base.clone();
        c["shutdown_wait_seconds"] = value;
        if let Ok(c) = serde_json::from_value::<file_mover::Config>(c) {
            assert!(c.validate().is_err());
        }
    }
    assert!(!f.root.join("state/instance.lock").exists());
}
#[test]
fn local_controller_observes_clean_stop_without_sqlite_or_transfer_mount_access() {
    let mut f = Fixture::new(300);
    let (ok, s) = local_status(&f);
    assert!(ok);
    assert_eq!(s["phase"], "Running");
    assert_eq!(s["shutdown_wait_seconds"], 60);
    // Status/stop do not need source traversal, bindings, destination or a DB query.
    std::fs::rename(f.root.join("source"), f.root.join("source-hidden")).unwrap();
    let (ok, s) = local_status(&f);
    assert!(ok);
    assert_eq!(s["phase"], "Running");
    assert!(control_result(control_child(&f, "--stop"), 5).0);
    assert!(f.child.take().unwrap().wait().unwrap().success());
    assert!(!f.root.join("state/control.sock").exists());
    assert!(f.root.join("state/instance.lock").exists());
    let (ok, s) = local_status(&f);
    assert!(ok);
    assert_eq!(s["phase"], "NoActiveOwner");
    std::fs::rename(f.root.join("source-hidden"), f.root.join("source")).unwrap();
    f.start();
    f.stop();
}
#[test]
fn local_controller_absence_or_surviving_holder_never_creates_state_or_reports_false_completion() {
    let f = Fixture::uninitialized(300);
    for mode in ["--status", "--stop"] {
        let (ok, s) = control_result(control_child(&f, mode), 3);
        assert!(ok);
        assert_eq!(s["phase"], "NoActiveOwner");
    }
    assert!(!f.root.join("state/instance.lock").exists());
    let guard =
        mover_fs::InstanceGuard::for_database(f.root.join("state/jobs.sqlite").to_str().unwrap())
            .unwrap();
    for mode in ["--status", "--stop"] {
        let (ok, s) = control_result(control_child(&f, mode), 3);
        assert!(!ok);
        assert_eq!(s["phase"], "OwnerUnavailable");
        assert_eq!(s["message"], "shutdown incomplete; restart blocked");
    }
    assert!(!f.root.join("state/jobs.sqlite").exists());
    drop(guard);
}
#[test]
fn control_endpoint_rejects_invalid_requests_and_preserves_unsafe_named_files() {
    use std::os::unix::net::UnixStream;
    let mut f = Fixture::new(300);
    for body in [
        b"{}".to_vec(),
        vec![b'x'; 257],
        serde_json::to_vec(&json!({"version":1,"command":"stop","instance_id":"foreign"})).unwrap(),
        serde_json::to_vec(&json!({"version":2,"command":"stop","instance_id":null})).unwrap(),
    ] {
        let mut s = UnixStream::connect(f.root.join("state/control.sock")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        s.write_all(&body).unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = vec![];
        let _ = s.read_to_end(&mut reply);
        assert!(reply.is_empty());
        assert_eq!(local_status(&f).1["phase"], "Running");
    }
    f.stop();
    let endpoint = f.root.join("state/control.sock");
    std::fs::write(&endpoint, b"preserve this unrelated file").unwrap();
    let result = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
        .arg(f.root.join("config.json"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(
        std::fs::read(endpoint).unwrap(),
        b"preserve this unrelated file"
    );
}
#[test]
fn unresponsive_local_endpoint_returns_bounded_owner_unavailable() {
    use std::os::unix::net::UnixListener;
    let f = Fixture::uninitialized(300);
    let _guard =
        mover_fs::InstanceGuard::for_database(f.root.join("state/jobs.sqlite").to_str().unwrap())
            .unwrap();
    let endpoint = f.root.join("state/control.sock");
    let _socket = UnixListener::bind(&endpoint).unwrap();
    std::fs::set_permissions(&endpoint, std::fs::Permissions::from_mode(0o600)).unwrap();
    for mode in ["--status", "--stop"] {
        let start = Instant::now();
        let (ok, s) = control_result(control_child(&f, mode), 3);
        assert!(!ok);
        assert_eq!(s["phase"], "OwnerUnavailable");
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    assert!(!f.root.join("state/jobs.sqlite").exists());
}
#[test]
fn configured_stop_deadline_survives_repeated_requests_signals_and_config_edits() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for _ in 0..3 {
        let mut f = Fixture::new(300);
        f.stop();
        shutdown_config(&f, json!(2));
        let rendezvous = f.root.join("drain");
        std::fs::create_dir(&rendezvous).unwrap();
        std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command
            .env("FILE_MOVER_QUALIFICATION_PAUSE", "shutdown_drain")
            .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
        f.start_command(command);
        f.write("data", b"retained while stopping");
        let start = Instant::now();
        let first = control_child(&f, "--stop");
        let deadline = Instant::now() + Duration::from_secs(3);
        while !rendezvous.join("ready").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        shutdown_config(&f, json!(3600));
        assert!(
            Command::new("/bin/kill")
                .args(["-TERM", &f.child.as_ref().unwrap().id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let second = control_result(control_child(&f, "--stop"), 4);
        let first = control_result(first, 4);
        let identity = first.1["instance_id"].clone();
        for (ok, s) in [first, second] {
            assert!(!ok);
            assert_eq!(s["instance_id"], identity);
            assert_eq!(s["phase"], "ShutdownIncomplete");
            assert_eq!(s["shutdown_wait_seconds"], 2);
            assert_eq!(s["shutdown_remaining_ms"], 0);
        }
        // The client's conservative wait can end before the daemon's deadline.
        // Poll only within the original test bound; never treat Draining as exit.
        let status_deadline = start + Duration::from_secs(4);
        let mut last_remaining = 2000;
        loop {
            assert!(Instant::now() < status_deadline);
            let (ok, status) = local_status(&f);
            assert!(Instant::now() < status_deadline);
            assert!(f.child.as_mut().unwrap().try_wait().unwrap().is_none());
            assert_eq!(status["instance_id"], identity);
            assert_eq!(status["shutdown_wait_seconds"], 2);
            let remaining = status["shutdown_remaining_ms"].as_u64().unwrap();
            assert!(remaining <= last_remaining, "shutdown countdown increased");
            match status["phase"].as_str().unwrap() {
                "ShutdownIncomplete" => {
                    assert!(!ok);
                    assert_eq!(remaining, 0);
                    break;
                }
                "Draining" => {
                    assert!(ok);
                    assert!(remaining > 0);
                }
                phase => panic!("unexpected post-stop status: {phase}"),
            }
            last_remaining = remaining;
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut duplicate = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        duplicate
            .arg("--initialize-source")
            .arg(f.root.join("config.json"));
        instance_refusal(duplicate);
        std::fs::write(rendezvous.join("go"), b"").unwrap();
        assert!(f.child.take().unwrap().wait().unwrap().success());
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"retained while stopping"
        );
        assert_eq!(local_status(&f).1["phase"], "NoActiveOwner");
        f.start();
        f.stop();
    }
}
#[test]
fn default_sixty_second_stop_returns_incomplete_while_delayed_drain_retains_ownership() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    let rendezvous = f.root.join("default-drain");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "shutdown_drain")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    let start = Instant::now();
    let (ok, s) = control_result(control_child(&f, "--stop"), 64);
    assert!(!ok);
    assert_eq!(s["shutdown_wait_seconds"], 60);
    assert_eq!(s["phase"], "ShutdownIncomplete");
    assert!(
        start.elapsed() >= Duration::from_secs(59) && start.elapsed() < Duration::from_secs(63)
    );
    assert!(f.child.as_mut().unwrap().try_wait().unwrap().is_none());
    assert!(
        mover_fs::InstanceGuard::for_database(f.root.join("state/jobs.sqlite").to_str().unwrap())
            .is_err()
    );
    std::fs::write(rendezvous.join("go"), b"").unwrap();
    assert!(f.child.take().unwrap().wait().unwrap().success());
    assert!(local_status(&f).0);
    f.start();
    f.stop();
}

#[test]
fn unsafe_sqlite_files_refuse_all_effect_commands_before_source_access() {
    use std::os::unix::fs::symlink;
    let exe = std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        for case in ["symlink", "hardlink", "writable"] {
            let f = Fixture::uninitialized(300);
            let database = f.root.join("state/jobs.sqlite");
            if !suffix.is_empty() {
                std::fs::write(&database, b"original database").unwrap();
            }
            let candidate = database.with_file_name(format!("jobs.sqlite{suffix}"));
            let original = f.root.join("original");
            std::fs::write(&original, b"original content").unwrap();
            match case {
                "symlink" => symlink(&original, &candidate).unwrap(),
                "hardlink" => std::fs::hard_link(&original, &candidate).unwrap(),
                _ => {
                    std::fs::write(&candidate, b"unsafe content").unwrap();
                    std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o666))
                        .unwrap();
                }
            }
            let path = f.root.join("config.json");
            let mut c: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            c["source_root"] = json!(f.root.join("missing-source"));
            std::fs::write(&path, serde_json::to_vec(&c).unwrap()).unwrap();
            for mode in [None, Some("--initialize-source"), Some("--transfer-one")] {
                let mut command = Command::new(&exe);
                if let Some(mode) = mode {
                    command.arg(mode);
                }
                command.arg(&path);
                if mode == Some("--transfer-one") {
                    command.arg("1");
                }
                let mut child = command
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                let until = Instant::now() + Duration::from_secs(4);
                while child.try_wait().unwrap().is_none() {
                    if Instant::now() > until {
                        child.kill().unwrap();
                        child.wait().unwrap();
                        panic!("state refusal blocked");
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let output = child.wait_with_output().unwrap();
                assert!(!output.status.success());
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains("unsafe SQLite state file"),
                    "{output:?}"
                );
                assert_eq!(std::fs::read(&original).unwrap(), b"original content");
                assert!(!f.root.join("missing-source").exists());
                assert!(!f.root.join("state/control.sock").exists());
                if !suffix.is_empty() {
                    assert_eq!(std::fs::read(&database).unwrap(), b"original database");
                }
            }
        }
    }
}
#[test]
fn private_sqlite_files_recover_original_wal_after_coordinator_death() {
    let mut f = Fixture::new(300);
    f.write("data", b"retained across SQLite recovery");
    let body = f.input("state-recovery", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    for suffix in ["", "-wal", "-shm"] {
        assert_eq!(
            std::fs::metadata(f.root.join(format!("state/jobs.sqlite{suffix}")))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let mut child = f.child.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(f.root.join("state/jobs.sqlite-wal").exists());
    f.start();
    assert_eq!(f.post(&body).0, 202);
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
    f.stop();
    // Earlier private-directory databases may be 0644. Preserve their mode.
    let database = f.root.join("state/jobs.sqlite");
    std::fs::set_permissions(&database, std::fs::Permissions::from_mode(0o644)).unwrap();
    f.start();
    assert_eq!(f.post(&body).0, 202);
    f.stop();
    assert_eq!(
        std::fs::metadata(&database).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

#[test]
fn nfs_profile_configuration_is_explicit_and_cannot_downgrade_to_local() {
    let base = json!({"bind":"127.0.0.1:0","generator_id":"g","source_root":"/source",
        "destination_root":"/destination","state_database":"/state/jobs.sqlite",
        "source_binding":binding(),"destination_binding":destination_binding()});
    for role in ["source_binding", "destination_binding"] {
        let mut value = base.clone();
        value[role]["filesystem"] = json!("nfs");
        assert!(
            serde_json::from_value::<file_mover::Config>(value.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        value[role]["nfs_mount"] = json!({"profile":"NMP-41B","mountpoint":"/share",
            "source":"192.0.2.1:/export","addr":"192.0.2.1"});
        assert!(
            serde_json::from_value::<file_mover::Config>(value.clone())
                .unwrap()
                .validate()
                .is_ok()
        );
        value[role]["filesystem"] = json!("local");
        assert!(
            serde_json::from_value::<file_mover::Config>(value.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        value[role]["filesystem"] = json!("nfs");
        value[role]["nfs_mount"]["profile"] = json!("unknown");
        assert!(serde_json::from_value::<file_mover::Config>(value).is_err());
    }
}

fn clear_history_process(f: &Fixture, ids: &[&str], confirm: bool) -> Child {
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .arg("--clear-history")
        .arg(f.root.join("config.json"))
        .args(ids);
    if confirm {
        command.arg("--confirm");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
fn clear_history(f: &Fixture, ids: &[&str], confirm: bool) -> std::process::Output {
    clear_history_process(f, ids, confirm)
        .wait_with_output()
        .unwrap()
}

#[test]
fn offline_history_clear_forgets_committed_work_without_touching_or_readopting_files() {
    use std::os::unix::fs::MetadataExt;
    let mut f = Fixture::new(300);
    provision_destination(&f);
    let body = f.input("clear-and-reuse", json!(["data"]));
    f.write("data", b"original recording");
    assert_eq!(f.post(&body).0, 202);
    wait_manifest(&f, "1");
    f.write("data", b"newly produced recording");
    f.stop();
    let database = f.root.join("state/jobs.sqlite");
    let paths = [
        "source/.file-mover/1-0/data".to_owned(),
        f.destination("1", "data")
            .strip_prefix(&f.root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned(),
        f.destination("1", "COMMITTED.json")
            .strip_prefix(&f.root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned(),
        "source/current/data".to_owned(),
    ];
    let root = f.root.clone();
    let snapshot = |name: &str| {
        let p = root.join(name);
        let m = std::fs::metadata(&p).unwrap();
        (m.dev(), m.ino(), m.len(), std::fs::read(p).unwrap())
    };
    let before: Vec<_> = paths.iter().map(|p| snapshot(p)).collect();
    let preview_process = clear_history_process(&f, &["1"], false);
    let preview_pid = preview_process.id();
    let preview = preview_process.wait_with_output().unwrap();
    assert!(preview.status.success(), "{preview:?}");
    let epoch: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("state/workers.json")).unwrap()).unwrap();
    assert_eq!(epoch["group"].as_u64(), Some(u64::from(preview_pid)));
    assert_eq!(
        serde_json::from_slice::<Value>(&preview.stdout).unwrap()["confirmation_required"],
        true
    );
    assert!(
        mover_store::Store::open_read_only(&database)
            .unwrap()
            .get(1)
            .unwrap()
            .is_some()
    );
    // A separate coordinator exits completely; only its unguarded child survives.
    let helper = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "offline_history_epoch_helper", "--nocapture"])
        .env("FILE_MOVER_CLEAR_EPOCH_HELPER", &database)
        .output()
        .unwrap();
    assert!(helper.status.success(), "{helper:?}");
    let worker: u32 = String::from_utf8(helper.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("epoch-child:"))
        .expect("helper reports its child PID")
        .parse()
        .unwrap();
    let refused = clear_history(&f, &["1"], true);
    let orphan_backup = f.root.join("orphan-refused-backup");
    let inspection_refused = offline_state_command(&f, "--check-state", None)
        .output()
        .unwrap();
    let backup_refused = offline_state_command(&f, "--backup-state", Some(&orphan_backup))
        .output()
        .unwrap();
    let migration_refused = migration_command(&f, &orphan_backup, true)
        .output()
        .unwrap();
    assert!(
        Command::new("/bin/kill")
            .args(["-TERM", &worker.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while mover_fs::InstanceGuard::for_database(database.to_str().unwrap()).is_err() {
        assert!(Instant::now() < deadline, "orphan did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        !inspection_refused.status.success(),
        "{inspection_refused:?}"
    );
    assert!(!backup_refused.status.success(), "{backup_refused:?}");
    assert!(!migration_refused.status.success(), "{migration_refused:?}");
    assert!(!orphan_backup.exists());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("local instance or surviving worker already owns state")
    );
    assert!(
        mover_store::Store::open_read_only(&database)
            .unwrap()
            .get(1)
            .unwrap()
            .is_some()
    );
    // Normal startup must accept only after the old group has actually exited.
    f.start();
    f.stop();
    // Payload roots can be completely unavailable: this command is SQLite-only.
    std::fs::rename(f.root.join("source"), f.root.join("parked-source")).unwrap();
    std::fs::rename(
        f.root.join("destination"),
        f.root.join("parked-destination"),
    )
    .unwrap();
    let result = clear_history(&f, &["1", "9999", "1"], true);
    std::fs::rename(f.root.join("parked-source"), f.root.join("source")).unwrap();
    std::fs::rename(
        f.root.join("parked-destination"),
        f.root.join("destination"),
    )
    .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        json!({"cleared_count":1})
    );
    for (p, old) in paths.iter().zip(&before) {
        assert_eq!(&snapshot(p), old);
    }
    let s = mover_store::Store::open_read_only(&database).unwrap();
    assert!(s.get(1).unwrap().is_none());
    assert!(s.claim_intent(1, 0).unwrap().is_none());
    assert!(s.manifest(1).unwrap().is_none());
    assert!(s.destination_observation(1).unwrap().is_none());
    assert_eq!(s.retention(None).unwrap().unwrap().jobs, 0);
    assert!(s.source_ownership().unwrap().unwrap().object.is_some());
    drop(s);
    f.start();
    assert_eq!(status(&f, "1").0, 404);
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 0);
    assert_eq!(
        retention(&f, None).1["details"]["source_reserved_bytes"],
        "0"
    );
    let (code, fresh) = f.post(&body);
    assert_eq!(code, 202);
    assert_eq!(fresh["job_id"], "2");
    // The forgotten UUID is a fresh job, but its unmanaged destination is
    // still occupied. Never overwrite or adopt that old recording.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let current = status(&f, "2").1;
        if current["details"]["condition"] == "ReviewRequired" {
            break;
        }
        assert!(Instant::now() < deadline, "{current}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(f.destination("2", "data"), f.destination("1", "data"));
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/2-0/data")).unwrap(),
        b"newly produced recording"
    );
    assert_eq!(status(&f, "2").1["details"]["manifest_phase"], Value::Null);
    f.stop();
    for (p, old) in paths[..3].iter().zip(&before) {
        assert_eq!(&snapshot(p), old);
    }
}

#[test]
fn offline_history_clear_rejects_missing_or_foreign_state_and_bad_selections() {
    let f = Fixture::uninitialized(300);
    let database = f.root.join("state/jobs.sqlite");
    for ids in [
        vec![],
        vec!["0"],
        vec!["-1"],
        vec!["01"],
        vec!["+1"],
        vec!["1", "--confirm", "--confirm"],
        vec!["1"; 257],
    ] {
        let result = clear_history(&f, &ids, false);
        assert!(!result.status.success(), "{result:?}");
        assert!(!database.exists());
        assert!(!f.root.join("state/instance.lock").exists());
    }
    for confirm in [false, true] {
        assert!(!clear_history(&f, &["1"], confirm).status.success());
        assert!(!database.exists());
    }
    for contents in [b"".as_slice(), b"not a SQLite database".as_slice()] {
        std::fs::write(&database, contents).unwrap();
        std::fs::set_permissions(&database, std::fs::Permissions::from_mode(0o600)).unwrap();
        let result = clear_history(&f, &["1"], true);
        assert!(!result.status.success(), "{result:?}");
        assert_eq!(std::fs::read(&database).unwrap(), contents);
    }
}

#[test]
fn offline_history_epoch_helper() {
    let Ok(database) = std::env::var("FILE_MOVER_CLEAR_EPOCH_HELPER") else {
        return;
    };
    let guard = mover_fs::InstanceGuard::for_database(&database).unwrap();
    guard.prepare_workers().unwrap();
    let child = Command::new("/bin/sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    println!("\nepoch-child:{}", child.id());
    std::io::stdout().flush().unwrap();
    drop(guard); // No descriptor survives; the next process must consult the epoch.
    std::process::exit(0);
}

#[test]
fn incompatible_database_refuses_before_bootstrap_for_every_effect_entry_point() {
    let exe = std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap();
    let current = mover_store::SCHEMA_VERSION;
    for case in (1..current).chain([current + 1, 99, 100, 101]) {
        let f = Fixture::uninitialized(300);
        let database = f.root.join("state/jobs.sqlite");
        drop(mover_store::Store::open(&database).unwrap());
        // Positive control: this is valid current-schema state before changing
        // the header. The unavailable source below is deliberately not a clean
        // startup fixture; current state would pass schema checks and hit ENOENT.
        mover_store::Store::check_compatibility(&database, false).unwrap();
        let mut bytes = std::fs::read(&database).unwrap();
        if case == 100 {
            bytes[68..72].copy_from_slice(&42_u32.to_be_bytes());
        } else if case == 101 {
            bytes = b"corrupt database fixture".to_vec();
        } else {
            bytes[60..64].copy_from_slice(&(case as u32).to_be_bytes());
        }
        std::fs::write(&database, &bytes).unwrap();
        let config_path = f.root.join("config.json");
        let mut config: Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        config["source_root"] = json!(f.root.join("unavailable-source"));
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        for mode in [
            None,
            Some("--initialize-source"),
            Some("--transfer-one"),
            Some("--clear-history"),
        ] {
            let mut command = Command::new(&exe);
            if let Some(mode) = mode {
                command.arg(mode);
            }
            command.arg(&config_path);
            if mode == Some("--transfer-one") || mode == Some("--clear-history") {
                command.arg("1");
            }
            if mode == Some("--clear-history") {
                command.arg("--confirm");
            }
            let mut child = command
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let until = Instant::now() + Duration::from_secs(4);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() >= until {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("compatibility refusal blocked: {case} {mode:?}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let output = child.wait_with_output().unwrap();
            assert!(!output.status.success(), "{case} {mode:?}");
            let log = String::from_utf8_lossy(&output.stderr);
            assert!(
                log.contains(if case == 101 {
                    "file is not a database"
                } else if (11..current).contains(&case) {
                    "MigrationRequired"
                } else {
                    "UnsupportedSchema"
                }),
                "{case} {mode:?}: {log}"
            );
            assert_eq!(std::fs::read(&database).unwrap(), bytes);
            assert!(!f.root.join("state/control.sock").exists());
            assert!(!f.root.join("unavailable-source").exists());
            assert!(
                !f.root
                    .join("source/.file-mover/source-enrollment.json")
                    .exists()
            );
        }
    }
}

fn offline_state_command(f: &Fixture, action: &str, output: Option<&std::path::Path>) -> Command {
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command.arg(action).arg(f.root.join("config.json"));
    if let Some(output) = output {
        command.arg(output);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}
#[test]
fn offline_inspection_and_backup_preserve_original_recovery_without_payload_roots() {
    use std::os::unix::fs::MetadataExt;
    let mut f = Fixture::new(300);
    provision_destination(&f);
    f.write("data", b"offline backup custody");
    let input = f.input("offline-backup", json!(["data"]));
    assert_eq!(f.post(&input).0, 202);
    wait_manifest(&f, "1");
    let live = f.root.join("state/jobs.sqlite");
    let blocked = f.root.join("blocked-backup");
    for action in ["--check-state", "--backup-state"] {
        let result = offline_state_command(
            &f,
            action,
            if action == "--backup-state" {
                Some(&blocked)
            } else {
                None
            },
        )
        .output()
        .unwrap();
        assert!(!result.status.success(), "{result:?}");
        assert!(!blocked.exists());
    }
    f.stop();
    let original = std::fs::read(&live).unwrap();
    let original_inode = std::fs::metadata(&live).unwrap().ino();
    let manifest = std::fs::read(f.destination("1", "COMMITTED.json")).unwrap();
    std::fs::rename(f.root.join("source"), f.root.join("source-unavailable")).unwrap();
    std::fs::rename(
        f.root.join("destination"),
        f.root.join("destination-unavailable"),
    )
    .unwrap();
    let check = offline_state_command(&f, "--check-state", None)
        .spawn()
        .unwrap();
    let check_pid = check.id();
    let result = check.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["schema_version"], mover_store::SCHEMA_VERSION);
    assert_eq!(report["retained_jobs"], 1);
    assert_eq!(report["pairing_state"], "RecordedActive");
    let epoch: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("state/workers.json")).unwrap()).unwrap();
    assert_eq!(epoch["group"].as_u64(), Some(u64::from(check_pid)));
    let output = f.root.join("verified-backup");
    let backup = offline_state_command(&f, "--backup-state", Some(&output))
        .spawn()
        .unwrap();
    let backup_pid = backup.id();
    let result = backup.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let epoch: Value =
        serde_json::from_slice(&std::fs::read(f.root.join("state/workers.json")).unwrap()).unwrap();
    assert_eq!(epoch["group"].as_u64(), Some(u64::from(backup_pid)));
    let receipt: Value =
        serde_json::from_slice(&std::fs::read(output.join("VERIFIED.json")).unwrap()).unwrap();
    assert_eq!(receipt["retained_jobs"], 1);
    assert_eq!(receipt["migration_apply_enabled"], false);
    let inspected = mover_store::StateInspection::open(&live).unwrap();
    inspected
        .verify_snapshot(output.join("state.sqlite"))
        .unwrap();
    drop(inspected);
    assert_eq!(std::fs::read(&live).unwrap(), original);
    assert_eq!(std::fs::metadata(&live).unwrap().ino(), original_inode);
    assert!(
        !offline_state_command(&f, "--backup-state", Some(&output))
            .output()
            .unwrap()
            .status
            .success()
    );
    std::fs::rename(f.root.join("source-unavailable"), f.root.join("source")).unwrap();
    std::fs::rename(
        f.root.join("destination-unavailable"),
        f.root.join("destination"),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(f.destination("1", "COMMITTED.json")).unwrap(),
        manifest
    );
    f.start();
    assert_eq!(f.post(&input).0, 202);
    assert_eq!(status(&f, "1").1["state"], "Committed");
    f.stop();
}
#[test]
fn offline_backup_failures_preserve_state_and_do_not_authorize_reuse() {
    let mut f = Fixture::new(300);
    f.stop();
    let live = f.root.join("state/jobs.sqlite");
    let original = std::fs::read(&live).unwrap();
    for stage in [
        "copy",
        "copy_enospc",
        "file_sync",
        "receipt_write",
        "directory_sync",
        "postpublish_sync",
    ] {
        let output = f.root.join(format!("backup-fault-{stage}"));
        let result = offline_state_command(&f, "--backup-state", Some(&output))
            .env("FILE_MOVER_QUALIFICATION_BACKUP_FAULT", stage)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            !cfg!(feature = "nfs-qualification"),
            "{stage}: {result:?}"
        );
        assert_eq!(
            output.join("VERIFIED.json").exists(),
            !cfg!(feature = "nfs-qualification") || stage == "postpublish_sync"
        );
        assert!(
            !offline_state_command(&f, "--backup-state", Some(&output))
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(std::fs::read(&live).unwrap(), original);
    }
    for output in [
        f.root.join("state/backup"),
        f.root.join("source/backup"),
        f.root.join("destination/backup"),
    ] {
        assert!(
            !offline_state_command(&f, "--backup-state", Some(&output))
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!output.exists());
    }
}

#[test]
#[cfg(feature = "nfs-qualification")]
fn interrupted_backup_leaves_no_completion_and_new_attempt_requires_new_directory() {
    let mut f = Fixture::new(300);
    f.stop();
    let rendezvous = f.root.join("backup-rendezvous");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = f.root.join("interrupted-backup");
    let original = std::fs::read(f.root.join("state/jobs.sqlite")).unwrap();
    let mut child = offline_state_command(&f, "--backup-state", Some(&output))
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "backup_after_copy")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rendezvous.join("ready").exists() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let result = child.wait_with_output().unwrap();
            panic!("backup did not reach copy checkpoint: {result:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let contender = offline_state_command(&f, "--check-state", None)
        .output()
        .unwrap();
    child.kill().unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(!contender.status.success());
    assert!(output.join("state.sqlite").exists());
    assert!(!output.join("VERIFIED.json").exists());
    assert_eq!(
        std::fs::read(f.root.join("state/jobs.sqlite")).unwrap(),
        original
    );
    assert!(
        !offline_state_command(&f, "--backup-state", Some(&output))
            .output()
            .unwrap()
            .status
            .success()
    );
    let result = offline_state_command(&f, "--backup-state", Some(&f.root.join("fresh-backup")))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

fn migration_command(f: &Fixture, output: &std::path::Path, confirm: bool) -> Command {
    let mut c = offline_state_command(f, "--migrate-state", None);
    c.arg("--backup-dir").arg(output);
    if confirm {
        c.arg("--confirm");
    }
    c
}
#[test]
fn migration_cli_refuses_live_owner_bad_arguments_and_missing_state_then_validates_current_noop() {
    let mut f = Fixture::new(300);
    let backup = f.root.join("migration-backup");
    let before = retention(&f, None).1;
    let result = migration_command(&f, &backup, true).output().unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert!(!backup.exists());
    assert_eq!(retention(&f, None).1, before);
    f.stop();
    for confirm in [false, true] {
        let result = migration_command(&f, &backup, confirm).output().unwrap();
        assert!(result.status.success(), "{result:?}");
        let value: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(value["converted"], false);
        assert_eq!(value["schema_version"], mover_store::SCHEMA_VERSION);
        assert!(!backup.exists());
    }
    for args in [
        vec!["--confirm"],
        vec!["--backup-dir"],
        vec!["--backup-dir", "relative", "--confirm", "extra"],
        vec!["--backup-dir", "relative", "--confirm", "--confirm"],
    ] {
        let result = offline_state_command(&f, "--migrate-state", None)
            .args(args)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{result:?}");
    }
    let fresh = Fixture::uninitialized(300);
    let result = migration_command(&fresh, &fresh.root.join("backup"), true)
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert!(!fresh.root.join("state/jobs.sqlite").exists());
    assert!(!fresh.root.join("backup").exists());
}

#[test]
fn direct_uuid_wire_refuses_old_wire_and_publishes_v2() {
    let mut f = Fixture::new(300);
    provision_destination(&f);
    f.write("data", b"new producer recording");
    let old = json!({"generator_id":"recorder","submission_id":"old-wire",
        "source_path":f.root.join("source/current"),"files":[{"name":"data"}]});
    let refused = f.post(&old);
    assert_eq!(refused.0, 400);
    assert_eq!(refused.1["error"], "invalid_submission");
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"new producer recording"
    );
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 0);
    let body = f.input("direct-uuid-wire", json!(["data"]));
    let (code, accepted) = f.post(&body);
    assert_eq!(code, 202);
    assert_accepted(&accepted, body["recording_id"].as_str().unwrap());
    let manifest = wait_manifest(&f, "1");
    assert_eq!(manifest["version"], 2);
    assert_eq!(manifest["recording_id"], body["recording_id"]);
    assert_eq!(manifest["files"][0]["size_bytes"], "22");
    assert!(manifest.get("submission_id").is_none());
    let request =
        mover_fs::recording_codec::decode_producer(&serde_json::to_vec(&body).unwrap()).unwrap();
    let bytes = std::fs::read(f.destination("1", "COMMITTED.json")).unwrap();
    mover_fs::recording_codec::ManifestV2::decode(&bytes)
        .unwrap()
        .validate_request(&request)
        .unwrap();
    assert!(!f.root.join("destination/1").exists());
    f.stop();
}

fn seed_legacy(f: &Fixture, legacy_id: &str, claim: bool) -> i64 {
    assert!(f.child.is_none());
    let database = f.root.join("state/jobs.sqlite");
    let instance = mover_fs::InstanceGuard::for_database(database.to_str().unwrap()).unwrap();
    instance.prepare_workers().unwrap();
    let source = mover_fs::LocalClaimLock::acquire_bound(
        f.root.join("source").to_str().unwrap(),
        &binding(),
    )
    .unwrap();
    let store = mover_store::Store::open(&database).unwrap();
    let submission = mover_core::Submission::new(
        "recorder",
        legacy_id,
        f.root.join("source/current").to_str().unwrap(),
        vec![mover_core::FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let context = mover_store::AcceptanceContext {
        source_root_id: "local-source".into(),
        source_root_path: f.root.join("source").to_str().unwrap().into(),
        source_relative_directory: "current".into(),
        destination_path: f.root.join("destination").to_str().unwrap().into(),
        destination_binding: Some(destination_binding().encode()),
        missing_retry_seconds: 300,
        policy: mover_core::DeliveryPolicy {
            destination_id: "configured-local".into(),
            group_by_generator: false,
            delete_source_after_commit: false,
        },
    };
    let job = store.accept(&submission, &context).unwrap();
    if claim {
        mover_fs::claim(&store, job.job_id, 0).unwrap();
    }
    f.destinations
        .borrow_mut()
        .insert(job.job_id.to_string(), job.job_id.to_string());
    drop(store);
    drop(source);
    drop(instance);
    f.retire_test_epoch();
    job.job_id
}

#[test]
fn seeded_uuid_looking_legacy_job_recovers_numeric_destination_and_v1_after_restart() {
    if isolation::run(
        "seeded_uuid_looking_legacy_job_recovers_numeric_destination_and_v1_after_restart",
    ) {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    f.write("data", b"original legacy payload");
    let legacy_id = "11111111-2222-3333-4444-555555555555";
    assert_eq!(seed_legacy(&f, legacy_id, true), 1);
    f.write("data", b"producer reused legacy source");
    provision_destination(&f);
    f.start();
    let manifest = wait_manifest(&f, "1");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["submission_id"], legacy_id);
    assert_eq!(manifest["files"][0]["size_bytes"], 23);
    assert!(manifest.get("recording_id").is_none());
    assert_eq!(
        std::fs::read(f.root.join("destination/1/data")).unwrap(),
        b"original legacy payload"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer reused legacy source"
    );
    f.stop();
    let original_manifest = std::fs::read(f.root.join("destination/1/COMMITTED.json")).unwrap();
    f.start();
    assert_eq!(status(&f, "1").1["state"], "Committed");
    assert_eq!(
        std::fs::read(f.root.join("destination/1/COMMITTED.json")).unwrap(),
        original_manifest
    );
    // A same-text UUID in the new global namespace is independent of the
    // legacy generator/submission key and allocates fresh numeric job ID 2.
    let body = f.input(legacy_id, json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    assert_eq!(wait_manifest(&f, "2")["version"], 2);
    assert!(
        f.root
            .join("destination")
            .join(legacy_id)
            .join("data")
            .exists()
    );
    f.stop();
}

#[test]
fn uuid_http_lost_reply_permutation_restart_and_header_case_preserve_first_mapping() {
    let mut f = Fixture::new(300);
    f.write("sub/data", b"first durable payload");
    f.write("empty", b"");
    let body = f.input("lost-reply-permutation", json!(["sub/data", "empty"]));
    // Deliberately discard the response. Observe durable handoff via the
    // existing operator view before producer reuse; a lost reply grants none.
    let mut stream = TcpStream::connect(f.address).unwrap();
    stream.write_all(&post_bytes(&body)).unwrap();
    drop(stream);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let (code, job) = status(&f, "1");
        if code == 200 && job["source_paths_released"] == true {
            break;
        }
        assert!(Instant::now() < until, "{job}");
        std::thread::sleep(Duration::from_millis(20));
    }
    f.write("sub/data", b"producer reused original");
    f.write("empty", b"reused empty original");
    f.stop();
    provision_destination(&f);
    f.start();
    let mut replay = body.clone();
    replay["files"] = json!(["empty", "sub/data"]);
    replay["recording_id"] = json!(body["recording_id"].as_str().unwrap().to_ascii_uppercase());
    let text = serde_json::to_string(&replay).unwrap();
    let bytes = post_text(&text);
    let header = format!(
        "Host: localhost\r\nIdempotency-Key: {}\r\n",
        body["recording_id"].as_str().unwrap()
    );
    let raw = String::from_utf8(bytes)
        .unwrap()
        .replacen("Host: localhost\r\n", &header, 1);
    let (code, receipt) = f.raw(raw.as_bytes());
    assert_eq!(code, 202);
    assert_accepted(&receipt, body["recording_id"].as_str().unwrap());
    assert_eq!(receipt["job_id"], "1");
    let manifest = wait_manifest(&f, "1");
    assert_eq!(manifest["files"][0]["file_id"], "0");
    assert_eq!(manifest["files"][0]["path"], "sub/data");
    assert_eq!(manifest["files"][1]["path"], "empty");
    assert_eq!(
        std::fs::read(f.destination("1", "sub/data")).unwrap(),
        b"first durable payload"
    );
    assert_eq!(std::fs::read(f.destination("1", "empty")).unwrap(), b"");
    assert_eq!(
        std::fs::read(f.root.join("source/current/sub/data")).unwrap(),
        b"producer reused original"
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/empty")).unwrap(),
        b"reused empty original"
    );
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
    f.stop();
}

#[test]
fn current_size_policy_rechecks_private_partial_custody_but_preserves_whole_set_replay() {
    for supplied in [false, true] {
        let mut f = Fixture::new(300); // comparison is default-disabled
        f.write("data", b"abc");
        let mut body = f.input(
            if supplied {
                "partial-with-map"
            } else {
                "partial-without-map"
            },
            json!(["data", "late"]),
        );
        if supplied {
            body["expected_sizes_bytes"] = json!({"data":"999", "late":"0"});
        }
        let (code, pending) = f.post(&body);
        assert_eq!(code, 409);
        assert_eq!(pending["error"], "source_file_missing");
        let before = status(&f, "1").1;
        assert_eq!(before["details"]["files"][0]["size_bytes"], 3);
        assert_eq!(before["details"]["files"][0]["phase"], "Claimed");
        f.write("data", b"reused original must stay");
        f.stop();
        f.set_size_check(true);
        f.start();
        let (code, refusal) = f.post(&body);
        assert_eq!(code, if supplied { 409 } else { 400 });
        assert_eq!(
            refusal["error"],
            if supplied {
                "source_size_mismatch"
            } else {
                "invalid_submission"
            }
        );
        assert_eq!(refusal["retryable"], false);
        assert_eq!(status(&f, "1").1, before);
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"abc"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"reused original must stay"
        );
        // Adding/correcting a map changes immutable intent, even if it would
        // satisfy the current policy. It must not reset the existing job.
        let mut changed = body.clone();
        changed["expected_sizes_bytes"] = json!({"data":"3", "late":"0"});
        assert_eq!(f.post(&changed).1["error"], "recording_id_conflict");
        f.stop();
        f.set_size_check(false);
        f.start();
        f.write("late", b"");
        assert_eq!(f.post(&body).0, 202);
        f.write("late", b"new late file");
        f.stop();
        // A new enabled policy cannot revoke already confirmed whole-set 202,
        // even for the absent map or deliberately mismatching complete map.
        f.set_size_check(true);
        provision_destination(&f);
        f.start();
        assert_eq!(f.post(&body).0, 202);
        let manifest = wait_manifest(&f, "1");
        assert_eq!(manifest["files"][0]["size_bytes"], "3");
        assert_eq!(manifest["files"][1]["size_bytes"], "0");
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"reused original must stay"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/late")).unwrap(),
            b"new late file"
        );
        f.stop();
    }
}

#[test]
fn enabled_new_key_requires_complete_map_and_measures_exact_size() {
    let mut f = Fixture::new(300);
    f.stop();
    f.set_size_check(true);
    f.write("data", b"abc");
    f.start();
    let mut body = f.input("enabled-new", json!(["data"]));
    assert_eq!(f.post(&body).1["error"], "invalid_submission");
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 0);
    body["expected_sizes_bytes"] = json!({"data":"4"});
    let (code, error) = f.post(&body);
    assert_eq!(code, 409);
    assert_eq!(error["error"], "source_size_mismatch");
    assert_eq!(error["retryable"], false);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"abc"
    );
    assert_eq!(status(&f, "1").1["details"]["files"][0]["phase"], "Pending");
    let mut corrected = body.clone();
    corrected["expected_sizes_bytes"]["data"] = json!("3");
    assert_eq!(f.post(&corrected).1["error"], "recording_id_conflict");
    f.stop();
    f.set_size_check(false);
    f.start();
    assert_eq!(f.post(&body).0, 202);
    f.stop();
}

#[test]
fn malformed_new_wire_and_uuid_header_cannot_replay_or_claim() {
    let mut f = Fixture::new(300);
    f.write("data", b"unchanged");
    let valid = f.input("strict-http-wire", json!(["data"]));
    let mut bad = Vec::new();
    for (field, value) in [
        ("recording_id", json!("not-a-uuid")),
        ("files", json!(["../data"])),
        ("files", json!(["data", "data"])),
        ("files", json!(["data", "data/child"])),
        ("expected_sizes_bytes", Value::Null),
        ("expected_sizes_bytes", json!({})),
        ("expected_sizes_bytes", json!({"data":3})),
        ("expected_sizes_bytes", json!({"data":"03"})),
        (
            "expected_sizes_bytes",
            json!({"data":"18446744073709551616"}),
        ),
        ("expected_sizes_bytes", json!({"extra":"0"})),
    ] {
        let mut body = valid.clone();
        body[field] = value;
        bad.push(body);
    }
    for body in bad {
        assert_eq!(f.post(&body).0, 400, "{body}");
    }
    let duplicate = format!(
        "{{\"generator_id\":\"recorder\",\"recording_id\":{},\"source_directory\":{},\"files\":[\"data\"],\"expected_sizes_bytes\":{{\"data\":\"3\",\"\\u0064ata\":\"3\"}}}}",
        valid["recording_id"], valid["source_directory"]
    );
    let response = f.raw(&post_text(&duplicate));
    assert_eq!(response.0, 400);
    assert_eq!(response.1["error"], "invalid_json");
    let text = String::from_utf8(post_bytes(&valid)).unwrap();
    for header in [
        "Idempotency-Key: not-a-uuid\r\n".to_owned(),
        format!("Idempotency-Key: {}\r\n", fixture_uuid("different-id")),
    ] {
        let raw = text.replacen(
            "Host: localhost\r\n",
            &format!("Host: localhost\r\n{header}"),
            1,
        );
        let response = f.raw(raw.as_bytes());
        assert_eq!(response.0, 400);
        assert_eq!(response.1["error"], "idempotency_key_conflict");
        assert_producer_error(&response.1);
    }
    let header = format!(
        "Idempotency-Key: {}\r\nIdempotency-Key: {}\r\n",
        valid["recording_id"].as_str().unwrap(),
        valid["recording_id"].as_str().unwrap()
    );
    assert_eq!(
        f.raw(
            text.replacen(
                "Host: localhost\r\n",
                &format!("Host: localhost\r\n{header}"),
                1
            )
            .as_bytes()
        )
        .0,
        400
    );
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 0);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"unchanged"
    );
    assert_eq!(f.post(&valid).0, 202);
    // Valid-JSON malformed same-ID retries are rejected before receipt replay.
    let mut malformed = valid.clone();
    malformed["unexpected"] = json!(true);
    assert_eq!(f.post(&malformed).0, 400);
    let mut changed = valid.clone();
    changed["source_directory"] = json!(f.root.join("source/other"));
    assert_eq!(f.post(&changed).1["error"], "recording_id_conflict");
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
    f.stop();
}

#[test]
fn uuid_identity_conflicts_globally_after_configured_generator_changes() {
    let mut f = Fixture::new(300);
    f.write("data", b"first owner");
    let body = f.input("global-uuid", json!(["data"]));
    assert_eq!(f.post(&body).0, 202);
    f.write("data", b"other owner source remains");
    f.stop();
    let path = f.root.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["generator_id"] = json!("other");
    std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    f.start();
    let mut other = body.clone();
    other["generator_id"] = json!("other");
    let (code, conflict) = f.post(&other);
    assert_eq!(code, 409);
    assert_eq!(conflict["error"], "recording_id_conflict");
    assert_eq!(conflict["retryable"], false);
    assert!(conflict.get("job_id").is_none() && conflict.get("details").is_none());
    assert_eq!(retention(&f, None).1["details"]["retained_jobs"], 1);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"other owner source remains"
    );
    f.stop();
}

#[test]
fn partial_legacy_refuses_before_payload_bootstrap_and_preserves_original_custody() {
    if isolation::run(
        "partial_legacy_refuses_before_payload_bootstrap_and_preserves_original_custody",
    ) {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    f.write("data", b"legacy producer still owns this");
    assert_eq!(seed_legacy(&f, "partial-legacy", false), 1);
    let source = f.root.join("source");
    let saved = f.root.join("offline-source");
    std::fs::rename(&source, &saved).unwrap();
    let before = std::fs::read(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(refused_start(&f.root.join("config.json")).contains("legacy handoff is incomplete"));
    assert_eq!(
        std::fs::read(f.root.join("state/jobs.sqlite")).unwrap(),
        before
    );
    assert!(!source.exists());
    assert_eq!(
        std::fs::read(saved.join("current/data")).unwrap(),
        b"legacy producer still owns this"
    );
    let store = mover_store::Store::open_read_only(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(store.claim_intent(1, 0).unwrap().is_none());
    assert_eq!(
        store.get(1).unwrap().unwrap().recording.handoff(),
        mover_core::Handoff::Pending
    );
    drop(store);
}
#[test]
fn replay_and_policy_never_mask_lost_private_custody_or_reopen_producer_paths() {
    for complete in [false, true] {
        let mut f = Fixture::new(300);
        f.write("data", b"original");
        let mut body = f.input(
            if complete {
                "lost-private-complete"
            } else {
                "lost-private-partial"
            },
            if complete {
                json!(["data"])
            } else {
                json!(["data", "late"])
            },
        );
        if !complete {
            body["expected_sizes_bytes"] = json!({"data":"999","late":"0"});
        }
        assert_eq!(f.post(&body).0, if complete { 202 } else { 409 });
        f.stop();
        let private = f.root.join("source/.file-mover/1-0/data");
        let original = std::fs::read(&private).unwrap();
        std::fs::rename(&private, f.root.join("retained-original")).unwrap();
        std::fs::write(&private, b"foreign private object").unwrap();
        f.write("data", b"producer reused original");
        f.set_size_check(true);
        f.start();
        let r = f.post(&body);
        assert_eq!(r.0, 409);
        assert_eq!(r.1["error"], "recording_blocked");
        assert_eq!(r.1["source_paths_released"], false);
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"producer reused original"
        );
        assert_eq!(
            std::fs::read(f.root.join("retained-original")).unwrap(),
            original
        );
        f.stop();
    }
}

#[test]
fn explicit_initialization_retries_preserved_empty_database_but_refuses_sidecars() {
    use std::os::unix::fs::MetadataExt;
    for sidecar in [false, true] {
        let f = Fixture::uninitialized(300);
        let db = f.root.join("state/jobs.sqlite");
        std::fs::write(&db, []).unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
        let inode = std::fs::metadata(&db).unwrap().ino();
        if sidecar {
            std::fs::write(
                f.root.join("state/jobs.sqlite-wal"),
                b"preserve interrupted evidence",
            )
            .unwrap();
        }
        let result = initialize_source(&f.root.join("config.json"));
        if sidecar {
            assert!(!result.status.success(), "{result:?}");
            assert_eq!(std::fs::read(&db).unwrap(), b"");
            assert_eq!(
                std::fs::read(f.root.join("state/jobs.sqlite-wal")).unwrap(),
                b"preserve interrupted evidence"
            );
        } else {
            assert!(result.status.success(), "{result:?}");
            assert_eq!(std::fs::metadata(&db).unwrap().ino(), inode);
            let s = mover_store::Store::open_read_only(&db).unwrap();
            assert_eq!(s.job_count().unwrap(), 0);
            assert!(s.source_ownership().unwrap().is_some());
        }
    }
}

#[test]
fn exited_claim_worker_without_receipt_is_retryable_pending_and_recovers_original_intent() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    f.write("data", b"retained original");
    let rendezvous = f.root.join("receipt-loss-pause");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    cmd.env("FILE_MOVER_QUALIFICATION_PAUSE", "claim_apply")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(cmd);
    let body = f.input("lost-worker-receipt", json!(["data"]));
    let bytes = post_bytes(&body);
    let addr = f.address;
    let pending = std::thread::spawn(move || exchange(addr, &bytes));
    let until = Instant::now() + Duration::from_secs(5);
    while !rendezvous.join("ready").exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let marker = std::fs::read_to_string(rendezvous.join("ready")).unwrap();
    let worker: u32 = marker.split_whitespace().next().unwrap().parse().unwrap();
    let command = std::fs::read(format!("/proc/{worker}/cmdline")).unwrap();
    assert!(String::from_utf8_lossy(&command).contains("--internal-claim-worker"));
    let status = std::fs::read_to_string(format!("/proc/{worker}/status")).unwrap();
    assert!(status.lines().any(|line| {
        line.strip_prefix("PPid:")
            .is_some_and(|p| p.trim() == f.child.as_ref().unwrap().id().to_string())
    }));
    let killed = Instant::now();
    assert!(
        Command::new("/bin/kill")
            .args(["-KILL", &worker.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let reply = pending.join().unwrap();
    assert!(killed.elapsed() < Duration::from_secs(5));
    assert_eq!(reply.0, 503);
    assert_eq!(reply.1["error"], "handoff_pending");
    assert_eq!(reply.1["retryable"], true);
    assert_eq!(reply.1["source_paths_released"], false);
    assert_producer_error(&reply.1);
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"retained original"
    );
    f.stop();
    let s = mover_store::Store::open_read_only(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(!s.claim_intent(1, 0).unwrap().unwrap().1);
    drop(s);
    f.start();
    assert_eq!(f.post(&body).0, 202);
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
        b"retained original"
    );
    f.stop();
}

fn wait_condition(f: &Fixture, id: &str, condition: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (_, body) = status(f, id);
        if body["details"]["condition"] == condition {
            return body;
        }
        assert!(Instant::now() < deadline, "{id}: {body}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn cancelled_jobs_stop_claims_and_delivery_and_keep_their_files() {
    let mut f = Fixture::new(300);
    // Job 1: waiting for a missing file (handoff not complete).
    f.write("first", b"retained");
    let waiting = f.input("cancel-waiting", json!(["first", "missing"]));
    assert_eq!(f.post(&waiting).1["error"], "source_file_missing");
    // Job 2: fully handed off; delivery waits for the destination.
    f.write("data", b"abc");
    let ready = f.input("cancel-ready", json!(["data"]));
    assert_eq!(f.post(&ready).0, 202);
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        for id in [1, 2] {
            assert_eq!(
                s.admin_cancel(id, "dashboard-account", 100).unwrap(),
                mover_store::CancelOutcome::Accepted
            );
        }
    }
    provision_destination(&f);
    f.start();
    // Settled once no worker is on the jobs.
    let one = wait_condition(&f, "1", "Cancelled");
    assert_eq!(one["details"]["cancellation"]["state"], "Cancelled");
    assert_eq!(one["details"]["cancellation"]["requested_at"], 100);
    assert!(
        one["details"]["cancellation"]["stopped_at"]
            .as_i64()
            .unwrap()
            >= 100
    );
    wait_condition(&f, "2", "Cancelled");
    // Resubmitting the unfinished request honors the cancellation, even now
    // that the missing file arrived; nothing more is taken over.
    f.write("missing", b"arrived");
    let (code, refused) = f.post(&waiting);
    assert_eq!(
        (code, refused["error"].as_str()),
        (409, Some("recording_cancelled"))
    );
    assert_eq!(refused["retryable"], false);
    assert!(f.root.join("source/current/missing").exists());
    // The completed handoff keeps its original meaning on replay.
    assert_eq!(f.post(&ready).0, 202);
    // Delivery never runs for the cancelled job, though the destination is ready.
    std::thread::sleep(Duration::from_millis(600));
    assert!(!f.destination("2", "COMMITTED.json").exists());
    assert_eq!(status(&f, "2").1["details"]["manifest_phase"], Value::Null);
    // Files already taken over stay where they are.
    assert!(f.root.join("source/.file-mover/1-0/data").exists());
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/2-0/data")).unwrap(),
        b"abc"
    );
    // Operator resume is refused for a cancelled job.
    let (code, body) = f.raw(&resume_bytes(
        "2",
        &json!({"command_id":"r","expected_review_epoch":0,"reason":"x"}).to_string(),
    ));
    assert_eq!(
        (code, body["error"].as_str()),
        (409, Some("recording_cancelled"))
    );
    f.stop();
}

fn wait_deletion(f: &Fixture, id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (_, body) = status(f, id);
        if body["details"]["deletion"]["completion_pending"] == false {
            return body["details"]["deletion"].clone();
        }
        assert!(Instant::now() < deadline, "{id}: {body}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn confirmed_deletion_removes_only_retained_copies_and_keeps_replay() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.start();
    f.write("data", b"abc");
    let delivered = f.input("delete-delivered", json!(["data"]));
    assert_eq!(f.post(&delivered).0, 202);
    wait_manifest(&f, "1");
    // The producer reuses the original name of job 1's file.
    f.write("data", b"producer reuse");
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let (targets, digest) = s
            .deletion_preview(1, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        assert_eq!(targets.len(), 1);
        assert!(matches!(
            s.start_deletion(
                1,
                mover_store::DeletionScope::Source,
                "dashboard-account",
                &"a".repeat(64),
                &digest,
                100
            )
            .unwrap(),
            mover_store::DeletionStart::Started(_)
        ));
    }
    f.start();
    let result = wait_deletion(&f, "1");
    assert_eq!(
        result,
        json!({"completion_pending":false,"deleted_count":1,"failed_count":0})
    );
    // Only the private retained copy is gone.
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer reuse"
    );
    assert_eq!(std::fs::read(f.destination("1", "data")).unwrap(), b"abc");
    assert!(f.destination("1", "COMMITTED.json").exists());
    let after = retention(&f, Some("1")).1;
    assert_eq!(after["details"]["source_reserved_bytes"], "0");
    // Exact replay of the delivered request keeps its original meaning.
    assert_eq!(f.post(&delivered).0, 202);

    // Job 3: unlink happened but the result was recorded as a failure (sync or
    // receipt failed afterwards). Replay still keeps its 202 meaning, and a
    // fresh confirmation durably completes the deletion.
    f.write("third", b"333");
    let third = f.input("delete-uncertain", json!(["third"]));
    assert_eq!(f.post(&third).0, 202);
    wait_manifest(&f, "2");
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let (_, digest) = s
            .deletion_preview(2, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        s.start_deletion(
            2,
            mover_store::DeletionScope::Source,
            "dashboard-account",
            &"c".repeat(64),
            &digest,
            300,
        )
        .unwrap();
        std::fs::remove_file(f.root.join("source/.file-mover/2-0/data")).unwrap();
        s.finish_deletion_target(2, 0, false, Some("discard.sync_area errno=5"), 301)
            .unwrap();
    }
    f.start();
    assert_eq!(
        f.post(&third).0,
        202,
        "released custody is not required for replay"
    );
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let (remaining, digest) = s
            .deletion_preview(2, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        assert_eq!(remaining.len(), 1);
        s.start_deletion(
            2,
            mover_store::DeletionScope::Source,
            "dashboard-account",
            &"d".repeat(64),
            &digest,
            310,
        )
        .unwrap();
    }
    f.start();
    assert_eq!(
        wait_deletion(&f, "2"),
        json!({"completion_pending":false,"deleted_count":1,"failed_count":0})
    );
    assert!(!f.root.join("source/.file-mover/2-0").exists());

    // Job 2 waits for a second file (taken over, never delivered), is cancelled,
    // and its retained copy is swapped: refused, kept, reported.
    f.write("other", b"xyz");
    let cancelled = f.input("delete-cancelled", json!(["other", "never-there"]));
    assert_eq!(f.post(&cancelled).1["error"], "source_file_missing");
    f.stop();
    let copy = f.root.join("source/.file-mover/3-0/data");
    std::fs::remove_file(&copy).unwrap();
    std::fs::write(&copy, b"not the claimed object").unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).unwrap();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(
            s.admin_cancel(3, "dashboard-account", 200).unwrap(),
            mover_store::CancelOutcome::Accepted
        );
        s.settle_cancellations(201, || false, |_| false).unwrap();
        let (_, digest) = s
            .deletion_preview(3, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        s.start_deletion(
            3,
            mover_store::DeletionScope::Source,
            "dashboard-account",
            &"b".repeat(64),
            &digest,
            202,
        )
        .unwrap();
    }
    f.start();
    let result = wait_deletion(&f, "3");
    assert_eq!(
        result,
        json!({"completion_pending":false,"deleted_count":0,"failed_count":1})
    );
    assert_eq!(std::fs::read(&copy).unwrap(), b"not the claimed object");
    f.stop();
}

#[test]
fn partial_destination_files_are_deleted_on_confirmation_and_leftovers_after_delivery() {
    use mover_store::DeleteKind as K;
    let mut f = Fixture::new(300);
    // Both handed off while the destination is not provisioned: delivery waits.
    f.write("alpha", b"abc");
    f.write("beta", b"other");
    f.write("gamma", b"ggg");
    let partial = f.input("destination-partial", json!(["alpha", "beta"]));
    assert_eq!(f.post(&partial).0, 202);
    let retried = f.input("destination-retried", json!(["gamma"]));
    assert_eq!(f.post(&retried).0, 202);
    f.stop();
    provision_destination(&f);
    let db = f.root.join("state/jobs.sqlite");
    {
        let s = mover_store::Store::open(&db).unwrap();
        // As the service does: hold destination custody and pin its observed
        // identity for each job before any destination effect.
        let destination = f.root.join("destination");
        let lock = mover_fs::LocalClaimLock::acquire_destination(
            destination.to_str().unwrap(),
            &destination_binding(),
            None,
        )
        .unwrap();
        let observation = lock
            .destination_authorization()
            .unwrap()
            .observation
            .clone();
        for id in [1, 2] {
            s.pin_destination(id, &destination_binding().encode(), &observation)
                .unwrap();
        }
        // Job 1, with the real effects: file 0 published, file 1 allocated.
        let t0 = mover_fs::prepare_transfer_file(&s, 1, 0).unwrap();
        let t0 = mover_fs::authorize_publication(
            &s,
            &mover_fs::verify_stage(&s, &mover_fs::copy_stage(&s, &t0).unwrap()).unwrap(),
        )
        .unwrap();
        mover_fs::publish_stage(&s, &t0).unwrap();
        mover_fs::prepare_transfer_file(&s, 1, 1).unwrap();
        // Job 2: attempt 1 copied but its receipt lost; attempt 2 allocated.
        let t = mover_fs::prepare_transfer_file(&s, 2, 0).unwrap();
        {
            let ro = mover_store::Store::open_read_only(&db).unwrap();
            assert!(mover_fs::copy_stage(&ro, &t).is_err());
        }
        mover_fs::restart_transfer(&s, &s.transfer(2, 0).unwrap().unwrap()).unwrap();
        // Job 1 is cancelled; its whole selection is confirmed.
        assert_eq!(
            s.admin_cancel(1, "dashboard-account", 100).unwrap(),
            mover_store::CancelOutcome::Accepted
        );
        s.settle_cancellations(101, || false, |_| false).unwrap();
        // "Delete partial destination files": only the destination side.
        let scope = mover_store::DeletionScope::Destination;
        let (targets, digest) = s.deletion_preview(1, scope).unwrap().unwrap();
        assert_eq!(
            targets
                .iter()
                .map(|t| (t.kind, t.file_index, t.attempt))
                .collect::<Vec<_>>(),
            vec![
                (K::DestinationPayload, Some(0), Some(1)),
                (K::DestinationStaging, Some(1), Some(1)),
            ]
        );
        s.start_deletion(1, scope, "dashboard-account", &"a".repeat(64), &digest, 102)
            .unwrap();
        drop(lock);
    }
    let area = f.destination("1", "");
    assert!(area.join("alpha").exists());
    f.start();
    // The running service deletes the cancelled job's destination data and its
    // folder, and delivers job 2 from a later attempt meanwhile.
    assert_eq!(
        wait_deletion(&f, "1"),
        json!({"completion_pending":false,"deleted_count":2,"failed_count":0})
    );
    assert!(!area.exists());
    assert!(f.root.join("destination/.file-mover").exists());
    // The retained source copies belong to the other action: untouched.
    for i in 0..2 {
        assert!(
            f.root
                .join(format!("source/.file-mover/1-{i}/data"))
                .exists()
        );
    }
    assert_eq!(
        retention(&f, Some("1")).1["details"]["destination_reserved_bytes"],
        "0"
    );
    // Job 2: after its successful delivery the service removes the leftover
    // partial attempts by itself, with no confirmation.
    wait_manifest(&f, "2");
    // Recorded results release the reservation: wait until only the
    // published attempt is still reserved, then check the files.
    let deadline = Instant::now() + Duration::from_secs(10);
    while retention(&f, Some("2")).1["details"]["destination_reserved_bytes"] != "3" {
        assert!(
            Instant::now() < deadline,
            "leftover attempts not cleaned up"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let staging = f.destination("2", ".staging");
    assert!(
        !staging.exists()
            || !std::fs::read_dir(&staging).unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".part")),
        "no partial attempt is left"
    );
    assert_eq!(std::fs::read(f.destination("2", "gamma")).unwrap(), b"ggg");
    let manifest = std::fs::read(f.destination("2", "COMMITTED.json")).unwrap();
    assert_eq!(status(&f, "2").1["details"]["deletion"], Value::Null);
    f.stop();
    {
        let s = mover_store::Store::open(&db).unwrap();
        // The service restarted the unfinished attempt into a new one: every
        // attempt below the published one was superseded and cleaned up.
        let published = s.transfer(2, 0).unwrap().unwrap().attempt;
        assert!(published >= 2);
        assert!(s.next_automatic_cleanup().unwrap().is_none());
        let (manual, _) = s
            .deletion_preview(2, mover_store::DeletionScope::Destination)
            .unwrap()
            .unwrap();
        assert!(
            manual.is_empty(),
            "no manual destination action for a delivered job"
        );
    }
    f.start();
    assert_eq!(
        std::fs::read(f.destination("2", "COMMITTED.json")).unwrap(),
        manifest
    );
    // Both completed handoffs keep their original meaning on replay, though
    // their destination leftovers are gone.
    assert_eq!(f.post(&retried).0, 202);
    assert_eq!(f.post(&partial).0, 202);
    f.stop();
}

/// Deliver jobs offline with the real effects, as the service would, but
/// without any source cleanup running (the service is stopped).
fn deliver_offline(f: &Fixture, ids: &[i64]) {
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let destination = f.root.join("destination");
    let lock = mover_fs::LocalClaimLock::acquire_destination(
        destination.to_str().unwrap(),
        &destination_binding(),
        None,
    )
    .unwrap();
    let observation = lock
        .destination_authorization()
        .unwrap()
        .observation
        .clone();
    for &id in ids {
        s.pin_destination(id, &destination_binding().encode(), &observation)
            .unwrap();
        let t = mover_fs::prepare_transfer_file(&s, id, 0).unwrap();
        let t = mover_fs::authorize_publication(
            &s,
            &mover_fs::verify_stage(&s, &mover_fs::copy_stage(&s, &t).unwrap()).unwrap(),
        )
        .unwrap();
        mover_fs::publish_stage(&s, &t).unwrap();
        mover_fs::commit_manifest(&s, id).unwrap();
    }
}

#[test]
fn move_mode_removes_held_copies_only_after_verified_delivery() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_move_mode(true);
    f.start();
    // Job 1, a move: delivered, then its held copy is removed automatically.
    f.write("data", b"abc");
    let moved = f.input("move-1", json!(["data"]));
    assert_eq!(f.post(&moved).0, 202);
    f.write("data", b"producer reuse"); // the sender reuses its released path
    wait_manifest(&f, "1");
    let done = wait_condition(&f, "1", "Committed");
    assert_eq!(done["details"]["files"][0]["phase"], "SourceRemoved");
    assert_eq!(done["details"]["source_cleanup_enabled"], true);
    assert_eq!(done["details"]["source_cleanup"]["removed"], 1);
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"producer reuse",
        "the sender's path is never touched"
    );
    assert_eq!(std::fs::read(f.destination("1", "data")).unwrap(), b"abc");
    assert!(f.destination("1", "COMMITTED.json").exists());
    assert_eq!(
        retention(&f, Some("1")).1["details"]["source_reserved_bytes"],
        "0"
    );
    assert_eq!(f.post(&moved).0, 202, "replay keeps its meaning");

    // Job 2, accepted as a copy: later enabling move mode never converts it.
    f.stop();
    f.set_move_mode(false);
    f.start();
    f.write("copy", b"kept");
    let copied = f.input("move-2", json!(["copy"]));
    assert_eq!(f.post(&copied).0, 202);
    wait_manifest(&f, "2");
    wait_condition(&f, "2", "Committed");
    f.stop();
    f.set_move_mode(true);
    f.start();
    std::thread::sleep(Duration::from_millis(800));
    assert!(f.root.join("source/.file-mover/2-0/data").exists());
    let (_, copy) = status(&f, "2");
    assert_eq!(copy["details"]["condition"], "Committed");
    assert_eq!(copy["details"]["source_cleanup_enabled"], false);
    assert_eq!(copy["details"]["source_cleanup"], Value::Null);

    // Jobs 3-5, moves accepted while the destination is away, then delivered
    // offline so that no cleanup has run yet.
    f.stop();
    std::fs::rename(f.root.join("destination"), f.root.join("destination-away")).unwrap();
    f.start();
    let mut inputs = Vec::new();
    for (n, name) in ["paused", "verify", "interrupted"].into_iter().enumerate() {
        f.write(name, name.as_bytes());
        let input = f.input(&format!("move-{}", n + 3), json!([name]));
        assert_eq!(f.post(&input).0, 202);
        inputs.push(input);
    }
    let (paths, removed): (Vec<_>, Vec<_>) = (3..=5)
        .map(|id| f.recording_directory(&id.to_string()))
        .map(|d| (d.clone(), d))
        .unzip();
    f.stop();
    std::fs::rename(f.root.join("destination-away"), f.root.join("destination")).unwrap();
    deliver_offline(&f, &[3, 4, 5]);
    // Job 4: its delivered file is rewritten in place (same inode).
    let tampered = f.root.join("destination").join(&paths[1]).join("verify");
    std::fs::set_permissions(&tampered, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&tampered, b"VERIFY").unwrap();
    std::fs::set_permissions(&tampered, std::fs::Permissions::from_mode(0o400)).unwrap();
    // Job 5: interrupted after its removal was authorized and applied, before
    // the result was saved.
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        s.authorize_source_cleanup(5, 0, 1).unwrap();
    }
    std::fs::remove_dir_all(f.root.join("source/.file-mover/5-0")).unwrap();
    drop(removed);

    // Move mode off: nothing runs; jobs wait as CleanupPending.
    f.set_move_mode(false);
    f.start();
    std::thread::sleep(Duration::from_millis(800));
    let (_, paused) = status(&f, "3");
    assert_eq!(paused["details"]["condition"], "CleanupPending");
    assert_eq!(paused["details"]["source_cleanup"]["enabled"], false);
    assert!(f.root.join("source/.file-mover/3-0/data").exists());
    // The authorized-but-unrecorded removal keeps its 202 on replay.
    assert_eq!(f.post(&inputs[2]).0, 202);
    f.stop();

    // Move mode on: job 3 completes; job 4 fails verification before any
    // authorization and keeps its copy; job 5 is recorded after the sync.
    f.set_move_mode(true);
    f.start();
    wait_condition(&f, "3", "Committed");
    assert!(!f.root.join("source/.file-mover/3-0").exists());
    wait_condition(&f, "5", "Committed");
    let deadline = Instant::now() + Duration::from_secs(10);
    let failed = loop {
        let (_, body) = status(&f, "4");
        if body["details"]["source_cleanup"]["failed"] == 1 {
            break body;
        }
        assert!(Instant::now() < deadline, "{body}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(failed["details"]["condition"], "CleanupPending");
    assert!(failed["details"]["source_cleanup"]["next_attempt_at"].is_i64());
    assert!(failed["details"]["source_cleanup"]["last_error"].is_string());
    assert_eq!(
        std::fs::read(f.root.join("source/.file-mover/4-0/data")).unwrap(),
        b"verify",
        "a changed delivery never costs the good source copy"
    );
    // Not authorized: replay still validates the intact held copy.
    assert_eq!(f.post(&inputs[1]).0, 202);
    f.stop();
}

/// Wait until a condition on a job's status holds.
fn wait_status(f: &Fixture, id: &str, seconds: u64, ok: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let (_, body) = status(f, id);
        if ok(&body) {
            return body;
        }
        assert!(Instant::now() < deadline, "{id}: {body}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
/// Post, retrying 503 service_busy (back-pressure) like a real sender.
fn post_unbusy(f: &Fixture, body: &Value) -> (u16, Value) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let reply = f.post(body);
        if reply.1["error"] != "service_busy" || Instant::now() >= deadline {
            return reply;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}
fn handed_off(body: &Value) -> bool {
    body["source_paths_released"] == true
}

#[test]
fn late_missing_files_are_claimed_once_stable_without_a_resend() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    // Another job's replays keep the claim thread busy all along.
    f.write("busy", b"busy");
    let busy = f.input("retry-busy", json!(["busy"]));
    assert_eq!(f.post(&busy).0, 202);
    let traffic = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (running, address, bytes) = (traffic.clone(), f.address, post_bytes(&busy));
    let replays = std::thread::spawn(move || {
        let mut n = 0;
        while running.load(std::sync::atomic::Ordering::Relaxed) {
            // 503 service_busy is normal back-pressure (one-slot queue).
            let (code, body) = exchange(address, &bytes);
            assert!(
                code == 202 || body["error"] == "service_busy",
                "{code} {body}"
            );
            n += u32::from(code == 202);
            std::thread::sleep(Duration::from_millis(50));
        }
        n
    });
    // Job 2: "late" is missing at submission; the sender never resends.
    f.write("early", b"early");
    let late = f.input("retry-late", json!(["early", "late"]));
    assert_eq!(post_unbusy(&f, &late).1["error"], "source_file_missing");
    // A growing file is not claimed while it keeps changing.
    let path = f.root.join("source/current/late");
    let writer = {
        let path = path.clone();
        std::thread::spawn(move || {
            use std::io::Write;
            let mut file = std::fs::File::create(&path).unwrap();
            for i in 0..10 {
                file.write_all(format!("chunk {i}\n").as_bytes()).unwrap();
                file.sync_all().unwrap();
                std::thread::sleep(Duration::from_millis(300));
            }
        })
    };
    std::thread::sleep(Duration::from_millis(2000));
    assert!(path.exists(), "claimed while still being written");
    writer.join().unwrap();
    let expected = std::fs::read(&path).unwrap();
    // Stable now: claimed without any resend, then delivered.
    wait_status(&f, "2", 15, handed_off);
    assert!(!path.exists());
    wait_manifest(&f, "2");
    assert_eq!(std::fs::read(f.destination("2", "late")).unwrap(), expected);
    // The sender's later resend gets its normal 202.
    assert_eq!(post_unbusy(&f, &late).0, 202);
    traffic.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(
        replays.join().unwrap() > 20,
        "requests were served throughout"
    );
    f.stop();
}

#[test]
fn retries_respect_deadlines_cancellation_and_reset() {
    let mut f = Fixture::new(3);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    // Job 1: the file never comes in time. The timer persists the block
    // without any request; a file appearing afterwards is not claimed.
    let lost = f.input("retry-deadline", json!(["never"]));
    assert_eq!(f.post(&lost).1["error"], "source_file_missing");
    let blocked = wait_status(&f, "1", 10, |b| {
        b["details"]["missing"][0]["blocked"] == true
    });
    assert_eq!(blocked["details"]["condition"], "ReviewRequired");
    f.write("never", b"too late");
    std::thread::sleep(Duration::from_millis(3000));
    assert!(
        f.root.join("source/current/never").exists(),
        "claimed after the deadline"
    );
    assert_eq!(f.post(&lost).1["error"], "recording_blocked");
    // Job 2: cancellation requested while waiting: never claimed.
    let cancelled = f.input("retry-cancel", json!(["gone"]));
    assert_eq!(f.post(&cancelled).1["error"], "source_file_missing");
    // This synthetic request uses Store offline, never a second live writer.
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        s.admin_cancel(2, "dashboard-account", 1).unwrap();
    }
    f.start();
    f.write("gone", b"cancelled");
    std::thread::sleep(Duration::from_millis(3000));
    assert!(
        f.root.join("source/current/gone").exists(),
        "claimed a cancelled job"
    );
    // Job 1 again: a reviewed reset-missing makes the timer resume.
    let (_, before) = status(&f, "1");
    let reset = json!({"command_id":"retry-reset","expected_missing_review_epoch":before["details"]["missing_review_epoch"],
        "file_id":"0","retry_window_seconds":300,"reason":"File restored; resume"}).to_string();
    assert_eq!(f.raw(&reset_bytes(&reset)).0, 200);
    wait_status(&f, "1", 15, handed_off);
    assert!(!f.root.join("source/current/never").exists());
    assert_eq!(f.post(&lost).0, 202);
    f.stop();
}

/// Real loopback service/claim-thread load, without qualification-only hooks.
mod sustained_sender_load {
    use super::*;
    use load_diagnostics::LoadPhase;
    use std::{
        collections::BTreeSet,
        os::unix::fs::MetadataExt,
        sync::{Arc, atomic::AtomicBool},
    };

    #[derive(Default)]
    struct Counts {
        accepted: u64,
        busy: u64,
        pending: u64,
        limited: u64,
    }
    struct StatusPolls {
        latencies: Vec<Duration>,
        busy: usize,
        unavailable: usize,
    }
    impl StatusPolls {
        fn report(&mut self) {
            assert!(!self.latencies.is_empty(), "status poller did not run");
            self.latencies.sort_unstable();
            eprintln!(
                "SUSTAINED_STATUS_POLL samples={} service_busy={} storage_unavailable={} p50_seconds={:.6} p95_seconds={:.6} p99_seconds={:.6} max_seconds={:.6}",
                self.latencies.len(),
                self.busy,
                self.unavailable,
                percentile(&self.latencies, 50).as_secs_f64(),
                percentile(&self.latencies, 95).as_secs_f64(),
                percentile(&self.latencies, 99).as_secs_f64(),
                self.latencies.last().unwrap().as_secs_f64()
            );
        }
    }
    fn percentile(sorted: &[Duration], percent: usize) -> Duration {
        sorted[(sorted.len() * percent).div_ceil(100).saturating_sub(1)]
    }
    fn poll_status(
        address: SocketAddr,
        id: &str,
        quit: &AtomicBool,
        abort: &AtomicBool,
    ) -> StatusPolls {
        // One bounded client, independent of the monitor/senders. Fifty ms
        // between replies avoids intentionally saturating the reader pool.
        let request = format!("GET /api/v2/jobs/{id} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let mut polls = StatusPolls {
            latencies: Vec::new(),
            busy: 0,
            unavailable: 0,
        };
        while !quit.load(Ordering::Acquire) && !abort.load(Ordering::Relaxed) {
            let started = Instant::now();
            let (code, body) = exchange(address, request.as_bytes());
            let elapsed = started.elapsed();
            assert!(
                polls.latencies.len() < 4096,
                "status latency sample budget exhausted"
            );
            polls.latencies.push(elapsed);
            polls.busy += usize::from(body["error"] == "service_busy");
            polls.unavailable += usize::from(body["error"] == "storage_unavailable");
            if code != 200 || elapsed >= Duration::from_secs(2) {
                polls.report();
                panic!(
                    "ordinary status poll failed: job={id} http={code} elapsed={elapsed:?} body={body}"
                );
            }
            assert_eq!(body["job_id"], id);
            assert_eq!(body["state"], "Committed");
            assert!(handed_off(&body));
            std::thread::sleep(Duration::from_millis(50));
        }
        polls
    }
    #[test]
    fn latency_percentiles_use_nearest_rank() {
        let sorted: Vec<_> = (1..=10).map(Duration::from_millis).collect();
        assert_eq!(percentile(&sorted, 50), Duration::from_millis(5));
        assert_eq!(percentile(&sorted, 95), Duration::from_millis(10));
        assert_eq!(percentile(&sorted, 99), Duration::from_millis(10));
    }
    struct Sender<'a> {
        address: SocketAddr,
        finish_by: Instant,
        abort: &'a AtomicBool,
        finish_load: Option<&'a AtomicBool>,
        jitter: u64,
        last_attempted: bool,
        counts: Counts,
        diagnostics: &'a Arc<load_diagnostics::Diagnostics>,
        clients: &'a producer_clients::Clients,
        confirmation: bool,
    }
    impl Sender<'_> {
        /// Compressed producer retry delays with deterministic per-sender jitter.
        /// An interval ending parks attempted work for post-load completion; it
        /// does not assert fairness of the service's try_send admission race.
        fn ready(&mut self, input: &Value) -> Option<Value> {
            self.diagnostics.request(input);
            let _on_panic = self.diagnostics.on_panic();
            let bytes = post_bytes(input);
            self.last_attempted = false;
            while !self.abort.load(Ordering::Relaxed) {
                if Instant::now() >= self.finish_by
                    || self
                        .finish_load
                        .is_some_and(|done| done.load(Ordering::Acquire))
                {
                    return None;
                }
                let diagnostics = self.diagnostics;
                let clients = self.clients;
                let mut attempt = self.confirmation.then(|| diagnostics.attempt(input));
                let connection =
                    clients.connection(self.confirmation, self.finish_by, self.abort)?;
                if self
                    .finish_load
                    .is_some_and(|done| done.load(Ordering::Acquire))
                {
                    return None;
                }
                self.last_attempted = true;
                if let Some(attempt) = &mut attempt {
                    attempt.sent();
                }
                let (code, body) = exchange(self.address, &bytes);
                if let Some(attempt) = attempt {
                    attempt.complete(code, &body);
                }
                drop(connection); // Never retain a wire slot over retry backoff.

                match (code, body["error"].as_str()) {
                    (202, None) => {
                        assert_accepted(&body, input["recording_id"].as_str().unwrap());
                        assert!(handed_off(&body));
                        self.counts.accepted += 1;
                        return Some(body);
                    }
                    (503, Some("service_busy")) => {
                        assert_producer_error(&body);
                        assert_eq!(body["retryable"], true);
                        self.counts.busy += 1;
                    }
                    (503, Some("handoff_pending")) => {
                        assert_producer_error(&body);
                        assert_eq!(body["retryable"], true);
                        self.counts.pending += 1;
                    }
                    (429, Some("rate_limited")) => {
                        assert_producer_error(&body);
                        assert_eq!(body["retryable"], true);
                        self.counts.limited += 1;
                    }
                    _ => {
                        eprintln!(
                            "SUSTAINED_FAILURE unexpected reply recording_id={} reply_job_id={} http={code} body={body}",
                            input["recording_id"], body["job_id"]
                        );
                        self.diagnostics.report("unexpected sustained-load reply");
                        panic!("unexpected sustained-load reply: {code} {body}");
                    }
                }
                // Keep the exact request/UUID. Jitter avoids synchronized
                // retries while a full claim lane owns the admission slot.
                self.jitter = self
                    .jitter
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1);
                let pause = if code == 429 {
                    Duration::from_secs(1)
                } else {
                    Duration::from_millis(20 + self.jitter % 81)
                };
                std::thread::sleep(
                    pause.min(self.finish_by.saturating_duration_since(Instant::now())),
                );
            }
            None
        }
    }
    /// On a monitoring assertion/panic, stop dispatch and join every scoped
    /// sender before Fixture can stop/remove its service and files.
    struct AbortOnDrop(Arc<AtomicBool>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn timer_retries_do_not_starve_under_sustained_sender_load() {
        const SENDERS: usize = 6;
        const JOBS_PER_SENDER: usize = 4;
        const LATE_JOBS: usize = 4;
        const LATE_FILES: usize = 4;
        const LOAD: Duration = Duration::from_secs(45);
        const CONFIRM_GRACE: Duration = Duration::from_secs(20);
        // Child exchanges dominate throughput: 32 files took 25 s even with
        // no senders on WSL. Check continued claim progress, not a wall-time
        // bound inferred from the retry pass's operation budget. Sixteen late
        // files leave ample completion slack within this load window.
        const CLAIM_STALL: Duration = Duration::from_secs(10);
        let senders = match std::env::var("FILE_MOVER_TEST_SUSTAINED_SENDERS") {
            Err(std::env::VarError::NotPresent) => SENDERS,
            Ok(value) if value == "6" => SENDERS,
            Ok(value) if value == "0" => 0,
            _ => panic!("FILE_MOVER_TEST_SUSTAINED_SENDERS must be 0 (baseline) or 6 (load)"),
        };
        let test_started = Instant::now();
        let mut f = Fixture::new_diagnosed(300, (LATE_JOBS + 1 + SENDERS * JOBS_PER_SENDER) as u64);
        let diagnostics = f.diagnostics.as_ref().unwrap().clone();
        f.stop();
        let logging_level = configure_logging_measurement(&f);
        provision_destination(&f);
        f.set_config("missing_file_settle_seconds", json!(1));
        f.set_config("delivery_concurrency", json!(4));
        // Bound retained work without confusing retention refusal with ingress
        // back-pressure. At the cap, every sender continues seed and own-job replays.
        f.set_config(
            "max_retained_jobs",
            json!(LATE_JOBS + 1 + SENDERS * JOBS_PER_SENDER),
        );
        f.start();
        let seed_name = "load-committed-seed";
        f.write(seed_name, seed_name.as_bytes());
        let seed = f.input(seed_name, json!([seed_name]));
        let seed_reply = post_unbusy(&f, &seed);
        assert_eq!(seed_reply.0, 202, "{:?}", seed_reply.1);
        let seed_id = seed_reply.1["job_id"].as_str().unwrap().to_owned();
        wait_status(&f, &seed_id, 15, |body| body["state"] == "Committed");
        let seed = Arc::new(seed);
        let mut inputs = Vec::new();
        for sender in 0..SENDERS {
            let mut jobs = Vec::new();
            for job in 0..JOBS_PER_SENDER {
                let name = format!("load-new-{sender}-{job}");
                f.write(&name, name.as_bytes());
                jobs.push(f.input(&name, json!([name])));
            }
            inputs.push(jobs);
        }
        // No bulk preparation or seed delivery may age the missing jobs:
        // start traffic directly after their first confirmed missing replies.
        let mut expected = Vec::new();
        let mut first_missing = None;
        for job in 0..LATE_JOBS {
            let names: Vec<_> = (0..LATE_FILES)
                .map(|file| format!("load-late-{job}-{file}"))
                .collect();
            let input = f.input(&format!("load-late-{job}"), json!(names));
            let (code, reply) = post_unbusy(&f, &input);
            assert_eq!(code, 409, "{reply}");
            assert_eq!(reply["error"], "source_file_missing");
            first_missing.get_or_insert_with(Instant::now);
            // Only the committed seed precedes these jobs in this fresh store.
            let id = seed_id.parse::<u64>().unwrap() + job as u64 + 1;
            expected.push((id.to_string(), input));
        }
        let first_missing = first_missing.unwrap();
        let clients = producer_clients::Clients::default();
        let abort = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        let finish_load = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let load_until = started + LOAD;
        let _load_window = diagnostics.load_window(
            started,
            load_until,
            first_missing,
            Duration::from_secs(1),
            logging_level == "off",
        );
        // Handoff must be observed before load_until. Keep producers alive
        // beyond the latest possible confirmation deadline; finish_load ends
        // them once the load window and all confirmations have completed.
        // Each of the four recorders gets its own 20-second re-ask budget.
        // Claim custody checks are serialized even when clients send together;
        // a shared batch deadline would charge later recorders for earlier IO.
        let sender_until = load_until + CONFIRM_GRACE * LATE_JOBS as u32 + Duration::from_secs(5);
        let address = f.address;
        let (
            reports,
            confirmations,
            late_claim,
            late_age,
            health_count,
            health_max,
            mut status_polls,
        ) = std::thread::scope(|scope| {
            let _abort_on_exit = AbortOnDrop(abort.clone());
            let poll_quit = Arc::new(AtomicBool::new(false));
            let _stop_poller = AbortOnDrop(poll_quit.clone());
            let poller = {
                let quit = poll_quit.clone();
                let abort = abort.clone();
                let id = seed_id.clone();
                let diagnostics = diagnostics.clone();
                scope.spawn(move || {
                    let _on_panic = diagnostics.on_panic();
                    poll_status(address, &id, &quit, &abort)
                })
            };
            let mut handles = Vec::new();
            for (sender_index, jobs) in inputs.into_iter().take(senders).enumerate() {
                let (abort, released, seed, seed_id) = (
                    abort.clone(),
                    released.clone(),
                    seed.clone(),
                    seed_id.clone(),
                );
                let diagnostics = diagnostics.clone();
                let finish_load = finish_load.clone();
                let clients = &clients;
                handles.push(scope.spawn(move || {
                    let _on_panic = diagnostics.on_panic();
                    let mut sender = Sender {
                        address,
                        finish_by: sender_until,
                        abort: &abort,
                        finish_load: Some(&finish_load),
                        jitter: sender_index as u64 + 1,
                        last_attempted: false,
                        counts: Counts::default(),
                        diagnostics: &diagnostics,
                        clients,
                        confirmation: false,
                    };
                    let mut jobs = jobs.into_iter();
                    let mut new_jobs = Vec::new();
                    let mut replay_index = 0;
                    // Unlike a Barrier, this also releases already-started
                    // threads if another spawn fails and the scope unwinds.
                    while !released.load(Ordering::Acquire) && !abort.load(Ordering::Relaxed) {
                        std::thread::yield_now();
                    }
                    while Instant::now() < sender_until
                        && !finish_load.load(Ordering::Acquire)
                        && !abort.load(Ordering::Relaxed)
                    {
                        if let Some(input) = jobs.next() {
                            // Record even an attempted request without a 202:
                            // handoff_pending may have admitted/claimed it.
                            new_jobs.push((None, input));
                            let (id, input) = new_jobs.last_mut().unwrap();
                            let Some(reply) = sender.ready(input) else {
                                if !sender.last_attempted {
                                    new_jobs.pop();
                                }
                                break;
                            };
                            *id = Some(reply["job_id"].as_str().unwrap().to_owned());
                            let Some(replay) = sender.ready(input) else {
                                break;
                            };
                            assert_eq!(
                                replay["job_id"].as_str(),
                                id.as_deref(),
                                "new job replay changed identity"
                            );
                        }
                        let Some(replay) = sender.ready(&seed) else {
                            break;
                        };
                        assert_eq!(
                            replay["job_id"], seed_id,
                            "committed replay changed identity"
                        );
                        // Keep claim-thread pressure after the finite new-job
                        // cap without building an unbounded delivery backlog.
                        if !new_jobs.is_empty() {
                            let (id, input) = &new_jobs[replay_index];
                            let id = id
                                .as_ref()
                                .expect("active sender completed its initial handoff");
                            let Some(replay) = sender.ready(input) else {
                                break;
                            };
                            assert_eq!(replay["job_id"], *id, "own job replay changed identity");
                            replay_index = (replay_index + 1) % new_jobs.len();
                        }
                    }
                    (sender.counts, new_jobs)
                }));
            }
            released.store(true, Ordering::Release);
            diagnostics.load_event(LoadPhase::SendersReleased, Instant::now(), None, None);
            let mut confirmation_sender = Sender {
                address,
                finish_by: sender_until,
                abort: &abort,
                finish_load: None,
                jitter: 71,
                last_attempted: false,
                counts: Counts::default(),
                diagnostics: &diagnostics,
                clients: &clients,
                confirmation: true,
            };
            let mut written = None;
            let mut observed = [false; LATE_JOBS];
            let mut late_claim = None;
            let mut late_age = None;
            let mut claimed_files = 0;
            let mut claimed_seen = [[false; LATE_FILES]; LATE_JOBS];
            let mut last_probe_seen = [[None; LATE_FILES]; LATE_JOBS];
            let mut last_claim_progress = None;
            let (mut health_count, mut health_max) = (0_u64, Duration::ZERO);
            let mut next_thread_sample = started;
            let mut next_progress_sample = started;
            while Instant::now() < load_until {
                let capture_progress = Instant::now() >= next_progress_sample;
                if capture_progress {
                    next_progress_sample = Instant::now() + Duration::from_secs(1);
                }
                if Instant::now() >= next_thread_sample {
                    diagnostics.progress_threads(f.child.as_ref().unwrap().id(), started.elapsed());
                    next_thread_sample = Instant::now() + Duration::from_secs(5);
                }
                assert!(!poller.is_finished(), "status poller exited during load");
                assert!(
                    handles.iter().all(|handle| !handle.is_finished()),
                    "sender exited during load"
                );
                assert!(
                    f.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                    "service exited during load"
                );
                if written.is_none() && started.elapsed() >= Duration::from_secs(2) {
                    // Conservative clock: includes writing every late file.
                    written = Some(Instant::now());
                    diagnostics.load_event(LoadPhase::LateWriteStarted, Instant::now(), None, None);
                    for (id, input) in &expected {
                        for (file, name) in input["files"].as_array().unwrap().iter().enumerate() {
                            let name = name.as_str().unwrap();
                            f.write(name, name.as_bytes());
                            diagnostics.load_event(
                                LoadPhase::LateFileWritten,
                                Instant::now(),
                                Some(id.parse().unwrap()),
                                Some(file),
                            );
                        }
                    }
                    diagnostics.load_event(
                        LoadPhase::LateWriteFinished,
                        Instant::now(),
                        None,
                        None,
                    );
                }
                if written.is_some() && late_age.is_none() {
                    let age = first_missing.elapsed();
                    late_age = Some(age);
                }
                if let Some(written) = written {
                    // In this disposable fixture only the claim worker can
                    // remove these freshly written source names. Fail on
                    // lookup errors rather than mistaking them for claims.
                    let mut claimed = 0;
                    for (job, (id, input)) in expected.iter().enumerate() {
                        for (file, name) in input["files"].as_array().unwrap().iter().enumerate() {
                            if !f
                                .root
                                .join("source/current")
                                .join(name.as_str().unwrap())
                                .try_exists()
                                .unwrap()
                            {
                                claimed += 1;
                                if !claimed_seen[job][file] {
                                    claimed_seen[job][file] = true;
                                    diagnostics.load_event(
                                        LoadPhase::SourceClaimObserved,
                                        Instant::now(),
                                        Some(id.parse().unwrap()),
                                        Some(file),
                                    );
                                }
                            }
                        }
                    }
                    if capture_progress || claimed != claimed_files {
                        diagnostics.progress(json!({"kind":"late-claims","load_ms":started.elapsed().as_millis(),
                            "since_written_ms":written.elapsed().as_millis(),"claimed_files":claimed,
                            "observed_handoffs":observed}));
                    }
                    assert!(claimed >= claimed_files, "late claim progress regressed");
                    let last_progress = last_claim_progress.get_or_insert(written);
                    if claimed > claimed_files {
                        claimed_files = claimed;
                        *last_progress = Instant::now();
                    }
                    assert!(
                        claimed_files == LATE_JOBS * LATE_FILES
                            || last_progress.elapsed() < CLAIM_STALL,
                        "late claims stalled for {:?}: {claimed_files}/{} claimed",
                        last_progress.elapsed(),
                        LATE_JOBS * LATE_FILES
                    );
                    for (index, (id, _)) in expected.iter().enumerate() {
                        if !observed[index] {
                            let queried = Instant::now();
                            let (code, body) = status(&f, id);
                            if capture_progress || handed_off(&body) != observed[index] {
                                diagnostics.progress(json!({"kind":"late-status","job":id,"http":code,
                                    "load_ms":started.elapsed().as_millis(),"status_latency_ms":queried.elapsed().as_millis(),
                                    "released":body["source_paths_released"],"state":body["state"],
                                    "condition":body["details"]["condition"],"missing":body["details"]["missing"],
                                    "problem":body["details"]["problem"],
                                    "files":body["details"]["files"].as_array().map(|files|files.iter().take(LATE_FILES).map(|f|
                                        json!({"file_id":f["file_id"],"phase":f["phase"],"attempt":f["attempt"],
                                               "transfer_phase":f["transfer_phase"]})).collect::<Vec<_>>())}));
                            }
                            assert_eq!(code, 200, "{body}");
                            assert_ne!(body["details"]["condition"], "ReviewRequired", "{body}");
                            if let Some(missing) = body["details"]["missing"].as_array() {
                                for row in missing.iter().take(LATE_FILES) {
                                    let file = row["file_id"]
                                        .as_str()
                                        .and_then(|id| id.parse::<usize>().ok());
                                    let Some(file) = file.filter(|i| *i < LATE_FILES) else {
                                        continue;
                                    };
                                    let seen = row["last_seen_at"].as_i64();
                                    if seen != last_probe_seen[index][file] {
                                        last_probe_seen[index][file] = seen;
                                        diagnostics.load_event(
                                            LoadPhase::ProbeStateChangeObserved,
                                            Instant::now(),
                                            Some(id.parse().unwrap()),
                                            Some(file),
                                        );
                                    }
                                }
                            }
                            observed[index] = handed_off(&body);
                            if observed[index] {
                                diagnostics.load_event(
                                    LoadPhase::HandoffObserved,
                                    Instant::now(),
                                    Some(id.parse().unwrap()),
                                    None,
                                );
                            }
                        }
                    }
                    if late_claim.is_none() && observed.iter().all(|ready| *ready) {
                        let handoff_observed = Instant::now();
                        let elapsed = handoff_observed.duration_since(written);
                        assert!(
                            handoff_observed < load_until
                                && handles.iter().all(|handle| !handle.is_finished())
                        );
                        // Prove timer-only handoff BEFORE any late resend: a
                        // producer resend must not be what claims the files.
                        for (_, input) in &expected {
                            for name in input["files"].as_array().unwrap() {
                                assert!(
                                    !f.root
                                        .join("source/current")
                                        .join(name.as_str().unwrap())
                                        .exists()
                                );
                            }
                        }
                        late_claim = Some(elapsed);
                        // These are re-asks by the same six-client producer pool,
                        // not a seventh producer competing outside its full FIFO.
                        // Existing requests finish normally; one released slot is
                        // reserved for confirmations until this batch completes.
                        let _confirmation_clients = clients.confirmations();
                        for (id, input) in &expected {
                            let confirmation_started = Instant::now();
                            let confirmation_until = confirmation_started + CONFIRM_GRACE;
                            confirmation_sender.finish_by = confirmation_until;
                            let reply = confirmation_sender
                                .ready(input)
                                .unwrap_or_else(|| {
                                    panic!(
                                        "late 202 confirmation deadline {confirmation_until:?} expired: \
                                         budget={CONFIRM_GRACE:?} from this recorder's first re-ask \
                                         recording_id={} job={id}",
                                        input["recording_id"]
                                    )
                                });
                            assert_eq!(reply["job_id"], *id, "late replay changed identity");
                            assert!(
                                Instant::now() < confirmation_until
                                    && handles.iter().all(|handle| !handle.is_finished()),
                                "late 202 confirmation recording_id={} job={id} must finish by \
                                 {confirmation_until:?} with all senders still running \
                                 (sender deadline {sender_until:?})",
                                input["recording_id"]
                            );
                        }
                    }
                }
                let health_started = Instant::now();
                let (code, body) = f.raw(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n");
                assert_eq!(code, 200, "health during load: {body}");
                let elapsed = health_started.elapsed();
                health_max = health_max.max(elapsed);
                assert!(
                    elapsed < Duration::from_secs(5),
                    "health stalled for {elapsed:?}"
                );
                health_count += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            diagnostics.load_event(LoadPhase::WindowExit, Instant::now(), None, None);
            if late_claim.is_none() {
                diagnostics.load_event(LoadPhase::NoTimerHandoff, Instant::now(), None, None);
            }
            let late_claim = late_claim.expect("no timer-driven late handoff during load");
            // The load window ends after confirmations, never in their
            // middle. Senders keep applying pressure until finish_load.
            finish_load.store(true, Ordering::Release);
            poll_quit.store(true, Ordering::Release);
            let status_polls = poller.join().expect("status poller failed");
            let reports: Vec<_> = handles
                .into_iter()
                .map(|handle| handle.join().expect("sender failed"))
                .collect();
            (
                reports,
                confirmation_sender.counts,
                late_claim,
                late_age.unwrap(),
                health_count,
                health_max,
                status_polls,
            )
        });
        eprintln!("LOGGING_SUSTAINED level={logging_level}");
        status_polls.report();
        assert_eq!(
            status_polls.busy, 0,
            "ordinary status polling must not saturate the pool"
        );
        assert_eq!(
            status_polls.unavailable, 0,
            "healthy loaded status reads must remain available"
        );
        let load_seconds = started.elapsed().as_secs_f64();
        let mut counts = confirmations;
        let mut initial_202 = 0;
        let drain_started = Instant::now();
        // One post-load budget for resolving every attempted UUID, checking
        // replay identity and waiting for all deliveries to commit.
        let drain_by = drain_started + Duration::from_secs(30);
        let completion_abort = AtomicBool::new(false);
        let mut completion = Sender {
            address,
            finish_by: drain_by,
            abort: &completion_abort,
            finish_load: None,
            jitter: 97,
            last_attempted: false,
            counts: Counts::default(),
            diagnostics: &diagnostics,
            clients: &clients,
            confirmation: false,
        };
        for (sender_counts, jobs) in reports {
            initial_202 += jobs.iter().filter(|(id, _)| id.is_some()).count();
            counts.accepted += sender_counts.accepted;
            counts.busy += sender_counts.busy;
            counts.pending += sender_counts.pending;
            counts.limited += sender_counts.limited;
            for (known_id, input) in jobs {
                let reply = completion
                    .ready(&input)
                    .expect("attempted job did not complete after load stopped");
                let id = reply["job_id"].as_str().unwrap().to_owned();
                if let Some(known_id) = known_id {
                    assert_eq!(id, known_id, "post-load job identity changed");
                }
                let replay = completion
                    .ready(&input)
                    .expect("post-load replay did not finish");
                assert_eq!(replay["job_id"], id, "post-load replay changed identity");
                expected.push((id, input));
            }
        }
        // A final real replay also detects claim-thread panics. There is no
        // per-sender fairness promise while the six producers compete.
        let final_replay = completion
            .ready(&seed)
            .expect("seed replay did not finish after load");
        assert_eq!(final_replay["job_id"], seed_id);
        expected.push((seed_id, (*seed).clone()));
        let mut pending: Vec<_> = expected.iter().map(|(id, _)| id.as_str()).collect();
        while !pending.is_empty() {
            pending.retain(|id| {
                let (code, body) = status(&f, id);
                assert_eq!(code, 200, "{body}");
                assert_ne!(body["details"]["condition"], "ReviewRequired", "{body}");
                body["state"] != "Committed"
            });
            assert!(
                pending.is_empty() || Instant::now() < drain_by,
                "delivery did not commit before shutdown: {pending:?}"
            );
            if !pending.is_empty() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let drain_seconds = drain_started.elapsed().as_secs_f64();
        f.stop();
        let stderr = diagnostics.audit_stderr().unwrap();
        assert!(
            !stderr.contains("panicked") && !stderr.contains("retry pass used"),
            "service stderr: {stderr}"
        );
        let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(store.job_count().unwrap(), expected.len() as u64);
        let mut ids = BTreeSet::new();
        let mut recordings = BTreeSet::new();
        let mut objects = BTreeSet::new();
        for (id, input) in &expected {
            assert!(ids.insert(id.clone()), "duplicate job ID {id}");
            let uuid = input["recording_id"].as_str().unwrap();
            assert!(recordings.insert(uuid), "duplicate recording {uuid}");
            let id: i64 = id.parse().unwrap();
            let snapshot = store.status(id).unwrap().expect("accepted job lost");
            assert_eq!(snapshot.job.recording.submission().submission_id(), uuid);
            assert_eq!(
                snapshot.job.recording.handoff(),
                mover_core::Handoff::Ready202
            );
            assert!(
                snapshot.job.recording.is_committed(),
                "job {id} lost commitment"
            );
            assert!(
                snapshot.missing.is_empty(),
                "job {id} still has missing files"
            );
            assert!(
                snapshot
                    .delivery
                    .as_ref()
                    .is_none_or(|(failures, _, _)| *failures == 0),
                "delivery error for {id}"
            );
            for transfer in snapshot.transfers.iter().flatten() {
                assert_eq!(transfer.attempt, 1, "unexpected delivery retry for {id}");
            }
            for (index, name) in input["files"].as_array().unwrap().iter().enumerate() {
                let name = name.as_str().unwrap();
                let (intent, complete) =
                    store.claim_intent(id, index).unwrap().expect("claim lost");
                assert!(complete, "unfinished claim for {id}/{index}");
                assert!(
                    objects.insert((intent.source.device, intent.source.inode)),
                    "source claimed twice"
                );
                let held = f
                    .root
                    .join("source/.file-mover")
                    .join(&intent.private_name)
                    .join("data");
                assert_eq!(std::fs::read(&held).unwrap(), name.as_bytes());
                assert_eq!(std::fs::metadata(held).unwrap().nlink(), 1);
                assert!(!f.root.join("source/current").join(name).exists());
            }
        }
        let total = counts.accepted + counts.busy + counts.pending + counts.limited;
        eprintln!(
            "SUSTAINED_MISSING_RETRY_DRAIN accepted={} service_busy={} handoff_pending={} rate_limited={}",
            completion.counts.accepted,
            completion.counts.busy,
            completion.counts.pending,
            completion.counts.limited
        );
        eprintln!(
            "SUSTAINED_MISSING_RETRY senders={senders} load_seconds={load_seconds:.3} requests={total} requests_per_second={:.3} initial_202={initial_202} replay_202={} service_busy={} handoff_pending={} rate_limited={} late_files={} late_claim_seconds={:.3} late_age_at_write_seconds={:.3} drain_seconds={drain_seconds:.3} health_checks={health_count} health_max_seconds={:.3} retained_jobs={}",
            total as f64 / load_seconds,
            counts.accepted - initial_202 as u64,
            counts.busy,
            counts.pending,
            counts.limited,
            LATE_JOBS * LATE_FILES,
            late_claim.as_secs_f64(),
            late_age.as_secs_f64(),
            health_max.as_secs_f64(),
            expected.len()
        );
        // 45 s load + up to 20 s confirmation + 30 s drain, with
        // setup/shutdown slack. Ordinary successful runs end much earlier.
        assert!(
            test_started.elapsed() <= Duration::from_secs(110),
            "sustained test exceeded its total budget"
        );
    }
}

#[test]
fn many_waiting_files_are_claimed_across_bounded_passes() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    let names: Vec<String> = (0..64).map(|i| format!("part-{i:02}")).collect();
    let input = f.input("retry-many", json!(names));
    assert_eq!(f.post(&input).1["error"], "source_file_missing");
    for name in &names {
        f.write(name, name.as_bytes());
    }
    wait_status(&f, "1", 180, handed_off);
    for name in &names {
        assert!(!f.root.join("source/current").join(name).exists());
    }
    assert_eq!(f.post(&input).0, 202);
    f.stop();
}

#[test]
fn retry_budgets_ignore_concurrent_confirmed_deletions() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    // Job 1: 32 delivered files. Job 2: 64 files that have not arrived yet.
    let kept: Vec<String> = (0..32).map(|i| format!("kept-{i:02}")).collect();
    for name in &kept {
        f.write(name, name.as_bytes());
    }
    // Large requests are claimed across resends (handoff_pending).
    let delivered = f.input("delete-many", json!(kept));
    let deadline = Instant::now() + Duration::from_secs(60);
    while post_unbusy(&f, &delivered).0 != 202 {
        assert!(Instant::now() < deadline, "job 1 was not handed off");
        std::thread::sleep(Duration::from_millis(100));
    }
    wait_status(&f, "1", 120, |b| b["state"] == "Committed");
    let late: Vec<String> = (0..64).map(|i| format!("late-{i:02}")).collect();
    let waiting = f.input("retry-beside-deletion", json!(late));
    assert_eq!(f.post(&waiting).1["error"], "source_file_missing");
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let (targets, digest) = s
            .deletion_preview(1, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        assert_eq!(targets.len(), 32);
        assert!(matches!(
            s.start_deletion(
                1,
                mover_store::DeletionScope::Source,
                "dashboard-account",
                &"a".repeat(64),
                &digest,
                100
            )
            .unwrap(),
            mover_store::DeletionStart::Started(_)
        ));
    }
    for name in &late {
        f.write(name, name.as_bytes());
    }
    // Deletion children (delivery thread) and retry passes (claim thread) run
    // together; a debug build asserts each pass's own budget.
    f.start();
    let done = wait_status(&f, "1", 120, |b| {
        b["details"]["deletion"]["completion_pending"] == false
    });
    assert_eq!(
        done["details"]["deletion"],
        json!({"completion_pending":false,"deleted_count":32,"failed_count":0})
    );
    wait_status(&f, "2", 180, handed_off);
    assert_eq!(f.post(&waiting).0, 202, "the service is still up");
    f.stop();
}

/// Seed an authorized, applied claim whose receipt was lost: intent recorded,
/// the file moved into private custody, the claim not finished.
fn seed_lost_receipt(f: &Fixture, id: i64, index: usize, name: &str) {
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    let observed = mover_fs::observe_claim(
        id,
        index,
        f.root.join("source").to_str().unwrap(),
        &format!("current/{name}"),
        None,
    )
    .unwrap();
    let allocated = mover_fs::allocate_claim(&observed).unwrap();
    s.begin_claim(&allocated).unwrap();
    mover_fs::apply_claim_effect(&allocated).unwrap();
    assert!(!f.root.join("source/current").join(name).exists());
    assert!(!s.claim_intent(id, index).unwrap().unwrap().1);
}

#[test]
fn retries_recover_authorized_claims_despite_deadline_and_cancellation() {
    let mut f = Fixture::new(3);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    for (n, label) in ["recover-expired", "recover-cancel"]
        .into_iter()
        .enumerate()
    {
        let present = format!("present-{n}");
        f.write(&present, b"present");
        let input = f.input(label, json!([present, format!("late-{n}")]));
        assert_eq!(f.post(&input).1["error"], "source_file_missing");
    }
    f.stop();
    for n in 0..2 {
        f.write(&format!("late-{n}"), b"late");
        seed_lost_receipt(&f, n as i64 + 1, 1, &format!("late-{n}"));
    }
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        // Job 2: cancellation requested. Settlement waits while an authorized
        // claim effect is unreconciled.
        s.admin_cancel(2, "dashboard-account", 1).unwrap();
        assert_eq!(s.settle_cancellations(2, || false, |_| false).unwrap(), 0);
    }
    std::thread::sleep(Duration::from_secs(4)); // Every window has expired.
    f.start();
    // Authorized intents are reconciled although the deadline passed (job 1)
    // and a cancellation is pending (job 2).
    wait_status(&f, "1", 20, handed_off);
    // Job 2: reconciled first, then the cancellation settles.
    let settled = wait_status(&f, "2", 20, |b| b["details"]["condition"] == "Cancelled");
    assert_eq!(settled["details"]["files"][1]["phase"], "Claimed");
    assert!(f.root.join("source/.file-mover/2-1/data").exists());
    f.stop();
}

#[test]
fn retries_keep_the_whole_job_size_policy() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    // Job 1: no expected-size map. Job 2: a map whose size for the claimed
    // file is wrong (accepted while checking is off). Job 3: (below).
    f.write("a1", b"aaa");
    assert_eq!(
        f.post(&f.input("size-nomap", json!(["a1", "b1"]))).1["error"],
        "source_file_missing"
    );
    f.write("a2", b"aaa");
    let wrong = f.input(
        "size-wrong",
        json!([{"name":"a2","size_bytes":9}, {"name":"b2","size_bytes":3}]),
    );
    assert_eq!(f.post(&wrong).1["error"], "source_file_missing");
    f.stop();
    f.set_size_check(true);
    f.start();
    // Job 3: checking on, the missing file's expected size is wrong.
    f.write("a3", b"aaa");
    let late_wrong = f.input(
        "size-late-wrong",
        json!([{"name":"a3","size_bytes":3}, {"name":"b3","size_bytes":5}]),
    );
    assert_eq!(f.post(&late_wrong).1["error"], "source_file_missing");
    for name in ["b1", "b2", "b3"] {
        f.write(name, b"bbb");
    }
    std::thread::sleep(Duration::from_secs(5));
    // The retry refuses exactly where a resend would: none is claimed.
    for name in ["b1", "b2", "b3"] {
        assert!(
            f.root.join("source/current").join(name).exists(),
            "{name} claimed"
        );
    }
    assert_eq!(status(&f, "1").1["details"]["files"][1]["phase"], "Pending");
    f.stop();
}

#[test]
fn recovery_keeps_the_whole_job_size_policy() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    f.start();
    // Job 1: no expected-size map. Job 2: a map whose size for the already
    // claimed file is wrong (accepted while checking was off).
    f.write("p1", b"aaa");
    assert_eq!(
        f.post(&f.input("recover-nomap", json!(["p1", "l1"]))).1["error"],
        "source_file_missing"
    );
    f.write("p2", b"aaa");
    let wrong = f.input(
        "recover-wrong",
        json!([{"name":"p2","size_bytes":9}, {"name":"l2","size_bytes":4}]),
    );
    assert_eq!(f.post(&wrong).1["error"], "source_file_missing");
    f.stop();
    for (id, name) in [(1, "l1"), (2, "l2")] {
        f.write(name, b"late");
        seed_lost_receipt(&f, id, 1, name);
    }
    f.set_size_check(true);
    f.start();
    std::thread::sleep(Duration::from_secs(5));
    // Neither unfinished intent is completed while the policy refuses the job.
    let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    for id in [1, 2] {
        assert!(!s.claim_intent(id, 1).unwrap().unwrap().1, "job {id}");
        assert_eq!(
            status(&f, &id.to_string()).1["source_paths_released"],
            false
        );
    }
    drop(s);
    f.stop();
}

#[test]
fn retry_admission_reads_the_clock_after_a_slow_allocation() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    let mut f = Fixture::new(30);
    f.stop();
    provision_destination(&f);
    f.set_config("missing_file_settle_seconds", json!(1));
    // Arm before creating the missing fact: stop/start must not consume its
    // retry window. Thirty seconds exceeds the unchanged 20 s rendezvous bound.
    // Expiry is still tested during Allocate, not bypassed or clock-overridden.
    let rendezvous = f.root.join("allocate-pause");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "claim_allocate")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    let input = f.input("retry-slow-allocate", json!(["slow"]));
    assert_eq!(f.post(&input).1["error"], "source_file_missing");
    let (_, initial) = status(&f, "1");
    let missing_deadline = initial["details"]["missing"][0]["deadline"]
        .as_i64()
        .unwrap();
    struct Release(PathBuf);
    impl Drop for Release {
        fn drop(&mut self) {
            let _ = std::fs::write(self.0.join("go"), b"");
        }
    }
    let _release = Release(rendezvous.clone());
    f.write("slow", b"slow");
    let until = Instant::now() + Duration::from_secs(20);
    while !rendezvous.join("ready").exists() {
        if Instant::now() >= until {
            let (code, job) = status(&f, "1");
            panic!(
                "retry did not reach Allocate: {} deadline={} blocked={:?}",
                manifest_status_summary(code, &job),
                missing_deadline,
                job["details"]["missing"][0]["blocked"].as_bool()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let unix_now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    assert!(
        unix_now() < missing_deadline,
        "Allocate reached after retry window expired"
    );
    // Keep the child paused across the actual persisted boundary. A stale
    // pre-allocation timestamp would incorrectly admit this claim on release.
    let expiry_wait = Instant::now() + Duration::from_secs(35);
    while unix_now() <= missing_deadline {
        assert!(
            Instant::now() < expiry_wait,
            "wall clock did not reach retry deadline"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(rendezvous.join("go"), b"").unwrap();
    // Admission reads the clock when the intent would be recorded: refused,
    // nothing recorded, the empty allocation released, the block persisted.
    wait_status(&f, "1", 15, |b| {
        b["details"]["missing"][0]["blocked"] == true
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(f.root.join("source/current/slow").exists());
    assert!(
        !f.root.join("source/.file-mover/1-0").exists(),
        "allocation released"
    );
    f.stop();
}

#[test]
fn replay_validation_tolerates_a_deletion_that_starts_mid_check() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.start();
    f.write("data", b"abc");
    let delivered = f.input("delete-mid-replay", json!(["data"]));
    assert_eq!(f.post(&delivered).0, 202);
    wait_manifest(&f, "1");
    f.stop();
    let rendezvous = f.root.join("replay-pause");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    struct Resume(PathBuf);
    impl Drop for Resume {
        fn drop(&mut self) {
            let _ = std::fs::write(self.0.join("go"), b"");
        }
    }
    let _resume = Resume(rendezvous.clone());
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "replay_validate")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    // The replay checks "released" (not yet), then pauses before validating.
    let bytes = post_bytes(&delivered);
    let address = f.address;
    let replay = std::thread::spawn(move || exchange(address, &bytes));
    let until = Instant::now() + Duration::from_secs(10);
    while !rendezvous.join("ready").exists() {
        assert!(Instant::now() < until, "replay did not reach validation");
        std::thread::sleep(Duration::from_millis(10));
    }
    // A confirmed deletion can be scheduled, but its removal must wait for
    // this replay's validation lease. Operator command admission is unchanged.
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let (_, digest) = s
            .deletion_preview(1, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        s.start_deletion(
            1,
            mover_store::DeletionScope::Source,
            "dashboard-account",
            &"a".repeat(64),
            &digest,
            100,
        )
        .unwrap();
    }
    assert!(
        f.root.join("source/.file-mover/1-0/data").exists(),
        "removal overlapped replay"
    );
    std::fs::write(rendezvous.join("go"), b"").unwrap();
    let (code, _) = replay.join().unwrap();
    assert_eq!(code, 202, "replay keeps its original meaning");
    let until = Instant::now() + Duration::from_secs(10);
    while f.root.join("source/.file-mover/1-0").exists() {
        assert!(
            Instant::now() < until,
            "deletion did not run after replay exit"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    f.stop();
}

#[test]
fn retained_copy_deletion_reports_kept_private_folder_without_deleting_extra_file() {
    use std::os::unix::fs::MetadataExt;
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.start();
    f.write("data", b"delivered payload");
    let request = f.input("private-leftover-warning", json!(["data"]));
    assert_eq!(f.post(&request).0, 202);
    wait_manifest(&f, "1");
    f.stop();
    let area = f.root.join("source/.file-mover/1-0");
    let extra = area.join("unmanaged-extra");
    std::fs::write(&extra, b"must stay untouched").unwrap();
    let before = std::fs::metadata(&extra).unwrap();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        let (_, digest) = s
            .deletion_preview(1, mover_store::DeletionScope::Source)
            .unwrap()
            .unwrap();
        assert!(matches!(
            s.start_deletion(
                1,
                mover_store::DeletionScope::Source,
                "dashboard-account",
                &"a".repeat(64),
                &digest,
                100
            )
            .unwrap(),
            mover_store::DeletionStart::Started(_)
        ));
    }
    f.start();
    assert_eq!(
        wait_deletion(&f, "1"),
        json!({"completion_pending":false,"deleted_count":1,"failed_count":0})
    );
    let expected = json!([{"file_id":"0","folder_path":area.to_str().unwrap()}]);
    let (_, body) = status(&f, "1");
    assert_eq!(body["details"]["private_leftovers"], expected);
    assert!(!body.to_string().contains("unmanaged-extra"));
    assert!(!area.join("data").exists());
    assert!(area.is_dir());
    assert_eq!(std::fs::read(&extra).unwrap(), b"must stay untouched");
    let after = std::fs::metadata(&extra).unwrap();
    assert_eq!(
        (after.dev(), after.ino(), after.mode()),
        (before.dev(), before.ino(), before.mode())
    );
    assert_eq!(
        (after.mtime(), after.mtime_nsec()),
        (before.mtime(), before.mtime_nsec())
    );
    assert_eq!(
        std::fs::read(f.destination("1", "data")).unwrap(),
        b"delivered payload"
    );
    // Durable across restart; replay remains the same accepted job.
    f.stop();
    f.start();
    assert_eq!(status(&f, "1").1["details"]["private_leftovers"], expected);
    assert_eq!(f.post(&request).0, 202);
    f.stop();
    {
        let s = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
        assert_eq!(
            s.admin_clear(1, |_| false).unwrap(),
            mover_store::ClearOutcome::Cleared
        );
    }
    // Clearing history forgets the warning; it does not clean unknown files.
    assert!(area.is_dir());
    assert_eq!(std::fs::read(extra).unwrap(), b"must stay untouched");
}

#[derive(Clone, Copy)]
enum AllocationChange {
    Sibling,
    Payload,
    Parent,
    ParentSymlink,
}
fn allocation_pause_change(change: AllocationChange) {
    if !cfg!(feature = "nfs-qualification") {
        eprintln!("SKIP: allocation race requires nfs-qualification pause support");
        return;
    }
    use std::os::unix::fs::{MetadataExt, symlink};
    struct ReleasePause(PathBuf);
    impl Drop for ReleasePause {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, b"");
        }
    }
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.write("data", b"original");
    let input = f.input("allocation-parent-metadata", json!(["data"]));
    let before = std::fs::metadata(f.root.join("source/current/data")).unwrap();
    let rendezvous = f.root.join("allocation-pause");
    std::fs::create_dir(&rendezvous).unwrap();
    std::fs::set_permissions(&rendezvous, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", "claim_allocate")
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &rendezvous);
    f.start_command(command);
    let address = f.address;
    let bytes = post_bytes(&input);
    let reply = std::thread::scope(|scope| {
        let posted = scope.spawn(move || exchange(address, &bytes));
        // Drop runs before scope joins on every panic path; never strand a child.
        let _release = ReleasePause(rendezvous.join("go"));
        let until = Instant::now() + Duration::from_secs(5);
        while !rendezvous.join("ready").exists() {
            assert!(Instant::now() < until, "claim did not reach Allocate");
            std::thread::sleep(Duration::from_millis(10));
        }
        match change {
            AllocationChange::Sibling => f.write("unrelated", b"leave this file alone"),
            AllocationChange::Payload => {
                std::fs::rename(
                    f.root.join("source/current/data"),
                    f.root.join("original-payload"),
                )
                .unwrap();
                f.write("data", b"replacement");
            }
            AllocationChange::Parent | AllocationChange::ParentSymlink => {
                std::fs::rename(f.root.join("source/current"), f.root.join("moved-current"))
                    .unwrap();
                if matches!(change, AllocationChange::ParentSymlink) {
                    symlink(f.root.join("moved-current"), f.root.join("source/current")).unwrap();
                } else {
                    std::fs::create_dir(f.root.join("source/current")).unwrap();
                    std::fs::set_permissions(
                        f.root.join("source/current"),
                        std::fs::Permissions::from_mode(0o700),
                    )
                    .unwrap();
                    // Same source inode/bytes, genuinely different parent inode.
                    std::fs::rename(
                        f.root.join("moved-current/data"),
                        f.root.join("source/current/data"),
                    )
                    .unwrap();
                }
            }
        }
        if !matches!(change, AllocationChange::Payload) {
            let after = std::fs::metadata(f.root.join("source/current/data")).unwrap();
            assert_eq!(
                (
                    before.dev(),
                    before.ino(),
                    before.uid(),
                    before.mode(),
                    before.len(),
                    before.mtime(),
                    before.mtime_nsec(),
                    before.nlink()
                ),
                (
                    after.dev(),
                    after.ino(),
                    after.uid(),
                    after.mode(),
                    after.len(),
                    after.mtime(),
                    after.mtime_nsec(),
                    after.nlink()
                )
            );
        }
        std::fs::write(rendezvous.join("go"), b"").unwrap();
        posted.join().unwrap()
    });
    if matches!(change, AllocationChange::Sibling) {
        assert_eq!(reply.0, 202, "{}", reply.1);
        assert_accepted(&reply.1, input["recording_id"].as_str().unwrap());
        wait_status(&f, "1", 15, |b| b["state"] == "Committed");
        assert_eq!(
            std::fs::read(f.destination("1", "data")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/unrelated")).unwrap(),
            b"leave this file alone"
        );
        f.stop();
        return;
    }
    let changed_payload = matches!(change, AllocationChange::Payload);
    assert_eq!(
        reply.0,
        if changed_payload { 503 } else { 409 },
        "{}",
        reply.1
    );
    assert_eq!(
        reply.1["error"],
        if changed_payload {
            "handoff_pending"
        } else {
            "recording_blocked"
        }
    );
    assert_eq!(reply.1["retryable"], changed_payload);
    assert_eq!(reply.1["source_paths_released"], false);
    assert!(!f.root.join("source/.file-mover/1-0").exists());
    assert!(f.root.join("source/current/data").exists());
    f.stop();
    {
        let store = mover_store::Store::open_read_only(f.root.join("state/jobs.sqlite")).unwrap();
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        let snapshot = store.status(1).unwrap().unwrap();
        assert!(snapshot.missing.is_empty());
        if !matches!(change, AllocationChange::ParentSymlink) {
            assert!(snapshot.problem.is_none());
        }
        assert!(snapshot.transfers.iter().all(Option::is_none));
        assert!(snapshot.manifest_phase.is_none());
    }
    if changed_payload {
        assert_eq!(
            std::fs::read(f.root.join("original-payload")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"replacement"
        );
        // A new stable observation on the identical request needs no reset/resume.
        f.start();
        assert_eq!(f.post(&input).0, 202);
        wait_status(&f, "1", 15, |b| b["state"] == "Committed");
        assert_eq!(
            std::fs::read(f.destination("1", "data")).unwrap(),
            b"replacement"
        );
        assert_eq!(
            std::fs::read(f.root.join("original-payload")).unwrap(),
            b"original"
        );
        f.stop();
    } else {
        assert_eq!(
            std::fs::read(f.root.join("source/current/data")).unwrap(),
            b"original"
        );
    }
}
#[test]
fn claim_allocation_accepts_unrelated_parent_entries_during_the_pause() {
    allocation_pause_change(AllocationChange::Sibling);
}
#[test]
fn claim_allocation_retries_a_changed_payload_without_claiming_it() {
    allocation_pause_change(AllocationChange::Payload);
}
#[test]
fn claim_allocation_refuses_a_replaced_parent_with_the_same_source_inode() {
    allocation_pause_change(AllocationChange::Parent);
}
#[test]
fn claim_allocation_refuses_a_symlinked_parent() {
    allocation_pause_change(AllocationChange::ParentSymlink);
}

#[test]
fn delivery_guard_error_stops_the_daemon_with_nonzero_exit() {
    let mut f = Fixture::new(300);
    // Corrupt only this disposable fixture's guard mode. The delivery loop
    // validates it before effects; this must be an error stop, not clean exit.
    let path = f.root.join("state").join(mover_fs::INSTANCE_LOCK);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
    let until = Instant::now() + Duration::from_secs(15);
    let exit = loop {
        if let Some(exit) = f.child.as_mut().unwrap().try_wait().unwrap() {
            break exit;
        }
        assert!(
            Instant::now() < until,
            "daemon did not stop after guard failure"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut child = f.child.take().unwrap(); // Already reaped; no clean-stop assertion.
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    let _ = child.wait(); // Returns the status already reaped by try_wait.
    assert!(
        stderr.contains("service failure: instance_guard_invalid"),
        "{stderr}"
    );
    assert!(!exit.success(), "error stop exited successfully: {exit}");
    assert_eq!(exit.code(), Some(1), "unexpected daemon exit: {exit}");
}

#[test]
fn systemd_lifecycle_notifies_after_real_service_readiness_and_on_stop() {
    use std::os::unix::net::UnixDatagram;
    let mut f = Fixture::uninitialized(300);
    assert!(
        initialize_source(&f.root.join("config.json"))
            .status
            .success()
    );
    let path = f.root.join("notify.sock");
    let socket = UnixDatagram::bind(&path).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command.env("NOTIFY_SOCKET", &path);
    f.start_command(command);
    let mut bytes = [0; 256];
    let n = socket.recv(&mut bytes).unwrap();
    assert_eq!(&bytes[..n], b"READY=1\nSTATUS=Ready");
    assert_eq!(
        f.raw(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").0,
        200
    );
    let names: Vec<_> = std::fs::read_dir(format!("/proc/{}/task", f.child.as_ref().unwrap().id()))
        .unwrap()
        .filter_map(|entry| std::fs::read_to_string(entry.ok()?.path().join("comm")).ok())
        .collect();
    for name in [
        "mover-local-cla",
        "mover-local-del",
        "mover-status",
        "mover-sqlite",
    ] {
        assert!(
            names.iter().any(|comm| comm.starts_with(name)),
            "READY before {name}: {names:?}"
        );
    }
    f.stop();
    let n = socket.recv(&mut bytes).unwrap();
    assert_eq!(&bytes[..n], b"STOPPING=1\nSTATUS=Stopping");
    assert!(
        path.exists(),
        "notifier removed the borrowed manager socket"
    );
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let error = socket.recv(&mut bytes).unwrap_err();
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
}

#[test]
fn systemd_failed_startup_never_emits_ready() {
    use std::os::unix::net::UnixDatagram;
    let mut f = Fixture::uninitialized(300);
    // Valid config, but an absent fixture-only source fails bootstrap after
    // notifier setup. No real storage or credentials are touched.
    f.set_config("source_root", json!(f.root.join("absent-source")));
    let path = f.root.join("notify.sock");
    let socket = UnixDatagram::bind(&path).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    f.child = Some(
        Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap())
            .env("NOTIFY_SOCKET", &path)
            .arg(f.root.join("config.json"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if f.child.as_mut().unwrap().try_wait().unwrap().is_some() {
            break;
        }
        assert!(Instant::now() < until, "failed startup did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = f.child.take().unwrap().wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Ready on"));
    let mut bytes = [0; 256];
    let n = socket
        .recv(&mut bytes)
        .expect("failed startup omitted STOPPING");
    assert_eq!(
        &bytes[..n],
        b"STOPPING=1\nSTATUS=Stopping after service failure"
    );
    let error = socket
        .recv(&mut bytes)
        .expect_err("failed startup sent duplicate notifications");
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
}

mod systemd_watchdog;

#[test]
fn slow_stop_visibility_normal() {
    let mut deadlines = stop_diagnostics::StopDeadlines::default();
    // Simulated five seconds: no production threshold or wall-clock wait change.
    assert_eq!(
        deadlines.observe(Duration::from_secs(5)),
        stop_diagnostics::StopWait::Slow
    );
    let line = "file-mover-test: slow_stop threshold_s=5 pid=1 elapsed_ms=5000 \
        stop_threads=[] truncated=false vanished=0 errors=0 capture_ms=0 io_pressure=[unavailable]";
    assert!(isolation::slow_stop::valid(line));
    assert!(!isolation::slow_stop::valid(
        &line.replace("unavailable]", "CANARY]")
    ));
    let populated = line.replace(
        "stop_threads=[]",
        "stop_threads=[stop_thread tid=7 \
        comm=[redacted] state=D wchan=jbd2_log_wait_commit]",
    );
    assert!(isolation::slow_stop::valid(&populated));
    assert!(!isolation::slow_stop::valid(
        &populated.replace("state=D", "state=CANARY")
    ));
    isolation::slow_stop::emit(line);
}
#[test]
fn slow_stop_visibility_isolated() {
    if isolation::run("slow_stop_visibility_isolated") {
        return;
    }
    slow_stop_visibility_normal();
}
