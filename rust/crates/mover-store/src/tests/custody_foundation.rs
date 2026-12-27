//! R04-5a foundation: no quarantine/retirement command is enabled yet.
use super::*;

fn predecessor() -> Fixture {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    store
        .accept(&input("g", "one", "data"), &context())
        .unwrap();
    drop(store);
    Connection::open(f.db())
        .unwrap()
        .execute_batch(include_str!("../../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    f
}

#[test]
fn custody_migration_preserves_rekeyed_facts_and_seeds_exact_active_permits() {
    let f = predecessor();
    let before = f.0.join("schema19.sqlite");
    let state = StateInspection::open(f.db()).unwrap();
    state.snapshot_into(before.to_str().unwrap()).unwrap();
    state.verify_snapshot(&before).unwrap();
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let instance = state.summary().instance_id.clone();
    let result = state.upgrade_custody(f.db(), |_| Ok(())).unwrap();
    assert_eq!(result.schema_version, 20);
    assert_eq!(result.instance_id, instance);
    let c = Connection::open(f.db()).unwrap();
    let old = Connection::open(&before).unwrap();
    inspection::compare_rows(&c, &old, false).unwrap();
    assert_eq!(
        c.query_row("SELECT count(*) FROM active_source_reservations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
    let keys = c
        .prepare(
            "SELECT name FROM pragma_table_info('reservations') \
        WHERE pk>0 ORDER BY pk",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(keys, vec!["job_id", "file_index"]);
    drop(c);
    let store = Store::open(f.db()).unwrap();
    assert!(matches!(
        store.accept(&input("g", "third", "data"), &context()),
        Err(StoreError::SourceReserved)
    ));
}

#[test]
fn custody_migration_cuts_preserve_original_or_complete_new_state() {
    for stage in [
        "before_create",
        "after_create",
        "before_commit",
        "after_commit",
    ] {
        let f = predecessor();
        let c = Connection::open(f.db()).unwrap();
        let before = retained_table_rows(&c);
        drop(c);
        let result = StateInspection::open(f.db())
            .unwrap()
            .upgrade_custody(f.db(), |point| {
                if point == stage {
                    Err(std::io::Error::other("injected custody migration cut"))
                } else {
                    Ok(())
                }
            });
        assert!(
            matches!(result, Err(StoreError::Io(_))),
            "{stage}: {result:?}"
        );
        let c = Connection::open(f.db()).unwrap();
        if stage == "after_commit" {
            assert_eq!(
                StateInspection::open(f.db())
                    .unwrap()
                    .summary()
                    .schema_version,
                20
            );
            assert_eq!(
                c.query_row("SELECT count(*) FROM active_source_reservations", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                2
            );
            assert!(Store::open(f.db()).is_ok());
        } else {
            assert_eq!(retained_table_rows(&c), before, "{stage}");
            assert_eq!(
                StateInspection::open(f.db())
                    .unwrap()
                    .summary()
                    .schema_version,
                19
            );
        }
    }
}

#[test]
fn custody_foundation_detects_missing_mismatched_or_orphan_active_permits() {
    for sql in [
        "DELETE FROM active_source_reservations WHERE file_index=0",
        "UPDATE active_source_reservations SET source_relative_path='current/wrong' \
         WHERE file_index=0",
        "UPDATE active_source_reservations SET job_id=999",
    ] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        s.accept(&input("g", "one", "data"), &context()).unwrap();
        drop(s);
        let c = Connection::open(f.db()).unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        assert!(
            matches!(StateInspection::open(f.db()), Err(StoreError::CorruptState)),
            "{sql}"
        );
        assert!(
            matches!(Store::open(f.db()), Err(StoreError::CorruptState)),
            "{sql}"
        );
    }
}

#[test]
fn custody_backup_verifies_both_rekeyed_facts_and_active_permits() {
    let f = predecessor();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("copy.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    let c = Connection::open(&backup).unwrap();
    c.execute("DELETE FROM active_source_reservations WHERE job_id=1", [])
        .unwrap();
    assert!(matches!(
        inspection::compare_rows(&state.connection, &c, false),
        Err(StoreError::CorruptState)
    ));
    drop(c);
    assert!(state.verify_snapshot(&backup).is_err());
}

#[test]
fn custody_foundation_refuses_future_facts_or_consumed_sequence_before_writes() {
    for sql in [
        "UPDATE custody_resolution_sequence SET next_id=2",
        "INSERT INTO custody_resolution_audit \
         VALUES(1,1,'11111111-1111-4111-8111-111111111111',1,'future')",
        "INSERT INTO custody_resolution_members VALUES(1,0,'allocation:1',1,'future')",
        "INSERT INTO job_quarantines VALUES(1,1,0,NULL,'future')",
        "INSERT INTO quarantine_work_cancellations VALUES(1,1,'future')",
        "INSERT INTO quarantine_claim_fences \
            (job_id,source_scope,fence_key,kind,device,inode,private_name,record) VALUES(1,'scope','inode:1',0,'1','1',NULL,'future')",
        "INSERT INTO source_path_releases \
         VALUES(1,1,'scope','current/data',0,'allocation:1',printf('%064d',1),'future')",
    ] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        s.accept(&input("g", "one", "data"), &context()).unwrap();
        drop(s);
        let c = Connection::open(f.db()).unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        let bytes = std::fs::read(f.db()).unwrap();
        assert!(
            matches!(Store::open(f.db()), Err(StoreError::UnsupportedSchema)),
            "{sql}"
        );
        assert!(
            matches!(
                StateInspection::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ),
            "{sql}"
        );
        assert_eq!(std::fs::read(f.db()).unwrap(), bytes);
    }
}

#[test]
fn custody_migration_refuses_corrupt_predecessor_without_new_tables() {
    let f = predecessor();
    let c = Connection::open(f.db()).unwrap();
    c.execute(
        "UPDATE reservations SET source_relative_path='current/wrong' \
         WHERE file_index=0",
        [],
    )
    .unwrap();
    let before = retained_table_rows(&c);
    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::CorruptState)
    ));
    assert_eq!(retained_table_rows(&c), before);
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='active_source_reservations'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn fresh_claim_requires_its_exact_active_permit_without_changing_preserved_facts() {
    for damage in [
        "DELETE FROM active_source_reservations WHERE job_id=1 AND file_index=0",
        "UPDATE active_source_reservations SET source_relative_path='other/data' \
         WHERE job_id=1 AND file_index=0",
    ] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        let job = s.accept(&input("g", "permit", "data"), &context()).unwrap();
        let intent = intent_for(&job, 0, 7);
        // Simulate release/damage through the owner only; no accepted markers
        // or runtime command is activated by this synthetic fixture.
        s.call(move |db| {
            db.connection.execute_batch(damage)?;
            Ok(())
        })
        .unwrap();
        let before = s
            .call(|db| Ok(retained_table_rows(&db.connection)))
            .unwrap();
        assert!(matches!(
            s.begin_claim(&intent),
            Err(StoreError::SourcePermitMissing)
        ));
        assert_eq!(
            s.call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap(),
            before
        );
        s.call(|db| {
            let claims: i64 = db
                .connection
                .query_row("SELECT count(*) FROM claims", [], |r| r.get(0))?;
            let facts: i64 =
                db.connection
                    .query_row("SELECT count(*) FROM reservations", [], |r| r.get(0))?;
            assert_eq!(claims, 0);
            assert_eq!(facts, 2);
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn completed_claim_replay_needs_no_released_active_permit() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let job = s
        .accept(&input("g", "completed-permit", "data"), &context())
        .unwrap();
    for index in 0..job.recording.submission().files().len() {
        let intent = intent_for(&job, index, if index == 0 { 7 } else { u64::MAX });
        s.begin_claim(&intent).unwrap();
        s.finish_claim(&intent).unwrap();
    }
    s.begin_claim(&intent_for(&job, 0, 7)).unwrap();
}

#[test]
fn cross_job_claim_fences_block_objects_and_names_but_not_local_path_reuse() {
    for resolved in [false, true] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        let old = s
            .accept(&input("g", "old-object", "data"), &context())
            .unwrap();
        super::custody_facts::marker(&s, old.job_id, resolved);
        s.call(|db| {
            db.connection
                .execute("DELETE FROM active_source_reservations", [])?;
            Ok(())
        })
        .unwrap();
        let new = s
            .accept(&input("g", "new-object", "data"), &context())
            .unwrap();
        let intent = intent_for(&new, 0, 7);
        let scope = custody::claim_scope(&intent.root);
        let private = format!(".file-mover/{}", intent.private_name);
        s.call(move |db| {
            db.connection.execute(
                "INSERT INTO quarantine_claim_fences \
            (job_id,source_scope,fence_key,kind,device,inode,private_name,record) VALUES \
                (1,?1,'object',0,'1','2',NULL,'opaque-test')",
                [&scope],
            )?;
            db.connection.execute(
                "INSERT INTO quarantine_claim_fences \
            (job_id,source_scope,fence_key,kind,device,inode,private_name,record) VALUES \
                (1,?1,'private',1,NULL,NULL,?2,'opaque-test')",
                params![scope, private],
            )?;
            Ok(())
        })
        .unwrap();
        let before = s
            .call(|db| Ok(retained_table_rows(&db.connection)))
            .unwrap();
        assert!(matches!(
            s.begin_claim(&intent),
            Err(StoreError::SourceObjectFenced)
        ));
        let mut different = intent.clone();
        different.source.inode = 999;
        assert!(matches!(
            s.begin_claim(&different),
            Err(StoreError::SourceObjectFenced)
        ));
        assert_eq!(
            s.call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap(),
            before
        );
        // Leave only the uncertain old identity: a different object at the same
        // source pathname is permitted; original fact rows remain untouched.
        s.call(|db| {
            db.connection
                .execute("DELETE FROM quarantine_claim_fences WHERE kind=1", [])?;
            Ok(())
        })
        .unwrap();
        s.begin_claim(&different).unwrap();
        assert_eq!(
            s.claim_intent(new.job_id, 0).unwrap(),
            Some((different, false))
        );
    }
}

#[test]
fn birth_time_fence_distinguishes_reuse_and_falls_back_without_evidence() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let job = s
        .accept(&input("g", "birth-fence", "data"), &context())
        .unwrap();
    super::custody_facts::marker(&s, job.job_id, false);
    let intent = intent_for(&job, 0, 7);
    let scope = custody::claim_scope(&intent.root);
    s.call(move |db| {
        db.connection.execute(
            "INSERT INTO quarantine_claim_fences \
            (job_id,source_scope,fence_key,kind,device,inode,record,birth_time) \
            VALUES(1,?1,'object',0,'1','2','opaque-test','100:123')",
            [&scope],
        )?;
        Ok(())
    })
    .unwrap();
    for (birth, blocked) in [
        (Some((100, 123)), true),
        (Some((101, 123)), false),
        (None, true),
    ] {
        let mut source = intent.source.clone();
        source.birth_time = birth;
        let root = intent.root.clone();
        let result = s.call(move |db| {
            custody::require_claim_object(&db.connection, &root, &source, ".file-mover/different")
        });
        if blocked {
            assert!(matches!(result, Err(StoreError::SourceObjectFenced)));
        } else {
            result.unwrap();
        }
    }
    s.call(|db| {
        db.connection
            .execute("UPDATE quarantine_claim_fences SET birth_time=NULL", [])?;
        Ok(())
    })
    .unwrap();
    let mut source = intent.source.clone();
    source.birth_time = Some((101, 123));
    assert!(matches!(
        s.call(move |db| custody::require_claim_object(
            &db.connection,
            &intent.root,
            &source,
            ".file-mover/different"
        )),
        Err(StoreError::SourceObjectFenced)
    ));
}
