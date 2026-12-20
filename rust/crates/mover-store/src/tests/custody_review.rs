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
