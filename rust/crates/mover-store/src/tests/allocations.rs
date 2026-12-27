//! R04-1 SQL corruption/compatibility fixtures; runtime transitions have separate controls.
use super::*;
use crate::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationReceipt,
    allocation_digest,
};

fn object(inode: u64) -> ObjectIdentity {
    ObjectIdentity {
        birth_time: None,
        device: 1,
        inode,
        uid: 1000,
        size: 0,
        modified_seconds: 1,
        modified_nanos: 0,
        links: 1,
    }
}
fn descriptor(instance: &str, job: i64) -> (AllocationAuthorization, AllocationObservation) {
    (
        AllocationAuthorization {
            instance_id: instance.into(),
            worker_epoch: "epoch".into(),
            binding: "binding".into(),
            scope_pin: "pin".into(),
        },
        AllocationObservation {
            kind: AllocationKind::Claim,
            job_id: job,
            file_index: 0,
            attempt: 0,
            root_path: "/mnt/recordings".into(),
            relative_path: format!(".file-mover/{job}-0"),
            root: object(10),
            parent: object(11),
            namespace: object(12),
            directory_modes: [0o755, 0o755, 0o700],
            source_name: Some("current/data".into()),
            source: Some(object(13)),
            expected_size: None,
            size_policy_enabled: false,
        },
    )
}
fn receipt(auth: &AllocationAuthorization, obs: &AllocationObservation) -> AllocationReceipt {
    AllocationReceipt {
        allocation_id: 1,
        descriptor_sha256: allocation_digest(auth, obs).unwrap(),
        object: object(20),
        mode: 0o700,
        synced: true,
    }
}
fn journal(f: &Fixture) -> (Connection, AllocationAuthorization, AllocationObservation) {
    let store = Store::open(f.db()).unwrap();
    store
        .enroll_source("/mnt/recordings", "binding", "pin")
        .unwrap();
    let job = store
        .accept(&input("g", "alloc", "data"), &context())
        .unwrap();
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    let instance = c
        .query_row(
            "SELECT value FROM metadata WHERE key='instance_id'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap();
    let (auth, obs) = descriptor(&instance, job.job_id);
    c.execute(
        "INSERT INTO allocation_intents VALUES(1,?1,0,0,0,?2,?3,?4,?5,0,NULL)",
        params![
            job.job_id,
            obs.root_path,
            obs.relative_path,
            auth.encode().unwrap(),
            obs.encode().unwrap()
        ],
    )
    .unwrap();
    c.execute("UPDATE allocation_sequence SET next_id=2", [])
        .unwrap();
    (c, auth, obs)
}
fn corrupt(f: &Fixture) {
    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::CorruptState)
    ));
}

#[test]
fn allocation_codecs_are_canonical_bounded_and_bind_every_field() {
    let (auth, obs) = descriptor(&"a".repeat(32), 1);
    assert_eq!(
        AllocationAuthorization::decode(&auth.encode().unwrap()).unwrap(),
        auth
    );
    let mut seen = std::collections::BTreeSet::new();
    for kind in [
        AllocationKind::Claim,
        AllocationKind::Directory,
        AllocationKind::Payload,
        AllocationKind::Manifest,
    ] {
        let mut o = obs.clone();
        o.kind = kind;
        if kind != AllocationKind::Claim {
            o.source = None;
            o.source_name = None;
        }
        if matches!(kind, AllocationKind::Directory | AllocationKind::Manifest) {
            o.file_index = -1;
        }
        if matches!(kind, AllocationKind::Payload | AllocationKind::Manifest) {
            o.attempt = 1;
        }
        assert_eq!(
            AllocationObservation::decode(&o.encode().unwrap()).unwrap(),
            o
        );
        assert!(seen.insert(allocation_digest(&auth, &o).unwrap()));
    }
    let r = receipt(&auth, &obs);
    assert_eq!(AllocationReceipt::decode(&r.encode().unwrap()).unwrap(), r);
    let encoded = obs.encode().unwrap();
    for bad in [
        encoded.clone() + "x",
        encoded.replacen("O1;", "O2;", 1),
        encoded.replacen("O1;1:0", "O1;01:0", 1),
        "O1;1:é".into(),
        "x".repeat(65537),
    ] {
        assert!(matches!(
            AllocationObservation::decode(&bad),
            Err(StoreError::CorruptState)
        ));
    }
    let mut o = obs.clone();
    o.relative_path = "../escape".into();
    assert!(o.encode().is_err());
    o = obs.clone();
    o.source.as_mut().unwrap().links = 2;
    assert!(o.encode().is_err());
    o = obs.clone();
    o.directory_modes[2] = 0o755;
    assert!(o.encode().is_err());
    o = obs.clone();
    o.size_policy_enabled = true;
    o.expected_size = Some(1);
    assert!(o.encode().is_err());
    let mut bad = r.clone();
    bad.synced = false; // Create succeeded but fsync failed: no positive receipt.
    assert!(bad.encode().is_err());
    bad = r;
    bad.mode = 0o666;
    assert!(bad.encode().is_err());
    let mut altered = obs;
    altered.size_policy_enabled = true;
    assert_ne!(
        allocation_digest(&auth, &altered).unwrap(),
        allocation_digest(&auth, &descriptor(&auth.instance_id, 1).1).unwrap()
    );
}

#[test]
fn allocation_legacy_api_stays_unjournaled_and_pending_metadata_is_not_effect_permission() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let job = store
        .accept(&input("g", "ordinary", "data"), &context())
        .unwrap();
    let intent = intent_for(&job, 0, 7);
    store.begin_claim(&intent).unwrap();
    store.finish_claim(&intent).unwrap();
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    assert_eq!(
        c.query_row("SELECT count(*) FROM allocation_intents", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        c.query_row("SELECT next_id FROM allocation_sequence", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(c);
    drop(Store::open(f.db()).unwrap());

    let f = Fixture::new();
    let (c, _, _) = journal(&f);
    drop(c);
    assert_eq!(
        StateInspection::open(f.db())
            .unwrap()
            .summary()
            .schema_version,
        SCHEMA_VERSION
    );
    let store = Store::open(f.db()).unwrap();
    assert!(store.has_pending_allocations().unwrap());
    assert!(matches!(
        store.get_for_effect(1),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    drop(store);
    drop(StateInspection::open_current_with(f.db(), |_, _, _, _| Ok(())).unwrap());
    drop(Store::open_read_only(f.db()).unwrap());
}

#[test]
fn allocation_last_row_corruption_and_sequence_regression_refuse() {
    for sql in [
        "UPDATE allocation_sequence SET next_id=1",
        "DELETE FROM allocation_sequence",
        "UPDATE allocation_intents SET authorization='A9;'",
        "UPDATE allocation_intents SET relative_path='.file-mover/foreign'",
        "UPDATE allocation_intents SET job_id=999",
        "UPDATE allocation_intents SET observation='O2;'",
    ] {
        let f = Fixture::new();
        let (c, _, _) = journal(&f);
        // Deliberately bypass FK enforcement to exercise the persisted-state
        // validator, including its foreign_key_check on the dangling-job case.
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        corrupt(&f);
    }
    let f = Fixture::new();
    let (c, auth, mut obs) = journal(&f);
    obs.file_index = 1;
    obs.relative_path = format!(".file-mover/{}-1", obs.job_id);
    obs.source_name = Some("current/telemetry/events".into());
    obs.expected_size = Some(u64::MAX);
    c.execute(
        "INSERT INTO allocation_intents VALUES(2,?1,0,1,0,?2,?3,?4,?5,0,NULL)",
        params![
            obs.job_id,
            obs.root_path,
            obs.relative_path,
            auth.encode().unwrap(),
            obs.encode().unwrap()
        ],
    )
    .unwrap();
    c.execute("UPDATE allocation_sequence SET next_id=3", [])
        .unwrap();
    crate::allocations::validate(&c, &auth.instance_id).unwrap();
    c.execute(
        "UPDATE allocation_intents SET observation='O9;' WHERE allocation_id=2",
        [],
    )
    .unwrap();
    drop(c);
    corrupt(&f);
}

#[test]
fn allocation_receipts_require_exact_authority_and_normal_attachment() {
    let f = Fixture::new();
    let (c, auth, obs) = journal(&f);
    let r = receipt(&auth, &obs);
    for phase in [1, 3] {
        // Receipted and Retiring retain the exact synced receipt.
        c.execute(
            "UPDATE allocation_intents SET phase=?1,receipt=?2",
            params![phase, r.encode().unwrap()],
        )
        .unwrap();
        crate::allocations::validate(&c, &auth.instance_id).unwrap();
    }
    c.execute("UPDATE allocation_intents SET phase=2", [])
        .unwrap();
    assert!(matches!(
        crate::allocations::validate(&c, &auth.instance_id),
        Err(StoreError::CorruptState)
    )); // No normal claim yet.
    c.execute("UPDATE allocation_intents SET phase=1", [])
        .unwrap();
    for field in 0..4 {
        let mut wrong = r.clone();
        match field {
            0 => wrong.allocation_id = 2,
            1 => wrong.descriptor_sha256 = "0".repeat(64),
            2 => wrong.object.uid += 1,
            _ => wrong.mode = 0o600,
        }
        c.execute(
            "UPDATE allocation_intents SET receipt=?1",
            [wrong.encode().unwrap()],
        )
        .unwrap();
        assert!(matches!(
            crate::allocations::validate(&c, &auth.instance_id),
            Err(StoreError::CorruptState)
        ));
    }
    c.execute(
        "UPDATE allocation_intents SET receipt=?1",
        [r.encode().unwrap()],
    )
    .unwrap();
    drop(c);
    let snapshot = f.0.join("journal-backup.sqlite");
    let inspection = StateInspection::open(f.db()).unwrap();
    inspection
        .snapshot_into(snapshot.to_str().unwrap())
        .unwrap();
    inspection.verify_snapshot(&snapshot).unwrap();
    let b = Connection::open(&snapshot).unwrap();
    b.execute("UPDATE allocation_sequence SET next_id=99", [])
        .unwrap();
    drop(b);
    assert!(inspection.verify_snapshot(&snapshot).is_err());
}

fn schema_eighteen(f: &Fixture) {
    let store = Store::open(f.db()).unwrap();
    ready_job(&store);
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents; DROP TABLE allocation_sequence;",
        "PRAGMA user_version=18;"
    ))
    .unwrap();
    validate_schema_for(&c, 18).unwrap();
}

#[test]
fn allocation_migration_preserves_custody_snapshot_and_refuses_normal_old_startup() {
    let f = Fixture::new();
    schema_eighteen(&f);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    let instance = state.summary().instance_id.clone();
    let before = retained_table_rows(&state.connection);
    let job_sequence: i64 = state
        .connection
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let snapshot = f.0.join("before.sqlite");
    state.snapshot_into(snapshot.to_str().unwrap()).unwrap();
    state.verify_snapshot(&snapshot).unwrap();
    let summary = state.upgrade_allocations(f.db(), |_| Ok(())).unwrap();
    assert_eq!(summary.schema_version, 19);
    assert_eq!(summary.instance_id, instance);
    let c = Connection::open(f.db()).unwrap();
    assert_eq!(
        c.query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        job_sequence
    );
    let old = Connection::open(&snapshot).unwrap();
    inspection::compare_rows(&c, &old, false).unwrap();
    c.execute("UPDATE allocation_sequence SET next_id=2", [])
        .unwrap();
    assert!(inspection::compare_rows(&c, &old, false).is_err());
    c.execute("UPDATE allocation_sequence SET next_id=1", [])
        .unwrap();
    let mut after = retained_table_rows(&c);
    after.retain(|name, _| !name.starts_with("allocation_"));
    assert_eq!(before, after);
    // A schema-18 reference rejects the new definitions. Exact old artifact
    // refusal is qualification work; this is not an executed predecessor binary.
    assert!(validate_schema_for(&c, 18).is_err());
    drop(c);
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    let store = Store::open(f.db()).unwrap();
    assert_eq!(
        store.get(1).unwrap().unwrap().recording.handoff(),
        Handoff::Ready202
    );
}

#[test]
fn allocation_migration_rollback_and_commit_ack_loss_are_unambiguous() {
    for point in [
        "before_create",
        "after_create",
        "before_commit",
        "after_commit",
    ] {
        let f = Fixture::new();
        schema_eighteen(&f);
        let state = StateInspection::open(f.db()).unwrap();
        let error = state
            .upgrade_allocations(f.db(), |stage| {
                if stage == point {
                    Err(std::io::Error::other("injected allocation migration"))
                } else {
                    Ok(())
                }
            })
            .expect_err("injected migration failure");
        assert!(error.to_string().contains("injected allocation migration"));
        let state = StateInspection::open(f.db()).unwrap();
        assert_eq!(
            state.summary().schema_version,
            if point == "after_commit" { 19 } else { 18 }
        );
        let c = Connection::open(f.db()).unwrap();
        let count: i64 = c
            .query_row(
                concat!(
                    "SELECT count(*) FROM sqlite_schema WHERE type='table' ",
                    "AND name LIKE 'allocation_%'"
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, if point == "after_commit" { 2 } else { 0 });
    }
}

#[test]
fn allocation_attached_claim_allows_recorded_metadata_change_not_inode_change() {
    let f = Fixture::new();
    let (c, auth, obs) = journal(&f);
    let r = receipt(&auth, &obs);
    let mut area = r.object.clone();
    area.modified_seconds += 1; // Linking the source legitimately changes the directory.
    c.execute(
        "INSERT INTO claims VALUES(?1,0,?2,'current/data',?3,?4,?5,?6,?7,0)",
        params![
            obs.job_id,
            obs.root_path,
            format!("{}-0", obs.job_id),
            obs.root.encode(),
            obs.parent.encode(),
            area.encode(),
            obs.source.as_ref().unwrap().encode()
        ],
    )
    .unwrap();
    c.execute(
        "UPDATE allocation_intents SET phase=2,receipt=?1",
        [r.encode().unwrap()],
    )
    .unwrap();
    crate::allocations::validate(&c, &auth.instance_id).unwrap();
    for phase in [1, 3] {
        c.execute("UPDATE allocation_intents SET phase=?1", [phase])
            .unwrap();
        assert!(matches!(
            crate::allocations::validate(&c, &auth.instance_id),
            Err(StoreError::CorruptState)
        ));
    }
    c.execute("UPDATE allocation_intents SET phase=2", [])
        .unwrap();
    // No filesystem existence check: legitimate later removal is interpreted
    // through normal custody/removal receipts in R04-4, never by recreating it.
    area.inode += 1;
    c.execute("UPDATE claims SET area_identity=?1", [area.encode()])
        .unwrap();
    assert!(matches!(
        crate::allocations::validate(&c, &auth.instance_id),
        Err(StoreError::CorruptState)
    ));
}

#[test]
fn allocation_destination_classes_require_exact_job_names_and_pins() {
    for kind in [
        AllocationKind::Directory,
        AllocationKind::Payload,
        AllocationKind::Manifest,
    ] {
        let f = Fixture::new();
        let (c, auth, mut obs) = journal(&f);
        c.execute(
            "INSERT INTO destination_bindings VALUES(?1,'binding','pin')",
            [obs.job_id],
        )
        .unwrap();
        obs.kind = kind;
        obs.source_name = None;
        obs.source = None;
        obs.root_path = "/mnt/archive".into();
        obs.file_index = if kind == AllocationKind::Payload {
            0
        } else {
            -1
        };
        obs.attempt = if kind == AllocationKind::Directory {
            0
        } else {
            1
        };
        obs.relative_path = match kind {
            AllocationKind::Directory => format!("{}/telemetry", obs.job_id),
            AllocationKind::Payload => format!("{}/.staging/1.part", obs.job_id),
            _ => format!("{}/.staging/COMMITTED.part", obs.job_id),
        };
        c.execute(
            concat!(
                "UPDATE allocation_intents SET kind=?1,file_index=?2,attempt=?3,root_path=?4,",
                "relative_path=?5,observation=?6"
            ),
            params![
                kind as i64,
                obs.file_index,
                obs.attempt,
                obs.root_path,
                obs.relative_path,
                obs.encode().unwrap()
            ],
        )
        .unwrap();
        crate::allocations::validate(&c, &auth.instance_id).unwrap();
        let mut changed = obs.clone();
        changed.relative_path.push_str("-foreign");
        c.execute(
            "UPDATE allocation_intents SET relative_path=?1,observation=?2",
            params![changed.relative_path, changed.encode().unwrap()],
        )
        .unwrap();
        assert!(matches!(
            crate::allocations::validate(&c, &auth.instance_id),
            Err(StoreError::CorruptState)
        ));
        c.execute(
            "UPDATE allocation_intents SET relative_path=?1,observation=?2",
            params![obs.relative_path, obs.encode().unwrap()],
        )
        .unwrap();
        c.execute(
            "UPDATE destination_bindings SET observation='changed-pin'",
            [],
        )
        .unwrap();
        assert!(matches!(
            crate::allocations::validate(&c, &auth.instance_id),
            Err(StoreError::CorruptState)
        ));
    }
}

#[test]
fn allocation_migration_refuses_corrupt_predecessor_before_creating_tables() {
    let f = Fixture::new();
    schema_eighteen(&f);
    let state = StateInspection::open(f.db()).unwrap();
    let c = Connection::open(f.db()).unwrap();
    c.execute(
        "UPDATE claims SET source_identity='invalid' WHERE file_index=1",
        [],
    )
    .unwrap();
    let error = state
        .upgrade_allocations(f.db(), |_| panic!("corruption must fail first"))
        .expect_err("corrupt last claim");
    assert!(matches!(error, StoreError::CorruptState));
    assert_eq!(
        c.pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        18
    );
    assert_eq!(
        c.query_row(
            concat!(
                "SELECT count(*) FROM sqlite_schema WHERE name IN ",
                "('allocation_sequence','allocation_intents')"
            ),
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn allocation_empty_fast_path_needs_no_job_linkage_and_rejects_nonpositive_ids() {
    let c = Connection::open_in_memory().unwrap();
    // Deliberately no jobs/files/claims tables: an empty journal must not even
    // prepare linkage against them. Complete schema validation is separate.
    create_allocation_tables(&c).unwrap();
    crate::allocations::validate(&c, &"a".repeat(32)).unwrap();
    c.execute_batch(concat!(
        "PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON;",
        "INSERT INTO allocation_intents ",
        "VALUES(0,1,0,0,0,'/root','name','A','O',0,NULL);"
    ))
    .unwrap();
    assert!(matches!(
        crate::allocations::validate(&c, &"a".repeat(32)),
        Err(StoreError::CorruptState)
    ));
}

#[test]
#[ignore = "startup phase attribution: 10,000 jobs / 2,560,000 files; run explicitly"]
fn read_startup_allocation_abba_at_ten_thousand_jobs() {
    use std::time::Instant;
    let f = Fixture::new();
    populate_settled_claim_history(&f, 10_000, 256);
    let c = Connection::open(f.db()).unwrap();
    c.pragma_update(None, "trusted_schema", "OFF").unwrap();
    let mut current = 20;
    // Same binary and rows: isolate the reservation/custody schema foundation.
    for (run, version) in [20, 19, 19, 20].into_iter().enumerate() {
        if version != current {
            if version == 19 {
                c.execute_batch(include_str!("../../tests/fixtures/schema20_to19.sql"))
                    .unwrap();
            } else {
                custody::create(&c).unwrap();
            }
            c.pragma_update(None, "user_version", version).unwrap();
            current = version;
        }
        JOB_LOADS.with(|count| count.set(0));
        CLAIM_POINT_LOADS.with(|count| count.set(0));
        CONTENT_VALIDATIONS.with(|count| count.set(0));
        let started = Instant::now();
        validate_job_sequence(&c).unwrap();
        validate_contents(&c, version).unwrap();
        if version >= 19 {
            assert!(!crate::allocations::any_pending(&c).unwrap());
        }
        let elapsed = started.elapsed();
        let phases = VALIDATION_TIMES.with(std::cell::Cell::get);
        assert_eq!(JOB_LOADS.with(std::cell::Cell::get), 10_000);
        assert_eq!(CLAIM_POINT_LOADS.with(std::cell::Cell::get), 0);
        assert_eq!(CONTENT_VALIDATIONS.with(std::cell::Cell::get), 1);
        eprintln!(
            "READ_ALLOCATION_ABBA run={run} schema={version} jobs=10000 files=2560000 \
             total={elapsed:?} aggregates={:?} foreign_keys={:?} identities={:?} \
             allocations={:?} typed_jobs={:?}",
            phases[0], phases[1], phases[2], phases[3], phases[4]
        );
    }
}
