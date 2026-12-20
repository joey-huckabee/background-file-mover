//! Migration refusals must preserve committed, uncheckpointed target frames.
use super::*;

fn pending_target(from: i64) -> (Fixture, PathBuf) {
    let f = Fixture::new();
    if from == 11 {
        drop(schema_eleven_fixture(&f.db(), false));
    } else {
        drop(Store::open(f.db()).unwrap());
        Connection::open(f.db())
            .unwrap()
            .execute_batch(include_str!("../../tests/fixtures/schema20_to19.sql"))
            .unwrap();
    }
    let main = std::fs::read(f.db()).unwrap();
    let c = Connection::open(f.db()).unwrap();
    c.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    c.execute_batch("INSERT INTO metadata VALUES('pending-wal','committed')")
        .unwrap();
    drop(c);
    let wal = std::fs::read(f.db().with_file_name("state.sqlite-wal")).unwrap();
    assert!(wal.len() > 32, "must contain committed WAL frames");

    // Use an independently verified inspection copy so no live target reader
    // can accidentally suppress the migration connection's close checkpoint.
    // The changed-target cell also proves refusal preserves an untrusted path.
    let state = StateInspection::open(f.db()).unwrap();
    let snapshot = f.0.join("inspection.sqlite");
    state.snapshot_into(snapshot.to_str().unwrap()).unwrap();
    state.verify_snapshot(&snapshot).unwrap();
    drop(state);
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "control checkpointed early"
    );
    assert!(
        std::fs::read(f.db().with_file_name("state.sqlite-wal")).unwrap() == wal,
        "control changed WAL"
    );
    (f, snapshot)
}

#[test]
fn migration_wal_refusal_and_precommit_cuts_preserve_main_and_frames() {
    for from in [11, 19] {
        for cut in ["schema_refusal", "before_create", "before_commit"] {
            let (f, snapshot) = pending_target(from);
            let state = StateInspection::open_mode(&snapshot, false).unwrap();
            if cut == "schema_refusal" {
                let c = Connection::open(f.db()).unwrap();
                c.set_db_config(
                    rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                    true,
                )
                .unwrap();
                c.execute_batch("CREATE TABLE unexpected_target(value INTEGER)")
                    .unwrap();
            }
            let main = std::fs::read(f.db()).unwrap();
            let wal_path = f.db().with_file_name("state.sqlite-wal");
            let wal = std::fs::read(&wal_path).unwrap();
            let mut reached = false;
            let checkpoint = |point| {
                assert_ne!(
                    cut, "schema_refusal",
                    "changed target must refuse before create"
                );
                if point == cut {
                    reached = true;
                    Err(std::io::Error::other("injected migration WAL cut"))
                } else {
                    Ok(())
                }
            };
            let result = if from == 11 {
                state.migrate_legacy(f.db(), &snapshot, checkpoint)
            } else {
                state.upgrade_custody(f.db(), checkpoint)
            };
            if cut == "schema_refusal" {
                assert!(
                    matches!(result, Err(StoreError::UnsupportedSchema)),
                    "{result:?}"
                );
                assert!(!reached);
            } else {
                let error = result.expect_err("injected migration WAL cut");
                assert!(error.to_string().contains("injected migration WAL cut"));
                assert!(reached, "from={from} cut={cut}");
            }
            assert!(
                std::fs::read(f.db()).unwrap() == main,
                "refusal checkpointed main: from={from} cut={cut}"
            );
            assert!(
                std::fs::read(&wal_path).unwrap() == wal,
                "refusal changed WAL: from={from} cut={cut}"
            );
        }
    }
}

#[test]
fn migration_wal_success_and_postcommit_error_restore_checkpoint_behavior() {
    for from in [11, 19] {
        for report_error in [false, true] {
            let (f, snapshot) = pending_target(from);
            let state = StateInspection::open_mode(&snapshot, false).unwrap();
            let main = std::fs::read(f.db()).unwrap();
            let mut committed = false;
            let checkpoint = |point| {
                if point == "after_commit" {
                    committed = true;
                    if report_error {
                        return Err(std::io::Error::other("injected after COMMIT"));
                    }
                }
                Ok(())
            };
            let result = if from == 11 {
                state.migrate_legacy(f.db(), &snapshot, checkpoint)
            } else {
                state.upgrade_custody(f.db(), checkpoint)
            };
            assert!(committed);
            if report_error {
                assert!(
                    result
                        .expect_err("injected after COMMIT")
                        .to_string()
                        .contains("injected after COMMIT")
                );
            } else {
                assert_eq!(result.unwrap().schema_version, from + 1);
            }
            assert!(
                std::fs::read(f.db()).unwrap() != main,
                "committed close did not checkpoint"
            );
            let state = StateInspection::open(f.db()).unwrap();
            assert_eq!(state.summary().schema_version, from + 1);
            assert_eq!(
                state
                    .connection
                    .query_row(
                        "SELECT value FROM metadata WHERE key='pending-wal'",
                        [],
                        |r| r.get::<_, String>(0)
                    )
                    .unwrap(),
                "committed"
            );
        }
    }
}
