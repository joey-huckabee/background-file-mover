//! Opaque markers exercise owner guards; accepted quarantine records stay disabled.
use super::custody_facts::{blocked, marker};
use super::*;

fn snapshot(s: &Store) -> std::collections::BTreeMap<String, Vec<Vec<rusqlite::types::Value>>> {
    s.call(|db| Ok(retained_table_rows(&db.connection)))
        .unwrap()
}

#[test]
fn quarantine_refuses_destination_pin_creation_and_replay_without_changes() {
    for resolved in [false, true] {
        for pinned in [false, true] {
            let (_f, s, _) = super::destination_allocations::setup();
            if !pinned {
                s.call(|db| {
                    db.connection.execute(
                        "UPDATE destination_bindings SET observation=NULL WHERE job_id=1",
                        [],
                    )?;
                    Ok(())
                })
                .unwrap();
            }
            marker(&s, 1, resolved);
            let before = snapshot(&s);
            blocked(s.pin_destination(1, "binding", "pin"));
            blocked(s.pin_destination(1, "binding", "changed"));
            assert_eq!(before, snapshot(&s));
            assert_eq!(
                s.destination_observation(1).unwrap(),
                pinned.then(|| "pin".into())
            );
        }
    }
}

#[test]
fn quarantine_preserves_move_cleanup_authorization_outcomes_and_backoff() {
    for resolved in [false, true] {
        for state in ["none", "intent", "failed", "removed"] {
            let f = Fixture::new();
            let s = Store::open(f.db()).unwrap();
            let q = history_job_with(&s, "quarantined-move", 4, true);
            let work = s.next_source_cleanup(200, 16).unwrap().unwrap();
            assert_eq!(work.job_id, q.job_id);
            assert!(s.source_cleanup_eligible(&work, 200).unwrap());
            match state {
                "intent" => s.authorize_source_cleanup(q.job_id, 0, 200).unwrap(),
                "failed" => s
                    .finish_source_cleanup(
                        q.job_id,
                        &[(0, Some("failed verification".into()))],
                        200,
                    )
                    .unwrap(),
                "removed" => {
                    s.authorize_source_cleanup(q.job_id, 0, 200).unwrap();
                    s.finish_source_cleanup(q.job_id, &[(0, None)], 200)
                        .unwrap();
                }
                _ => (),
            }
            let other = history_job_with(&s, "ordinary-move", 4, true);
            marker(&s, q.job_id, resolved);
            let before = snapshot(&s);
            blocked(s.get_for_effect(q.job_id));
            assert_eq!(
                s.next_source_cleanup(10_000, 16).unwrap().unwrap().job_id,
                other.job_id
            );
            assert!(!s.source_cleanup_eligible(&work, 10_000).unwrap());
            blocked(s.authorize_source_cleanup(q.job_id, 0, 10_000));
            for outcome in [
                None,
                Some(PRIVATE_LEFTOVERS.into()),
                Some("failed removal".into()),
            ] {
                blocked(s.finish_source_cleanup(q.job_id, &[(0, outcome)], 10_000));
            }
            blocked(s.finish_source_cleanup(q.job_id, &[], 10_000));
            assert_eq!(before, snapshot(&s), "state={state}, resolved={resolved}");
            drop(s);
            assert!(matches!(
                Store::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ));
        }
    }
}

fn start_pass(s: &Store, job: i64, scope: DeletionScope) {
    let (targets, digest) = s.deletion_preview(job, scope).unwrap().unwrap();
    assert!(!targets.is_empty());
    assert!(matches!(
        s.start_deletion(job, scope, "test", &"c".repeat(64), &digest, 200)
            .unwrap(),
        DeletionStart::Started(_)
    ));
}

#[test]
fn quarantine_preserves_manual_source_and_destination_passes_and_targets() {
    for resolved in [false, true] {
        for destination in [false, true] {
            let f = Fixture::new();
            let s = Store::open(f.db()).unwrap();
            let phase = if destination { 2 } else { 4 };
            let q = history_job(&s, "quarantined-deletion", phase);
            let scope = if destination {
                DeletionScope::Destination
            } else {
                DeletionScope::Source
            };
            if destination {
                s.admin_cancel(q.job_id, "test", 150).unwrap();
                s.settle_cancellations(151, || false, |_| false).unwrap();
            }
            start_pass(&s, q.job_id, scope);
            let work = if destination {
                let work = s.next_destination_deletion().unwrap().unwrap();
                assert_eq!(work.job_id, q.job_id);
                Some(work)
            } else {
                assert_eq!(s.next_deletion_target().unwrap().unwrap().0, q.job_id);
                assert!(s.retained_deletion_claim(q.job_id, 0).unwrap().unwrap().1);
                None
            };
            let other = history_job(&s, "ordinary-deletion", phase);
            if destination {
                s.admin_cancel(other.job_id, "test", 150).unwrap();
                s.settle_cancellations(151, || false, |_| false).unwrap();
            }
            start_pass(&s, other.job_id, scope);
            marker(&s, q.job_id, resolved);
            let before = snapshot(&s);
            blocked(s.get_for_effect(q.job_id));
            if let Some(work) = work {
                assert_eq!(
                    s.next_destination_deletion().unwrap().unwrap().job_id,
                    other.job_id
                );
                for deleted in [false, true] {
                    blocked(s.finish_destination_deletion(&work, deleted, None, 201));
                    blocked(s.finish_destination_deletion(&work, deleted, Some("failed"), 201));
                }
            } else {
                assert_eq!(s.next_deletion_target().unwrap().unwrap().0, other.job_id);
                blocked(s.retained_deletion_claim(q.job_id, 0));
                assert!(s.claim_intent(q.job_id, 0).unwrap().unwrap().1);
                assert!(
                    s.retained_deletion_claim(other.job_id, 0)
                        .unwrap()
                        .unwrap()
                        .1
                );
                for deleted in [false, true] {
                    blocked(s.finish_deletion_target(q.job_id, 0, deleted, None, 201));
                    blocked(s.finish_deletion_target(q.job_id, 0, deleted, Some("failed"), 201));
                }
            }
            assert_eq!(before, snapshot(&s));
            assert!(
                s.status(q.job_id)
                    .unwrap()
                    .unwrap()
                    .deletion
                    .unwrap()
                    .completion_pending
            );
        }
    }
}

#[test]
fn quarantine_skips_superseded_cleanup_and_refuses_stale_result_writes() {
    for resolved in [false, true] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        let q = history_job(&s, "quarantined-superseded", 4);
        let work = s.next_automatic_cleanup().unwrap().unwrap();
        assert_eq!(work.job_id, q.job_id);
        assert!(s.automatic_cleanup_eligible(&work).unwrap());
        let other = history_job(&s, "ordinary-superseded", 4);
        marker(&s, q.job_id, resolved);
        let before = snapshot(&s);
        blocked(s.get_for_effect(q.job_id));
        assert_eq!(
            s.next_automatic_cleanup().unwrap().unwrap().job_id,
            other.job_id
        );
        assert!(!s.automatic_cleanup_eligible(&work).unwrap());
        for deleted in [false, true] {
            blocked(s.finish_automatic_cleanup(&work, deleted, None));
            blocked(s.finish_automatic_cleanup(&work, deleted, Some("failed")));
        }
        assert_eq!(before, snapshot(&s));
        assert!(s.retained_copy_released(q.job_id, 0).is_ok());
    }
}

#[test]
fn quarantine_preserves_pending_cancellation_for_both_delivery_outcomes() {
    for resolved in [false, true] {
        for committed in [false, true] {
            let f = Fixture::new();
            let s = Store::open(f.db()).unwrap();
            let q = history_job(&s, "quarantined-settlement", if committed { 4 } else { 2 });
            if committed {
                // The real cancel API skips committed jobs. Seed its valid
                // Pending-before-commit race, as the existing settlement test does.
                s.call(move |db| {
                    db.connection.execute(
                        "INSERT INTO cancellations VALUES(?1,'Pending','test',200,NULL)",
                        [q.job_id],
                    )?;
                    Ok(())
                })
                .unwrap();
            } else {
                assert_eq!(
                    s.admin_cancel(q.job_id, "test", 200).unwrap(),
                    CancelOutcome::Accepted
                );
            }
            let other = history_job(&s, "ordinary-settlement", 2);
            assert_eq!(
                s.admin_cancel(other.job_id, "test", 200).unwrap(),
                CancelOutcome::Accepted
            );
            marker(&s, q.job_id, resolved);
            let before = snapshot(&s);
            let id = q.job_id;
            // Prove exclusion precedes callbacks/materialization, not merely UPDATE.
            assert_eq!(
                s.settle_cancellations(201, || true, |_| panic!("claim active"))
                    .unwrap(),
                0
            );
            assert_eq!(
                s.settle_cancellations(
                    201,
                    || false,
                    move |job| {
                        assert_ne!(job, id, "quarantine reached normal settlement");
                        true
                    }
                )
                .unwrap(),
                0
            );
            assert_eq!(before, snapshot(&s));
            assert_eq!(
                s.settle_cancellations(
                    201,
                    || false,
                    move |job| {
                        assert_ne!(job, id, "quarantine reached normal settlement");
                        false
                    }
                )
                .unwrap(),
                1
            );
            let mut expected = before;
            let after = snapshot(&s);
            // Only the ordinary job's cancellation may change.
            let rows = expected.get_mut("cancellations").unwrap();
            let position = rows
                .iter()
                .position(|r| r[0] == rusqlite::types::Value::Integer(other.job_id))
                .unwrap();
            assert_eq!(
                s.status(other.job_id)
                    .unwrap()
                    .unwrap()
                    .cancellation
                    .unwrap()
                    .state,
                CancelState::Cancelled
            );
            rows[position][1] = rusqlite::types::Value::Text("Cancelled".into());
            rows[position][4] = rusqlite::types::Value::Integer(201);
            assert_eq!(expected, after);
            let cancellation = s.status(id).unwrap().unwrap().cancellation.unwrap();
            assert_eq!(cancellation.state, CancelState::Pending);
            assert_eq!(cancellation.stopped_at, None);
            drop(s);
            assert!(matches!(
                Store::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ));
        }
    }
}

#[test]
fn quarantine_preserves_problem_and_delivery_backoff_writes() {
    for resolved in [false, true] {
        for committed in [false, true] {
            let f = Fixture::new();
            let s = Store::open(f.db()).unwrap();
            let q = history_job(&s, "diagnostic-q", if committed { 4 } else { 2 });
            s.record_problem(
                q.job_id,
                ProblemStage::Delivery,
                "prior diagnostic",
                Some(0),
                200,
            )
            .unwrap();
            marker(&s, q.job_id, resolved);
            let before = snapshot(&s);
            for stage in [ProblemStage::Claim, ProblemStage::Delivery] {
                blocked(s.record_problem(q.job_id, stage, "new diagnostic", None, 300));
            }
            blocked(s.delivery_failed(q.job_id, 300));
            blocked(s.delivery_failed_with_kind(
                q.job_id,
                300,
                DeliveryFailureKind::DestinationCapacity,
            ));
            blocked(s.delivery_deferred(q.job_id, 300));
            blocked(s.destination_binding_refused(q.job_id, 300));
            assert_eq!(before, snapshot(&s));
            assert_eq!(
                s.status(q.job_id)
                    .unwrap()
                    .unwrap()
                    .problem
                    .unwrap()
                    .diagnostic,
                "prior diagnostic"
            );
        }
    }
}

#[test]
fn clock_anomaly_discovery_skips_quarantine_and_leaves_facts_readable() {
    for resolved in [false, true] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        let mut ids = Vec::new();
        for name in ["clock-q", "clock-other"] {
            let input = Submission::new(
                "g",
                name,
                "/mnt/recordings/current",
                vec![FileSpec::new(name, None).unwrap()],
            )
            .unwrap();
            let job = s.accept(&input, &context()).unwrap();
            s.note_missing(job.job_id, 0, 100).unwrap();
            ids.push(job.job_id);
        }
        assert_eq!(s.missing_deadlines_between(0, i64::MAX).unwrap(), ids);
        assert_eq!(s.missing_recorded_after(0).unwrap(), ids);
        marker(&s, ids[0], resolved);
        let before = snapshot(&s);
        assert_eq!(
            s.missing_deadlines_between(0, i64::MAX).unwrap(),
            vec![ids[1]]
        );
        assert_eq!(s.missing_recorded_after(0).unwrap(), vec![ids[1]]);
        assert!(s.status(ids[0]).unwrap().is_some());
        assert_eq!(before, snapshot(&s));
    }
}
