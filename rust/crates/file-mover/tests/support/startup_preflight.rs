//! Explicit developer-scale measurement, ignored by ordinary gates. Synthetic
//! SQLite rows only; uses the existing Python stdlib fixture builder, not cargo
//! dependencies or operational state. The caller runs with normal gate flags.
use super::*;

#[test]
#[ignore = "startup-scale measurement: 10K256 rows; python3 and audited FILE_MOVER_TEST_EXECUTABLE required"]
fn daemon_preflight_at_ten_thousand_jobs_keeps_corrupt_last_row_refusal() {
    let f = Fixture::uninitialized(300);
    let config_path = f.root.join("config.json");
    let mut json: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    let state = f.root.join("systemd-preflight");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    json["state_database"] = json!(state.join("jobs.sqlite"));
    json["max_retained_jobs"] = json!(10_000);
    std::fs::write(&config_path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(initialize_source(&config_path).status.success());
    let scripts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts");
    let seeded = Command::new("python3").args(["-c", "import json,sys; from pathlib import Path; sys.path.insert(0,sys.argv[1]); from systemd_history import populate; c=json.loads(Path(sys.argv[2]).read_text()); populate(Path(c['state_database']),c)"])
        .arg(&scripts).arg(&config_path).output().unwrap();
    assert!(
        seeded.status.success(),
        "{}",
        String::from_utf8_lossy(&seeded.stderr)
    );
    let config: file_mover::Config = serde_json::from_value(json).unwrap();
    let instance = mover_fs::InstanceGuard::for_database(&config.state_database).unwrap();
    let began = Instant::now();
    file_mover::check_state_compatibility(&config, &instance, false).unwrap();
    eprintln!(
        "DAEMON_PREFLIGHT jobs=10000 files=2560000 elapsed={:?} scope=actual-compatibility-preflight-no-admin-credentials",
        began.elapsed()
    );
    // The guarded offline test owns the state, with no daemon/Store writer.
    // Corrupt the final job only after the successful inspection has closed.
    let damaged = Command::new("python3").args(["-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('UPDATE jobs SET file_count=255 WHERE job_id=10000'); c.commit(); c.close()"])
        .arg(&config.state_database).output().unwrap();
    assert!(
        damaged.status.success(),
        "{}",
        String::from_utf8_lossy(&damaged.stderr)
    );
    let began = Instant::now();
    assert!(
        file_mover::check_state_compatibility(&config, &instance, false).is_err(),
        "last retained row corruption must refuse before bootstrap/READY"
    );
    eprintln!(
        "DAEMON_PREFLIGHT corrupt_last_job_refused={:?}",
        began.elapsed()
    );
    // Instance/epoch exclusion is retained through all SQL closure and teardown.
    drop(instance);
}
