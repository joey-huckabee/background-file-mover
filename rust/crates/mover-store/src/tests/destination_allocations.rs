//! SQL transition controls; actual filesystem crash cells are in the API suite.
use super::*;
use crate::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationReceipt,
    AllocationRecord, allocation_digest,
};
fn checkpoint(_: &'static str) -> std::io::Result<()> {
    Ok(())
}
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
pub(super) fn setup() -> (Fixture, Store, AllocationAuthorization) {
    setup_files(&["nest/data"])
}
fn setup_files(paths: &[&str]) -> (Fixture, Store, AllocationAuthorization) {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let mut c = context();
    c.policy.group_by_generator = false;
    c.destination_binding = Some("binding".into());
    let input = Submission::new(
        "g",
        "destination-allocation",
        "/mnt/recordings/current",
        paths
            .iter()
            .map(|p| FileSpec::new(*p, None).unwrap())
            .collect(),
    )
    .unwrap();
    let job = store.accept(&input, &c).unwrap();
    store.pin_destination(job.job_id, "binding", "pin").unwrap();
    for index in 0..paths.len() {
        let claim = intent_for(&job, index, 7);
        store.begin_claim(&claim).unwrap();
        store.finish_claim(&claim).unwrap();
    }
    let auth = AllocationAuthorization {
        instance_id: store.instance_id().unwrap(),
        worker_epoch: "epoch".into(),
        binding: "binding".into(),
        scope_pin: "pin".into(),
    };
    (f, store, auth)
}
fn observation(kind: AllocationKind, path: &str, parent: u64) -> AllocationObservation {
    let directory = kind == AllocationKind::Directory;
    AllocationObservation {
        kind,
        job_id: 1,
        file_index: if directory || kind == AllocationKind::Manifest {
            -1
        } else {
            0
        },
        attempt: if directory { 0 } else { 1 },
        root_path: "/mnt/archive".into(),
        relative_path: path.into(),
        root: object(10),
        parent: object(parent),
        namespace: object(12),
        directory_modes: [0o755, 0o700, 0o700],
        source_name: None,
        source: None,
        expected_size: None,
        size_policy_enabled: false,
    }
}
fn prepare(
    store: &Store,
    auth: &AllocationAuthorization,
    obs: AllocationObservation,
) -> AllocationRecord {
    store
        .prepare_destination_allocation(auth.clone(), obs, checkpoint)
        .unwrap()
}
fn receipt(store: &Store, p: &AllocationRecord, inode: u64) -> AllocationRecord {
    store
        .receipt_destination_allocation(
            p,
            AllocationReceipt {
                allocation_id: p.id,
                descriptor_sha256: allocation_digest(&p.authorization, &p.observation).unwrap(),
                object: object(inode),
                mode: if p.observation.kind == AllocationKind::Directory {
                    0o700
                } else {
                    0o600
                },
                synced: true,
            },
            checkpoint,
        )
        .unwrap()
}
fn phase(store: &Store, id: i64) -> i64 {
    store
        .call(move |db| {
            Ok(db.connection.query_row(
                "SELECT phase FROM allocation_intents WHERE allocation_id=?1",
                [id],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}
fn transfer() -> Transfer {
    Transfer {
        job_id: 1,
        recording_directory: "1".into(),
        file_index: 0,
        attempt: 1,
        destination_root: "/mnt/archive".into(),
        relative_name: "nest/data".into(),
        root: object(10),
        area: object(20),
        parent: object(22),
        staging_directory: object(21),
        stage: object(23),
        sha256: None,
        phase: TransferPhase::Intent,
    }
}
fn records(store: &Store, auth: &AllocationAuthorization) -> Vec<AllocationRecord> {
    [
        (AllocationKind::Directory, "1", 10, 20),
        (AllocationKind::Directory, "1/.staging", 20, 21),
        (AllocationKind::Directory, "1/nest", 20, 22),
        (AllocationKind::Payload, "1/.staging/1.part", 21, 23),
    ]
    .into_iter()
    .map(|(kind, path, parent, inode)| {
        let p = prepare(store, auth, observation(kind, path, parent));
        receipt(store, &p, inode)
    })
    .collect()
}
fn published(store: &Store, t: &Transfer) {
    let mut next = t.clone();
    next.stage.size = 7;
    next.sha256 = Some("a".repeat(64));
    for phase in [
        TransferPhase::Copied,
        TransferPhase::Verified,
        TransferPhase::PublishIntent,
        TransferPhase::Published,
    ] {
        next.phase = phase;
        store.save_transfer(&next).unwrap();
    }
}
#[test]
fn destination_prepared_never_authorizes_normal_facts_or_shared_children() {
    let (_f, store, auth) = setup();
    let obs = observation(AllocationKind::Directory, "1", 10);
    let p = prepare(&store, &auth, obs.clone());
    assert!(matches!(
        store.prepare_destination_allocation(auth, obs, checkpoint),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    assert!(matches!(
        store.validate_destination_directory(1, "1", &object(20)),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    assert!(matches!(
        store.save_transfer(&transfer()),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    assert!(
        store
            .save_allocated_transfer(&transfer(), std::slice::from_ref(&p))
            .is_err()
    );
    assert_eq!(phase(&store, p.id), 0);
    assert!(store.transfer(1, 0).unwrap().is_none());
    let r = receipt(&store, &p, 20);
    assert!(
        store
            .validate_destination_directory(1, "1", &object(20))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .validate_destination_directory(1, "1", &object(99))
            .is_err()
    );
    assert_eq!(phase(&store, r.id), 1);
}
#[test]
fn destination_payload_prepare_reserves_claimed_size_without_an_in_memory_hold() {
    let (_f, store, auth) = setup();
    let obs = observation(AllocationKind::Payload, "1/.staging/1.part", 21);
    store.configure_limits(10, 6).unwrap();
    assert!(matches!(
        store.prepare_destination_allocation(auth.clone(), obs.clone(), checkpoint),
        Err(StoreError::AdmissionFull)
    ));
    let count = store
        .call(|db| {
            Ok(db
                .connection
                .query_row("SELECT count(*) FROM allocation_intents", [], |r| {
                    r.get::<_, i64>(0)
                })?)
        })
        .unwrap();
    assert_eq!(count, 0);
    store.configure_limits(10, 7).unwrap();
    let row = prepare(&store, &auth, obs);
    assert_eq!(row.id, 1);
    assert_eq!(phase(&store, row.id), 0);
    assert_eq!(
        store
            .retention(Some(1))
            .unwrap()
            .unwrap()
            .destination_reserved_bytes,
        7
    );
}
#[test]
fn destination_layout_prepare_does_not_gate_on_a_lowered_byte_limit() {
    let (_f, store, auth) = setup();
    store.configure_limits(10, 7).unwrap();
    let _hold = store.transfer_capacity(1, 0).unwrap();
    store.configure_limits(10, 1).unwrap();
    let row = prepare(
        &store,
        &auth,
        observation(AllocationKind::Directory, "1", 10),
    );
    assert_eq!(phase(&store, row.id), 0);
}
#[test]
fn destination_receipts_attach_with_the_normal_fact_or_roll_back_together() {
    let (f, store, auth) = setup();
    store.configure_limits(10, 7).unwrap();
    // Preparing the durable payload replaces this hold rather than charging twice.
    let hold = store.transfer_capacity(1, 0).unwrap();
    let r = records(&store, &auth);
    drop(hold);
    let t = transfer();
    assert_eq!(
        store
            .retention(Some(1))
            .unwrap()
            .unwrap()
            .destination_reserved_bytes,
        7
    );
    assert!(store.save_allocated_transfer(&t, &r[..3]).is_err());
    store
        .call(|db| {
            db.connection.execute_batch(
                "CREATE TRIGGER fail_destination BEFORE INSERT ON transfers BEGIN \
         SELECT RAISE(ABORT,'injected destination attach'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    let error = store.save_allocated_transfer(&t, &r).expect_err("rollback");
    assert!(error.to_string().contains("injected destination attach"));
    for row in &r {
        assert_eq!(phase(&store, row.id), 1);
    }
    assert!(store.transfer(1, 0).unwrap().is_none());
    store
        .call(|db| {
            db.connection
                .execute_batch("DROP TRIGGER fail_destination")?;
            Ok(())
        })
        .unwrap();
    store.save_allocated_transfer(&t, &r).unwrap();
    for row in &r {
        assert_eq!(phase(&store, row.id), 2);
    }
    assert_eq!(
        store
            .retention(Some(1))
            .unwrap()
            .unwrap()
            .destination_reserved_bytes,
        7
    );
    drop(store);
    drop(Store::open(f.db()).unwrap());
}
#[test]
fn destination_cancellation_keeps_receipts_and_blocks_settlement_without_deleting() {
    let (_f, store, auth) = setup();
    let r = records(&store, &auth);
    store.admin_cancel(1, "operator", 1).unwrap();
    assert!(matches!(
        store.save_allocated_transfer(&transfer(), &r),
        Err(StoreError::Cancelled)
    ));
    assert_eq!(
        store.settle_cancellations(2, || false, |_| false).unwrap(),
        0
    );
    for row in &r {
        assert_eq!(phase(&store, row.id), 1);
    }
    assert!(store.transfer(1, 0).unwrap().is_none());
}
#[test]
fn destination_manifest_allocation_attaches_before_any_manifest_write() {
    let (f, store, auth) = setup();
    let r = records(&store, &auth);
    let t = transfer();
    store.save_allocated_transfer(&t, &r).unwrap();
    published(&store, &t);
    // The published payload is already charged; empty manifest allocation
    // must still finish after a configuration reload lowers the byte limit.
    store.configure_limits(10, 1).unwrap();
    let mut m = ManifestRecord {
        job_id: 1,
        bytes: "manifest".into(),
        sha256: "a".repeat(64),
        phase: 0,
        object: None,
    };
    store.save_manifest(&m).unwrap();
    let p = prepare(
        &store,
        &auth,
        observation(AllocationKind::Manifest, "1/.staging/COMMITTED.part", 21),
    );
    let r = receipt(&store, &p, 24);
    m.phase = 1;
    m.object = Some(object(24));
    assert!(matches!(
        store.save_manifest(&m),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    store
        .call(|db| {
            db.connection.execute_batch(
                "CREATE TRIGGER fail_manifest BEFORE INSERT ON manifests WHEN NEW.phase=1 BEGIN \
         SELECT RAISE(ABORT,'injected manifest attach'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    let error = store
        .save_allocated_manifest(&m, std::slice::from_ref(&r))
        .expect_err("rollback");
    assert!(error.to_string().contains("injected manifest attach"));
    assert_eq!(phase(&store, r.id), 1);
    assert_eq!(store.manifest(1).unwrap().unwrap().phase, 0);
    store
        .call(|db| {
            db.connection.execute_batch("DROP TRIGGER fail_manifest")?;
            Ok(())
        })
        .unwrap();
    store
        .save_allocated_manifest(&m, std::slice::from_ref(&r))
        .unwrap();
    assert_eq!(phase(&store, r.id), 2);
    drop(store);
    drop(Store::open(f.db()).unwrap());
}
#[test]
fn destination_bad_sync_or_digest_never_records_a_positive_receipt() {
    let (_f, store, auth) = setup();
    let p = prepare(
        &store,
        &auth,
        observation(AllocationKind::Payload, "1/.staging/1.part", 21),
    );
    let valid = AllocationReceipt {
        allocation_id: p.id,
        descriptor_sha256: allocation_digest(&p.authorization, &p.observation).unwrap(),
        object: object(23),
        mode: 0o600,
        synced: true,
    };
    for fault in 0..2 {
        let mut bad = valid.clone();
        if fault == 0 {
            bad.synced = false;
        } else {
            bad.descriptor_sha256 = "0".repeat(64);
        }
        assert!(matches!(
            store.receipt_destination_allocation(&p, bad, checkpoint),
            Err(StoreError::CorruptState)
        ));
        assert_eq!(phase(&store, p.id), 0);
    }
    store
        .receipt_destination_allocation(&p, valid, checkpoint)
        .unwrap();
    assert_eq!(phase(&store, p.id), 1);
    assert!(store.save_transfer(&transfer()).is_err());
}

#[test]
fn shared_receipted_layout_attaches_in_either_parallel_file_order() {
    let (f, store, auth) = setup_files(&["anchor/data", "shared/one", "shared/two"]);
    let mut anchor_records = Vec::new();
    for (path, parent, inode) in [("1", 10, 20), ("1/.staging", 20, 21), ("1/anchor", 20, 22)] {
        let p = prepare(
            &store,
            &auth,
            observation(AllocationKind::Directory, path, parent),
        );
        anchor_records.push(receipt(&store, &p, inode));
    }
    let p = prepare(
        &store,
        &auth,
        observation(AllocationKind::Payload, "1/.staging/1.part", 21),
    );
    anchor_records.push(receipt(&store, &p, 23));
    let mut first = transfer();
    first.relative_name = "anchor/data".into();
    store
        .save_allocated_transfer(&first, &anchor_records)
        .unwrap();
    let p = prepare(
        &store,
        &auth,
        observation(AllocationKind::Directory, "1/shared", 20),
    );
    let shared = receipt(&store, &p, 25);
    let mut stages = Vec::new();
    let mut payloads = Vec::new();
    let mut transfers = Vec::new();
    for (index, stage, payload, path) in [(1, 24, 26, "shared/one"), (2, 27, 28, "shared/two")] {
        let p = prepare(
            &store,
            &auth,
            observation(
                AllocationKind::Directory,
                &format!("1/.staging/{index}"),
                21,
            ),
        );
        stages.push(receipt(&store, &p, stage));
        let mut obs = observation(
            AllocationKind::Payload,
            &format!("1/.staging/{index}/1.part"),
            stage,
        );
        obs.file_index = index;
        let p = prepare(&store, &auth, obs);
        payloads.push(receipt(&store, &p, payload));
        let mut t = first.clone();
        t.file_index = index as usize;
        t.relative_name = path.into();
        t.parent = object(25);
        t.staging_directory = object(stage);
        t.stage = object(payload);
        transfers.push(t);
    }
    // Both children saw the same committed positive receipt. The second file
    // attaches it first; the first file may then attach the identical receipt.
    for index in [1, 0] {
        let records = [
            stages[index].clone(),
            shared.clone(),
            payloads[index].clone(),
        ];
        store
            .save_allocated_transfer(&transfers[index], &records)
            .unwrap();
    }
    assert_eq!(phase(&store, shared.id), 2);
    drop(store);
    drop(Store::open(f.db()).unwrap());
}

fn prepared_class(kind: AllocationKind) -> (Fixture, Store, AllocationRecord) {
    let (f, store, auth) = setup();
    let mut obs = if kind == AllocationKind::Directory {
        observation(kind, "1", 10)
    } else {
        let r = records(&store, &auth);
        store.save_allocated_transfer(&transfer(), &r).unwrap();
        if kind == AllocationKind::Manifest {
            published(&store, &transfer());
            store
                .save_manifest(&ManifestRecord {
                    job_id: 1,
                    bytes: "manifest".into(),
                    sha256: "a".repeat(64),
                    phase: 0,
                    object: None,
                })
                .unwrap();
            observation(kind, "1/.staging/COMMITTED.part", 21)
        } else {
            observation(kind, "1/.staging/2.part", 21)
        }
    };
    if kind == AllocationKind::Payload {
        obs.attempt = 2;
    }
    let p = prepare(&store, &auth, obs);
    (f, store, p)
}
fn no_create_after_commit(stage: &'static str) -> std::io::Result<()> {
    if stage == "destination_allocation_no_create_after_commit" {
        return Err(std::io::Error::other(
            "injected NoCreate acknowledgement loss",
        ));
    }
    Ok(())
}
#[test]
fn destination_no_create_retires_only_prepared_and_never_reuses_consumed_ids() {
    for kind in [
        AllocationKind::Directory,
        AllocationKind::Payload,
        AllocationKind::Manifest,
    ] {
        let (f, store, p) = prepared_class(kind);
        let before = store
            .retention(Some(1))
            .unwrap()
            .unwrap()
            .destination_reserved_bytes;
        store
            .retire_destination_allocation_no_create(&p, checkpoint)
            .unwrap();
        store
            .call(move |db| {
                let count: i64 = db.connection.query_row(
                    "SELECT count(*) FROM allocation_intents WHERE allocation_id=?1",
                    [p.id],
                    |r| r.get(0),
                )?;
                assert_eq!(count, 0);
                let next: i64 = db.connection.query_row(
                    "SELECT next_id FROM allocation_sequence",
                    [],
                    |r| r.get(0),
                )?;
                assert!(next > p.id);
                Ok(())
            })
            .unwrap();
        if kind == AllocationKind::Payload {
            assert_eq!(
                store
                    .retention(Some(1))
                    .unwrap()
                    .unwrap()
                    .destination_reserved_bytes,
                before - 7
            );
        }
        drop(store);
        drop(Store::open(f.db()).unwrap());
    }
}
#[test]
fn destination_no_create_rollback_ack_loss_and_receipted_refusal_preserve_facts() {
    for after in [false, true] {
        let (f, store, p) = prepared_class(AllocationKind::Directory);
        if !after {
            store
                .call(|db| {
                    db.connection.execute_batch(
                        "CREATE TRIGGER fail_no_create BEFORE DELETE ON allocation_intents \
                     BEGIN SELECT RAISE(ABORT,'injected NoCreate rollback'); END;",
                    )?;
                    Ok(())
                })
                .unwrap();
        }
        let error = store
            .retire_destination_allocation_no_create(
                &p,
                if after {
                    no_create_after_commit
                } else {
                    checkpoint
                },
            )
            .expect_err("injected NoCreate failure");
        assert!(error.to_string().contains(if after {
            "injected NoCreate acknowledgement loss"
        } else {
            "injected NoCreate rollback"
        }));
        if after {
            drop(store);
            drop(Store::open(f.db()).unwrap());
        } else {
            assert_eq!(phase(&store, p.id), 0);
            store
                .call(|db| {
                    db.connection.execute_batch("DROP TRIGGER fail_no_create")?;
                    Ok(())
                })
                .unwrap();
            let r = receipt(&store, &p, 20);
            assert!(
                store
                    .retire_destination_allocation_no_create(&p, checkpoint)
                    .is_err()
            );
            assert!(
                store
                    .retire_destination_allocation_no_create(&r, checkpoint)
                    .is_err()
            );
            assert_eq!(phase(&store, p.id), 1);
        }
    }
}

#[test]
fn destination_no_create_cannot_retire_attached_custody_or_a_forged_scope() {
    let (_f, store, p) = prepared_class(AllocationKind::Directory);
    let mut forged = p.clone();
    forged.authorization.worker_epoch = "other-epoch".into();
    assert!(
        store
            .retire_destination_allocation_no_create(&forged, checkpoint)
            .is_err()
    );
    assert_eq!(phase(&store, p.id), 0);
    drop(store);
    let (f, store, auth) = setup();
    let r = records(&store, &auth);
    store.save_allocated_transfer(&transfer(), &r).unwrap();
    for mut attached in r {
        attached.phase = crate::allocations::AllocationPhase::Attached;
        assert!(
            store
                .retire_destination_allocation_no_create(&attached, checkpoint)
                .is_err()
        );
        assert_eq!(phase(&store, attached.id), 2);
    }
    assert_eq!(store.transfer(1, 0).unwrap(), Some(transfer()));
    drop(store);
    drop(Store::open(f.db()).unwrap());
}

fn allocation_commands(store: &Store) -> usize {
    store
        .call(|_| Ok(OWNER_COMMANDS.with(std::cell::Cell::get)))
        .unwrap()
}
#[test]
fn delivery_snapshot_batches_reads_and_only_caches_attached_directory_receipts() {
    let (_f, store, auth) = setup_files(&["nest/data", "nest/second"]);
    let paths = vec!["1/nest".into(), "1/.staging".into()];
    let r = records(&store, &auth);
    let before = store.delivery_file_state(1, 1, paths.clone()).unwrap();
    assert!(
        before.directories.is_empty(),
        "Receipted is not an Attached witness"
    );
    assert!(before.claim.unwrap().1);
    assert!(before.transfer.is_none());
    store.save_allocated_transfer(&transfer(), &r).unwrap();
    let start = allocation_commands(&store);
    assert!(!store.cancellation_requested(1).unwrap());
    assert!(store.claim_intent(1, 1).unwrap().unwrap().1);
    assert!(store.transfer(1, 1).unwrap().is_none());
    assert!(store.transfer(1, 0).unwrap().is_some());
    assert!(
        store
            .validate_destination_directory(1, "1/nest", &object(22))
            .unwrap()
            .is_some()
    );
    assert_eq!(allocation_commands(&store) - start - 1, 5);
    let start = allocation_commands(&store);
    let state = store.delivery_file_state(1, 1, paths.clone()).unwrap();
    assert_eq!(allocation_commands(&store) - start - 1, 1);
    assert!(!state.cancelled);
    assert!(state.anchor.is_some());
    assert_eq!(state.directories.len(), 2);
    assert_eq!(state.directories[0].relative_path, "1/nest");
    assert_eq!(state.directories[0].object.inode, 22);
    assert_eq!(state.directories[0].mode, 0o700);
    assert!(matches!(
        store.delivery_file_state(1, 1, vec!["x".into(); 17]),
        Err(StoreError::InvalidContext)
    ));
    store.admin_cancel(1, "operator", 1).unwrap();
    let cancelled = store.delivery_file_state(1, 1, paths).unwrap();
    assert!(cancelled.cancelled && cancelled.directories.is_empty());
}
#[derive(Clone, Copy, Debug)]
enum DeliverySetup {
    MainEquivalent,
    BeforeBatching,
    Batched,
    Chain,
}
fn delivery_setup_sample(mode: DeliverySetup) -> (usize, Duration) {
    let (_f, store, auth) = setup();
    store.configure_limits(10, 1_000_000).unwrap();
    let start = allocation_commands(&store);
    let clock = std::time::Instant::now();
    if matches!(mode, DeliverySetup::Batched | DeliverySetup::Chain) {
        let state = store.delivery_file_state(1, 0, Vec::new()).unwrap();
        assert!(!state.cancelled && state.claim.unwrap().1 && state.transfer.is_none());
    } else {
        assert!(!store.cancellation_requested(1).unwrap());
        assert!(store.claim_intent(1, 0).unwrap().unwrap().1);
        assert!(store.transfer(1, 0).unwrap().is_none());
    }
    let hold = store.transfer_capacity(1, 0).unwrap();
    if matches!(mode, DeliverySetup::MainEquivalent) {
        // Main 8fe7435a: directories/payload were created outside SQLite, then
        // one normal transfer save. Empty-journal legacy save remains valid.
        // This counts owner turns; it does not emulate main's filesystem I/O.
        store.save_transfer(&transfer()).unwrap();
    } else if matches!(mode, DeliverySetup::Chain) {
        let chain = store
            .prepare_destination_chain(chain_proposal(&auth), count_chain_commits)
            .unwrap();
        let records = chain_records(&chain);
        store
            .save_destination_chain_transfer(&transfer(), &records, count_chain_commits)
            .unwrap();
    } else {
        let r = records(&store, &auth); // Three directories + one payload: 8 commands.
        store.save_allocated_transfer(&transfer(), &r).unwrap();
    }
    drop(hold); // Include the unchanged lifetime reservation release turn.
    let elapsed = clock.elapsed();
    let count = allocation_commands(&store) - start - 1;
    if matches!(mode, DeliverySetup::Chain) {
        let commits = store
            .call(|_| Ok(CHAIN_COMMITS.with(std::cell::Cell::get)))
            .unwrap();
        assert_eq!(commits, 2, "prepare then combined receipt/normal attach");
    }
    assert_eq!(store.transfer(1, 0).unwrap(), Some(transfer()));
    (count, elapsed)
}
#[test]
fn delivery_setup_owner_turn_budget_preserves_each_new_directory_durability_barrier() {
    assert_eq!(delivery_setup_sample(DeliverySetup::MainEquivalent).0, 6);
    assert_eq!(delivery_setup_sample(DeliverySetup::BeforeBatching).0, 14);
    assert_eq!(delivery_setup_sample(DeliverySetup::Batched).0, 12);
    assert_eq!(delivery_setup_sample(DeliverySetup::Chain).0, 5);
}
#[test]
#[ignore = "store-only command/timing microbenchmark; coordinator runs with gate SQLite flags"]
fn allocation_writer_commands_per_file_benchmark() {
    for mode in [
        DeliverySetup::MainEquivalent,
        DeliverySetup::BeforeBatching,
        DeliverySetup::Batched,
        DeliverySetup::Chain,
    ] {
        let mut count = 0;
        let mut elapsed = Duration::ZERO;
        for _ in 0..16 {
            let sample = delivery_setup_sample(mode);
            count += sample.0;
            elapsed += sample.1;
        }
        eprintln!(
            "ALLOCATION_WRITER_DELIVERY mode={mode:?} files=16 new_dirs_per_file=3 \
            commands={count} commands_per_file={} elapsed_ms={} filesystem_effects=false",
            count / 16,
            elapsed.as_millis()
        );
        let expected = match mode {
            DeliverySetup::MainEquivalent => 96,
            DeliverySetup::BeforeBatching => 224,
            DeliverySetup::Batched => 192,
            DeliverySetup::Chain => 80,
        };
        assert_eq!(count, expected);
        let commits = match mode {
            DeliverySetup::MainEquivalent => 1,
            DeliverySetup::Chain => 2,
            _ => 9,
        };
        eprintln!(
            "ALLOCATION_WRITER_DELIVERY mode={mode:?} allocation_commits_per_file={commits} \
            commit_count_source=actual_call_sequence_excluding_setup_state_capacity_and_copy"
        );
    }
}

thread_local! {
    static CHAIN_COMMITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
fn count_chain_commits(stage: &'static str) -> std::io::Result<()> {
    if matches!(
        stage,
        "destination_chain_prepare_after_commit" | "destination_chain_attach_after_commit"
    ) {
        CHAIN_COMMITS.with(|count| count.set(count.get() + 1));
    }
    Ok(())
}
pub(super) fn chain_proposal(
    auth: &AllocationAuthorization,
) -> crate::allocations::chain::PreparedChain {
    use crate::allocations::chain::{ChainParent, ChainPlan, PreparedChain};
    let entries = [
        (
            AllocationKind::Directory,
            "1",
            ChainParent::Known(object(10), 0o755),
        ),
        (
            AllocationKind::Directory,
            "1/.staging",
            ChainParent::Prior(0),
        ),
        (AllocationKind::Directory, "1/nest", ChainParent::Prior(0)),
        (
            AllocationKind::Payload,
            "1/.staging/1.part",
            ChainParent::Prior(1),
        ),
    ];
    PreparedChain {
        authorization: auth.clone(),
        plans: entries
            .into_iter()
            .enumerate()
            .map(|(slot, (kind, path, parent))| ChainPlan {
                batch: 0,
                slot,
                count: 4,
                job: 1,
                file: 0,
                kind,
                attempt: if kind == AllocationKind::Directory {
                    0
                } else {
                    1
                },
                root_path: "/mnt/archive".into(),
                relative_path: path.into(),
                root: object(10),
                namespace: object(12),
                root_mode: 0o755,
                namespace_mode: 0o700,
                parent,
            })
            .collect(),
    }
}
fn chain_records(chain: &crate::allocations::chain::PreparedChain) -> Vec<AllocationRecord> {
    chain_records_at(chain, 20)
}
fn chain_records_at(
    chain: &crate::allocations::chain::PreparedChain,
    first_inode: u64,
) -> Vec<AllocationRecord> {
    use crate::allocations::{AllocationPhase, chain::ChainParent};
    let mut result: Vec<AllocationRecord> = Vec::new();
    for p in &chain.plans {
        let (parent, mode) = match &p.parent {
            ChainParent::Known(parent, mode) => (parent.clone(), *mode),
            ChainParent::Prior(slot) => (
                result[*slot].receipt.as_ref().unwrap().object.clone(),
                0o700,
            ),
        };
        let mut obs = observation(p.kind, &p.relative_path, parent.inode);
        obs.job_id = p.job;
        obs.file_index = p.file_index();
        obs.attempt = p.attempt;
        obs.root_path = p.root_path.clone();
        obs.root = p.root.clone();
        obs.namespace = p.namespace.clone();
        obs.parent = parent;
        obs.directory_modes = [p.root_mode, mode, p.namespace_mode];
        let proof = AllocationReceipt {
            allocation_id: p.id(),
            descriptor_sha256: allocation_digest(&chain.authorization, &obs).unwrap(),
            object: object(first_inode + p.slot as u64),
            mode: if p.kind == AllocationKind::Directory {
                0o700
            } else {
                0o600
            },
            synced: true,
        };
        result.push(AllocationRecord {
            id: p.id(),
            authorization: chain.authorization.clone(),
            observation: obs,
            phase: AllocationPhase::Receipted,
            receipt: Some(proof),
        });
    }
    result
}
fn assert_whole_chain_prepared(store: &Store) {
    store
        .call(|db| {
            let (count, prepared): (i64, i64) = db.connection.query_row(
                concat!(
                    "SELECT count(*),sum(phase=0 AND receipt IS NULL ",
                    "AND substr(observation,1,3)='P1;') FROM allocation_intents"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!((count, prepared), (4, 4));
            Ok(())
        })
        .unwrap();
    assert!(store.transfer(1, 0).unwrap().is_none());
}
#[test]
fn destination_chain_prepares_all_members_and_attaches_all_receipts_atomically() {
    let (f, store, auth) = setup();
    let chain = store
        .prepare_destination_chain(chain_proposal(&auth), checkpoint)
        .unwrap();
    assert_whole_chain_prepared(&store);
    let records = chain_records(&chain);
    chain.check_records(&records).unwrap();
    store
        .save_destination_chain_transfer(&transfer(), &records, checkpoint)
        .unwrap();
    assert_eq!(store.transfer(1, 0).unwrap(), Some(transfer()));
    store
        .call(|db| {
            let count: i64 = db.connection.query_row(
                concat!(
                    "SELECT count(*) FROM allocation_intents ",
                    "WHERE phase=2 AND substr(observation,1,3)='O1;'"
                ),
                [],
                |r| r.get(0),
            )?;
            assert_eq!(count, 4);
            Ok(())
        })
        .unwrap();
    drop(store);
    drop(Store::open(f.db()).unwrap());
}
#[test]
fn destination_chain_pending_reopen_and_corrupt_last_parent_refuse() {
    for corrupt in [false, true] {
        let (f, store, auth) = setup();
        let chain = store
            .prepare_destination_chain(chain_proposal(&auth), checkpoint)
            .unwrap();
        if corrupt {
            let mut last = chain.plans.last().unwrap().clone();
            last.parent = crate::allocations::chain::ChainParent::Prior(2);
            let raw = last.encode().unwrap();
            let id = last.id();
            store
                .call(move |db| {
                    db.connection.execute(
                        "UPDATE allocation_intents SET observation=?2 WHERE allocation_id=?1",
                        params![id, raw],
                    )?;
                    Ok(())
                })
                .unwrap();
        }
        drop(store);
        if corrupt {
            assert!(matches!(Store::open(f.db()), Err(StoreError::CorruptState)));
        } else {
            let reopened = Store::open(f.db()).unwrap();
            assert!(matches!(
                reopened.get_for_effect(1),
                Err(StoreError::AllocationRecoveryRequired)
            ));
        }
    }
}
#[test]
fn destination_chain_attach_refusal_or_sql_error_preserves_entire_prepared_permission() {
    for refusal in ["cancel", "capacity", "sql", "missing", "parent"] {
        let (_f, store, auth) = setup();
        let chain = store
            .prepare_destination_chain(chain_proposal(&auth), checkpoint)
            .unwrap();
        let mut records = chain_records(&chain);
        match refusal {
            "cancel" => {
                store.admin_cancel(1, "operator", 1).unwrap();
            }
            "capacity" => store.configure_limits(10, 1).unwrap(),
            "sql" => store
                .call(|db| {
                    db.connection.execute_batch(concat!(
                        "CREATE TRIGGER fail_chain BEFORE INSERT ON transfers ",
                        "BEGIN SELECT RAISE(ABORT,'injected chain rollback'); END;"
                    ))?;
                    Ok(())
                })
                .unwrap(),
            "missing" => {
                records.pop();
            }
            _ => {
                records[3].observation.parent = object(99);
            }
        }
        let error = store
            .save_destination_chain_transfer(&transfer(), &records, checkpoint)
            .expect_err("chain must not attach partial/invalid or refused effects");
        if refusal == "sql" {
            assert!(error.to_string().contains("injected chain rollback"));
        }
        if refusal == "cancel" {
            assert!(matches!(error, StoreError::Cancelled));
        }
        if refusal == "capacity" {
            assert!(matches!(error, StoreError::AdmissionFull));
        }
        if matches!(refusal, "cancel" | "capacity") {
            assert_whole_chain_receipted(&store);
        } else {
            assert_whole_chain_prepared(&store);
        }
    }
}
fn chain_cut_before(stage: &'static str) -> std::io::Result<()> {
    if stage == "destination_chain_attach_before_commit" {
        return Err(std::io::Error::other("injected chain before COMMIT"));
    }
    Ok(())
}
fn chain_cut_after(stage: &'static str) -> std::io::Result<()> {
    if stage == "destination_chain_attach_after_commit" {
        return Err(std::io::Error::other("injected chain after COMMIT"));
    }
    Ok(())
}
#[test]
fn destination_chain_commit_cuts_have_no_partial_resolution_or_normal_permission() {
    use crate::allocations::AllocationCheckpoint;
    for (cut, applied, text) in [
        (
            chain_cut_before as AllocationCheckpoint,
            false,
            "injected chain before COMMIT",
        ),
        (
            chain_cut_after as AllocationCheckpoint,
            true,
            "injected chain after COMMIT",
        ),
    ] {
        let (f, store, auth) = setup();
        let chain = store
            .prepare_destination_chain(chain_proposal(&auth), checkpoint)
            .unwrap();
        let error = store
            .save_destination_chain_transfer(&transfer(), &chain_records(&chain), cut)
            .expect_err("injected batch COMMIT cut");
        assert!(error.to_string().contains(text));
        if applied {
            assert_eq!(store.transfer(1, 0).unwrap(), Some(transfer()));
        } else {
            assert_whole_chain_prepared(&store);
        }
        drop(store);
        let reopened = Store::open(f.db());
        if applied {
            drop(reopened.unwrap());
        } else {
            let reopened = reopened.unwrap();
            assert!(matches!(
                reopened.get_for_effect(1),
                Err(StoreError::AllocationRecoveryRequired)
            ));
        }
    }
}
#[test]
fn destination_chain_no_create_is_exact_and_keeps_sequence_consumed() {
    let (f, store, auth) = setup();
    let chain = store
        .prepare_destination_chain(chain_proposal(&auth), checkpoint)
        .unwrap();
    let mut wrong = chain.clone();
    wrong.authorization.worker_epoch = "wrong".into();
    assert!(
        store
            .retire_destination_chain_no_create(&wrong, checkpoint)
            .is_err()
    );
    assert_whole_chain_prepared(&store);
    let maximum = chain.plans.last().unwrap().id();
    store
        .retire_destination_chain_no_create(&chain, checkpoint)
        .unwrap();
    store
        .call(move |db| {
            let count: i64 =
                db.connection
                    .query_row("SELECT count(*) FROM allocation_intents", [], |r| r.get(0))?;
            let next: i64 =
                db.connection
                    .query_row("SELECT next_id FROM allocation_sequence", [], |r| r.get(0))?;
            assert_eq!(count, 0);
            assert!(next > maximum);
            Ok(())
        })
        .unwrap();
    drop(store);
    drop(Store::open(f.db()).unwrap());
}

#[test]
fn chain_codec_and_future_parent_permissions_refuse_before_prepare() {
    let (_f, store, auth) = setup();
    let proposal = chain_proposal(&auth);
    for p in &proposal.plans {
        let raw = p.encode().unwrap();
        assert_eq!(
            crate::allocations::chain::ChainPlan::decode(&raw).unwrap(),
            *p
        );
        assert!(
            AllocationObservation::decode(&raw).is_err(),
            "old O1-only readers must refuse P1"
        );
    }
    for mutation in 0..4 {
        let mut bad = proposal.clone();
        match mutation {
            0 => bad.plans[1].parent = crate::allocations::chain::ChainParent::Prior(3),
            1 => bad.plans[3].relative_path = "1/.staging/other.part".into(),
            2 => bad.plans[3].count = 3,
            _ => bad.authorization.scope_pin = "other".into(),
        }
        assert!(store.prepare_destination_chain(bad, checkpoint).is_err());
        store
            .call(|db| {
                let count: i64 = db.connection.query_row(
                    "SELECT count(*) FROM allocation_intents",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(count, 0);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn destination_chain_later_flat_file_and_manifest_attach_without_repeating_parent_commits() {
    use crate::allocations::chain::{ChainParent, PreparedChain};
    let (f, store, auth) = setup_files(&["nest/data", "empty"]);
    let first = store
        .prepare_destination_chain(chain_proposal(&auth), checkpoint)
        .unwrap();
    store
        .save_destination_chain_transfer(&transfer(), &chain_records(&first), checkpoint)
        .unwrap();
    let mut directory = chain_proposal(&auth).plans[0].clone();
    directory.file = 1;
    directory.count = 2;
    directory.relative_path = "1/.staging/1".into();
    directory.parent = ChainParent::Known(object(21), 0o700);
    let mut payload = directory.clone();
    payload.slot = 1;
    payload.kind = AllocationKind::Payload;
    payload.attempt = 1;
    payload.relative_path = "1/.staging/1/1.part".into();
    payload.parent = ChainParent::Prior(0);
    let second = store
        .prepare_destination_chain(
            PreparedChain {
                authorization: auth.clone(),
                plans: vec![directory, payload],
            },
            checkpoint,
        )
        .unwrap();
    let mut t = transfer();
    t.file_index = 1;
    t.relative_name = "empty".into();
    t.parent = object(20);
    t.staging_directory = object(30);
    t.stage = object(31);
    store
        .save_destination_chain_transfer(&t, &chain_records_at(&second, 30), checkpoint)
        .unwrap();
    published(&store, &transfer());
    published(&store, &t);
    store.configure_limits(10, 1).unwrap(); // Manifests add no retained payload bytes.
    let mut m = ManifestRecord {
        job_id: 1,
        bytes: "manifest".into(),
        sha256: "a".repeat(64),
        phase: 0,
        object: None,
    };
    store.save_manifest(&m).unwrap();
    let mut plan = chain_proposal(&auth).plans[0].clone();
    plan.count = 1;
    plan.kind = AllocationKind::Manifest;
    plan.attempt = 1;
    plan.relative_path = "1/.staging/COMMITTED.part".into();
    plan.parent = ChainParent::Known(object(21), 0o700);
    let manifest = store
        .prepare_destination_chain(
            PreparedChain {
                authorization: auth,
                plans: vec![plan],
            },
            checkpoint,
        )
        .unwrap();
    let proof = chain_records_at(&manifest, 40);
    m.phase = 1;
    m.object = Some(object(40));
    store
        .save_destination_chain_manifest(&m, &proof, checkpoint)
        .unwrap();
    assert_eq!(store.manifest(1).unwrap(), Some(m));
    drop(store);
    drop(Store::open(f.db()).unwrap());
}

#[test]
fn destination_chain_manifest_resolution_rolls_back_with_normal_fact() {
    use crate::allocations::chain::{ChainParent, PreparedChain};
    let (_f, store, auth) = setup();
    let r = records(&store, &auth);
    store.save_allocated_transfer(&transfer(), &r).unwrap();
    published(&store, &transfer());
    let mut m = ManifestRecord {
        job_id: 1,
        bytes: "manifest".into(),
        sha256: "a".repeat(64),
        phase: 0,
        object: None,
    };
    store.save_manifest(&m).unwrap();
    let mut p = chain_proposal(&auth).plans[0].clone();
    p.count = 1;
    p.kind = AllocationKind::Manifest;
    p.attempt = 1;
    p.relative_path = "1/.staging/COMMITTED.part".into();
    p.parent = ChainParent::Known(object(21), 0o700);
    let chain = store
        .prepare_destination_chain(
            PreparedChain {
                authorization: auth,
                plans: vec![p],
            },
            checkpoint,
        )
        .unwrap();
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_manifest_chain BEFORE UPDATE ON manifests ",
                "BEGIN SELECT RAISE(ABORT,'injected manifest chain rollback'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    m.phase = 1;
    m.object = Some(object(40));
    let error = store
        .save_destination_chain_manifest(&m, &chain_records_at(&chain, 40), checkpoint)
        .expect_err("normal manifest write must roll back resolved chain");
    assert!(
        error
            .to_string()
            .contains("injected manifest chain rollback")
    );
    assert_eq!(store.manifest(1).unwrap().unwrap().phase, 0);
    store
        .call(|db| {
            let count: i64 = db.connection.query_row(
                concat!(
                    "SELECT count(*) FROM allocation_intents WHERE kind=3 AND phase=0 ",
                    "AND receipt IS NULL AND substr(observation,1,3)='P1;'"
                ),
                [],
                |r| r.get(0),
            )?;
            assert_eq!(count, 1);
            Ok(())
        })
        .unwrap();
}

fn assert_whole_chain_receipted(store: &Store) {
    let rows = store.pending_allocation_objects_for_job(1, 0, 64).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter().all(
            |r| r.phase == crate::allocations::AllocationPhase::Receipted && r.receipt.is_some()
        )
    );
    assert!(store.transfer(1, 0).unwrap().is_none());
}

#[test]
fn cancel_during_chain_keeps_every_positive_receipt_across_reopen() {
    let (f, store, auth) = setup();
    let chain = store
        .prepare_destination_chain(chain_proposal(&auth), checkpoint)
        .unwrap();
    let records = chain_records(&chain);
    store.admin_cancel(1, "operator", 1).unwrap();
    assert!(matches!(
        store.save_destination_chain_transfer(&transfer(), &records, checkpoint),
        Err(StoreError::Cancelled)
    ));
    assert_whole_chain_receipted(&store);
    drop(store);
    let reopened = Store::open(f.db()).unwrap();
    assert_whole_chain_receipted(&reopened);
    assert!(matches!(
        reopened.get_for_effect(1),
        Err(StoreError::AllocationRecoveryRequired)
    ));
}

#[test]
fn prepared_chain_pages_count_groups_and_never_split_or_accept_a_mid_group_cursor() {
    use crate::allocations::PendingAllocation;
    let (f, store, auth) = setup();
    let chain = store
        .prepare_destination_chain(chain_proposal(&auth), checkpoint)
        .unwrap();
    let page = store.pending_allocations(0, 1).unwrap();
    assert_eq!(page, vec![PendingAllocation::Chain(chain.clone())]);
    assert_eq!(page[0].member_count(), 4);
    assert_eq!(page[0].first_id(), chain.plans[0].id());
    assert_eq!(page[0].last_id(), chain.plans[3].id());
    for slot in 0..3 {
        assert!(matches!(
            store.pending_allocations(chain.plans[slot].id(), 1),
            Err(StoreError::InvalidContext)
        ));
    }
    assert!(
        store
            .pending_allocations(page[0].last_id(), 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.pending_allocations_for_job(1, 0, 1).unwrap(), page);
    store
        .mark_pending_allocation_fence(&page[0], "prepared group control", 1)
        .unwrap();
    assert_whole_chain_prepared(&store);
    assert!(store.allocation_fenced(1).unwrap());
    drop(store);
    let inspected = StateInspection::open(f.db()).unwrap();
    assert_eq!(inspected.pending_allocations(0, 1).unwrap(), page);
    assert_eq!(inspected.connection.total_changes(), 0);
}

#[test]
fn prepared_chain_page_cursor_resumes_at_the_next_object_without_duplicate_members() {
    use crate::allocations::PendingAllocation;
    let (f, store, auth) = setup();
    let chain = store
        .prepare_destination_chain(chain_proposal(&auth), checkpoint)
        .unwrap();
    let input = Submission::new(
        "g",
        "next-group",
        "/mnt/recordings/current",
        vec![FileSpec::new("other", None).unwrap()],
    )
    .unwrap();
    let mut c = context();
    c.policy.group_by_generator = false;
    c.destination_binding = Some("binding".into());
    let job = store.accept(&input, &c).unwrap();
    store.pin_destination(job.job_id, "binding", "pin").unwrap();
    let claim = intent_for(&job, 0, 7);
    store.begin_claim(&claim).unwrap();
    store.finish_claim(&claim).unwrap();
    let mut obs = observation(AllocationKind::Directory, "2", 10);
    obs.job_id = job.job_id;
    let object = store
        .prepare_destination_allocation(auth, obs, checkpoint)
        .unwrap();
    let one = store.pending_allocations(0, 1).unwrap();
    assert_eq!(one, vec![PendingAllocation::Chain(chain)]);
    let two = store.pending_allocations(one[0].last_id(), 1).unwrap();
    assert_eq!(two, vec![PendingAllocation::Object(Box::new(object))]);
    assert!(
        store
            .pending_allocations(two[0].last_id(), 1)
            .unwrap()
            .is_empty()
    );
    let all = store.pending_allocations(0, 64).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        all.iter()
            .map(PendingAllocation::member_count)
            .sum::<usize>(),
        5
    );
    drop(store);
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.pending_allocations(one[0].last_id(), 1).unwrap(), two);
    assert_eq!(state.connection.total_changes(), 0);
}

#[test]
fn cancelled_manifest_chain_keeps_its_receipt_without_manifest_write_permission() {
    use crate::allocations::chain::{ChainParent, PreparedChain};
    let (f, store, auth) = setup();
    let r = records(&store, &auth);
    store.save_allocated_transfer(&transfer(), &r).unwrap();
    published(&store, &transfer());
    let mut m = ManifestRecord {
        job_id: 1,
        bytes: "manifest".into(),
        sha256: "a".repeat(64),
        phase: 0,
        object: None,
    };
    store.save_manifest(&m).unwrap();
    let mut plan = chain_proposal(&auth).plans[0].clone();
    plan.count = 1;
    plan.kind = AllocationKind::Manifest;
    plan.attempt = 1;
    plan.relative_path = "1/.staging/COMMITTED.part".into();
    plan.parent = ChainParent::Known(object(21), 0o700);
    let chain = store
        .prepare_destination_chain(
            PreparedChain {
                authorization: auth,
                plans: vec![plan],
            },
            checkpoint,
        )
        .unwrap();
    let proof = chain_records_at(&chain, 40);
    store.admin_cancel(1, "operator", 1).unwrap();
    m.phase = 1;
    m.object = Some(object(40));
    assert!(matches!(
        store.save_destination_chain_manifest(&m, &proof, checkpoint),
        Err(StoreError::Cancelled)
    ));
    assert_eq!(store.manifest(1).unwrap().unwrap().phase, 0);
    let pending = store.pending_allocation_objects_for_job(1, 0, 64).unwrap();
    assert_eq!(pending, proof);
    drop(store);
    let reopened = Store::open(f.db()).unwrap();
    assert_eq!(
        reopened
            .pending_allocation_objects_for_job(1, 0, 64)
            .unwrap(),
        proof
    );
    assert_eq!(reopened.manifest(1).unwrap().unwrap().phase, 0);
}

#[test]
fn prepared_chain_count_missing_member_and_partial_phase_refuse_group_inspection() {
    for fault in ["count", "missing", "phase", "zero"] {
        let (f, store, auth) = setup();
        let chain = store
            .prepare_destination_chain(chain_proposal(&auth), checkpoint)
            .unwrap();
        let first = chain.plans[0].id();
        let last = chain.plans[3].id();
        let mut wrong = chain.plans[0].clone();
        wrong.count = 3;
        let raw = wrong.encode().unwrap();
        let mut zero = chain.plans[0].clone();
        zero.batch = 0;
        zero.slot = 1;
        let zero = zero.encode().unwrap();
        let receipt = chain_records(&chain)[3]
            .receipt
            .as_ref()
            .unwrap()
            .encode()
            .unwrap();
        store
            .call(move |db| {
                match fault {
                    "count" => {
                        db.connection.execute(
                            "UPDATE allocation_intents SET observation=?2 WHERE allocation_id=?1",
                            params![first, raw],
                        )?;
                    }
                    "missing" => {
                        db.connection.execute(
                            "DELETE FROM allocation_intents WHERE allocation_id=?1",
                            [last],
                        )?;
                    }
                    "zero" => {
                        db.connection.execute(
                            "UPDATE allocation_intents SET observation=?2 WHERE allocation_id=?1",
                            params![first, zero],
                        )?;
                    }
                    _ => {
                        db.connection.execute(
                            "UPDATE allocation_intents SET phase=1,receipt=?2 \
                             WHERE allocation_id=?1",
                            params![last, receipt],
                        )?;
                    }
                }
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(
                store.pending_allocations(0, 1),
                Err(StoreError::CorruptState)
            ),
            "{fault}: invalid groups must never become partial pages"
        );
        drop(store);
        assert!(
            matches!(Store::open(f.db()), Err(StoreError::CorruptState)),
            "{fault}"
        );
    }
}

fn quarantined_destination_checkpoint(_: &'static str) -> std::io::Result<()> {
    panic!("quarantined destination reached a dispatch/commit checkpoint")
}
#[test]
fn quarantine_blocks_destination_objects_and_normal_delivery_without_mutation() {
    use super::custody_facts::{blocked, marker};
    use crate::allocations::AllocationPhase;
    for resolved in [false, true] {
        for stage in ["prepared", "receipted", "attached"] {
            let (f, s, auth) = setup();
            let mut rows = Vec::new();
            for (kind, path, parent, inode) in [
                (AllocationKind::Directory, "1", 10, 20),
                (AllocationKind::Directory, "1/.staging", 20, 21),
                (AllocationKind::Directory, "1/nest", 20, 22),
                (AllocationKind::Payload, "1/.staging/1.part", 21, 23),
            ] {
                let p = prepare(&s, &auth, observation(kind, path, parent));
                rows.push(if kind == AllocationKind::Payload && stage == "prepared" {
                    p
                } else {
                    receipt(&s, &p, inode)
                });
            }
            if stage == "attached" {
                s.save_allocated_transfer(&transfer(), &rows).unwrap();
                for row in &mut rows {
                    row.phase = AllocationPhase::Attached;
                }
            }
            let other = ready_job(&s);
            marker(&s, 1, resolved);
            let before = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            assert!(!s.delivery_candidates(500, 32).unwrap().contains(&1));
            assert!(
                s.delivery_candidates(500, 32)
                    .unwrap()
                    .contains(&other.job_id)
            );
            assert!(!s.is_delivery_candidate(1, 500).unwrap());
            blocked(s.delivery_file_state(1, 0, vec![]));
            blocked(s.transfer_capacity(1, 0));
            blocked(s.validate_destination_directory(1, "1", &object(20)));
            for row in &rows {
                blocked(s.prepare_destination_allocation(
                    auth.clone(),
                    row.observation.clone(),
                    quarantined_destination_checkpoint,
                ));
                blocked(s.resume_destination_allocation(
                    auth.clone(),
                    row.observation.clone(),
                    quarantined_destination_checkpoint,
                ));
                blocked(s.retire_destination_allocation_no_create(
                    row,
                    quarantined_destination_checkpoint,
                ));
                let proof = AllocationReceipt {
                    allocation_id: row.id,
                    descriptor_sha256: allocation_digest(&row.authorization, &row.observation)
                        .unwrap(),
                    object: object(30),
                    mode: 0o600,
                    synced: true,
                };
                blocked(s.receipt_destination_allocation(
                    row,
                    proof,
                    quarantined_destination_checkpoint,
                ));
            }
            blocked(s.save_allocated_transfer(&transfer(), &rows));
            let mut t = transfer();
            for phase in [
                TransferPhase::Intent,
                TransferPhase::Copied,
                TransferPhase::Verified,
                TransferPhase::PublishIntent,
                TransferPhase::Published,
            ] {
                t.phase = phase;
                if phase != TransferPhase::Intent {
                    t.sha256 = Some("a".repeat(64));
                    t.stage.size = 7;
                }
                blocked(s.save_transfer(&t));
            }
            let mut m = ManifestRecord {
                job_id: 1,
                bytes: "manifest".into(),
                sha256: "b".repeat(64),
                phase: 0,
                object: None,
            };
            for phase in 0..=4 {
                m.phase = phase;
                m.object = (phase > 0).then(|| object(70));
                blocked(s.save_manifest(&m));
            }
            assert_eq!(
                before,
                s.call(|db| Ok(retained_table_rows(&db.connection)))
                    .unwrap()
            );
            drop(s);
            assert!(matches!(
                Store::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ));
        }
    }
}

#[test]
fn quarantine_keeps_prepared_chains_whole_for_payload_and_manifest() {
    use super::custody_facts::{blocked, marker};
    use crate::allocations::chain::{ChainParent, PreparedChain};
    for resolved in [false, true] {
        for manifest in [false, true] {
            let (_f, s, auth) = setup();
            let m = ManifestRecord {
                job_id: 1,
                bytes: "manifest".into(),
                sha256: "a".repeat(64),
                phase: 0,
                object: None,
            };
            let proposal = if manifest {
                let rows = records(&s, &auth);
                s.save_allocated_transfer(&transfer(), &rows).unwrap();
                published(&s, &transfer());
                s.save_manifest(&m).unwrap();
                let mut p = chain_proposal(&auth).plans[0].clone();
                p.count = 1;
                p.kind = AllocationKind::Manifest;
                p.attempt = 1;
                p.relative_path = "1/.staging/COMMITTED.part".into();
                p.parent = ChainParent::Known(object(21), 0o700);
                PreparedChain {
                    authorization: auth.clone(),
                    plans: vec![p],
                }
            } else {
                chain_proposal(&auth)
            };
            let chain = s
                .prepare_destination_chain(proposal.clone(), checkpoint)
                .unwrap();
            let proofs = chain_records_at(&chain, if manifest { 70 } else { 20 });
            let other = ready_job(&s);
            marker(&s, 1, resolved);
            let before = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            let page = s.pending_allocation_jobs(0, None).unwrap();
            assert!(page.jobs.is_empty());
            assert_eq!(page.quarantined_jobs, vec![1]);
            assert!(page.complete);
            assert_eq!(page.last, chain.plans.last().unwrap().id());
            let raw = s.pending_allocations_for_job(1, 0, 64).unwrap();
            assert_eq!(raw.len(), 1);
            assert_eq!(raw[0].member_count(), chain.plans.len());
            assert!(matches!(
                &raw[0],
                crate::allocations::PendingAllocation::Chain(_)
            ));
            blocked(s.prepare_destination_chain(proposal, quarantined_destination_checkpoint));
            blocked(
                s.retire_destination_chain_no_create(&chain, quarantined_destination_checkpoint),
            );
            if manifest {
                let mut next = m.clone();
                next.phase = 1;
                next.object = proofs[0].receipt.as_ref().map(|r| r.object.clone());
                blocked(s.save_destination_chain_manifest(
                    &next,
                    &proofs,
                    quarantined_destination_checkpoint,
                ));
                blocked(s.save_allocated_manifest(&next, &proofs));
                // Public context refusal and the writer's authoritative-group guard
                // independently prohibit resolving Q through an unmarked job.
                next.job_id = other.job_id;
                assert!(matches!(
                    s.save_allocated_manifest(&next, &proofs),
                    Err(StoreError::InvalidContext)
                ));
                let proofs = proofs.clone();
                blocked(s.call(move |db| db.save_manifest_allocations(&next, &proofs)));
            } else {
                blocked(s.save_destination_chain_transfer(
                    &transfer(),
                    &proofs,
                    quarantined_destination_checkpoint,
                ));
                blocked(s.save_allocated_transfer(&transfer(), &proofs));
                let mut unrelated = transfer();
                unrelated.job_id = other.job_id;
                assert!(matches!(
                    s.save_allocated_transfer(&unrelated, &proofs),
                    Err(StoreError::InvalidContext)
                ));
                let proofs = proofs.clone();
                blocked(s.call(move |db| db.save_transfer_allocations(&unrelated, &proofs)));
            }
            assert_eq!(
                before,
                s.call(|db| Ok(retained_table_rows(&db.connection)))
                    .unwrap(),
                "chain resolved or lost receipt: manifest={manifest}, resolved={resolved}"
            );
        }
    }
}
