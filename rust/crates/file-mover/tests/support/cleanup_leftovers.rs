//! Live automatic move cleanup must propagate a kept-folder warning to status.
use super::*;
use std::os::unix::fs::MetadataExt;

#[test]
fn automatic_move_cleanup_reports_preserved_extra_files_without_retry_or_data_loss() {
    let mut f = Fixture::new(300);
    f.stop();
    f.set_move_mode(true);
    // Destination is still absent: acceptance can finish, but no delivery or
    // automatic cleanup can race fixture preparation.
    f.start();
    f.write("data", b"delivered recording");
    let request = f.input("automatic-leftovers", json!(["data"]));
    assert_eq!(f.post(&request).0, 202);
    f.stop();
    let area = f.root.join("source/.file-mover/1-0");
    assert!(area.join("data").is_file());
    let name = "<img src=x onerror=alert(1)>";
    let extra = area.join(name);
    std::fs::write(&extra, b"unknown bytes must remain").unwrap();
    let before = std::fs::metadata(&extra).unwrap();
    f.write("data", b"next recording at reused producer path");
    provision_destination(&f);
    f.start();
    wait_manifest(&f, "1");
    let done = wait_condition(&f, "1", "Committed");
    let expected = json!([{"file_id":"0","folder_path":area.to_str().unwrap()}]);
    assert_eq!(done["details"]["private_leftovers"], expected);
    assert!(!done.to_string().contains(name));
    assert_eq!(done["details"]["source_cleanup"]["removed"], 1);
    assert_eq!(done["details"]["source_cleanup"]["pending"], 0);
    assert_eq!(done["details"]["source_cleanup"]["failed"], 0);
    assert_eq!(
        done["details"]["source_cleanup"]["next_attempt_at"],
        Value::Null
    );
    assert_eq!(done["details"]["source_cleanup"]["last_error"], Value::Null);
    assert_eq!(done["details"]["files"][0]["phase"], "SourceRemoved");
    assert!(!area.join("data").exists());
    assert!(area.is_dir());
    assert_eq!(std::fs::read(&extra).unwrap(), b"unknown bytes must remain");
    let after = std::fs::metadata(&extra).unwrap();
    assert_eq!(
        (
            after.dev(),
            after.ino(),
            after.mode(),
            after.mtime(),
            after.mtime_nsec(),
        ),
        (
            before.dev(),
            before.ino(),
            before.mode(),
            before.mtime(),
            before.mtime_nsec(),
        )
    );
    assert_eq!(
        std::fs::read(f.root.join("source/current/data")).unwrap(),
        b"next recording at reused producer path"
    );
    assert_eq!(
        std::fs::read(f.destination("1", "data")).unwrap(),
        b"delivered recording"
    );
    assert_eq!(f.post(&request).0, 202);
    f.stop();
    f.start();
    assert_eq!(status(&f, "1").1["details"]["private_leftovers"], expected);
    f.stop();
    // Never open a second writable Store while the daemon owns the database.
    let store = mover_store::Store::open(f.root.join("state/jobs.sqlite")).unwrap();
    assert!(store.next_source_cleanup(i64::MAX, 16).unwrap().is_none());
    assert_eq!(
        store.admin_clear(1, |_| false).unwrap(),
        mover_store::ClearOutcome::Cleared
    );
    drop(store);
    assert_eq!(std::fs::read(extra).unwrap(), b"unknown bytes must remain");
    assert!(area.is_dir(), "history clear must not clean unknown bytes");
}
