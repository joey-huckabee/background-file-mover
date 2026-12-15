//! Exact disposable coordinator/child death cuts. Production never arms these points.
use super::*;
struct Resume(PathBuf);
impl Drop for Resume {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("go"), b"");
    }
}
fn wait_pause(path: &std::path::Path) {
    let end = Instant::now() + Duration::from_secs(30);
    while !path.join("ready").exists() {
        assert!(
            Instant::now() < end,
            "destination allocation pause not reached"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn kill_paused(f: &mut Fixture, resume: &Resume, point: &str) {
    let coordinator = f.child.as_ref().unwrap().id();
    assert!(
        f.child.as_mut().unwrap().try_wait().unwrap().is_none(),
        "coordinator exited before the armed cut"
    );
    let ready = std::fs::read_to_string(resume.0.join("ready")).unwrap();
    let fields: Vec<_> = ready.split_whitespace().collect();
    assert_eq!(fields[1], point);
    let worker: u32 = fields[0].parse().unwrap();
    if worker != coordinator {
        // The marker is not sufficient authority to signal a PID: require the
        // current child of this owned fixture coordinator, still paused.
        let status = std::fs::read_to_string(format!("/proc/{worker}/status")).unwrap();
        let parent = status
            .lines()
            .find_map(|l| l.strip_prefix("PPid:"))
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_eq!(parent, coordinator);
        assert!(
            Command::new("kill")
                .args(["-KILL", &worker.to_string()])
                .status()
                .unwrap()
                .success()
        );
    }
    let mut child = isolation::OwnedChild::new(f.child.take().unwrap());
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    std::fs::write(resume.0.join("go"), b"").unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(guard) = mover_fs::InstanceGuard::for_database(
            f.root.join("state/jobs.sqlite").to_str().unwrap(),
        ) {
            // Read-only inspection permits pending rows; current startup does not.
            let state =
                mover_store::StateInspection::open(f.root.join("state/jobs.sqlite")).unwrap();
            assert_eq!(state.summary().retained_jobs, 1);
            drop(state);
            drop(guard);
            break;
        }
        assert!(
            Instant::now() < end,
            "allocation worker still owns the old instance"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn paused(f: &mut Fixture, point: &str) -> Resume {
    let directory = f.root.join("destination-allocation-pause");
    std::fs::create_dir(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", point)
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &directory);
    f.start_command(command);
    Resume(directory)
}
#[test]
fn destination_allocation_crash_cells_preserve_custody_and_fence_unattached_objects() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for class in [
        "directory",
        "layout_staging",
        "layout_file_staging",
        "layout_parent",
        "payload",
        "manifest",
    ] {
        for boundary in [
            "prepare_before_commit",
            "prepare_after_commit",
            "prepared",
            "created",
            "receipt_before_commit",
            "receipt_after_commit",
            "receipted",
            "attached",
        ] {
            let point = format!("{class}_allocation_{boundary}");
            let mut f = Fixture::new(300);
            f.stop();
            provision_destination(&f);
            let first = if class == "layout_parent" {
                "nest/deep/data"
            } else {
                "data"
            };
            std::fs::create_dir_all(f.root.join("source/current").join(first).parent().unwrap())
                .unwrap();
            f.write(first, b"owned source payload");
            let multi = class == "layout_file_staging";
            if multi {
                f.write("second", b"second owned payload");
            }
            let resume = paused(&mut f, &point);
            let names = if multi {
                json!([first, "second"])
            } else {
                json!([first])
            };
            let input = f.input(&point, names);
            f.destinations
                .borrow_mut()
                .insert("1".into(), input["recording_id"].as_str().unwrap().into());
            // A writer cut can precede the producer's final status snapshot.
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
                reply
            });
            wait_pause(&resume.0);
            f.write(first, b"producer reused name");
            kill_paused(&mut f, &resume, &point);
            let _ = sender.join().unwrap(); // Coordinator death may cut its reply.
            assert_eq!(
                std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
                b"owned source payload",
                "{point}"
            );
            assert_eq!(
                std::fs::read(f.root.join("source/current").join(first)).unwrap(),
                b"producer reused name",
                "{point}"
            );
            if multi {
                assert_eq!(
                    std::fs::read(f.root.join("source/.file-mover/1-1/data")).unwrap(),
                    b"second owned payload"
                );
            }
            let target = if multi { "second" } else { first };
            let final_name = f.destination("1", target);
            assert!(
                !f.destination("1", "COMMITTED.json").exists(),
                "commitment before allocation attachment: {point}"
            );
            if class == "manifest" {
                assert_eq!(std::fs::read(&final_name).unwrap(), b"owned source payload");
            } else {
                assert!(
                    !final_name.exists(),
                    "payload used before normal receipt: {point}"
                );
            }
            let recoverable = boundary == "attached"
                || (boundary == "prepare_before_commit"
                    && matches!(class, "directory" | "manifest" | "layout_file_staging"));
            if recoverable {
                f.start();
                wait_manifest(&f, "1");
                assert_eq!(f.post(&input).0, 202);
                f.stop();
            } else {
                assert!(
                    refused_start(&f.root.join("config.json"))
                        .contains("AllocationRecoveryRequired"),
                    "{point}"
                );
                let stage = if multi {
                    ".staging/1/1.part"
                } else {
                    ".staging/1.part"
                };
                for file in [
                    f.destination("1", stage),
                    f.destination("1", ".staging/COMMITTED.part"),
                ] {
                    if let Ok(meta) = std::fs::metadata(&file)
                        && (class != "manifest" || file.ends_with("COMMITTED.part"))
                    {
                        assert_eq!(meta.len(), 0, "{point}");
                    }
                }
            }
            eprintln!(
                "DESTINATION_ALLOCATION_CELL class={class} boundary={boundary} \
                recoverable={recoverable}"
            );
        }
    }
}
#[test]
fn destination_allocations_cover_nested_parallel_files_and_restart_replay() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.set_config("delivery_file_concurrency", json!(3));
    for path in ["anchor/data", "shared/deep/one", "shared/deep/two"] {
        std::fs::create_dir_all(f.root.join("source/current").join(path).parent().unwrap())
            .unwrap();
        f.write(path, path.as_bytes());
    }
    f.start();
    let input = f.input(
        "parallel-journal",
        json!(["anchor/data", "shared/deep/one", "shared/deep/two"]),
    );
    assert_eq!(f.post(&input).0, 202);
    wait_manifest(&f, "1");
    f.stop();
    f.start();
    assert_eq!(f.post(&input).0, 202);
    f.stop();
    for path in ["anchor/data", "shared/deep/one", "shared/deep/two"] {
        assert_eq!(
            std::fs::read(f.destination("1", path)).unwrap(),
            path.as_bytes()
        );
    }
}

#[test]
fn destination_sync_failure_fences_without_copy_and_production_ignores_selectors() {
    for class in ["directory", "payload", "manifest"] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("data", b"retained original");
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command.env(
            "FILE_MOVER_QUALIFICATION_DESTINATION_ALLOCATION_SYNC_FAILURE",
            class,
        );
        f.start_command(command);
        assert_eq!(f.post(&f.input(class, json!(["data"]))).0, 202);
        if cfg!(feature = "nfs-qualification") {
            wait_status(&f, "1", 45, |v| {
                v["details"]["condition"] == "ReviewRequired"
            });
            f.stop();
            assert!(
                refused_start(&f.root.join("config.json")).contains("AllocationRecoveryRequired")
            );
            assert!(!f.destination("1", "COMMITTED.json").exists());
            if class == "manifest" {
                assert_eq!(
                    std::fs::read(f.destination("1", "data")).unwrap(),
                    b"retained original"
                );
                assert_eq!(
                    std::fs::metadata(f.destination("1", ".staging/COMMITTED.part"))
                        .unwrap()
                        .len(),
                    0
                );
            } else {
                assert!(!f.destination("1", "data").exists());
            }
        } else {
            wait_manifest(&f, "1");
            f.stop();
        }
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"retained original"
        );
    }
}
#[test]
fn destination_exclusive_creates_never_adopt_or_remove_foreign_objects_or_symlinks() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for class in ["directory", "payload", "manifest"] {
        for symlink in [false, true] {
            let mut f = Fixture::new(300);
            f.stop();
            provision_destination(&f);
            f.write("data", b"retained original");
            let point = format!("{class}_allocation_prepared");
            let resume = paused(&mut f, &point);
            let input = f.input(&point, json!(["data"]));
            f.destinations
                .borrow_mut()
                .insert("1".into(), input["recording_id"].as_str().unwrap().into());
            let bytes = post_bytes(&input);
            let address = f.address;
            let sender = std::thread::spawn(move || exchange(address, &bytes));
            wait_pause(&resume.0);
            let target = if class == "directory" {
                f.root.join("destination").join(f.recording_directory("1"))
            } else {
                f.destination(
                    "1",
                    if class == "payload" {
                        ".staging/1.part"
                    } else {
                        ".staging/COMMITTED.part"
                    },
                )
            };
            let foreign = f.root.join("foreign");
            if class == "directory" {
                std::fs::create_dir(&foreign).unwrap();
                std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o700)).unwrap();
                std::fs::write(foreign.join("unknown"), b"foreign contents").unwrap();
                if !symlink {
                    std::fs::create_dir(&target).unwrap();
                    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700))
                        .unwrap();
                    std::fs::write(target.join("unknown"), b"foreign contents").unwrap();
                }
            } else {
                std::fs::write(&foreign, b"foreign contents").unwrap();
                if !symlink {
                    std::fs::write(&target, b"foreign contents").unwrap();
                }
            }
            if symlink {
                std::os::unix::fs::symlink(&foreign, &target).unwrap();
            }
            std::fs::write(resume.0.join("go"), b"").unwrap();
            let reply = sender.join().unwrap();
            assert_eq!(reply.0, 202);
            wait_status(&f, "1", 45, |v| {
                v["details"]["condition"] == "ReviewRequired"
            });
            f.stop();
            if symlink {
                assert_eq!(std::fs::read_link(&target).unwrap(), foreign);
            }
            let content = if class == "directory" {
                target.join("unknown")
            } else {
                target.clone()
            };
            assert_eq!(std::fs::read(content).unwrap(), b"foreign contents");
            assert_eq!(
                std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
                b"retained original"
            );
            if class == "payload" {
                // Earlier positive layout receipts remain conservatively fenced.
                assert!(
                    refused_start(&f.root.join("config.json"))
                        .contains("AllocationRecoveryRequired")
                );
            } else {
                // Definite EEXIST retired only the failed Prepared row.
                f.start();
                assert_eq!(status(&f, "1").1["details"]["condition"], "ReviewRequired");
                f.stop();
                assert_eq!(
                    std::fs::read(if class == "directory" {
                        target.join("unknown")
                    } else {
                        target.clone()
                    })
                    .unwrap(),
                    b"foreign contents"
                );
            }
        }
    }
}

#[test]
fn destination_changed_parent_refuses_before_creating_in_a_displaced_directory() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for class in ["payload", "manifest"] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("data", b"retained original");
        let point = format!("{class}_allocation_prepared");
        let resume = paused(&mut f, &point);
        let input = f.input(&point, json!(["data"]));
        f.destinations
            .borrow_mut()
            .insert("1".into(), input["recording_id"].as_str().unwrap().into());
        let bytes = post_bytes(&input);
        let address = f.address;
        let sender = std::thread::spawn(move || exchange(address, &bytes));
        wait_pause(&resume.0);
        let staging = f.destination("1", ".staging");
        let displaced = f.destination("1", "displaced-staging");
        std::fs::rename(&staging, &displaced).unwrap();
        std::fs::create_dir(&staging).unwrap();
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(staging.join("foreign"), b"foreign contents").unwrap();
        std::fs::write(resume.0.join("go"), b"").unwrap();
        assert_eq!(sender.join().unwrap().0, 202);
        wait_status(&f, "1", 45, |v| {
            v["details"]["condition"] == "ReviewRequired"
        });
        f.stop();
        let leaf = if class == "payload" {
            "1.part"
        } else {
            "COMMITTED.part"
        };
        assert!(!staging.join(leaf).exists());
        assert!(!displaced.join(leaf).exists());
        assert_eq!(
            std::fs::read(staging.join("foreign")).unwrap(),
            b"foreign contents"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"retained original"
        );
        if class == "payload" {
            assert!(
                refused_start(&f.root.join("config.json")).contains("AllocationRecoveryRequired")
            );
        } else {
            f.start();
            f.stop();
            assert_eq!(
                std::fs::read(staging.join("foreign")).unwrap(),
                b"foreign contents"
            );
        }
    }
}

#[test]
fn definite_recording_collision_retires_no_create_and_reviewed_retry_can_deliver() {
    let mut f = Fixture::new(300);
    f.stop();
    provision_destination(&f);
    f.write("data", b"owned payload");
    let input = f.input("no-create-reviewed-retry", json!(["data"]));
    let collision = f
        .root
        .join("destination")
        .join(input["recording_id"].as_str().unwrap());
    std::fs::create_dir(&collision).unwrap();
    std::fs::set_permissions(&collision, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(collision.join("foreign"), b"preserve foreign").unwrap();
    f.start();
    assert_eq!(f.post(&input).0, 202);
    wait_status(&f, "1", 30, |v| {
        v["details"]["delivery_retry"]["failures"]
            .as_u64()
            .is_some_and(|n| n >= 1)
    });
    f.stop();
    assert_eq!(
        std::fs::read(collision.join("foreign")).unwrap(),
        b"preserve foreign"
    );
    assert!(!collision.join(".staging").exists());
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    while store.status(1).unwrap().unwrap().delivery.unwrap().0 < 3 {
        store.delivery_failed(1, 100).unwrap();
    }
    drop(store);
    // Only this fixture removes its own planted collision, never the service.
    std::fs::remove_file(collision.join("foreign")).unwrap();
    std::fs::remove_dir(&collision).unwrap();
    f.start();
    assert_eq!(status(&f, "1").1["details"]["condition"], "ReviewRequired");
    assert_eq!(resume(&f, "1", &resume_body(0)).0, 200);
    assert_eq!(
        resume(&f, "1", &resume_body(0)).1["details"]["replay"],
        true
    );
    wait_manifest(&f, "1");
    assert_eq!(
        std::fs::read(f.destination("1", "data")).unwrap(),
        b"owned payload"
    );
    f.stop();
}

#[test]
fn destination_no_create_commit_cuts_preserve_foreign_content_and_unknown_outcomes() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (point, retired) in [
        ("destination_allocation_no_create_before_commit", false),
        ("destination_allocation_no_create_after_commit", true),
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("data", b"owned source");
        let input = f.input(point, json!(["data"]));
        let collision = f
            .root
            .join("destination")
            .join(input["recording_id"].as_str().unwrap());
        std::fs::create_dir(&collision).unwrap();
        std::fs::set_permissions(&collision, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(collision.join("foreign"), b"foreign collision").unwrap();
        let resume = paused(&mut f, point);
        let address = f.address;
        let bytes = post_bytes(&input);
        let sender = std::thread::spawn(move || {
            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
            socket.write_all(&bytes).unwrap();
            let _ = socket.take(4096).read_to_end(&mut Vec::new());
        });
        wait_pause(&resume.0);
        kill_paused(&mut f, &resume, point);
        sender.join().unwrap();
        assert_eq!(
            std::fs::read(collision.join("foreign")).unwrap(),
            b"foreign collision"
        );
        assert!(!collision.join(".staging").exists());
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"owned source"
        );
        let opened = mover_store::Store::open(f.root.join("state/jobs.sqlite"));
        if retired {
            drop(opened.unwrap());
        } else {
            assert!(matches!(
                opened,
                Err(mover_store::StoreError::AllocationRecoveryRequired)
            ));
        }
    }
}

#[test]
fn nfs_eexist_policy_fences_but_pre_syscall_no_create_remains_valid() {
    for before_syscall in [false, true] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("data", b"owned source");
        let input = f.input("nfs-eexist-policy", json!(["data"]));
        let collision = f
            .root
            .join("destination")
            .join(input["recording_id"].as_str().unwrap());
        std::fs::create_dir(&collision).unwrap();
        std::fs::set_permissions(&collision, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(collision.join("foreign"), b"preserve foreign").unwrap();
        let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
        command.env("FILE_MOVER_QUALIFICATION_DESTINATION_NFS_EEXIST", "1");
        if before_syscall {
            command.env(
                "FILE_MOVER_QUALIFICATION_EFFECT_FAULT",
                "staging_directory_create",
            );
        }
        f.start_command(command);
        assert_eq!(f.post(&input).0, 202);
        wait_status(&f, "1", 30, |v| {
            v["details"]["delivery_retry"]["failures"]
                .as_u64()
                .is_some_and(|n| n >= 1)
        });
        f.stop();
        assert_eq!(
            std::fs::read(collision.join("foreign")).unwrap(),
            b"preserve foreign"
        );
        assert!(!collision.join(".staging").exists());
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"owned source"
        );
        let opened = mover_store::Store::open(f.root.join("state/jobs.sqlite"));
        if cfg!(feature = "nfs-qualification") && !before_syscall {
            assert!(matches!(
                opened,
                Err(mover_store::StoreError::AllocationRecoveryRequired)
            ));
            assert!(
                refused_start(&f.root.join("config.json")).contains("AllocationRecoveryRequired")
            );
        } else {
            // Pre-syscall proof works on any filesystem; production ignores
            // both qualification selectors and uses its real local EEXIST.
            drop(opened.unwrap());
        }
    }
}

#[test]
#[ignore = "same-host alone measurement; run once per main/candidate executable"]
fn nested_two_file_delivery_latency() {
    let variant =
        std::env::var("FILE_MOVER_TEST_MEASUREMENT_VARIANT").unwrap_or_else(|_| "candidate".into());
    assert!(matches!(variant.as_str(), "main" | "candidate"));
    for sample in 0..3 {
        let mut f = Fixture::new(300);
        f.stop();
        configure_space(
            &f,
            json!({
                "enabled":true, "min_available_bytes":1, "min_available_percent":1,
                "max_sample_age_seconds":30
            }),
        );
        provision_destination(&f);
        f.start();
        f.write("sub/data", b"native statistics");
        f.write("empty", b"");
        let input = f.input(
            "nested-latency",
            json!([
                {"name":"sub/data"}, {"name":"empty", "size_bytes":0}
            ]),
        );
        let began = Instant::now();
        assert_eq!(
            space_post_until(&f, &input, 202)["source_paths_released"],
            true
        );
        let accepted = Instant::now();
        let deadline = accepted + Duration::from_secs(10);
        let mut polls = 0;
        loop {
            let (code, current) = status(&f, "1");
            assert_eq!(code, 200, "nested measurement status request failed");
            polls += 1;
            if current["state"] == "Committed" {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "nested measurement missed unchanged 10 s bound"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let committed = Instant::now();
        assert_eq!(
            std::fs::read(f.destination("1", "sub/data")).unwrap(),
            b"native statistics"
        );
        assert_eq!(
            std::fs::metadata(f.destination("1", "empty"))
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            retention(&f, None).1["details"]["source_reserved_bytes"],
            "17"
        );
        assert_eq!(f.post(&input).0, 202);
        f.stop();
        // No path, request IDs, payloads or credentials in measurement output.
        eprintln!(
            "NESTED_DELIVERY variant={variant} sample={sample} files=2 nested_dirs=1 \
             admission_and_claim_ms={} post202_to_committed_ms={} total_ms={} status_polls={polls}",
            accepted.duration_since(began).as_millis(),
            committed.duration_since(accepted).as_millis(),
            committed.duration_since(began).as_millis()
        );
    }
}
