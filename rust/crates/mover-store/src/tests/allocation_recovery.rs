//! Startup/paging controls use real serialized journal transitions, not payload effects.
use super::*;
use crate::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationPhase,
    AllocationReceipt, allocation_digest,
};
fn checkpoint(_: &'static str) -> std::io::Result<()> {
    Ok(())
}
fn problem_start(store: &Store, id: i64) -> i64 {
    store
        .call(move |db| {
            Ok(db.connection.query_row(
                "SELECT started_at FROM allocation_problem_starts WHERE allocation_id=?1",
                [id],
                |row| row.get(0),
            )?)
        })
        .unwrap()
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
pub(super) fn pending_fixture() -> (Fixture, Store) {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    store
        .enroll_source("/mnt/recordings", "binding", "pin")
        .unwrap();
    let auth = AllocationAuthorization {
        instance_id: store.instance_id().unwrap(),
        worker_epoch: "epoch".into(),
        binding: "binding".into(),
        scope_pin: "pin".into(),
    };
    // Separate jobs let ordinary prepare enforce an existing job's fence.
    // Inspection skips job 1's Attached history and pages all pending phases.
    for job in 1..=4 {
        let name = format!("file{job}");
        let input = Submission::new(
            "g",
            format!("pending-page-{job}"),
            "/mnt/recordings/current",
            vec![FileSpec::new(&name, None).unwrap()],
        )
        .unwrap();
        let accepted = store.accept(&input, &context()).unwrap();
        assert_eq!(accepted.job_id, job);
        let obs = AllocationObservation {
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
            source_name: Some(format!("current/{name}")),
            source: Some(object(30 + job as u64)),
            expected_size: None,
            size_policy_enabled: false,
        };
        let prepared = store
            .prepare_claim_allocation(auth.clone(), obs.clone(), false, || 1, checkpoint)
            .unwrap()
            .unwrap();
        if job == 2 {
            continue;
        }
        let receipt = AllocationReceipt {
            allocation_id: prepared.id,
            descriptor_sha256: allocation_digest(&auth, &obs).unwrap(),
            object: object(100 + job as u64),
            mode: 0o700,
            synced: true,
        };
        let receipted = store
            .receipt_claim_allocation(&prepared, receipt, checkpoint)
            .unwrap();
        if job == 1 {
            assert!(
                store
                    .attach_claim_allocation(&receipted, false, || 1, checkpoint)
                    .unwrap()
            );
        } else if job == 4 {
            store
                .retire_claim_allocation(&receipted, checkpoint)
                .unwrap();
        }
    }
    (f, store)
}
#[test]
fn pending_allocation_pages_are_bounded_read_only_and_exclude_attached_rows() {
    let (f, store) = pending_fixture();
    let first = store.pending_allocation_objects(0, 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, 2);
    assert_eq!(first[0].phase, AllocationPhase::Prepared);
    drop(store);
    let inspected = StateInspection::open(f.db()).unwrap();
    let second = inspected
        .pending_allocation_objects(first[0].id, 2)
        .unwrap();
    assert_eq!(second.iter().map(|r| r.id).collect::<Vec<_>>(), vec![3, 4]);
    assert_eq!(second[0].phase, AllocationPhase::Receipted);
    assert_eq!(second[1].phase, AllocationPhase::Retiring);
    assert!(
        inspected
            .pending_allocation_objects(4, 64)
            .unwrap()
            .is_empty()
    );
    for (after, limit) in [(-1, 1), (0, 0), (0, 65)] {
        assert!(matches!(
            inspected.pending_allocation_objects(after, limit),
            Err(StoreError::InvalidContext)
        ));
    }
    assert_eq!(inspected.connection.total_changes(), 0);
    assert_eq!(inspected.summary().retained_jobs, 4);
}
#[test]
fn pending_page_cannot_hide_corruption_in_a_later_journal_row() {
    let (f, store) = pending_fixture();
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    c.execute(
        "UPDATE allocation_intents SET authorization='broken' WHERE allocation_id=4",
        [],
    )
    .unwrap();
    drop(c);
    assert!(matches!(
        StateInspection::open(f.db()),
        Err(StoreError::CorruptState)
    ));
}

#[test]
fn pending_facts_fence_effects_not_reads_other_jobs_or_exact_replay() {
    let (_f, store) = pending_fixture();
    let page = store.pending_allocation_jobs(0, None).unwrap();
    assert_eq!(page.jobs, vec![2, 3, 4]);
    assert!(page.complete);
    let record = store.pending_allocation_objects(0, 1).unwrap().remove(0);
    store
        .mark_allocation_fence(&record, "present without receipt", 1)
        .unwrap();
    assert!(
        store
            .status(2)
            .unwrap()
            .unwrap()
            .problem
            .unwrap()
            .diagnostic
            .starts_with("allocation 2:")
    );
    for job in [2, 3, 4] {
        assert!(store.get(job).unwrap().is_some());
        assert!(matches!(
            store.get_for_effect(job),
            Err(StoreError::AllocationRecoveryRequired)
        ));
        assert!(!store.is_delivery_candidate(job, 1).unwrap());
        assert!(matches!(
            store.resume_delivery(job, &resume_request(0), 1),
            Err(StoreError::AllocationRecoveryRequired)
        ));
    }
    assert!(store.get_for_effect(1).unwrap().is_some());
    assert_eq!(store.missing_retry_jobs().unwrap(), vec![(1, 0)]);
    // A diagnostic is not the effect gate. Clearing it cannot lift a fence.
    store
        .call(|db| {
            db.connection.execute("DELETE FROM job_problems", [])?;
            db.connection.execute("DELETE FROM delivery_failures", [])?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        store.get_for_effect(2),
        Err(StoreError::AllocationRecoveryRequired)
    ));
    for job in [2, 3, 4] {
        assert_eq!(
            store.admin_clear(job, |_| false).unwrap(),
            history::ClearOutcome::Skipped
        );
    }
    let input = Submission::new(
        "g",
        "pending-page-2",
        "/mnt/recordings/current",
        vec![FileSpec::new("file2", None).unwrap()],
    )
    .unwrap();
    assert_eq!(store.accept(&input, &context()).unwrap().job_id, 2);
    assert_eq!(store.pending_allocation_objects(0, 64).unwrap().len(), 3);
}

#[test]
fn recovered_claim_attachment_rolls_back_and_cannot_bypass_cancellation() {
    for cancel in [false, true] {
        let (f, store) = pending_fixture();
        let record = store
            .pending_allocation_objects_for_job(3, 0, 64)
            .unwrap()
            .remove(0);
        store
            .mark_allocation_fence(&record, "receipt awaiting observation", 1)
            .unwrap();
        store
            .call(|db| {
                db.connection.execute_batch(
                    "CREATE TRIGGER fail_recovered_attach BEFORE INSERT ON claims \
                 BEGIN SELECT RAISE(ABORT,'injected recovery attach'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        let error = store
            .attach_recovered_claims(std::slice::from_ref(&record), || 1, checkpoint)
            .expect_err("injected transaction failure");
        assert!(error.to_string().contains("injected recovery attach"));
        assert_eq!(
            store.pending_allocation_objects_for_job(3, 0, 64).unwrap(),
            vec![record.clone()]
        );
        assert!(store.claim_intent(3, 0).unwrap().is_none());
        store
            .call(|db| {
                db.connection
                    .execute_batch("DROP TRIGGER fail_recovered_attach")?;
                Ok(())
            })
            .unwrap();
        if cancel {
            store.admin_cancel(3, "operator", 1).unwrap();
        }
        assert_eq!(
            store
                .attach_recovered_claims(std::slice::from_ref(&record), || 2, checkpoint)
                .unwrap(),
            !cancel
        );
        if cancel {
            assert_eq!(
                store.pending_allocation_objects_for_job(3, 0, 64).unwrap(),
                vec![record]
            );
            assert_eq!(
                store.settle_cancellations(3, || false, |_| false).unwrap(),
                0
            );
        } else {
            assert!(
                store
                    .pending_allocation_objects_for_job(3, 0, 64)
                    .unwrap()
                    .is_empty()
            );
            assert!(store.claim_intent(3, 0).unwrap().is_some());
            store.finish_allocation_reconciliation(3).unwrap();
            assert!(store.status(3).unwrap().unwrap().problem.is_none());
        }
        drop(store);
        let reopened = Store::open(f.db()).unwrap();
        assert_eq!(reopened.allocation_fenced(3).unwrap(), cancel);
    }
}

#[test]
fn pending_paging_uses_three_bounded_phase_indexes_and_never_attached_history() {
    let (_f, store) = pending_fixture();
    store
        .call(|db| {
            let mut q = db.connection.prepare(
                "EXPLAIN QUERY PLAN SELECT allocation_id FROM allocation_intents \
             INDEXED BY allocation_pending WHERE phase=0 AND allocation_id>0 \
             ORDER BY allocation_id LIMIT 64",
            )?;
            let plans = q
                .query_map([], |r| r.get::<_, String>(3))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert!(plans.iter().any(|p| p.contains("allocation_pending")));
            Ok(())
        })
        .unwrap();
    let mut after = 0;
    let mut ids = Vec::new();
    loop {
        let page = store.pending_allocation_objects(after, 1).unwrap();
        let Some(row) = page.first() else { break };
        assert!(row.id > after);
        after = row.id;
        ids.push(row.id);
    }
    assert_eq!(ids, vec![2, 3, 4]);
}

#[test]
fn failed_delivery_with_pending_journal_requires_review_without_repeated_dispatch() {
    let (_f, store) = pending_fixture();
    store
        .record_problem(
            3,
            ProblemStage::Delivery,
            "staging_allocation_sync errno=5",
            None,
            1,
        )
        .unwrap();
    store.delivery_failed(3, 2).unwrap();
    let snapshot = store.status(3).unwrap().unwrap();
    assert_eq!(
        snapshot.delivery,
        Some((3, 2, "delivery_requires_review".into()))
    );
    assert_eq!(
        snapshot.problem.unwrap().diagnostic,
        "staging_allocation_sync errno=5"
    );
    assert!(!store.is_delivery_candidate(3, i64::MAX).unwrap());
    let record = store
        .pending_allocation_objects_for_job(3, 0, 64)
        .unwrap()
        .remove(0);
    assert!(
        store
            .attach_recovered_claims(&[record], || 2, checkpoint)
            .unwrap()
    );
    store.finish_allocation_reconciliation(3).unwrap();
    // A successful allocation continuation must not clear an unrelated I/O review.
    assert!(store.status(3).unwrap().unwrap().problem.is_some());
    assert_eq!(store.status(3).unwrap().unwrap().delivery.unwrap().0, 3);
}

fn before_attach_commit(stage: &'static str) -> std::io::Result<()> {
    if stage == "allocation_recovery_claim_attach_before_commit" {
        return Err(std::io::Error::other("injected cold before commit"));
    }
    Ok(())
}
fn after_attach_commit(stage: &'static str) -> std::io::Result<()> {
    if stage == "allocation_recovery_claim_attach_after_commit" {
        return Err(std::io::Error::other("injected cold after commit"));
    }
    Ok(())
}
#[test]
fn cold_claim_attachment_distinguishes_rollback_from_applied_acknowledgement_loss() {
    use crate::allocations::AllocationCheckpoint;
    for (point, applied, text) in [
        (
            before_attach_commit as AllocationCheckpoint,
            false,
            "injected cold before commit",
        ),
        (
            after_attach_commit as AllocationCheckpoint,
            true,
            "injected cold after commit",
        ),
    ] {
        let (f, store) = pending_fixture();
        let record = store
            .pending_allocation_objects_for_job(3, 0, 64)
            .unwrap()
            .remove(0);
        let error = store
            .attach_recovered_claims(std::slice::from_ref(&record), || 1, point)
            .expect_err("checkpoint failure");
        assert!(error.to_string().contains(text));
        drop(store);
        let reopened = Store::open(f.db()).unwrap();
        let after = reopened.claim_allocation(3, 0).unwrap().unwrap();
        assert_eq!(after.id, record.id);
        assert_eq!(after.authorization, record.authorization);
        assert_eq!(after.observation, record.observation);
        assert_eq!(after.receipt, record.receipt);
        assert_eq!(
            after.phase,
            if applied {
                AllocationPhase::Attached
            } else {
                AllocationPhase::Receipted
            }
        );
        assert_eq!(reopened.claim_intent(3, 0).unwrap().is_some(), applied);
        assert_eq!(reopened.allocation_fenced(3).unwrap(), !applied);
    }
}

#[test]
fn allocation_fencing_preserves_original_problem_and_first_fence() {
    let (_f, store) = pending_fixture();
    let record = store
        .pending_allocation_objects_for_job(3, 0, 64)
        .unwrap()
        .remove(0);
    let began = problem_start(&store, record.id);
    store
        .record_problem(
            3,
            ProblemStage::Delivery,
            "staging_allocation_sync errno=5",
            Some(0),
            began,
        )
        .unwrap();
    let original = store.status(3).unwrap().unwrap().problem.unwrap();
    store
        .mark_allocation_fence(&record, "receipt observation uncertain", began + 1)
        .unwrap();
    store
        .mark_pending_allocation_fence(
            &crate::allocations::PendingAllocation::Object(Box::new(record)),
            "second inspection uncertain",
            began + 2,
        )
        .unwrap();
    assert_eq!(store.status(3).unwrap().unwrap().problem, Some(original));
    assert!(store.allocation_fenced(3).unwrap());
    let first = store
        .pending_allocation_objects_for_job(2, 0, 64)
        .unwrap()
        .remove(0);
    store
        .mark_allocation_fence(&first, "first unknown create", 40)
        .unwrap();
    let original = store.status(2).unwrap().unwrap().problem.unwrap();
    store
        .mark_allocation_fence(&first, "later generic fence", 50)
        .unwrap();
    assert_eq!(store.status(2).unwrap().unwrap().problem, Some(original));
    assert!(store.allocation_fenced(2).unwrap());
}

#[test]
fn allocation_fencing_replaces_stale_or_unknown_problems_but_keeps_associated_errors() {
    for (known, offset, allocation_fence, keep) in [
        (true, -1, false, false),
        (true, 0, false, true),
        (true, 1, false, true),
        (false, 1, false, false),
        (true, -1, true, true),
        (false, -1, true, true),
    ] {
        let (f, store) = pending_fixture();
        let record = store
            .pending_allocation_objects_for_job(3, 0, 64)
            .unwrap()
            .remove(0);
        let began = problem_start(&store, record.id);
        if !known {
            let id = record.id;
            store
                .call(move |db| {
                    db.connection.execute(
                        "DELETE FROM allocation_problem_starts WHERE allocation_id=?1",
                        [id],
                    )?;
                    Ok(())
                })
                .unwrap();
        }
        let diagnostic = if allocation_fence {
            format!("allocation {}: previous fence; preserve objects", record.id)
        } else {
            "retention_capacity errno=28".into()
        };
        store
            .record_problem(
                3,
                ProblemStage::Delivery,
                &diagnostic,
                Some(0),
                began + offset,
            )
            .unwrap();
        let previous = store.status(3).unwrap().unwrap().problem.unwrap();
        store
            .mark_pending_allocation_fence(
                &crate::allocations::PendingAllocation::Object(Box::new(record.clone())),
                "observation uncertain",
                began + 10,
            )
            .unwrap();
        let actual = store.status(3).unwrap().unwrap().problem.unwrap();
        if keep {
            assert_eq!(actual, previous);
        } else {
            assert_eq!(actual.stage, ProblemStage::Claim);
            assert_eq!(actual.recorded_at, began + 10);
            assert_eq!(
                actual.diagnostic,
                format!(
                    "allocation {}: observation uncertain; preserve objects",
                    record.id
                )
            );
        }
        assert!(store.allocation_fenced(3).unwrap());
        drop(store);
        let reopened = Store::open(f.db()).unwrap();
        assert_eq!(reopened.status(3).unwrap().unwrap().problem, Some(actual));
        assert!(matches!(
            reopened.get_for_effect(3),
            Err(StoreError::AllocationRecoveryRequired)
        ));
    }
}

#[test]
fn allocation_problem_timing_is_pending_only_and_backup_verified() {
    let (f, store) = pending_fixture();
    store
        .call(|db| {
            assert_eq!(
                db.connection.query_row(
                    "SELECT count(*) FROM allocation_problem_starts",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                3
            );
            assert_eq!(
                db.connection.query_row(
                    "SELECT count(*) FROM allocation_problem_starts s JOIN allocation_intents a \
             USING(allocation_id) WHERE a.phase=2",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
            Ok(())
        })
        .unwrap();
    drop(store);
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.allocation_problem_started_at(1).unwrap(), None);
    assert!(state.allocation_problem_started_at(3).unwrap().is_some());
    assert!(matches!(
        state.allocation_problem_started_at(0),
        Err(StoreError::InvalidContext)
    ));
    let snapshot = f.0.join("timing.sqlite");
    state.snapshot_into(snapshot.to_str().unwrap()).unwrap();
    state.verify_snapshot(&snapshot).unwrap();
    let c = Connection::open(&snapshot).unwrap();
    c.execute("UPDATE allocation_problem_starts SET started_at=0", [])
        .unwrap();
    drop(c);
    assert!(state.verify_snapshot(&snapshot).is_err());
}

#[test]
fn allocation_problem_timing_corruption_refuses_before_effects() {
    for sql in [
        "UPDATE allocation_problem_starts SET allocation_id=999 WHERE allocation_id=3",
        "UPDATE allocation_problem_starts SET started_at=-1 WHERE allocation_id=3",
        "UPDATE allocation_problem_starts SET started_at='invalid' WHERE allocation_id=3",
        "INSERT INTO allocation_problem_starts VALUES(1,0)",
    ] {
        let (f, store) = pending_fixture();
        drop(store);
        let c = Connection::open(f.db()).unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON;")
            .unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        assert!(
            matches!(Store::open(f.db()), Err(StoreError::CorruptState)),
            "{sql}"
        );
        assert!(
            matches!(StateInspection::open(f.db()), Err(StoreError::CorruptState)),
            "{sql}"
        );
    }
}

#[test]
fn allocation_fencing_replaces_resolved_or_foreign_fences_even_when_recent() {
    for prior in [1, 2, 99999] {
        let (_f, store) = pending_fixture();
        let record = store
            .pending_allocation_objects_for_job(3, 0, 64)
            .unwrap()
            .remove(0);
        let began = problem_start(&store, record.id);
        // 1 is Attached, 2 is pending for another job, 99999 is absent.
        store
            .record_problem(
                3,
                ProblemStage::Claim,
                &format!("allocation {prior}: old fence; preserve objects"),
                None,
                began + 10,
            )
            .unwrap();
        store
            .mark_allocation_fence(&record, "current uncertainty", began + 20)
            .unwrap();
        assert_eq!(
            store
                .status(3)
                .unwrap()
                .unwrap()
                .problem
                .unwrap()
                .diagnostic,
            format!(
                "allocation {}: current uncertainty; preserve objects",
                record.id
            )
        );
    }
    let (f, store) = pending_fixture();
    let record = store
        .pending_allocation_objects_for_job(3, 0, 64)
        .unwrap()
        .remove(0);
    let retired = store.retire_claim_allocation(&record, checkpoint).unwrap();
    store
        .finish_claim_allocation_retirement(
            &retired,
            crate::allocations::ClaimAllocationRetirement::RemovedAndSynced,
            checkpoint,
        )
        .unwrap();
    let next = store
        .prepare_claim_allocation(
            record.authorization,
            record.observation,
            false,
            || 0,
            checkpoint,
        )
        .unwrap()
        .unwrap();
    let began = problem_start(&store, next.id);
    store
        .record_problem(
            3,
            ProblemStage::Claim,
            &format!("allocation {}: resolved fence; preserve objects", record.id),
            None,
            began + 10,
        )
        .unwrap();
    store
        .mark_allocation_fence(&next, "new uncertainty", began + 20)
        .unwrap();
    let expected = store.status(3).unwrap().unwrap().problem.unwrap();
    assert_eq!(
        expected.diagnostic,
        format!("allocation {}: new uncertainty; preserve objects", next.id)
    );
    drop(store);
    assert_eq!(
        Store::open(f.db())
            .unwrap()
            .status(3)
            .unwrap()
            .unwrap()
            .problem,
        Some(expected)
    );
}

#[test]
fn quarantine_excludes_each_pending_phase_from_startup_but_not_raw_inspection() {
    use super::custody_facts::marker;
    for resolved in [false, true] {
        // Job 2 is Prepared, 3 Receipted, 4 Retiring. No payload lookup is
        // needed to suppress even local Prepared/Retiring absence recovery.
        for quarantined in [2, 3, 4] {
            let (_f, s) = pending_fixture();
            marker(&s, quarantined, resolved);
            let before = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            let page = s.pending_allocation_jobs(0, None).unwrap();
            assert_eq!(page.quarantined_jobs, vec![quarantined]);
            assert_eq!(
                page.jobs,
                [2, 3, 4]
                    .into_iter()
                    .filter(|job| *job != quarantined)
                    .collect::<Vec<_>>()
            );
            assert!(page.complete);
            assert_eq!(page.last, 4);
            assert_eq!(s.pending_allocation_objects(0, 64).unwrap().len(), 3);
            assert_eq!(
                s.pending_allocations_for_job(quarantined, 0, 64)
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(
                before,
                s.call(|db| Ok(retained_table_rows(&db.connection)))
                    .unwrap()
            );
            // Unknown marker states remain corruption, never a silent skip.
            s.call(move |db| {
                db.connection
                    .pragma_update(None, "ignore_check_constraints", true)?;
                db.connection.execute(
                    "UPDATE job_quarantines SET state=2 WHERE job_id=?1",
                    [quarantined],
                )?;
                Ok(())
            })
            .unwrap();
            assert!(matches!(
                s.pending_allocation_jobs(0, None),
                Err(StoreError::CorruptState)
            ));
        }
    }
}
