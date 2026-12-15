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
        device: 1,
        inode,
        uid: 1000,
        size: 0,
        modified_seconds: 1,
        modified_nanos: 0,
        links: 1,
    }
}
fn setup() -> (Fixture, Store, AllocationAuthorization) {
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
}
fn delivery_setup_sample(mode: DeliverySetup) -> (usize, Duration) {
    let (_f, store, auth) = setup();
    store.configure_limits(10, 1_000_000).unwrap();
    let start = allocation_commands(&store);
    let clock = std::time::Instant::now();
    if matches!(mode, DeliverySetup::Batched) {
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
    } else {
        let r = records(&store, &auth); // Three directories + one payload: 8 commands.
        store.save_allocated_transfer(&transfer(), &r).unwrap();
    }
    drop(hold); // Include the unchanged lifetime reservation release turn.
    let elapsed = clock.elapsed();
    let count = allocation_commands(&store) - start - 1;
    assert_eq!(store.transfer(1, 0).unwrap(), Some(transfer()));
    (count, elapsed)
}
#[test]
fn delivery_setup_owner_turn_budget_preserves_each_new_directory_durability_barrier() {
    assert_eq!(delivery_setup_sample(DeliverySetup::MainEquivalent).0, 6);
    assert_eq!(delivery_setup_sample(DeliverySetup::BeforeBatching).0, 14);
    assert_eq!(delivery_setup_sample(DeliverySetup::Batched).0, 12);
}
#[test]
#[ignore = "store-only command/timing microbenchmark; coordinator runs with gate SQLite flags"]
fn allocation_writer_commands_per_file_benchmark() {
    for mode in [
        DeliverySetup::MainEquivalent,
        DeliverySetup::BeforeBatching,
        DeliverySetup::Batched,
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
        };
        assert_eq!(count, expected);
    }
}
