use super::*;
use crate::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationPhase,
    AllocationReceipt, ClaimAllocation, ClaimAllocationRetirement, allocation_digest,
};
fn setup() -> (
    Fixture,
    Store,
    AllocationAuthorization,
    AllocationObservation,
) {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    store
        .enroll_source("/mnt/recordings", "binding", "pin")
        .unwrap();
    let job = store
        .accept(&input("g", "journal", "data"), &context())
        .unwrap();
    let identity = |inode| ObjectIdentity {
        birth_time: None,
        device: 1,
        inode,
        uid: 1000,
        size: 7,
        modified_seconds: 1,
        modified_nanos: 0,
        links: 1,
    };
    let auth = AllocationAuthorization {
        instance_id: store.instance_id().unwrap(),
        worker_epoch: "epoch".into(),
        binding: "binding".into(),
        scope_pin: "pin".into(),
    };
    let obs = AllocationObservation {
        kind: AllocationKind::Claim,
        job_id: job.job_id,
        file_index: 0,
        attempt: 0,
        root_path: "/mnt/recordings".into(),
        relative_path: format!(".file-mover/{}-0", job.job_id),
        root: identity(10),
        parent: identity(11),
        namespace: identity(12),
        directory_modes: [0o755, 0o755, 0o700],
        source_name: Some("current/data".into()),
        source: Some(identity(13)),
        expected_size: None,
        size_policy_enabled: false,
    };
    (f, store, auth, obs)
}
fn prepared(
    store: &Store,
    auth: AllocationAuthorization,
    obs: AllocationObservation,
) -> ClaimAllocation {
    store
        .prepare_claim_allocation(auth, obs, false, || 0, checkpoint)
        .unwrap()
        .unwrap()
}
fn receipted(store: &Store, record: &ClaimAllocation) -> ClaimAllocation {
    let mut object = record.observation.namespace.clone();
    object.inode = 20;
    let r = AllocationReceipt {
        allocation_id: record.id,
        descriptor_sha256: allocation_digest(&record.authorization, &record.observation).unwrap(),
        object,
        mode: 0o700,
        synced: true,
    };
    store
        .receipt_claim_allocation(record, r, checkpoint)
        .unwrap()
}

#[test]
fn claim_allocation_attachment_and_history_are_transactional() {
    let (f, store, auth, obs) = setup();
    let id = obs.job_id;
    store.configure_limits(10, 7).unwrap();
    let p = prepared(&store, auth.clone(), obs.clone());
    let mut second = obs.clone();
    second.file_index = 1;
    second.relative_path = format!(".file-mover/{id}-1");
    second.source_name = Some("current/telemetry/events".into());
    second.expected_size = Some(u64::MAX);
    second.source.as_mut().unwrap().inode = 14;
    assert!(matches!(
        store.prepare_claim_allocation(auth.clone(), second, false, || 0, checkpoint),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    assert!(matches!(
        store.prepare_claim_allocation(auth, obs, false, || 0, checkpoint),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    assert!(store.claim_intent(id, 0).unwrap().is_none());
    assert!(matches!(
        store.begin_claim(&p.intent().unwrap()),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    let r = receipted(&store, &p);
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_attach BEFORE INSERT ON claims ",
                "BEGIN SELECT RAISE(ABORT,'injected allocation attach'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    let error = store
        .attach_claim_allocation(&r, false, || 0, checkpoint)
        .expect_err("rollback");
    assert!(error.to_string().contains("injected allocation attach"));
    assert_eq!(store.claim_allocation(id, 0).unwrap(), Some(r.clone()));
    assert!(store.claim_intent(id, 0).unwrap().is_none());
    store
        .call(|db| {
            db.connection.execute_batch("DROP TRIGGER fail_attach")?;
            Ok(())
        })
        .unwrap();
    store.configure_limits(10, 7).unwrap();
    assert!(
        store
            .attach_claim_allocation(&r, false, || 0, checkpoint)
            .unwrap()
    );
    assert_eq!(
        store
            .retention(Some(id))
            .unwrap()
            .unwrap()
            .source_reserved_bytes,
        7
    );
    let attached = store.claim_allocation(id, 0).unwrap().unwrap();
    assert_eq!(attached.phase, AllocationPhase::Attached);
    assert!(
        store
            .retire_claim_allocation(&attached, checkpoint)
            .is_err()
    );
    store.finish_claim(&attached.intent().unwrap()).unwrap();
    drop(store);
    let store = Store::open(f.db()).unwrap(); // Attached is ordinary recoverable custody.
    assert_eq!(
        store.claim_allocation(id, 0).unwrap(),
        Some(attached.clone())
    );
    store.admin_cancel(id, "operator", 1).unwrap();
    assert_eq!(
        store.settle_cancellations(2, || false, |_| false).unwrap(),
        1
    );
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_history BEFORE DELETE ON jobs ",
                "BEGIN SELECT RAISE(ABORT,'injected allocation history'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    let error = store
        .admin_clear(id, |_| false)
        .expect_err("history rollback");
    assert!(error.to_string().contains("injected allocation history"));
    assert_eq!(store.claim_allocation(id, 0).unwrap(), Some(attached));
    store
        .call(|db| {
            db.connection.execute_batch("DROP TRIGGER fail_history")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.admin_clear(id, |_| false).unwrap(),
        history::ClearOutcome::Cleared
    );
    assert!(store.claim_allocation(id, 0).unwrap().is_none());
    assert_eq!(
        store
            .call(|db| Ok(db.connection.query_row(
                "SELECT next_id FROM allocation_sequence",
                [],
                |r| r.get::<_, i64>(0)
            )?))
            .unwrap(),
        2
    );
    drop(store);
    drop(Store::open(f.db()).unwrap());
}

#[test]
fn claim_allocation_admission_rechecks_and_retiring_fences_settlement() {
    for cancel in [false, true] {
        let (_f, store, auth, obs) = setup();
        let id = obs.job_id;
        store.note_missing(id, 0, 0).unwrap();
        let p = store
            .prepare_claim_allocation(auth, obs, true, || 1, checkpoint)
            .unwrap()
            .unwrap();
        let r = receipted(&store, &p);
        if cancel {
            store.admin_cancel(id, "operator", 2).unwrap();
        }
        assert!(
            !store
                .attach_claim_allocation(&r, true, move || if cancel { 2 } else { 300 }, checkpoint)
                .unwrap()
        );
        assert!(store.claim_intent(id, 0).unwrap().is_none());
        assert_eq!(store.claim_allocation(id, 0).unwrap(), Some(r.clone()));
        let retiring = store.retire_claim_allocation(&r, checkpoint).unwrap();
        assert_eq!(retiring.phase, AllocationPhase::Retiring);
        assert_eq!(
            store
                .retention(Some(id))
                .unwrap()
                .unwrap()
                .source_reserved_bytes,
            7
        );
        store.admin_cancel(id, "operator", 301).unwrap();
        assert_eq!(
            store
                .settle_cancellations(302, || false, |_| false)
                .unwrap(),
            0
        );
        assert_eq!(
            store.admin_clear(id, |_| false).unwrap(),
            history::ClearOutcome::Skipped
        );
        // Exited-child removal+sync proof supplied by the trusted supervisor.
        store
            .finish_claim_allocation_retirement(
                &retiring,
                ClaimAllocationRetirement::RemovedAndSynced,
                checkpoint,
            )
            .unwrap();
        assert_eq!(
            store
                .retention(Some(id))
                .unwrap()
                .unwrap()
                .source_reserved_bytes,
            0
        );
        assert_eq!(
            store
                .settle_cancellations(303, || false, |_| false)
                .unwrap(),
            1
        );
        assert_eq!(
            store.admin_clear(id, |_| false).unwrap(),
            history::ClearOutcome::Cleared
        );
    }
}

#[test]
fn claim_allocation_pre_effect_refusal_consumes_id_without_claim_or_deletion() {
    let (_f, store, auth, obs) = setup();
    let p = prepared(&store, auth.clone(), obs.clone());
    // Discovery cannot redispatch a merely Prepared row. Cold recovery owns it.
    assert!(store.missing_retry_jobs().unwrap().is_empty());
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_no_create BEFORE DELETE ON allocation_intents ",
                "BEGIN SELECT RAISE(ABORT,'injected no-create retirement'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    let error = store
        .finish_claim_allocation_retirement(&p, ClaimAllocationRetirement::NoCreate, checkpoint)
        .expect_err("no-create rollback");
    assert!(error.to_string().contains("injected no-create retirement"));
    assert_eq!(
        store.claim_allocation(p.observation.job_id, 0).unwrap(),
        Some(p.clone())
    );
    store
        .call(|db| {
            db.connection.execute_batch("DROP TRIGGER fail_no_create")?;
            Ok(())
        })
        .unwrap();
    // Only an explicit negative receipt BEFORE any create attempt permits this.
    store
        .finish_claim_allocation_retirement(&p, ClaimAllocationRetirement::NoCreate, checkpoint)
        .unwrap();
    let next = prepared(&store, auth, obs);
    assert!(next.id > p.id);
    assert!(
        store
            .claim_intent(next.observation.job_id, 0)
            .unwrap()
            .is_none()
    );
}

#[test]
fn claim_allocation_preparation_refuses_capacity_cancel_scope_and_deadline() {
    for case in 0..4 {
        let (_f, store, mut auth, obs) = setup();
        match case {
            0 => store.configure_limits(10, 6).unwrap(),
            1 => {
                store.admin_cancel(obs.job_id, "operator", 1).unwrap();
            }
            2 => auth.scope_pin = "foreign".into(),
            _ => {
                store.note_missing(obs.job_id, 0, 0).unwrap();
            }
        }
        let result =
            store.prepare_claim_allocation(auth, obs.clone(), case == 3, || 300, checkpoint);
        match case {
            0 => assert!(matches!(result, Err(StoreError::AdmissionFull))),
            1 => assert!(matches!(result, Err(StoreError::Cancelled))),
            2 => assert!(matches!(result, Err(StoreError::InvalidContext))),
            _ => assert_eq!(result.unwrap(), None),
        }
        assert!(store.claim_allocation(obs.job_id, 0).unwrap().is_none());
        assert!(store.claim_intent(obs.job_id, 0).unwrap().is_none());
    }
}

#[test]
fn claim_allocation_receipt_commit_failure_keeps_prepared_and_cancel_pending() {
    let (f, store, auth, obs) = setup();
    let p = prepared(&store, auth, obs);
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_receipt BEFORE UPDATE ON allocation_intents ",
                "WHEN NEW.phase=1 BEGIN SELECT RAISE(ABORT,'injected allocation receipt'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    let mut object = p.observation.namespace.clone();
    object.inode = 20;
    let error = store
        .receipt_claim_allocation(
            &p,
            AllocationReceipt {
                allocation_id: p.id,
                descriptor_sha256: allocation_digest(&p.authorization, &p.observation).unwrap(),
                object,
                mode: 0o700,
                synced: true,
            },
            checkpoint,
        )
        .expect_err("injected receipt persistence failure");
    assert!(error.to_string().contains("injected allocation receipt"));
    assert_eq!(
        store.claim_allocation(p.observation.job_id, 0).unwrap(),
        Some(p.clone())
    );
    assert!(
        store
            .claim_intent(p.observation.job_id, 0)
            .unwrap()
            .is_none()
    );
    store
        .admin_cancel(p.observation.job_id, "operator", 1)
        .unwrap();
    assert_eq!(
        store.settle_cancellations(2, || false, |_| false).unwrap(),
        0
    );
    store
        .call(|db| {
            db.connection.execute_batch("DROP TRIGGER fail_receipt")?;
            Ok(())
        })
        .unwrap();
    drop(store);
    let reopened = Store::open(f.db()).unwrap();
    assert!(reopened.allocation_fenced(1).unwrap());
    assert!(matches!(
        reopened.get_for_effect(1),
        Err(StoreError::AllocationRecoveryRequired)
    ));
}

#[test]
fn claim_allocation_retirement_rollback_keeps_the_fence_and_capacity() {
    let (_f, store, auth, obs) = setup();
    let p = prepared(&store, auth, obs);
    let r = receipted(&store, &p);
    assert!(
        store
            .finish_claim_allocation_retirement(
                &p,
                ClaimAllocationRetirement::RemovedAndSynced,
                checkpoint
            )
            .is_err()
    );
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_retire BEFORE UPDATE ON allocation_intents ",
                "WHEN NEW.phase=3 BEGIN SELECT RAISE(ABORT,'injected Retiring commit'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    let error = store
        .retire_claim_allocation(&r, checkpoint)
        .expect_err("injected Retiring failure");
    assert!(error.to_string().contains("injected Retiring commit"));
    assert_eq!(
        store.claim_allocation(r.observation.job_id, 0).unwrap(),
        Some(r.clone())
    );
    store
        .call(|db| {
            db.connection.execute_batch("DROP TRIGGER fail_retire")?;
            Ok(())
        })
        .unwrap();
    let retiring = store.retire_claim_allocation(&r, checkpoint).unwrap();
    assert!(
        store
            .finish_claim_allocation_retirement(
                &retiring,
                ClaimAllocationRetirement::NoCreate,
                checkpoint
            )
            .is_err()
    );
    store
        .call(|db| {
            db.connection.execute_batch(concat!(
                "CREATE TRIGGER fail_finish BEFORE DELETE ON allocation_intents ",
                "BEGIN SELECT RAISE(ABORT,'injected retirement commit'); END;"
            ))?;
            Ok(())
        })
        .unwrap();
    let error = store
        .finish_claim_allocation_retirement(
            &retiring,
            ClaimAllocationRetirement::RemovedAndSynced,
            checkpoint,
        )
        .expect_err("injected retirement failure");
    assert!(error.to_string().contains("injected retirement commit"));
    assert_eq!(
        store.claim_allocation(r.observation.job_id, 0).unwrap(),
        Some(retiring)
    );
    assert_eq!(
        store
            .retention(Some(r.observation.job_id))
            .unwrap()
            .unwrap()
            .source_reserved_bytes,
        7
    );
}

fn checkpoint(_: &'static str) -> std::io::Result<()> {
    Ok(())
}

#[test]
fn claim_allocation_prepare_never_redispatches_an_existing_phase() {
    for phase in 0..4 {
        let (_f, store, auth, obs) = setup();
        let p = prepared(&store, auth.clone(), obs.clone());
        let record = if phase == 0 {
            p
        } else {
            let r = receipted(&store, &p);
            match phase {
                1 => r,
                2 => {
                    assert!(
                        store
                            .attach_claim_allocation(&r, false, || 0, checkpoint)
                            .unwrap()
                    );
                    store.claim_allocation(obs.job_id, 0).unwrap().unwrap()
                }
                _ => store.retire_claim_allocation(&r, checkpoint).unwrap(),
            }
        };
        assert!(matches!(
            store.prepare_claim_allocation(auth, obs.clone(), false, || 0, checkpoint),
            Err(StoreError::AllocationRecoveryRequired)
        ));
        assert_eq!(store.claim_allocation(obs.job_id, 0).unwrap(), Some(record));
    }
}

#[test]
fn claim_allocation_attach_preserves_cancel_and_capacity_refusals() {
    for cancel in [false, true] {
        let (_f, store, auth, obs) = setup();
        let p = prepared(&store, auth, obs.clone());
        let r = receipted(&store, &p);
        if cancel {
            store.admin_cancel(obs.job_id, "operator", 1).unwrap();
        } else {
            store.configure_limits(10, 1).unwrap();
        }
        let error = store
            .attach_claim_allocation(&r, false, || 0, checkpoint)
            .expect_err("post-receipt refusal");
        assert!(matches!(
            (cancel, error),
            (true, StoreError::Cancelled) | (false, StoreError::AdmissionFull)
        ));
        assert_eq!(store.claim_allocation(obs.job_id, 0).unwrap(), Some(r));
        assert!(store.claim_intent(obs.job_id, 0).unwrap().is_none());
    }
}

fn allocation_receipt(record: &ClaimAllocation) -> AllocationReceipt {
    let mut object = record.observation.namespace.clone();
    object.inode = 20;
    AllocationReceipt {
        allocation_id: record.id,
        descriptor_sha256: allocation_digest(&record.authorization, &record.observation).unwrap(),
        object,
        mode: 0o700,
        synced: true,
    }
}
fn commands(store: &Store) -> usize {
    store
        .call(|_| Ok(OWNER_COMMANDS.with(std::cell::Cell::get)))
        .unwrap()
}
fn claim_turn_sample(combined: bool, checked: bool, retry: bool) -> (usize, Duration) {
    use crate::allocations::ClaimAttachOutcome;
    let (_f, store, auth, obs) = setup();
    let start = commands(&store);
    let clock = std::time::Instant::now();
    if combined {
        let snapshot = store.claim_start_state(1, 0).unwrap().unwrap();
        assert!(snapshot.claim.is_none() && !snapshot.allocation_exists);
    } else {
        // The exact pre-optimization owner-call sequence in claim_file.
        store.get(1).unwrap().unwrap();
        if checked {
            assert!(store.claim_intent(1, 0).unwrap().is_none());
        }
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        assert!(store.claim_allocation(1, 0).unwrap().is_none());
        if retry {
            assert!(store.claim_admissible(1, || 0).unwrap());
        }
    }
    let prepared = store
        .prepare_claim_allocation(auth, obs, retry, || 0, checkpoint)
        .unwrap()
        .unwrap();
    let proof = allocation_receipt(&prepared);
    let intent = if combined {
        let result = store
            .receipt_and_attach_claim_allocation(&prepared, proof, retry, || 0, checkpoint)
            .unwrap();
        assert_eq!(result.outcome, ClaimAttachOutcome::Attached);
        assert_eq!(result.record.phase, AllocationPhase::Attached);
        result.record.intent().unwrap()
    } else {
        let receipt = store
            .receipt_claim_allocation(&prepared, proof, checkpoint)
            .unwrap();
        assert!(
            store
                .attach_claim_allocation(&receipt, retry, || 0, checkpoint)
                .unwrap()
        );
        let intent = receipt.intent().unwrap();
        assert_eq!(
            store.claim_intent(1, 0).unwrap(),
            Some((intent.clone(), false))
        );
        intent
    };
    store.finish_claim(&intent).unwrap();
    let elapsed = clock.elapsed();
    let count = commands(&store) - start - 1; // Exclude the trailing counter read.
    assert_eq!(store.claim_intent(1, 0).unwrap(), Some((intent, true)));
    (count, elapsed)
}
#[test]
fn fresh_claim_writer_turn_budget_is_four_without_redundant_admission_or_lookup() {
    for checked in [false, true] {
        for retry in [false, true] {
            let (before, _) = claim_turn_sample(false, checked, retry);
            let (after, _) = claim_turn_sample(true, checked, retry);
            assert_eq!(before, 8 + usize::from(checked) + usize::from(retry));
            assert_eq!(after, 4);
        }
    }
}
#[test]
#[ignore = "store-only command/timing microbenchmark; coordinator runs with gate SQLite flags"]
fn allocation_writer_commands_per_file_benchmark() {
    for combined in [false, true] {
        let mut count = 0;
        let mut elapsed = Duration::ZERO;
        for _ in 0..16 {
            let sample = claim_turn_sample(combined, false, true);
            count += sample.0;
            elapsed += sample.1;
        }
        eprintln!(
            "ALLOCATION_WRITER_CLAIM combined={combined} files=16 commands={count} \
            commands_per_file={} elapsed_ms={} filesystem_effects=false",
            count / 16,
            elapsed.as_millis()
        );
        assert_eq!(count, if combined { 64 } else { 144 });
    }
}
#[test]
fn combined_claim_commit_preserves_refusal_receipts_and_transaction_rollback() {
    use crate::allocations::ClaimAttachOutcome;
    for refusal in ["cancel", "deadline", "capacity", "sql"] {
        let (f, store, auth, obs) = setup();
        let p = prepared(&store, auth, obs);
        match refusal {
            "cancel" => {
                store.admin_cancel(1, "operator", 1).unwrap();
            }
            "deadline" => {
                store.note_missing(1, 0, 0).unwrap();
            }
            "capacity" => store.configure_limits(10, 1).unwrap(),
            _ => store
                .call(|db| {
                    db.connection.execute_batch(
                        "CREATE TRIGGER fail_fused BEFORE INSERT ON claims \
                     BEGIN SELECT RAISE(ABORT,'injected fused claim rollback'); END;",
                    )?;
                    Ok(())
                })
                .unwrap(),
        }
        let retry = refusal == "deadline";
        let result = store.receipt_and_attach_claim_allocation(
            &p,
            allocation_receipt(&p),
            retry,
            || i64::MAX,
            checkpoint,
        );
        if refusal == "sql" {
            let error = result.expect_err("injected SQL refusal");
            assert!(error.to_string().contains("injected fused claim rollback"));
            assert_eq!(store.claim_allocation(1, 0).unwrap(), Some(p));
            // The rollback fault has fired; restore supported DDL before reopen.
            store
                .call(|db| {
                    db.connection.execute_batch("DROP TRIGGER fail_fused")?;
                    Ok(())
                })
                .unwrap();
        } else {
            let result = result.unwrap();
            let expected = match refusal {
                "cancel" => ClaimAttachOutcome::Cancelled,
                "deadline" => ClaimAttachOutcome::Refused,
                _ => ClaimAttachOutcome::Capacity,
            };
            assert_eq!(result.outcome, expected);
            assert_eq!(result.record.phase, AllocationPhase::Receipted);
            assert!(result.record.receipt.is_some());
            assert_eq!(store.claim_allocation(1, 0).unwrap(), Some(result.record));
        }
        assert!(store.claim_intent(1, 0).unwrap().is_none());
        drop(store);
        let reopened = Store::open(f.db()).unwrap();
        assert!(reopened.claim_allocation(1, 0).unwrap().is_some());
        assert!(reopened.claim_intent(1, 0).unwrap().is_none());
        assert!(matches!(
            reopened.get_for_effect(1),
            Err(StoreError::AllocationRecoveryRequired)
        ));
    }
}

fn combined_before_commit(stage: &'static str) -> std::io::Result<()> {
    if stage == "claim_allocation_attach_before_commit" {
        return Err(std::io::Error::other("injected combined before COMMIT"));
    }
    Ok(())
}
fn combined_after_commit(stage: &'static str) -> std::io::Result<()> {
    if stage == "claim_allocation_receipt_after_commit" {
        return Err(std::io::Error::other("injected combined after COMMIT"));
    }
    Ok(())
}
#[test]
fn combined_claim_commit_cuts_never_expose_a_half_attached_normal_intent() {
    use crate::allocations::AllocationCheckpoint;
    for (point, applied, text) in [
        (
            combined_before_commit as AllocationCheckpoint,
            false,
            "injected combined before COMMIT",
        ),
        (
            combined_after_commit as AllocationCheckpoint,
            true,
            "injected combined after COMMIT",
        ),
    ] {
        let (f, store, auth, obs) = setup();
        let p = prepared(&store, auth, obs);
        let error = store
            .receipt_and_attach_claim_allocation(&p, allocation_receipt(&p), false, || 0, point)
            .expect_err("injected combined commit boundary");
        assert!(error.to_string().contains(text));
        let row = store.claim_allocation(1, 0).unwrap().unwrap();
        assert_eq!(
            row.phase,
            if applied {
                AllocationPhase::Attached
            } else {
                AllocationPhase::Prepared
            }
        );
        assert_eq!(row.receipt.is_some(), applied);
        assert_eq!(store.claim_intent(1, 0).unwrap().is_some(), applied);
        drop(store);
        let reopened = Store::open(f.db());
        if applied {
            drop(reopened.unwrap());
        } else {
            let reopened = reopened.unwrap();
            assert_eq!(reopened.claim_allocation(1, 0).unwrap(), Some(row));
            assert!(matches!(
                reopened.get_for_effect(1),
                Err(StoreError::AllocationRecoveryRequired)
            ));
        }
    }
}

fn quarantine_checkpoint_must_not_run(_: &'static str) -> std::io::Result<()> {
    panic!("quarantined claim reached a dispatch/commit checkpoint")
}

#[test]
fn quarantined_claim_actors_preserve_every_allocation_phase_and_normal_fact() {
    use super::custody_facts::{blocked, marker};
    for resolved in [false, true] {
        for phase in ["none", "prepared", "receipted", "retiring", "attached"] {
            let (f, s, auth, obs) = setup();
            let record = if phase == "none" {
                None
            } else {
                let mut p = prepared(&s, auth.clone(), obs.clone());
                if phase != "prepared" {
                    p = receipted(&s, &p);
                }
                if phase == "retiring" {
                    p = s.retire_claim_allocation(&p, checkpoint).unwrap();
                } else if phase == "attached" {
                    assert!(
                        s.attach_claim_allocation(&p, false, || 0, checkpoint)
                            .unwrap()
                    );
                    p = s.claim_allocation(1, 0).unwrap().unwrap();
                }
                Some(p)
            };
            s.note_missing(1, 1, 100).unwrap();
            let job = s.get(1).unwrap().unwrap();
            let intent = intent_for(&job, 1, u64::MAX);
            if phase == "attached" {
                // Leave only file 0's existing normal receipt unfinished. Its
                // completion would release the entire reservation ledger.
                s.begin_claim(&intent).unwrap();
                s.finish_claim(&intent).unwrap();
            }
            let mut other_context = context();
            other_context.source_relative_directory = "elsewhere".into();
            let other_input = Submission::new(
                "other",
                "other",
                "/mnt/recordings/elsewhere",
                vec![FileSpec::new("other", None).unwrap()],
            )
            .unwrap();
            let other = s.accept(&other_input, &other_context).unwrap();
            s.note_missing(other.job_id, 0, 100).unwrap();
            marker(&s, 1, resolved);
            assert!(
                !s.cancellation_requested(1).unwrap(),
                "guard must not rely on cancel"
            );
            let before = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            let jobs = s.missing_retry_jobs().unwrap();
            assert!(!jobs.iter().any(|(job, _)| *job == 1));
            assert!(jobs.iter().any(|(job, _)| *job == other.job_id));
            blocked(s.get_for_effect(1));
            blocked(s.claim_start_state(1, 1));
            blocked(s.begin_claim(&intent));
            blocked(s.begin_claim_admitted(&intent, || panic!("claim admission clock ran")));
            blocked(s.finish_claim(&intent));
            if let Some((existing, _)) = s.claim_intent(1, 0).unwrap() {
                blocked(s.finish_claim(&existing));
            }
            blocked(s.note_missing(1, 1, 101));
            blocked(s.claim_blocked(1, i64::MAX));
            blocked(s.claim_admissible(1, || panic!("retry admission clock ran")));
            blocked(s.prepare_claim_allocation(
                auth,
                obs,
                true,
                || panic!("prepare clock ran"),
                quarantine_checkpoint_must_not_run,
            ));
            blocked(s.finish_allocation_reconciliation(1));
            if let Some(p) = &record {
                blocked(s.receipt_claim_allocation(
                    p,
                    allocation_receipt(p),
                    quarantine_checkpoint_must_not_run,
                ));
                blocked(s.receipt_and_attach_claim_allocation(
                    p,
                    allocation_receipt(p),
                    true,
                    || panic!("receipt clock ran"),
                    quarantine_checkpoint_must_not_run,
                ));
                blocked(s.attach_claim_allocation(
                    p,
                    true,
                    || panic!("attach clock ran"),
                    quarantine_checkpoint_must_not_run,
                ));
                blocked(s.retire_claim_allocation(p, quarantine_checkpoint_must_not_run));
                for proof in [
                    ClaimAllocationRetirement::NoCreate,
                    ClaimAllocationRetirement::RemovedAndSynced,
                ] {
                    blocked(s.finish_claim_allocation_retirement(
                        p,
                        proof,
                        quarantine_checkpoint_must_not_run,
                    ));
                }
                blocked(s.attach_recovered_claims(
                    std::slice::from_ref(p),
                    || panic!("recovery clock ran"),
                    quarantine_checkpoint_must_not_run,
                ));
                assert_eq!(s.claim_allocation(1, 0).unwrap().as_ref(), Some(p));
            }
            // Ordinary inspection is still available; none of it grants Apply.
            assert!(s.get(1).unwrap().is_some());
            s.claim_intent(1, 0).unwrap();
            let after = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            assert_eq!(before, after, "changed state: {phase}, resolved={resolved}");
            drop(s);
            assert!(matches!(
                Store::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ));
        }
    }
}

#[test]
fn quarantined_allocation_fence_preserves_original_problem_and_failure() {
    use super::custody_facts::{blocked, marker};
    for resolved in [false, true] {
        let (_f, s, auth, obs) = setup();
        prepared(&s, auth, obs);
        let row = s.pending_allocation_objects(0, 1).unwrap().remove(0);
        s.mark_allocation_fence(&row, "prior fence", 100).unwrap();
        marker(&s, row.observation.job_id, resolved);
        let before = s
            .call(|db| Ok(retained_table_rows(&db.connection)))
            .unwrap();
        blocked(s.mark_allocation_fence(&row, "replacement fence", 300));
        blocked(s.delivery_failed(row.observation.job_id, 300));
        assert_eq!(
            before,
            s.call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap()
        );
    }
}

#[test]
fn missing_active_permit_propagates_from_attach_and_rolls_back_every_fact() {
    for fused in [false, true] {
        let (_f, store, auth, obs) = setup();
        let p = prepared(&store, auth, obs);
        let expected = if fused {
            p.clone()
        } else {
            receipted(&store, &p)
        };
        store
            .call(|db| {
                db.connection
                    .execute("DELETE FROM active_source_reservations WHERE job_id=1", [])?;
                Ok(())
            })
            .unwrap();
        let before = store
            .call(|db| Ok(retained_table_rows(&db.connection)))
            .unwrap();
        let result = if fused {
            store
                .receipt_and_attach_claim_allocation(
                    &p,
                    allocation_receipt(&p),
                    false,
                    || 0,
                    checkpoint,
                )
                .map(|_| ())
        } else {
            store
                .attach_claim_allocation(&expected, false, || 0, checkpoint)
                .map(|_| ())
        };
        assert!(matches!(result, Err(StoreError::SourcePermitMissing)));
        assert_eq!(
            store
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap(),
            before
        );
        assert_eq!(store.claim_allocation(1, 0).unwrap(), Some(expected));
        assert!(store.claim_intent(1, 0).unwrap().is_none());
    }
}

#[test]
fn cross_job_object_fence_refuses_before_allocation_prepare() {
    let (_f, store, auth, obs) = setup();
    let other = Submission::new(
        "g",
        "other-fence",
        "/mnt/recordings/current",
        vec![FileSpec::new("other", None).unwrap()],
    )
    .unwrap();
    let old = store.accept(&other, &context()).unwrap();
    super::custody_facts::marker(&store, old.job_id, false);
    let scope = custody::claim_scope(&obs.root);
    store
        .call(move |db| {
            db.connection.execute(
                "INSERT INTO quarantine_claim_fences \
            (job_id,source_scope,fence_key,kind,device,inode,private_name,record) VALUES \
            (?1,?2,'object',0,'1','13',NULL,'opaque-test')",
                params![old.job_id, scope],
            )?;
            Ok(())
        })
        .unwrap();
    let before = store
        .call(|db| Ok(retained_table_rows(&db.connection)))
        .unwrap();
    assert!(matches!(
        store.prepare_claim_allocation(auth, obs, false, || 0, checkpoint),
        Err(StoreError::SourceObjectFenced)
    ));
    assert_eq!(
        store
            .call(|db| Ok(retained_table_rows(&db.connection)))
            .unwrap(),
        before
    );
}
