//! Read-only custody selection, request identity and stale review controls.
use super::allocation_recovery::pending_fixture;
use super::*;
use crate::custody_review::*;

fn command(ids: Vec<i64>, confirm: &str) -> RetirementCommand {
    RetirementCommand::new(
        "a".repeat(32),
        RecordingId::parse("11111111-2222-3333-4444-555555555555").unwrap(),
        AllocationSelection::new(ids).unwrap(),
        confirm.into(),
    )
    .unwrap()
}
fn snapshot(f: &Fixture, ids: Vec<i64>) -> AllocationSelectionSnapshot {
    let state = StateInspection::open(f.db()).unwrap();
    match state
        .inspect_allocation_selection(&AllocationSelection::new(ids).unwrap())
        .unwrap()
    {
        AllocationSelectionInspection::Available(snapshot) => *snapshot,
        AllocationSelectionInspection::Missing(_) => panic!("expected selected metadata"),
    }
}
#[test]
fn custody_review_selection_and_command_are_bounded_and_canonical() {
    for ids in [vec![], vec![0], vec![-1], vec![1, 1], (1..=65).collect()] {
        assert!(AllocationSelection::new(ids).is_err());
    }
    assert_eq!(
        AllocationSelection::new((1..=64).rev().collect())
            .unwrap()
            .ids()[0],
        1
    );
    let cmd = command(vec![7, 3], &"b".repeat(64));
    let raw = cmd.encode();
    assert_eq!(RetirementCommand::decode(&raw).unwrap(), cmd);
    assert_eq!(cmd.selection().ids(), &[3, 7]);
    assert_eq!(cmd.confirmation(), "b".repeat(64));
    assert_eq!(
        cmd.request_id().to_string(),
        "11111111-2222-3333-4444-555555555555"
    );
    assert_eq!(
        cmd.request_digest(),
        command(vec![3, 7], &"b".repeat(64)).request_digest()
    );
    for bad in [
        raw.replace("CR1;", "CR2;"),
        raw.clone() + "extra",
        raw.replace("3:3,7", "4:03,7"),
        raw.replace("3:3,7", "3:7,3"),
        raw.replace("6:retire", "10:quarantine"),
        "X".repeat(4097),
    ] {
        assert!(matches!(
            RetirementCommand::decode(&bad),
            Err(StoreError::CorruptState)
        ));
    }
    assert!(
        RetirementCommand::new(
            "A".repeat(32),
            cmd.request_id(),
            cmd.selection().clone(),
            "b".repeat(64)
        )
        .is_err()
    );
    assert!(
        RetirementCommand::new(
            "a".repeat(32),
            cmd.request_id(),
            cmd.selection().clone(),
            "B".repeat(64)
        )
        .is_err()
    );
}
#[test]
fn custody_review_request_digest_uses_only_immutable_apply_inputs() {
    let cmd = command(vec![3], &"b".repeat(64));
    let mut variants = vec![
        command(vec![4], &"b".repeat(64)),
        command(vec![3], &"c".repeat(64)),
    ];
    variants.push(
        RetirementCommand::new(
            "d".repeat(32),
            cmd.request_id(),
            cmd.selection().clone(),
            cmd.confirmation().into(),
        )
        .unwrap(),
    );
    variants.push(
        RetirementCommand::new(
            "a".repeat(32),
            RecordingId::parse("11111111-2222-3333-4444-666666666666").unwrap(),
            cmd.selection().clone(),
            cmd.confirmation().into(),
        )
        .unwrap(),
    );
    for changed in variants {
        assert_ne!(changed.request_digest(), cmd.request_digest());
    }
    // No database or old job/units are parameters: lost-ack replay can compute
    // this key before preview, after retirement or after unrelated state changes.
    assert_eq!(
        RetirementCommand::decode(&cmd.encode())
            .unwrap()
            .request_digest(),
        cmd.request_digest()
    );
}
#[test]
fn custody_review_o1_snapshot_is_read_only_and_missing_is_not_success() {
    let (f, store) = pending_fixture();
    drop(store);
    let before = std::fs::read(f.db()).unwrap();
    let first = snapshot(&f, vec![3]);
    assert_eq!(first.schema_version, SCHEMA_VERSION);
    assert_eq!(first.job_id, 3);
    assert_eq!(first.physical_members, 1);
    assert!(!first.committed);
    assert_eq!(first.cancellation, None);
    assert_eq!(
        first.units[0].encoding,
        UnitEncoding::Object(crate::allocations::AllocationKind::Claim)
    );
    assert_eq!(
        first.units[0].phase,
        crate::allocations::AllocationPhase::Receipted
    );
    assert!(first.units[0].positive_receipt);
    assert_eq!(snapshot(&f, vec![3]), first);
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        matches!(
            state.inspect_allocation_selection(&AllocationSelection::new(vec![1]).unwrap()),
            Err(StoreError::InvalidContext)
        ),
        "Attached is not a retirement selection"
    );
    assert!(
        matches!(
            state.inspect_allocation_selection(&AllocationSelection::new(vec![2, 3]).unwrap()),
            Err(StoreError::InvalidContext)
        ),
        "mixed jobs refuse"
    );
    assert_eq!(
        state
            .inspect_allocation_selection(&AllocationSelection::new(vec![3, 99999]).unwrap())
            .unwrap(),
        AllocationSelectionInspection::Missing(vec![99999])
    );
    assert_eq!(std::fs::read(f.db()).unwrap(), before);
}
#[test]
fn custody_review_snapshot_stales_on_job_facts_but_not_other_jobs() {
    let (f, store) = pending_fixture();
    let first = snapshot(&f, vec![3]);
    store.admin_cancel(2, "test", 10).unwrap();
    assert_eq!(snapshot(&f, vec![3]), first);
    store.admin_cancel(3, "test", 10).unwrap();
    let changed = snapshot(&f, vec![3]);
    assert_ne!(changed.metadata_digest, first.metadata_digest);
    assert_eq!(changed.cancellation.unwrap().state, CancelState::Pending);
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("selection-snapshot.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    assert!(store.allocation_fenced(3).unwrap());
    assert!(matches!(
        store.get_for_effect(3),
        Err(StoreError::AllocationRecoveryRequired)
    ));
}
#[test]
fn custody_review_p1_selection_is_indivisible_and_counts_physical_members() {
    let (f, store, auth) = super::destination_allocations::setup();
    let chain = store
        .prepare_destination_chain(
            super::destination_allocations::chain_proposal(&auth),
            |_| Ok(()),
        )
        .unwrap();
    let first = chain.plans[0].id();
    let last = chain.plans.last().unwrap().id();
    drop(store);
    let selected = snapshot(&f, vec![first]);
    assert_eq!(selected.physical_members, 4);
    assert_eq!(selected.units.len(), 1);
    assert_eq!(
        (selected.units[0].first_id, selected.units[0].last_id),
        (first, last)
    );
    assert_eq!(selected.units[0].encoding, UnitEncoding::PreparedChain);
    assert_eq!(
        selected.units[0].phase,
        crate::allocations::AllocationPhase::Prepared
    );
    assert!(!selected.units[0].positive_receipt);
    let state = StateInspection::open(f.db()).unwrap();
    for ids in [vec![first + 1], vec![first, first + 1]] {
        assert!(
            matches!(
                state.inspect_allocation_selection(&AllocationSelection::new(ids).unwrap()),
                Err(StoreError::InvalidContext)
            ),
            "no internal slot or overlapping selection"
        );
    }
}

#[test]
fn custody_review_new_selection_refuses_corrupt_last_row_without_affecting_request_identity() {
    let (f, store) = pending_fixture();
    let request = command(vec![3], &"b".repeat(64));
    let encoded = request.encode();
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    c.execute(
        "UPDATE allocation_intents SET observation='O9;' WHERE allocation_id=4",
        [],
    )
    .unwrap();
    drop(c);
    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::CorruptState)
    ));
    assert_eq!(
        RetirementCommand::decode(&encoded)
            .unwrap()
            .request_digest(),
        request.request_digest()
    );
}

// Any future exclusion needs a named reason here. There are currently none:
// every table with a job_id column contributes to the metadata digest.
const EXPLICIT_JOB_EXCLUSIONS: &[(&str, &str)] = &[];
fn job_scoped_tables(c: &Connection) -> std::collections::BTreeSet<String> {
    let names = c
        .prepare("SELECT name FROM sqlite_schema WHERE type='table'")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    names
        .into_iter()
        .filter(|table| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo(?1) WHERE lower(name)='job_id')",
                [table],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        })
        .collect()
}
#[test]
fn custody_review_schema_inventory_requires_digest_or_explicit_exclusion_for_every_job_table() {
    use std::collections::BTreeSet;
    let c = Connection::open_in_memory().unwrap();
    create_tables(&c).unwrap();
    let actual = job_scoped_tables(&c);
    let included = crate::custody_review::JOB_SNAPSHOT_TABLES
        .iter()
        .map(|(table, _)| table.to_string())
        .collect::<BTreeSet<_>>();
    let excluded = EXPLICIT_JOB_EXCLUSIONS
        .iter()
        .map(|(table, reason)| {
            assert!(
                !reason.trim().is_empty(),
                "exclusion requires rationale: {table}"
            );
            table.to_string()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        included.len(),
        crate::custody_review::JOB_SNAPSHOT_TABLES.len()
    );
    assert!(
        included.is_subset(&actual),
        "stale/incorrect digest registry"
    );
    assert!(excluded.is_subset(&actual), "stale/incorrect exclusion");
    assert!(included.is_disjoint(&excluded));
    let covered = included.union(&excluded).cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        actual, covered,
        "job-scoped metadata is missing from review identity"
    );
    // Demonstrate that schema drift cannot silently pass this guard.
    c.execute_batch("CREATE TABLE future_job_fact(JoB_Id INTEGER, fact TEXT)")
        .unwrap();
    assert_eq!(
        job_scoped_tables(&c)
            .difference(&covered)
            .cloned()
            .collect::<Vec<_>>(),
        vec!["future_job_fact".to_string()]
    );
}
#[test]
fn custody_review_future_custody_rows_are_hashed_by_job_without_enabling_them() {
    let (f, store) = pending_fixture();
    drop(store);
    let mut c = Connection::open(f.db()).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let instance: String = c
        .query_row(
            "SELECT value FROM metadata WHERE key='instance_id'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // These are opaque synthetic fixtures, NOT valid active quarantines or
    // settlement witnesses. Full validation must continue refusing them.
    for (op, job, uuid) in [
        (1, 3, "11111111-2222-3333-4444-555555555555"),
        (2, 4, "11111111-2222-3333-4444-666666666666"),
    ] {
        c.execute(
            "INSERT INTO custody_resolution_audit VALUES(?1,?2,?3,1,'fixture')",
            params![op, job, uuid],
        )
        .unwrap();
        c.execute(
            "INSERT INTO custody_resolution_members VALUES(?1,0,?2,?3,'fixture')",
            params![op, format!("allocation:{job}"), job],
        )
        .unwrap();
        c.execute(
            "INSERT INTO job_quarantines VALUES(?1,?2,0,NULL,'fixture')",
            params![job, op],
        )
        .unwrap();
        c.execute(
            "INSERT INTO quarantine_work_cancellations VALUES(?1,?2,'fixture')",
            params![job, op],
        )
        .unwrap();
        c.execute(
            "INSERT INTO quarantine_claim_fences \
            (job_id,source_scope,fence_key,kind,device,inode,private_name,record) \
            VALUES(?1,'scope','private-name',1,NULL,NULL,'.file-mover/fixture','fixture')",
            [job],
        )
        .unwrap();
        c.execute(
            "INSERT INTO source_path_releases \
            VALUES(?1,?2,'scope','current/file',0,'allocation',?3,'fixture')",
            params![op, job, "a".repeat(64)],
        )
        .unwrap();
    }
    c.execute("UPDATE custody_resolution_sequence SET next_id=3", [])
        .unwrap();
    let selection = AllocationSelection::new(vec![3]).unwrap();
    let original = crate::custody_review::metadata_digest(&c, &instance, &selection, 3).unwrap();
    for table in [
        "custody_resolution_audit",
        "job_quarantines",
        "quarantine_work_cancellations",
        "quarantine_claim_fences",
        "source_path_releases",
        "custody_resolution_members",
    ] {
        for job in [3, 4] {
            let tx = c.transaction().unwrap();
            let (key, value) = if table == "custody_resolution_members" {
                ("operation_id", job - 2)
            } else {
                ("job_id", job)
            };
            let changed = tx
                .execute(
                    &format!("UPDATE {table} SET record='changed' WHERE {key}=?1"),
                    [value],
                )
                .unwrap();
            assert_eq!(changed, 1, "{table} job={job}");
            let digest =
                crate::custody_review::metadata_digest(&tx, &instance, &selection, 3).unwrap();
            if job == 3 {
                assert_ne!(digest, original, "omitted {table}");
            } else {
                assert_eq!(digest, original, "other-job leakage: {table}");
            }
            tx.rollback().unwrap();
        }
    }
    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
}

#[test]
fn custody_review_release_job_filter_uses_a_job_leading_index() {
    let c = Connection::open_in_memory().unwrap();
    create_tables(&c).unwrap();
    let mut q = c
        .prepare(
            "EXPLAIN QUERY PLAN SELECT * FROM source_path_releases WHERE job_id=?1 \
         ORDER BY operation_id,source_scope,source_path,fact_kind,fact_key",
        )
        .unwrap();
    let plan = q
        .query_map([3], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("SEARCH source_path_releases")
                && line.contains("source_release_jobs")
                && line.contains("job_id=?")),
        "{plan:?}"
    );
    assert!(
        !plan
            .iter()
            .any(|line| line.contains("SCAN source_path_releases")),
        "{plan:?}"
    );
}

#[test]
fn custody_review_old_schema_twenty_without_release_job_index_refuses_unchanged() {
    let f = Fixture::new();
    drop(Store::open(f.db()).unwrap());
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("DROP INDEX source_release_jobs").unwrap();
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        20
    );
    drop(c);
    let before = std::fs::read(f.db()).unwrap();
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(std::fs::read(f.db()).unwrap(), before);
    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(std::fs::read(f.db()).unwrap(), before);
}

#[test]
fn custody_review_old_schema_twenty_in_pending_wal_refuses_without_checkpoint() {
    let f = Fixture::new();
    drop(Store::open(f.db()).unwrap());
    let main = std::fs::read(f.db()).unwrap();
    let c = Connection::open(f.db()).unwrap();
    c.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    c.execute_batch("DROP INDEX source_release_jobs").unwrap();
    drop(c); // No writer remains to prevent a refused open's close checkpoint.
    let wal_path = f.db().with_file_name("state.sqlite-wal");
    let wal = std::fs::read(&wal_path).unwrap();
    assert!(wal.len() > 32, "control must contain committed WAL frames");
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "database bytes changed"
    );

    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "database bytes changed"
    );
    assert!(
        std::fs::read(&wal_path).unwrap() == wal,
        "WAL bytes changed"
    );
    assert!(matches!(
        Store::check_compatibility(f.db(), false),
        Err(StoreError::UnsupportedSchema)
    ));
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "database bytes changed"
    );
    assert!(
        std::fs::read(&wal_path).unwrap() == wal,
        "WAL bytes changed"
    );
    assert!(matches!(
        Store::open_for_history_clear(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "database bytes changed"
    );
    assert!(
        std::fs::read(&wal_path).unwrap() == wal,
        "WAL bytes changed"
    );
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "database bytes changed"
    );
    assert!(
        std::fs::read(&wal_path).unwrap() == wal,
        "WAL bytes changed"
    );
}

#[test]
fn custody_review_successful_open_restores_close_checkpoint_behavior() {
    let f = Fixture::new();
    drop(Store::open(f.db()).unwrap());
    let main = std::fs::read(f.db()).unwrap();
    let c = Connection::open(f.db()).unwrap();
    c.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    c.execute_batch("INSERT INTO metadata VALUES('wal-control','committed')")
        .unwrap();
    drop(c);
    assert!(
        std::fs::read(f.db()).unwrap() == main,
        "control checkpointed early"
    );
    let s = Store::open(f.db()).unwrap();
    let disabled = s
        .call(|db| {
            Ok(db
                .connection
                .db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE)?)
        })
        .unwrap();
    assert!(
        !disabled,
        "successful owner must restore normal close behavior"
    );
    let value = s
        .call(|db| {
            Ok(db.connection.query_row(
                "SELECT value FROM metadata WHERE key='wal-control'",
                [],
                |r| r.get::<_, String>(0),
            )?)
        })
        .unwrap();
    assert_eq!(value, "committed");
    drop(s);
    assert!(
        std::fs::read(f.db()).unwrap() != main,
        "successful close did not checkpoint"
    );
}
