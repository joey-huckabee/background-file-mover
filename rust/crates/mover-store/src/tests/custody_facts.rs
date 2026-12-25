//! Read-only native fact references and the first transaction-local actor gates.
use super::*;
use crate::custody_facts::*;

fn inventory_fixture() -> (Fixture, Vec<i64>) {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let moving = history_job_with(&s, "moving-facts", 4, true);
    s.authorize_source_cleanup(moving.job_id, 0, 200).unwrap();
    let copy = history_job(&s, "copy-facts", 4);
    let partial = history_job(&s, "partial-facts", 2);
    s.admin_cancel(partial.job_id, "test", 200).unwrap();
    s.settle_cancellations(201, || false, |_| false).unwrap();
    for (id, scope) in [
        (copy.job_id, DeletionScope::Source),
        (partial.job_id, DeletionScope::Destination),
    ] {
        let (targets, digest) = s.deletion_preview(id, scope).unwrap().unwrap();
        assert!(
            !targets.is_empty(),
            "fixture must produce native target rows"
        );
        assert!(matches!(
            s.start_deletion(id, scope, "test", &"a".repeat(64), &digest, 202)
                .unwrap(),
            DeletionStart::Started(_)
        ));
    }
    drop(s);
    (f, vec![moving.job_id, copy.job_id, partial.job_id])
}

#[test]
fn custody_native_registry_pages_every_kind_without_effects_or_losing_old_attempts() {
    let (f, jobs) = inventory_fixture();
    let before = std::fs::read(f.db()).unwrap();
    let state = StateInspection::open(f.db()).unwrap();
    let mut observed = std::collections::BTreeSet::new();
    for job in jobs {
        for kind in NormalFactKind::ALL {
            let mut after = None;
            let mut keys = Vec::new();
            loop {
                let page = state
                    .normal_custody_facts(job, kind, after.as_ref(), 1)
                    .unwrap()
                    .unwrap();
                assert_eq!(page.job_id, job);
                assert_eq!(page.kind, kind);
                assert!(page.keys.len() <= 1);
                for key in &page.keys {
                    assert_eq!(key.kind(), kind);
                }
                keys.extend(page.keys);
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            if !keys.is_empty() {
                observed.insert(kind.table());
            }
            let all = state
                .normal_custody_facts(job, kind, None, 64)
                .unwrap()
                .unwrap();
            assert_eq!(all.keys, keys);
            assert!(all.next.is_none());
            if kind == NormalFactKind::Transfer {
                assert_eq!(
                    keys,
                    vec![
                        NormalFactKey::Transfer {
                            file_index: 0,
                            attempt: 1
                        },
                        NormalFactKey::Transfer {
                            file_index: 0,
                            attempt: 2
                        },
                    ]
                );
            }
        }
    }
    assert_eq!(
        observed,
        NormalFactKind::ALL.iter().map(|k| k.table()).collect()
    );
    assert!(
        state
            .normal_custody_facts(999, NormalFactKind::Claim, None, 1)
            .unwrap()
            .is_none()
    );
    assert!(
        std::fs::read(f.db()).unwrap() == before,
        "inspection changed database bytes"
    );
}

#[test]
fn custody_native_registry_refuses_foreign_cursors_and_invalid_bounds() {
    let (f, jobs) = inventory_fixture();
    let state = StateInspection::open(f.db()).unwrap();
    let page = state
        .normal_custody_facts(jobs[0], NormalFactKind::Transfer, None, 1)
        .unwrap()
        .unwrap();
    let cursor = page.next.as_ref().unwrap();
    let (other, other_jobs) = inventory_fixture();
    assert_eq!(
        jobs[0], other_jobs[0],
        "control must collide on numeric job ID"
    );
    let other_state = StateInspection::open(other.db()).unwrap();
    assert!(matches!(
        other_state.normal_custody_facts(other_jobs[0], NormalFactKind::Transfer, Some(cursor), 1),
        Err(StoreError::InvalidContext)
    ));
    for (job, kind, limit) in [
        (jobs[1], NormalFactKind::Transfer, 1),
        (jobs[0], NormalFactKind::Claim, 1),
        (jobs[0], NormalFactKind::Transfer, 0),
        (jobs[0], NormalFactKind::Transfer, 65),
        (0, NormalFactKind::Transfer, 1),
    ] {
        assert!(matches!(
            state.normal_custody_facts(job, kind, Some(cursor), limit),
            Err(StoreError::InvalidContext)
        ));
    }
}

#[test]
fn custody_native_registry_uses_the_jobs_primary_key_ranges_without_sorting_history() {
    let c = Connection::open_in_memory().unwrap();
    create_tables(&c).unwrap();
    for kind in NormalFactKind::ALL {
        let mut q = c
            .prepare(&format!("EXPLAIN QUERY PLAN {}", kind.sql()))
            .unwrap();
        let plan = q
            .query_map(params![1, -1, "", -1, 2], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH") && line.contains(kind.table())),
            "{kind:?}: {plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|line| line.contains("SCAN") || line.contains("TEMP B-TREE")),
            "{kind:?}: {plan:?}"
        );
    }
}

pub(super) fn marker(s: &Store, job: i64, resolved: bool) {
    // Opaque future records, injected only after opening the test owner.
    // Foundation validation MUST continue refusing these on every reopen.
    s.call(move |db| {
        let tx = db.connection.transaction()?;
        for (op, request, action) in [
            (1, "11111111-2222-3333-4444-555555555555", 1),
            (2, "11111111-2222-3333-4444-666666666666", 2),
        ] {
            tx.execute(
                "INSERT INTO custody_resolution_audit VALUES(?1,?2,?3,?4,'opaque-test')",
                params![op, job, request, action],
            )?;
        }
        tx.execute("UPDATE custody_resolution_sequence SET next_id=3", [])?;
        tx.execute(
            "INSERT INTO job_quarantines VALUES(?1,1,?2,?3,'opaque-test')",
            params![job, i64::from(resolved), resolved.then_some(2)],
        )?;
        tx.commit()?;
        Ok(())
    })
    .unwrap();
}
pub(super) fn blocked<T>(r: Result<T>) {
    match r {
        Err(StoreError::Quarantined) => {}
        Err(other) => panic!("wrong refusal: {other}"),
        Ok(_) => panic!("quarantine guard accepted normal action"),
    }
}

#[test]
fn custody_admin_guards_precede_replay_and_apply_to_committed_and_resolved_jobs() {
    for committed in [false, true] {
        for resolved in [false, true] {
            let f = Fixture::new();
            let s = Store::open(f.db()).unwrap();
            let job = history_job(&s, "admin-guard", if committed { 4 } else { 0 });
            let id = job.job_id;
            let resume = resume_request(0);
            assert!(s.resume_delivery(id, &resume, 120).unwrap().replay);
            let reset = MissingResetRequest {
                command_id: "missing-reset".into(),
                review_epoch: 0,
                file_index: 0,
                retry_window_seconds: 10,
                actor: "test".into(),
                reason: "Inspected original recording".into(),
            };
            assert!(s.reset_missing(id, &reset, 500).unwrap().replay);
            let retry = RetryOccurrence {
                job_id: id,
                context_key: "c".repeat(64),
                principal: "test".into(),
                instance_id: s.instance_id().unwrap(),
                review_epoch: Some(1),
                reason: "test replay".into(),
                occurrence: 0,
            };
            s.admin_retry(&retry, 200).unwrap();
            assert!(s.admin_retry(&retry, 200).unwrap().replay);
            if !committed {
                s.admin_cancel(id, "test", 200).unwrap();
                s.settle_cancellations(201, || false, |_| false).unwrap();
            }
            assert_eq!(s.cancellation_requested(id).unwrap(), !committed);
            let (_, delete_digest) = s
                .deletion_preview(id, DeletionScope::Source)
                .unwrap()
                .unwrap();
            assert!(matches!(
                s.start_deletion(
                    id,
                    DeletionScope::Source,
                    "test",
                    &"a".repeat(64),
                    &delete_digest,
                    202
                )
                .unwrap(),
                DeletionStart::Started(_)
            ));
            let other = s
                .accept(&input("other", "unmarked", "other"), &context())
                .unwrap();
            marker(&s, id, resolved);
            assert_eq!(
                s.quarantine_state(id).unwrap(),
                Some(if resolved {
                    QuarantineState::Resolved
                } else {
                    QuarantineState::Fenced
                })
            );
            let before = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            blocked(s.resume_delivery(id, &resume, 210));
            blocked(s.reset_missing(id, &reset, 510));
            blocked(s.admin_retry(&retry, 210));
            let mut fresh_retry = retry.clone();
            fresh_retry.occurrence = 1;
            blocked(s.admin_retry(&fresh_retry, 210));
            let mut fresh_resume = resume.clone();
            fresh_resume.command_id.push_str("-new");
            blocked(s.resume_delivery(id, &fresh_resume, 210));
            let mut fresh_reset = reset.clone();
            fresh_reset.command_id.push_str("-new");
            blocked(s.reset_missing(id, &fresh_reset, 510));
            let mut unmarked = retry.clone();
            unmarked.job_id = other.job_id;
            unmarked.review_epoch = None;
            assert_eq!(
                s.admin_retry(&unmarked, 210).unwrap().outcome,
                RetryOutcome::Skipped
            );
            for scope in [DeletionScope::Source, DeletionScope::Destination] {
                blocked(s.deletion_preview(id, scope));
                blocked(s.start_deletion(id, scope, "test", &"a".repeat(64), &"b".repeat(64), 210));
            }
            let after = s
                .call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap();
            assert_eq!(before, after, "guard refusal must not change any row");
            drop(s);
            assert!(matches!(
                Store::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ));
            assert!(matches!(
                StateInspection::open(f.db()),
                Err(StoreError::UnsupportedSchema)
            ));
        }
    }
}

#[test]
fn custody_native_registry_does_not_reinterpret_an_unknown_target_kind() {
    let (f, jobs) = inventory_fixture();
    let state = StateInspection::open(f.db()).unwrap();
    // Deliberate corruption injection only: normal callers retain exclusion.
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("PRAGMA ignore_check_constraints=ON")
        .unwrap();
    c.execute(
        "UPDATE deletion_targets SET kind='unknown' WHERE job_id=?1",
        [jobs[1]],
    )
    .unwrap();
    assert!(matches!(
        state.normal_custody_facts(jobs[1], NormalFactKind::DeletionTarget, None, 1),
        Err(StoreError::CorruptState)
    ));
}

#[test]
fn custody_history_clear_refuses_single_and_skips_batch_without_forgetting_markers() {
    for resolved in [false, true] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        let protected = history_job(&s, "protected-clear", 4);
        let other = history_job(&s, "ordinary-clear", 4);
        marker(&s, protected.job_id, resolved);
        s.call(|db| {
            db.history_clear = true;
            Ok(())
        })
        .unwrap();
        let before = s
            .call(|db| Ok(retained_table_rows(&db.connection)))
            .unwrap();
        blocked(s.admin_clear(protected.job_id, |_| {
            panic!("must refuse before busy callback")
        }));
        assert_eq!(s.clear_completed_history(&[protected.job_id]).unwrap(), 0);
        assert_eq!(
            s.call(|db| Ok(retained_table_rows(&db.connection)))
                .unwrap(),
            before
        );
        assert_eq!(
            s.clear_completed_history(&[protected.job_id, other.job_id])
                .unwrap(),
            1
        );
        assert!(s.get(protected.job_id).unwrap().is_some());
        assert!(s.get(other.job_id).unwrap().is_none());
        assert_eq!(
            s.quarantine_state(protected.job_id).unwrap(),
            Some(if resolved {
                QuarantineState::Resolved
            } else {
                QuarantineState::Fenced
            })
        );
    }
}

#[test]
fn custody_mixed_clear_and_retry_process_a_and_b_without_changing_q() {
    for retry in [false, true] {
        for resolved in [false, true] {
            let f = Fixture::new();
            let s = Store::open(f.db()).unwrap();
            let a = history_job(&s, "batch-a", if retry { 0 } else { 4 });
            let q = history_job(&s, "batch-q", if retry { 0 } else { 4 });
            let b = history_job(&s, "batch-b", if retry { 0 } else { 4 });
            if retry {
                for job in [&a, &q, &b] {
                    review(&s, job.job_id);
                }
                s.admin_cancel(q.job_id, "test", 200).unwrap();
            }
            marker(&s, q.job_id, resolved);
            let instance = s.instance_id().unwrap();
            // Fixed framing input only, not an allocation lookup/selection or
            // an apply token. The digest streams every job-scoped custody row.
            let selected = crate::custody_review::AllocationSelection::new(vec![1]).unwrap();
            let before = s
                .call({
                    let instance = instance.clone();
                    let selected = selected.clone();
                    move |db| {
                        crate::custody_review::metadata_digest(
                            &db.connection,
                            &instance,
                            &selected,
                            q.job_id,
                        )
                    }
                })
                .unwrap();
            let (mut processed, mut skipped) = (0, 0);
            for job in [&a, &q, &b] {
                if retry {
                    let request = RetryOccurrence {
                        job_id: job.job_id,
                        context_key: "d".repeat(64),
                        principal: "test".into(),
                        instance_id: instance.clone(),
                        review_epoch: Some(1),
                        reason: "mixed batch".into(),
                        occurrence: 0,
                    };
                    match s.admin_retry(&request, 300) {
                        Ok(r) => {
                            assert_eq!(r.outcome, RetryOutcome::Accepted);
                            processed += 1;
                        }
                        Err(StoreError::Quarantined) => skipped += 1,
                        Err(e) => panic!("unexpected retry error: {e}"),
                    }
                } else {
                    match s.admin_clear(job.job_id, |_| false) {
                        Ok(ClearOutcome::Cleared) => processed += 1,
                        Err(StoreError::Quarantined) => skipped += 1,
                        _ => panic!("unexpected clear outcome"),
                    }
                }
            }
            assert_eq!((processed, skipped), (2, 1));
            let after = s
                .call(move |db| {
                    crate::custody_review::metadata_digest(
                        &db.connection,
                        &instance,
                        &selected,
                        q.job_id,
                    )
                })
                .unwrap();
            assert_eq!(before, after, "Q changed during mixed batch");
            for job in [&a, &b] {
                if retry {
                    assert!(s.get(job.job_id).unwrap().is_some());
                    assert_eq!(
                        s.call({
                            let id = job.job_id;
                            move |db| operators::epoch(&db.connection, id)
                        })
                        .unwrap(),
                        2
                    );
                } else {
                    assert!(s.get(job.job_id).unwrap().is_none());
                }
            }
        }
    }
}

#[test]
fn persisted_markers_refuse_restart_without_changing_custody_or_diagnostic_rows() {
    for pending_wal in [false, true] {
        for committed in [false, true] {
            for resolved in [false, true] {
                let f = Fixture::new();
                let s = Store::open(f.db()).unwrap();
                let job = history_job(&s, "restart-q", if committed { 4 } else { 2 });
                s.record_problem(
                    job.job_id,
                    ProblemStage::Delivery,
                    "preserved restart diagnostic",
                    Some(0),
                    200,
                )
                .unwrap();
                if pending_wal {
                    // #168's no-writer-left control: validation must not
                    // checkpoint committed future facts when its handle closes.
                    s.call(|db| {
                        db.connection.set_db_config(
                            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                            true,
                        )?;
                        db.connection.pragma_update(None, "wal_autocheckpoint", 0)?;
                        Ok(())
                    })
                    .unwrap();
                }
                marker(&s, job.job_id, resolved);
                let rows = s
                    .call(|db| Ok(retained_table_rows(&db.connection)))
                    .unwrap();
                drop(s);
                let bytes = std::fs::read(f.db()).unwrap();
                let wal_path = f.db().with_file_name("state.sqlite-wal");
                let wal = std::fs::read(&wal_path).ok();
                if pending_wal {
                    assert!(wal.as_ref().is_some_and(|bytes| bytes.len() > 32));
                }
                for _ in 0..2 {
                    for (path, name) in [
                        "Store::open",
                        "StateInspection::open",
                        "check_compatibility(false)",
                        "check_compatibility(true)",
                        "open_for_history_clear",
                        "open_read_only",
                        "open_current_with",
                    ]
                    .iter()
                    .enumerate()
                    {
                        let mut visited = false;
                        let result = match path {
                            0 => Store::open(f.db()).map(drop),
                            1 => StateInspection::open(f.db()).map(drop),
                            2 => Store::check_compatibility(f.db(), false),
                            3 => Store::check_compatibility(f.db(), true),
                            4 => Store::open_for_history_clear(f.db()).map(drop),
                            5 => Store::open_read_only(f.db()).map(drop),
                            6 => StateInspection::open_current_with(f.db(), |_, _, _, _| {
                                visited = true;
                                Ok(())
                            })
                            .map(drop),
                            _ => unreachable!(),
                        };
                        assert!(
                            matches!(result, Err(StoreError::UnsupportedSchema)),
                            "{name} pending_wal={pending_wal}: {result:?}"
                        );
                        assert!(
                            !visited,
                            "daemon preflight visited an unsupported custody job"
                        );
                        assert_eq!(std::fs::read(f.db()).unwrap(), bytes, "{name}");
                        if let Some(expected) = &wal {
                            assert_eq!(std::fs::read(&wal_path).unwrap(), *expected, "{name} WAL");
                        } else {
                            // SQLite may create an empty bookkeeping WAL on open.
                            // It must not introduce frames or change the main file.
                            assert!(std::fs::read(&wal_path).unwrap_or_default().is_empty());
                        }
                        let c = Connection::open_with_flags(
                            f.db(),
                            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                        )
                        .unwrap();
                        assert_eq!(retained_table_rows(&c), rows);
                    }
                }
            }
        }
    }
}
