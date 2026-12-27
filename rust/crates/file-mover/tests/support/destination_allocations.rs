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
    if worker != coordinator {
        wait_worker_exited(worker);
    }
    std::fs::write(resume.0.join("go"), b"").unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(guard) = mover_fs::InstanceGuard::for_database(
            f.root.join("state/jobs.sqlite").to_str().unwrap(),
        ) {
            // Read-only inspection preserves pending rows before cold reconciliation.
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
    paused_mode(f, point, true)
}
fn paused_mode(f: &mut Fixture, point: &str, legacy: bool) -> Resume {
    let directory = f.root.join("destination-allocation-pause");
    std::fs::create_dir(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
    command
        .env("FILE_MOVER_QUALIFICATION_PAUSE", point)
        .env("FILE_MOVER_QUALIFICATION_RENDEZVOUS", &directory);
    if legacy {
        command.env("FILE_MOVER_QUALIFICATION_ALLOCATION_LEGACY", "1");
    } else {
        command.env_remove("FILE_MOVER_QUALIFICATION_ALLOCATION_LEGACY");
    }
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
            eprintln!("DESTINATION_ALLOCATION_CELL_BEGIN class={class} boundary={boundary}");
            let mut f = Fixture::new(300);
            // This cell joins senders before restart and does not pin its port.
            f.allow_port_retry = true;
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
            let recoverable = !matches!(boundary, "created" | "receipt_before_commit");
            if recoverable {
                f.start();
                wait_manifest(&f, "1");
                assert_eq!(f.post(&input).0, 202);
                f.stop();
            } else {
                claim_allocations::start_fenced(&mut f);
                f.start();
                assert_eq!(
                    f.post(&input).0,
                    202,
                    "established source handoff replays: {point}"
                );
                assert!(!f.destination("1", "COMMITTED.json").exists());
                f.stop();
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
            claim_allocations::start_fenced(&mut f);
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
                claim_allocations::start_fenced(&mut f);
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
            claim_allocations::start_fenced(&mut f);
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
            assert!(opened.unwrap().allocation_fenced(1).unwrap());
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
            let opened = opened.unwrap();
            assert!(opened.allocation_fenced(1).unwrap());
            drop(opened);
            claim_allocations::start_fenced(&mut f);
        } else {
            // Pre-syscall proof works on any filesystem; production ignores
            // both qualification selectors and uses its real local EEXIST.
            drop(opened.unwrap());
        }
    }
}

type TimingCapture = (Vec<Vec<u8>>, bool);
struct DeliveryTimings {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    reader: Option<std::thread::JoinHandle<TimingCapture>>,
}
impl DeliveryTimings {
    fn start(directory: &std::path::Path) -> Self {
        std::fs::create_dir(directory).unwrap();
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.join("events.sock");
        let socket = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let reader = std::thread::spawn(move || {
            let mut rows = Vec::new();
            let mut total = 0;
            let mut lost = false;
            let mut buffer = [0; 2049];
            loop {
                match socket.recv(&mut buffer) {
                    Ok(n) if n <= 2048 && total + n <= 1024 * 1024 => {
                        rows.push(buffer[..n].to_vec());
                        total += n;
                    }
                    Ok(_) => {
                        lost = true;
                        if stopping.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        if stopping.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    Err(_) => {
                        lost = true;
                        break;
                    }
                }
            }
            (rows, lost)
        });
        Self {
            stop,
            reader: Some(reader),
        }
    }
    fn finish(mut self, sample: usize, legacy: bool) {
        self.stop.store(true, Ordering::Release);
        let (rows, lost) = self.reader.take().unwrap().join().unwrap();
        assert!(
            !lost,
            "phase collector error or byte cap; incomplete profile"
        );
        emit_delivery_timings(rows, sample, legacy);
    }
}
impl Drop for DeliveryTimings {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
fn emit_delivery_timings(rows: Vec<Vec<u8>>, sample: usize, legacy: bool) {
    let mut stages = std::collections::BTreeSet::new();
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut sequences = std::collections::BTreeMap::<u64, Vec<u64>>::new();
    for bytes in rows {
        let row: Value = serde_json::from_slice(&bytes).unwrap();
        let fields = row.as_object().unwrap();
        assert_eq!(fields.len(), 10);
        for key in [
            "version",
            "pid",
            "row",
            "role",
            "stage",
            "job",
            "file",
            "allocation",
            "started_unix_us",
            "elapsed_us",
        ] {
            assert!(fields.contains_key(key));
        }
        assert_eq!(row["version"], 1);
        let stage = row["stage"].as_str().unwrap();
        assert!(stage.len() <= 80 && stage.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        assert_ne!(
            stage, "profile_cap",
            "lossy capped profile is not complete evidence"
        );
        assert!(matches!(
            row["role"].as_str(),
            Some("sqlite_owner" | "worker_or_coordinator")
        ));
        assert!(row["pid"].as_u64().unwrap() > 0);
        assert!(row["started_unix_us"].as_u64().unwrap() > 0);
        for key in ["job", "file", "allocation"] {
            assert!(row[key].as_i64().is_some());
        }
        assert!(row["elapsed_us"].is_null() || row["elapsed_us"].as_u64().is_some());
        sequences
            .entry(row["pid"].as_u64().unwrap())
            .or_default()
            .push(row["row"].as_u64().unwrap());
        *counts.entry(stage.to_owned()).or_default() += 1;
        stages.insert(stage.to_owned());
        // All fields validated: only static labels and nonsecret numbers.
        eprintln!("DELIVERY_PHASE sample={sample} {row}");
    }
    for rows in sequences.values_mut() {
        rows.sort_unstable();
        assert!(
            rows.iter()
                .enumerate()
                .all(|(index, row)| *row == index as u64),
            "missing/duplicate telemetry datagrams; profile is incomplete"
        );
    }
    for required in [
        "allocation_create",
        "allocation_object_sync",
        "allocation_parent_sync",
        "allocation_root_sync",
        "payload_copy",
        "payload_verify",
        "payload_publication",
        "manifest_allocate",
        "manifest_publication",
        "manifest_commit_owner",
        "allocation_transfer_attach",
    ] {
        assert!(stages.contains(required), "missing phase {required}");
    }
    if legacy {
        for phase in [
            "allocation_prepare_owner",
            "allocation_receipt_owner",
            "allocation_prepare_ipc",
            "allocation_receipt_ipc",
        ] {
            assert_eq!(counts.get(phase).copied(), Some(7), "{phase}");
        }
    } else {
        for phase in [
            "chain_prepare_owner",
            "chain_prepare_ipc",
            "destination_chain_prepare_before_commit",
            "destination_chain_prepare_after_commit",
            "destination_chain_attach_before_commit",
            "destination_chain_attach_after_commit",
        ] {
            assert_eq!(counts.get(phase).copied(), Some(3), "{phase}");
        }
        for phase in ["chain_receipt_buffer", "chain_receipt_ipc"] {
            assert_eq!(counts.get(phase).copied(), Some(7), "{phase}");
        }
    }
    eprintln!(
        "DELIVERY_COMMIT_BUDGET sample={sample} legacy={legacy} \
        allocation_and_normal_attach_commits={}",
        if legacy { 17 } else { 6 }
    );
}

#[test]
#[ignore = "same-host alone measurement; run once per main/candidate executable"]
fn nested_two_file_delivery_latency() {
    let variant =
        std::env::var("FILE_MOVER_TEST_MEASUREMENT_VARIANT").unwrap_or_else(|_| "candidate".into());
    assert!(matches!(variant.as_str(), "main" | "candidate"));
    let profiling = std::env::var("FILE_MOVER_TEST_DELIVERY_TIMINGS")
        .ok()
        .as_deref()
        == Some("1");
    assert!(
        !profiling || (cfg!(feature = "nfs-qualification") && variant == "candidate"),
        "phase profiling requires matching qualification candidate/harness; main uses timings off"
    );
    let legacy = std::env::var("FILE_MOVER_TEST_DELIVERY_LEGACY")
        .ok()
        .as_deref()
        == Some("1");
    assert!(
        !legacy || (cfg!(feature = "nfs-qualification") && variant == "candidate"),
        "legacy comparison requires matching qualification candidate/harness"
    );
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
        let timing_directory = f.root.join("delivery-timings");
        let collector = profiling.then(|| DeliveryTimings::start(&timing_directory));
        if profiling || legacy {
            let mut command = Command::new(std::env::var("FILE_MOVER_TEST_EXECUTABLE").unwrap());
            if profiling {
                command.env(
                    "FILE_MOVER_QUALIFICATION_DELIVERY_TIMINGS",
                    &timing_directory,
                );
            }
            if legacy {
                command.env("FILE_MOVER_QUALIFICATION_ALLOCATION_LEGACY", "1");
            } else {
                command.env_remove("FILE_MOVER_QUALIFICATION_ALLOCATION_LEGACY");
            }
            f.start_command(command);
        } else {
            f.start();
        }
        f.write("sub/data", b"native statistics");
        f.write("empty", b"");
        let input = f.input(
            "nested-latency",
            json!([
                {"name":"sub/data"}, {"name":"empty", "size_bytes":0}
            ]),
        );
        let unix_us = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_micros()
        };
        let began_unix = profiling.then(unix_us);
        let began = Instant::now();
        assert_eq!(
            space_post_until(&f, &input, 202)["source_paths_released"],
            true
        );
        let accepted = Instant::now();
        let accepted_unix = profiling.then(unix_us);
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
        let committed_unix = profiling.then(unix_us);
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
        if let Some(collector) = collector {
            collector.finish(sample, legacy);
            eprintln!(
                "DELIVERY_WINDOW sample={sample} began_unix_us={} accepted_unix_us={} \
                committed_unix_us={}",
                began_unix.unwrap(),
                accepted_unix.unwrap(),
                committed_unix.unwrap()
            );
        }
        // No path, request IDs, payloads or credentials in measurement output.
        eprintln!(
            "NESTED_DELIVERY variant={variant} sample={sample} legacy={legacy} \
             files=2 nested_dirs=1 admission_and_claim_ms={} post202_to_committed_ms={} \
             total_ms={} status_polls={polls}",
            accepted.duration_since(began).as_millis(),
            committed.duration_since(accepted).as_millis(),
            committed.duration_since(began).as_millis()
        );
    }
}

#[test]
fn destination_batched_chain_crash_cuts_fence_every_unattached_member() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (point, recoverable, created) in [
        ("destination_chain_prepare_before_commit", true, false),
        ("destination_chain_prepare_after_commit", false, false),
        ("destination_chain_prepared", false, false),
        ("directory_allocation_created", false, true),
        ("destination_chain_member_synced", false, true),
        ("layout_staging_allocation_created", false, true),
        ("layout_parent_allocation_created", false, true),
        ("payload_allocation_created", false, true),
        ("destination_chain_attach_before_commit", false, true),
        ("destination_chain_attach_after_commit", true, true),
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("sub/data", b"original nested payload");
        let input = f.input(point, json!(["sub/data"]));
        f.destinations
            .borrow_mut()
            .insert("1".into(), input["recording_id"].as_str().unwrap().into());
        let resume = paused_mode(&mut f, point, false);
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
        f.write("sub/data", b"producer reused name");
        kill_paused(&mut f, &resume, point);
        sender.join().unwrap();
        assert_eq!(
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"original nested payload",
            "{point}"
        );
        assert_eq!(
            std::fs::read(f.root.join("source/current/sub/data")).unwrap(),
            b"producer reused name",
            "{point}"
        );
        assert!(
            !f.destination("1", "sub/data").exists(),
            "copy before attach: {point}"
        );
        assert!(!f.destination("1", "COMMITTED.json").exists());
        if created {
            assert!(f.destination("1", "").is_dir(), "{point}");
        }
        if recoverable {
            f.start();
            wait_manifest(&f, "1");
            assert_eq!(f.post(&input).0, 202);
            f.stop();
        } else {
            assert_chain_inspection(&f, 4);
            claim_allocations::start_fenced(&mut f);
        }
    }
}

#[test]
fn destination_later_file_and_manifest_chain_crashes_preserve_all_custody() {
    if !cfg!(feature = "nfs-qualification") {
        return;
    }
    for (point, manifest, recoverable) in [
        ("layout_file_staging_allocation_prepared", false, false),
        ("layout_file_staging_allocation_created", false, false),
        ("layout_file_staging_allocation_attached", false, true),
        ("manifest_allocation_prepared", true, false),
        ("manifest_allocation_created", true, false),
        ("manifest_allocation_attached", true, true),
    ] {
        let mut f = Fixture::new(300);
        f.stop();
        provision_destination(&f);
        f.write("sub/data", b"original nested payload");
        f.write("empty", b"");
        let input = f.input(point, json!(["sub/data", "empty"]));
        f.destinations
            .borrow_mut()
            .insert("1".into(), input["recording_id"].as_str().unwrap().into());
        let resume = paused_mode(&mut f, point, false);
        let bytes = post_bytes(&input);
        let address = f.address;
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
            std::fs::read(f.root.join("source/.file-mover/1-0/data")).unwrap(),
            b"original nested payload"
        );
        assert_eq!(
            std::fs::metadata(f.root.join("source/.file-mover/1-1/data"))
                .unwrap()
                .len(),
            0
        );
        assert!(!f.destination("1", "COMMITTED.json").exists());
        if manifest {
            assert_eq!(
                std::fs::read(f.destination("1", "sub/data")).unwrap(),
                b"original nested payload"
            );
        } else {
            assert!(!f.destination("1", "empty").exists());
        }
        if recoverable {
            f.start();
            wait_manifest(&f, "1");
            assert_eq!(f.post(&input).0, 202);
            f.stop();
        } else {
            assert_chain_inspection(&f, if manifest { 1 } else { 2 });
            claim_allocations::start_fenced(&mut f);
        }
    }
}

fn assert_chain_inspection(f: &Fixture, expected: usize) {
    let output = allocation_recovery::inspect(f, "0", "1");
    assert!(
        output.status.success(),
        "chain inspection failed: {:?}",
        output.status
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["group_count"], 1);
    assert_eq!(value["member_count"], expected);
    let group = &value["allocations"][0];
    assert_eq!(group["kind"], "Chain");
    assert_eq!(group["phase"], "Prepared");
    assert_eq!(group["positive_receipt"], false);
    assert_eq!(group["members"].as_array().unwrap().len(), expected);
    assert_eq!(value["next_after"], group["last_allocation_id"]);
    let first = group["allocation_id"].as_i64().unwrap();
    if expected > 1 {
        assert!(
            !allocation_recovery::inspect(f, &first.to_string(), "1")
                .status
                .success()
        );
    }
    let after = group["last_allocation_id"].as_i64().unwrap().to_string();
    let next = allocation_recovery::inspect(f, &after, "1");
    assert!(next.status.success());
    let next: Value = serde_json::from_slice(&next.stdout).unwrap();
    assert!(next["allocations"].as_array().unwrap().is_empty());
    assert_eq!(value["read_only"], true);
    assert_eq!(value["payload_filesystem_inspected"], false);
}
