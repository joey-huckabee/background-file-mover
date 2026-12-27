use super::*;
use mover_core::Handoff;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[test]
fn schema_one_refuses_unsupported_state() {
    let fixture = Fixture::new();
    {
        let mut db = Database::open(&fixture.db(), false).unwrap();
        db.accept(&input("a", "old", "data"), &context()).unwrap();
        db.connection
            .execute_batch("DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; DROP TABLE missing_resets; DROP TABLE operator_resumes; DROP TABLE delivery_failures; DROP TABLE manifests; DROP TABLE metadata; DROP TABLE transfers; DROP TABLE missing; DROP TABLE claims; PRAGMA user_version=1;")
            .unwrap();
    }
    assert_unsupported_unchanged(&fixture.db());
}

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn source_ownership_preparation_survives_restart_and_activation_is_exact() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/source", "binding", "observed", "receipt")
        .unwrap();
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(
        s.source_ownership().unwrap().unwrap(),
        SourceOwnership {
            receipt: "receipt".into(),
            object: None
        }
    );
    s.prepare_source_ownership("/source", "binding", "observed", "receipt")
        .unwrap();
    assert!(
        s.prepare_source_ownership("/source", "binding", "observed", "foreign")
            .is_err()
    );
    let object = ObjectIdentity {
        birth_time: None,
        device: 1,
        inode: 2,
        uid: 1000,
        size: 7,
        modified_seconds: 0,
        modified_nanos: 0,
        links: 1,
    };
    assert!(
        s.activate_source_ownership("foreign", &object.encode())
            .is_err()
    );
    s.activate_source_ownership("receipt", &object.encode())
        .unwrap();
    s.activate_source_ownership("receipt", &object.encode())
        .unwrap();
    let mut foreign = object.clone();
    foreign.inode += 1;
    assert!(
        s.activate_source_ownership("receipt", &foreign.encode())
            .is_err()
    );
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(
        s.source_ownership().unwrap().unwrap().object,
        Some(object.encode())
    );
}

#[test]
fn schema_nine_refusal_preserves_jobs_and_enrollment() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.enroll_source("/mnt/recordings", "binding", "observed")
        .unwrap();
    let _job = s
        .accept(&input("g", "legacy-nine", "data"), &context())
        .unwrap();
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("DROP TABLE source_ownership; PRAGMA user_version=9;")
        .unwrap();
    drop(c);
    assert_unsupported_unchanged(&f.db());
}

#[test]
fn source_enrollment_is_durable_and_never_rebound() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.enroll_source("/mnt/recordings", "binding-v1", "observation-v1")
        .unwrap();
    let job = s
        .accept(&input("g", "enrolled", "data"), &context())
        .unwrap();
    drop(s);
    let s = Store::open(f.db()).unwrap();
    s.enroll_source("/mnt/recordings", "binding-v1", "observation-v1")
        .unwrap();
    for (path, binding, observation) in [
        ("/other", "binding-v1", "observation-v1"),
        ("/mnt/recordings", "foreign", "observation-v1"),
        ("/mnt/recordings", "binding-v1", "replaced"),
    ] {
        assert!(matches!(
            s.enroll_source(path, binding, observation),
            Err(StoreError::SourceRootChanged)
        ));
    }
    assert_eq!(s.get(job.job_id).unwrap().unwrap().recording, job.recording);
    s.enroll_source("/mnt/recordings", "binding-v1", "observation-v1")
        .unwrap();
    let mut other = context();
    other.source_root_path = "/other".into();
    assert!(matches!(
        s.accept(&input("g", "other-root", "other-data"), &other),
        Err(StoreError::SourceRootChanged)
    ));
}
#[test]
fn schema_seven_populated_state_refuses_without_mutation() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let _job = s.accept(&input("g", "legacy", "data"), &context()).unwrap();
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(
        "DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; PRAGMA user_version=7;",
    )
    .unwrap();
    drop(c);
    assert_unsupported_unchanged(&f.db());
}
#[test]
fn schema_seven_empty_state_refuses_without_enrollment() {
    let f = Fixture::new();
    drop(Store::open(f.db()).unwrap());
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(
        "DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; PRAGMA user_version=7;",
    )
    .unwrap();
    drop(c);
    assert_unsupported_unchanged(&f.db());
}

#[test]
fn retention_reports_pending_observations_without_truncating_large_totals() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let empty = s.retention(None).unwrap().unwrap();
    assert_eq!(empty.jobs, 0);
    assert_eq!(empty.source_reserved_bytes, 0);
    assert!(s.retention(Some(999)).unwrap().is_none());
    let j = ready_job(&s);
    let pending = s
        .accept(&input("h", "pending-retention", "other"), &context())
        .unwrap();
    s.begin_claim(&intent_for(&pending, 0, u64::MAX)).unwrap();
    s.configure_limits(2, u64::MAX).unwrap();
    let r = s.retention(None).unwrap().unwrap();
    assert_eq!(r.jobs, 2);
    assert_eq!(r.source_claims, 3);
    assert_eq!(r.confirmed_claims, 2);
    assert_eq!(r.unmeasured_files, 1);
    assert_eq!(r.source_reserved_bytes, 2 * u128::from(u64::MAX) + 3);
    assert_eq!(r.destination_reserved_bytes, 0);
    assert_eq!(r.configured_limits, Some((2, u64::MAX)));
    assert!(matches!(
        s.claim_capacity(0),
        Err(StoreError::AdmissionFull)
    ));
    let one = s.retention(Some(j.job_id)).unwrap().unwrap();
    assert_eq!(one.jobs, 1);
    assert_eq!(one.source_reserved_bytes, u128::from(u64::MAX) + 3);
    drop(s);
    let s = Store::open_read_only(f.db()).unwrap();
    let r = s.retention(None).unwrap().unwrap();
    assert_eq!(r.source_reserved_bytes, 2 * u128::from(u64::MAX) + 3);
    assert!(r.configured_limits.is_none());
}
#[test]
fn destination_capacity_check_and_reservation_are_one_step() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let mut c = context();
    c.policy.group_by_generator = false;
    let input = Submission::new(
        "g",
        "reservations",
        "/mnt/recordings/current",
        vec![
            FileSpec::new("a", None).unwrap(),
            FileSpec::new("b", None).unwrap(),
        ],
    )
    .unwrap();
    let j = s.accept(&input, &c).unwrap();
    let mut intents = Vec::new();
    for index in 0..2 {
        let mut intent = intent_for(&j, index, 3);
        intent.source.inode += index as u64;
        s.begin_claim(&intent).unwrap();
        s.finish_claim(&intent).unwrap();
        intents.push(intent);
    }
    // Room for 3 more destination bytes beside the 6 held at the source
    // (limits apply per side).
    s.configure_limits(10, 5).unwrap();
    // Two concurrent deliveries: the first reservation holds the room.
    let first = s.transfer_capacity(j.job_id, 0).unwrap();
    assert!(matches!(
        s.transfer_capacity(j.job_id, 1),
        Err(StoreError::AdmissionFull)
    ));
    // Re-checking the same file replaces its reservation (no double count);
    // dropping the older hold must not release the newer reservation.
    let again = s.transfer_capacity(j.job_id, 0).unwrap();
    drop(first);
    assert!(matches!(
        s.transfer_capacity(j.job_id, 1),
        Err(StoreError::AdmissionFull)
    ));
    // A dropped (unsaved) attempt frees the room.
    drop(again);
    let second = s.transfer_capacity(j.job_id, 1).unwrap();
    // While file 1 holds the room, file 0 cannot save a new attempt either.
    let intent = &intents[0];
    let t = Transfer {
        job_id: j.job_id,
        recording_directory: j.job_id.to_string(),
        file_index: 0,
        attempt: 1,
        destination_root: c.destination_path.clone(),
        relative_name: "a".into(),
        root: intent.root.clone(),
        area: intent.area.clone(),
        parent: intent.parent.clone(),
        staging_directory: intent.area.clone(),
        stage: ObjectIdentity {
            size: 0,
            ..intent.source.clone()
        },
        sha256: None,
        phase: TransferPhase::Intent,
    };
    assert!(matches!(
        s.save_transfer(&t),
        Err(StoreError::AdmissionFull)
    ));
    drop(second);
    // Saving the reserved attempt turns the reservation into the ledger
    // entry; dropping its hold afterwards changes nothing.
    let hold = s.transfer_capacity(j.job_id, 0).unwrap();
    s.save_transfer(&t).unwrap();
    drop(hold);
    assert_eq!(
        s.retention(None)
            .unwrap()
            .unwrap()
            .destination_reserved_bytes,
        3
    );
    // Ledger 3 + file 1's 3 > 5: still full, and nothing is left pending.
    assert!(matches!(
        s.transfer_capacity(j.job_id, 1),
        Err(StoreError::AdmissionFull)
    ));
    s.configure_limits(10, 6).unwrap();
    let _last = s.transfer_capacity(j.job_id, 1).unwrap();
}

#[test]
fn retention_counts_old_attempts_and_committed_sources_without_releasing_capacity() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let mut c = context();
    c.policy.group_by_generator = false;
    let input = Submission::new(
        "g",
        "attempts",
        "/mnt/recordings/current",
        vec![FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let j = s.accept(&input, &c).unwrap();
    let intent = intent_for(&j, 0, 3);
    s.begin_claim(&intent).unwrap();
    s.finish_claim(&intent).unwrap();
    let mut t = Transfer {
        job_id: j.job_id,
        recording_directory: j.job_id.to_string(),
        file_index: 0,
        attempt: 1,
        destination_root: c.destination_path,
        relative_name: "data".into(),
        root: intent.root.clone(),
        area: intent.area.clone(),
        parent: intent.parent.clone(),
        staging_directory: intent.area.clone(),
        stage: ObjectIdentity {
            size: 0,
            ..intent.source.clone()
        },
        sha256: None,
        phase: TransferPhase::Intent,
    };
    s.save_transfer(&t).unwrap();
    t.attempt = 2;
    t.stage.inode += 1;
    s.save_transfer(&t).unwrap();
    t.stage.size = 3;
    t.sha256 = Some("a".repeat(64));
    for phase in [
        TransferPhase::Copied,
        TransferPhase::Verified,
        TransferPhase::PublishIntent,
        TransferPhase::Published,
    ] {
        t.phase = phase;
        s.save_transfer(&t).unwrap();
    }
    let mut m = ManifestRecord {
        job_id: j.job_id,
        bytes: "trusted worker receipt".into(),
        sha256: "b".repeat(64),
        phase: 0,
        object: None,
    };
    s.save_manifest(&m).unwrap();
    m.phase = 1;
    m.object = Some(ObjectIdentity {
        size: 0,
        ..intent.source.clone()
    });
    s.save_manifest(&m).unwrap();
    m.object.as_mut().unwrap().size = m.bytes.len() as u64;
    for phase in 2..=4 {
        m.phase = phase;
        s.save_manifest(&m).unwrap();
    }
    s.configure_limits(1, 6).unwrap();
    let r = s.retention(Some(j.job_id)).unwrap().unwrap();
    assert_eq!(r.committed_jobs, 1);
    assert_eq!(r.source_reserved_bytes, 3);
    assert_eq!(r.destination_reserved_bytes, 6);
    assert_eq!(r.destination_attempts_by_phase, [1, 0, 0, 0, 1]);
    assert!(matches!(
        s.transfer_capacity(j.job_id, 0),
        Err(StoreError::AdmissionFull)
    ));
    drop(s);
    let s = Store::open_read_only(f.db()).unwrap();
    assert_eq!(
        s.retention(None)
            .unwrap()
            .unwrap()
            .destination_reserved_bytes,
        6
    );
}

fn reset_request(epoch: u32) -> MissingResetRequest {
    MissingResetRequest {
        command_id: format!("reset-{epoch}"),
        review_epoch: epoch,
        file_index: 1,
        retry_window_seconds: 10,
        actor: "test-operator".into(),
        reason: "Confirmed recorder still owns the missing entry".into(),
    }
}
#[test]
fn schema_six_refuses_unsupported_state() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let complete = ready_job(&s);
    review(&s, complete.job_id);
    s.resume_delivery(complete.job_id, &resume_request(0), 120)
        .unwrap();
    let pending = s
        .accept(&input("g", "pending", "other"), &context())
        .unwrap();
    s.note_missing(pending.job_id, 1, 100).unwrap();
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(
        "DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; DROP TABLE missing_resets; PRAGMA user_version=6;",
    )
    .unwrap();
    drop(c);
    assert_unsupported_unchanged(&f.db());
}
#[test]
fn missing_reset_preserves_claims_reservations_and_old_replays_do_not_extend_deadlines() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = s
        .accept(&input("g", "pending", "data"), &context())
        .unwrap();
    let intent = intent_for(&j, 0, 3);
    s.begin_claim(&intent).unwrap();
    s.finish_claim(&intent).unwrap();
    s.note_missing(j.job_id, 1, 100).unwrap();
    let r = reset_request(0);
    let receipt = s.reset_missing(j.job_id, &r, 400).unwrap();
    assert_eq!(receipt.new_deadline, 410);
    assert!(!receipt.replay);
    assert_eq!(s.claim_intent(j.job_id, 0).unwrap(), Some((intent, true)));
    let c = Connection::open(f.db()).unwrap();
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM reservations WHERE job_id=?1",
            [j.job_id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert!(!s.claim_blocked(j.job_id, 409).unwrap());
    assert!(s.claim_blocked(j.job_id, 410).unwrap());
    drop(s);
    let s = Store::open(f.db()).unwrap();
    let replay = s.reset_missing(j.job_id, &r, 500).unwrap();
    assert!(replay.replay);
    assert_eq!(replay.new_deadline, 410);
    assert!(s.claim_blocked(j.job_id, 500).unwrap());
    let mut stale = r.clone();
    stale.command_id = "different-stale".into();
    assert!(matches!(
        s.reset_missing(j.job_id, &stale, 500),
        Err(StoreError::ReviewConflict)
    ));
    let mut conflict = r.clone();
    conflict.retry_window_seconds = 20;
    assert!(matches!(
        s.reset_missing(j.job_id, &conflict, 500),
        Err(StoreError::ActionConflict)
    ));
    let a = s
        .status(j.job_id)
        .unwrap()
        .unwrap()
        .latest_missing_reset
        .unwrap();
    assert_eq!(a.prior_deadline, 400);
    assert!(!a.prior_blocked);
    assert_eq!(a.recorded_at, 400);
    s.reset_missing(j.job_id, &reset_request(1), 500).unwrap();
    assert!(!s.claim_blocked(j.job_id, 509).unwrap());
    assert_eq!(s.status(j.job_id).unwrap().unwrap().missing_review_epoch, 2);
}
#[test]
fn missing_reset_failure_rolls_back_audit_and_deadline_together() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = s
        .accept(&input("g", "pending", "data"), &context())
        .unwrap();
    s.note_missing(j.job_id, 1, 100).unwrap();
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("CREATE TRIGGER reject_deadline BEFORE UPDATE ON missing BEGIN SELECT RAISE(ABORT,'test rollback'); END;").unwrap();
    assert!(matches!(
        s.reset_missing(j.job_id, &reset_request(0), 400),
        Err(StoreError::Sqlite(_))
    ));
    let p = s.status(j.job_id).unwrap().unwrap();
    assert_eq!(p.missing, vec![(1, 400, false)]);
    assert_eq!(p.missing_review_epoch, 0);
    assert!(p.latest_missing_reset.is_none());
    c.execute_batch("DROP TRIGGER reject_deadline;").unwrap();
    assert!(
        !s.reset_missing(j.job_id, &reset_request(0), 400)
            .unwrap()
            .replay
    );
}
#[test]
fn missing_reset_checks_review_state_overflow_and_bounded_audit() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = s
        .accept(&input("g", "pending", "data"), &context())
        .unwrap();
    assert!(matches!(
        s.reset_missing(999, &reset_request(0), 100),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        s.reset_missing(j.job_id, &reset_request(0), 100),
        Err(StoreError::ReviewConflict)
    ));
    s.note_missing(j.job_id, 1, 100).unwrap();
    assert!(matches!(
        s.reset_missing(j.job_id, &reset_request(0), 399),
        Err(StoreError::ReviewConflict)
    ));
    for seconds in [0, 86401] {
        let mut r = reset_request(0);
        r.retry_window_seconds = seconds;
        assert!(matches!(
            s.reset_missing(j.job_id, &r, 400),
            Err(StoreError::InvalidContext)
        ));
    }
    assert!(matches!(
        s.reset_missing(j.job_id, &reset_request(0), i64::MAX),
        Err(StoreError::InvalidContext)
    ));
    for epoch in 0..64 {
        s.reset_missing(j.job_id, &reset_request(epoch), 400 + 10 * i64::from(epoch))
            .unwrap();
    }
    assert!(matches!(
        s.reset_missing(j.job_id, &reset_request(64), 1040),
        Err(StoreError::AuditFull)
    ));
    assert!(
        s.reset_missing(j.job_id, &reset_request(63), 2000)
            .unwrap()
            .replay
    );
    assert_eq!(
        s.status(j.job_id).unwrap().unwrap().missing_review_epoch,
        64
    );
}

fn ready_job(s: &Store) -> Accepted {
    let j = s
        .accept(&input("g", "operator", "data"), &context())
        .unwrap();
    for i in 0..2 {
        let intent = intent_for(&j, i, if i == 0 { 3 } else { u64::MAX });
        s.begin_claim(&intent).unwrap();
        s.finish_claim(&intent).unwrap();
    }
    s.get(j.job_id).unwrap().unwrap()
}
fn review(s: &Store, id: i64) {
    for time in [100, 105, 110] {
        s.delivery_failed(id, time).unwrap();
    }
}
fn resume_request(epoch: u32) -> ResumeRequest {
    ResumeRequest {
        command_id: format!("cmd-{epoch}"),
        review_epoch: epoch,
        actor: "test-operator".into(),
        reason: "Inspected retained custody".into(),
    }
}
#[test]
fn schema_five_refuses_unsupported_state() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    review(&s, j.job_id);
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(
        "DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; DROP TABLE missing_resets; DROP TABLE operator_resumes; PRAGMA user_version=5;",
    )
    .unwrap();
    drop(c);
    assert_unsupported_unchanged(&f.db());
}
#[test]
fn operator_resume_is_audited_idempotent_and_rejects_stale_review_epochs() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    let request = resume_request(0);
    assert!(matches!(
        s.resume_delivery(j.job_id, &request, 115),
        Err(StoreError::ReviewConflict)
    ));
    review(&s, j.job_id);
    assert_eq!(
        s.resume_delivery(j.job_id, &request, 115).unwrap(),
        ResumeReceipt {
            review_epoch: 1,
            replay: false
        }
    );
    assert_eq!(s.delivery_candidates(115, 1).unwrap(), vec![j.job_id]);
    drop(s);
    let s = Store::open(f.db()).unwrap();
    review(&s, j.job_id);
    assert!(s.resume_delivery(j.job_id, &request, 999).unwrap().replay);
    assert!(s.delivery_candidates(999, 1).unwrap().is_empty());
    let mut stale = request.clone();
    stale.command_id = "new-but-stale".into();
    assert!(matches!(
        s.resume_delivery(j.job_id, &stale, 999),
        Err(StoreError::ReviewConflict)
    ));
    let mut conflict = request.clone();
    conflict.reason = "different".into();
    assert!(matches!(
        s.resume_delivery(j.job_id, &conflict, 999),
        Err(StoreError::ActionConflict)
    ));
    let snapshot = s.status(j.job_id).unwrap().unwrap();
    let audit = snapshot.latest_resume.unwrap();
    assert_eq!(audit.recorded_at, 115);
    assert_eq!(audit.prior_retry_after, 115);
    assert_eq!(audit.reason, request.reason);
    assert_eq!(audit.actor, request.actor);
    assert_eq!(snapshot.review_epoch, 1);
    assert_eq!(snapshot.delivery.unwrap().0, 3);
    assert_eq!(
        s.resume_delivery(j.job_id, &resume_request(1), 1000)
            .unwrap()
            .review_epoch,
        2
    );
}
#[test]
fn operator_resume_rolls_back_audit_and_retry_reset_together() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    review(&s, j.job_id);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("CREATE TRIGGER reject_reset BEFORE DELETE ON delivery_failures BEGIN SELECT RAISE(ABORT,'test rollback'); END;").unwrap();
    assert!(matches!(
        s.resume_delivery(j.job_id, &resume_request(0), 115),
        Err(StoreError::Sqlite(_))
    ));
    let snapshot = s.status(j.job_id).unwrap().unwrap();
    assert_eq!(snapshot.review_epoch, 0);
    assert!(snapshot.latest_resume.is_none());
    assert_eq!(snapshot.delivery.unwrap().0, 3);
    c.execute_batch("DROP TRIGGER reject_reset;").unwrap();
    assert!(
        !s.resume_delivery(j.job_id, &resume_request(0), 116)
            .unwrap()
            .replay
    );
}
#[test]
fn operator_resume_bounds_audit_retention_and_rejects_invalid_commands() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    assert!(matches!(
        s.resume_delivery(999, &resume_request(0), 100),
        Err(StoreError::NotFound)
    ));
    for bad in ["", " ", "line\nfeed"] {
        let mut r = resume_request(0);
        r.reason = bad.into();
        assert!(matches!(
            s.resume_delivery(j.job_id, &r, 100),
            Err(StoreError::InvalidContext)
        ));
    }
    for epoch in 0..64 {
        review(&s, j.job_id);
        s.resume_delivery(j.job_id, &resume_request(epoch), 120)
            .unwrap();
    }
    review(&s, j.job_id);
    let mut r = resume_request(64);
    r.command_id = "overflow".into();
    assert!(matches!(
        s.resume_delivery(j.job_id, &r, 120),
        Err(StoreError::AuditFull)
    ));
    assert!(
        s.resume_delivery(j.job_id, &resume_request(63), 121)
            .unwrap()
            .replay
    );
    assert_eq!(s.status(j.job_id).unwrap().unwrap().review_epoch, 64);
}

#[test]
fn status_snapshot_preserves_deadlines_review_and_claims_across_restart() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    assert!(s.status(999).unwrap().is_none());
    let job = s.accept(&input("g", "status", "data"), &context()).unwrap();
    s.note_missing(job.job_id, 0, 100).unwrap();
    let before = s.status(job.job_id).unwrap().unwrap();
    assert_eq!(before.job.recording.handoff(), Handoff::Pending);
    assert!(!before.missing[0].2);
    let deadline = before.missing[0].1;
    // Observation does not persist expiry or change admission/retry state.
    assert_eq!(
        s.status(job.job_id).unwrap().unwrap().missing,
        before.missing
    );
    assert!(s.claim_blocked(job.job_id, deadline).unwrap());
    for t in [100, 105, 110] {
        s.delivery_failed(job.job_id, t).unwrap();
    }
    drop(s);
    let s = Store::open_read_only(f.db()).unwrap();
    let after = s.status(job.job_id).unwrap().unwrap();
    assert_eq!(after.missing, vec![(0, deadline, true)]);
    assert_eq!(
        after.delivery,
        Some((3, 115, "delivery_requires_review".into()))
    );
    assert!(after.transfers.iter().all(Option::is_none));
    assert!(after.manifest_phase.is_none());
}

// Build the exact historical schema-10 failure table using its retained DDL.
fn schema_ten_retry_table(c: &Connection) {
    let historical = include_str!("destination_bindings.sql");
    c.execute_batch(&historical[historical.find("ALTER TABLE delivery_failures").unwrap()..])
        .unwrap();
    c.pragma_update(None, "user_version", 10).unwrap();
}
fn retained_table_rows(
    c: &Connection,
) -> std::collections::BTreeMap<String, Vec<Vec<rusqlite::types::Value>>> {
    let names: Vec<String> = c.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<std::result::Result<_,_>>().unwrap();
    let mut rows = std::collections::BTreeMap::new();
    for name in names {
        let mut statement = c
            .prepare(&format!(
                "SELECT * FROM \"{}\" ORDER BY rowid",
                name.replace('"', "\"\"")
            ))
            .unwrap();
        let count = statement.column_count();
        let values = statement
            .query_map([], |r| {
                (0..count)
                    .map(|i| r.get(i))
                    .collect::<rusqlite::Result<Vec<rusqlite::types::Value>>>()
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        rows.insert(name, values);
    }
    rows
}
#[test]
fn schema_ten_refusal_preserves_every_populated_table_and_saved_deadline() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let mut context = context();
    context.policy.group_by_generator = false;
    context.destination_binding = Some("destination-binding".into());
    let submission = Submission::new(
        "g",
        "migration",
        "/mnt/recordings/current",
        vec![FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let job = s.accept(&submission, &context).unwrap();
    let claim = intent_for(&job, 0, 3);
    s.activate_source_ownership("receipt", &claim.source.encode())
        .unwrap();
    s.begin_claim(&claim).unwrap();
    s.finish_claim(&claim).unwrap();
    s.pin_destination(job.job_id, "destination-binding", "destination-observed")
        .unwrap();
    let mut transfer = Transfer {
        job_id: job.job_id,
        recording_directory: job.job_id.to_string(),
        file_index: 0,
        attempt: 1,
        destination_root: context.destination_path.clone(),
        relative_name: "data".into(),
        root: claim.root.clone(),
        area: claim.area.clone(),
        parent: claim.parent.clone(),
        staging_directory: claim.area.clone(),
        stage: ObjectIdentity {
            size: 0,
            ..claim.source.clone()
        },
        sha256: None,
        phase: TransferPhase::Intent,
    };
    s.save_transfer(&transfer).unwrap();
    transfer.attempt = 2;
    transfer.stage.inode += 1;
    s.save_transfer(&transfer).unwrap();
    transfer.stage.size = 3;
    transfer.sha256 = Some("a".repeat(64));
    for phase in [
        TransferPhase::Copied,
        TransferPhase::Verified,
        TransferPhase::PublishIntent,
        TransferPhase::Published,
    ] {
        transfer.phase = phase;
        s.save_transfer(&transfer).unwrap();
    }
    s.save_manifest(&ManifestRecord {
        job_id: job.job_id,
        bytes: "trusted persistence fixture".into(),
        sha256: "b".repeat(64),
        phase: 0,
        object: None,
    })
    .unwrap();
    review(&s, job.job_id);
    s.resume_delivery(job.job_id, &resume_request(0), 120)
        .unwrap();
    s.delivery_failed(job.job_id, 130).unwrap();
    s.delivery_failed(job.job_id, 135).unwrap();
    let pending = s
        .accept(&input("g", "pending-migration", "missing"), &context)
        .unwrap();
    s.note_missing(pending.job_id, 1, 100).unwrap();
    assert!(s.claim_blocked(pending.job_id, 500).unwrap());
    s.reset_missing(pending.job_id, &reset_request(0), 500)
        .unwrap();
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    schema_ten_retry_table(&c);
    let before = retained_table_rows(&c);
    drop(c);
    assert_unsupported_unchanged(&f.db());
    let c = Connection::open(f.db()).unwrap();
    assert_eq!(retained_table_rows(&c), before);
}
#[test]
fn corrupt_unsupported_schema_ten_refuses_without_mutation() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let id = ready_job(&s).job_id;
    s.delivery_failed(id, 100).unwrap();
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    schema_ten_retry_table(&c);
    // Even corrupt unsupported state must be preserved without attempting conversion.
    c.execute_batch("PRAGMA ignore_check_constraints=ON; UPDATE delivery_failures SET code='invalid_fixture_code'; PRAGMA ignore_check_constraints=OFF;").unwrap();
    let before = retained_table_rows(&c);
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    let c = Connection::open(f.db()).unwrap();
    assert_eq!(
        c.pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        10
    );
    assert_eq!(retained_table_rows(&c), before);
    let old: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='delivery_failures_v10'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old, 0);
}

#[test]
fn capacity_backoff_deadlines_review_and_audited_reset_survive_restart() {
    let f = Fixture::new();
    let mut s = Store::open(f.db()).unwrap();
    let id = ready_job(&s).job_id;
    let kind = DeliveryFailureKind::DestinationCapacity;
    for (now, failures, deadline) in [(100, 1, 130), (130, 2, 190), (190, 3, 310)] {
        s.delivery_failed_with_kind(id, now, kind).unwrap();
        drop(s);
        s = Store::open(f.db()).unwrap();
        assert_eq!(
            s.status(id).unwrap().unwrap().delivery,
            Some((failures, deadline, kind.code().into()))
        );
        assert!(s.delivery_candidates(deadline - 1, 1).unwrap().is_empty());
        assert_eq!(
            s.delivery_candidates(deadline, 1).unwrap(),
            if failures < 3 { vec![id] } else { vec![] }
        );
    }
    assert!(s.delivery_candidates(i64::MAX, 1).unwrap().is_empty());
    let reviewed = s.status(id).unwrap().unwrap().delivery;
    s.delivery_failed_with_kind(id, 999, kind).unwrap();
    assert_eq!(s.status(id).unwrap().unwrap().delivery, reviewed);
    let request = resume_request(0);
    assert!(!s.resume_delivery(id, &request, 200).unwrap().replay);
    let audit = s.status(id).unwrap().unwrap().latest_resume.unwrap();
    assert_eq!(audit.prior_code, kind.code());
    assert_eq!(audit.prior_retry_after, 310);
    assert_eq!(s.delivery_candidates(200, 1).unwrap(), vec![id]);
    s.delivery_failed_with_kind(id, 200, kind).unwrap();
    assert!(s.resume_delivery(id, &request, 201).unwrap().replay);
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((1, 230, kind.code().into()))
    );
    assert!(s.delivery_candidates(229, 1).unwrap().is_empty());
}
#[test]
fn capacity_backoff_keeps_mixed_failure_budget_binding_review_and_clock_bounds() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let id = ready_job(&s).job_id;
    let kind = DeliveryFailureKind::DestinationCapacity;
    s.delivery_failed(id, 100).unwrap();
    s.delivery_failed_with_kind(id, 105, kind).unwrap();
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((2, 165, kind.code().into()))
    );
    s.delivery_failed(id, 165).unwrap();
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((3, 170, "delivery_requires_review".into()))
    );
    s.destination_binding_refused(id, 200).unwrap();
    s.delivery_failed_with_kind(id, 999, kind).unwrap();
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((3, 200, "destination_binding_requires_review".into()))
    );
    s.resume_delivery(id, &resume_request(0), 1000).unwrap();
    assert!(matches!(
        s.delivery_failed_with_kind(id, -1, kind),
        Err(StoreError::InvalidContext)
    ));
    assert!(s.status(id).unwrap().unwrap().delivery.is_none());
    s.delivery_failed_with_kind(id, i64::MAX - 5, kind).unwrap();
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((1, i64::MAX, kind.code().into()))
    );
    assert!(s.delivery_candidates(i64::MAX - 1, 1).unwrap().is_empty());
    assert_eq!(s.delivery_candidates(i64::MAX, 1).unwrap(), vec![id]);
}
#[test]
fn capacity_backoff_persistence_failure_does_not_partially_update_count_or_deadline() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let id = ready_job(&s).job_id;
    let kind = DeliveryFailureKind::DestinationCapacity;
    s.delivery_failed_with_kind(id, 100, kind).unwrap();
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("CREATE TRIGGER reject_capacity BEFORE UPDATE ON delivery_failures BEGIN SELECT RAISE(ABORT,'test rollback'); END;").unwrap();
    assert!(matches!(
        s.delivery_failed_with_kind(id, 130, kind),
        Err(StoreError::Sqlite(_))
    ));
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((1, 130, kind.code().into()))
    );
    c.execute_batch("DROP TRIGGER reject_capacity;").unwrap();
    s.delivery_failed_with_kind(id, 130, kind).unwrap();
    assert_eq!(
        s.status(id).unwrap().unwrap().delivery,
        Some((2, 190, kind.code().into()))
    );
}

#[test]
fn coordination_refuses_unsupported_state() {
    let f = Fixture::new();
    let mut db = Database::open(&f.db(), false).unwrap();
    let _job = db.accept(&input("g", "old", "data"), &context()).unwrap();
    db.connection.execute_batch("DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; DROP TABLE missing_resets; DROP TABLE operator_resumes; DROP TABLE delivery_failures; DROP TABLE manifests; DROP TABLE metadata; PRAGMA user_version=4;").unwrap();
    drop(db);
    assert_unsupported_unchanged(&f.db());
}

#[test]
fn schema_three_refuses_unsupported_state() {
    let f = Fixture::new();
    let mut db = Database::open(&f.db(), false).unwrap();
    let job = db.accept(&input("g", "old", "data"), &context()).unwrap();
    let intent = intent_for(&job, 0, 7);
    db.begin_claim(&intent).unwrap();
    db.finish_claim(&intent).unwrap();
    db.connection
        .execute_batch("DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; DROP TABLE missing_resets; DROP TABLE operator_resumes; DROP TABLE delivery_failures; DROP TABLE manifests; DROP TABLE metadata; DROP TABLE transfers; PRAGMA user_version=3;")
        .unwrap();
    drop(db);
    assert_unsupported_unchanged(&f.db());
}

#[test]
fn transfer_phase_skips_and_failed_commit_cannot_advance_publication() {
    let f = Fixture::new();
    let mut db = Database::open(&f.db(), false).unwrap();
    let mut c = context();
    c.policy.group_by_generator = false;
    let input = Submission::new(
        "g",
        "one",
        "/mnt/recordings/current",
        vec![FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let job = db.accept(&input, &c).unwrap();
    let intent = intent_for(&job, 0, 3);
    db.begin_claim(&intent).unwrap();
    db.finish_claim(&intent).unwrap();
    let mut t = Transfer {
        job_id: job.job_id,
        recording_directory: job.job_id.to_string(),
        file_index: 0,
        attempt: 1,
        destination_root: c.destination_path,
        relative_name: "data".into(),
        root: intent.root.clone(),
        area: intent.area.clone(),
        parent: intent.parent.clone(),
        staging_directory: intent.area.clone(),
        stage: mover_core::ObjectIdentity {
            size: 0,
            ..intent.source
        },
        sha256: None,
        phase: TransferPhase::Intent,
    };
    db.save_transfer(&t).unwrap();
    t.stage.size = 3;
    t.sha256 = Some("a".repeat(64));
    t.phase = TransferPhase::Verified;
    assert!(db.save_transfer(&t).is_err());
    t.phase = TransferPhase::Copied;
    db.connection.execute_batch("CREATE TRIGGER refuse_transfer BEFORE UPDATE ON transfers BEGIN SELECT RAISE(ABORT,'receipt failure'); END;").unwrap();
    assert!(db.save_transfer(&t).is_err());
    assert_eq!(
        load_transfer(&db.connection, job.job_id, 0)
            .unwrap()
            .unwrap()
            .phase,
        TransferPhase::Intent
    );
    db.connection
        .execute_batch("DROP TRIGGER refuse_transfer")
        .unwrap();
    db.save_transfer(&t).unwrap();
    t.phase = TransferPhase::Verified;
    db.save_transfer(&t).unwrap();
    t.phase = TransferPhase::PublishIntent;
    db.save_transfer(&t).unwrap();
    t.phase = TransferPhase::Published;
    db.save_transfer(&t).unwrap();
    drop(db);
    assert_eq!(
        Store::open(f.db())
            .unwrap()
            .get(job.job_id)
            .unwrap()
            .unwrap()
            .recording
            .file_phase(0),
        Some(mover_core::FilePhase::Published)
    );
}

#[test]
fn missing_deadline_survives_restart_replay_and_clock_rollback() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let job = store
        .accept(&input("g", "missing", "data"), &context())
        .unwrap();
    assert!(!store.note_missing(job.job_id, 0, 100).unwrap());
    assert!(!store.note_missing(job.job_id, 0, 150).unwrap());
    drop(store);
    let store = Store::open(f.db()).unwrap();
    store
        .accept(&input("g", "missing", "data"), &context())
        .unwrap();
    assert!(!store.claim_blocked(job.job_id, 399).unwrap());
    assert!(store.claim_blocked(job.job_id, 400).unwrap());
    assert!(store.claim_blocked(job.job_id, 100).unwrap());
    assert!(store.note_missing(job.job_id, 0, 500).unwrap());
}

#[test]
fn schema_two_refuses_unsupported_state() {
    let f = Fixture::new();
    let mut db = Database::open(&f.db(), false).unwrap();
    let job = db.accept(&input("g", "old", "data"), &context()).unwrap();
    let intent = intent_for(&job, 0, 7);
    db.begin_claim(&intent).unwrap();
    db.finish_claim(&intent).unwrap();
    db.connection
        .execute_batch("DROP TABLE source_ownership; DROP TABLE destination_bindings; DROP TABLE source_enrollment; DROP TABLE missing_resets; DROP TABLE operator_resumes; DROP TABLE delivery_failures; DROP TABLE manifests; DROP TABLE metadata; DROP TABLE transfers; DROP TABLE missing; PRAGMA user_version=2;")
        .unwrap();
    drop(db);
    assert_unsupported_unchanged(&f.db());
}

fn intent_for(job: &Accepted, index: usize, size: u64) -> ClaimIntent {
    let identity = ObjectIdentity {
        birth_time: None,
        device: 1,
        inode: 2,
        uid: 1000,
        size,
        modified_seconds: 1,
        modified_nanos: 0,
        links: 1,
    };
    ClaimIntent {
        job_id: job.job_id,
        file_index: index,
        root_path: job.context.source_root_path.clone(),
        source_name: job
            .context
            .source_name(&job.recording.submission().files()[index]),
        private_name: format!("{}-{index}", job.job_id),
        root: identity.clone(),
        parent: identity.clone(),
        area: identity.clone(),
        source: identity,
    }
}

#[test]
fn failed_last_receipt_rolls_back_claim_fact_and_reservation_release() {
    let f = Fixture::new();
    let mut db = Database::open(&f.db(), false).unwrap();
    let job = db.accept(&input("a", "one", "data"), &context()).unwrap();
    let discoverable = |db: &Database| {
        db.connection
            .query_row(missing_retry::DISCOVERY_CANDIDATE, [job.job_id], |row| {
                row.get::<_, bool>(0)
            })
            .unwrap()
    };
    let first = intent_for(&job, 0, 7);
    let last = intent_for(&job, 1, u64::MAX);
    db.begin_claim(&first).unwrap();
    assert!(
        discoverable(&db),
        "unfinished first intent remains discoverable"
    );
    db.finish_claim(&first).unwrap();
    assert!(
        discoverable(&db),
        "first receipt must not release file 0's reservation"
    );
    assert_eq!(
        db.connection
            .query_row("SELECT count(*) FROM reservations", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
    db.begin_claim(&last).unwrap();
    assert!(
        discoverable(&db),
        "unfinished final intent remains discoverable"
    );
    db.connection.execute_batch("CREATE TRIGGER refuse_release BEFORE DELETE ON reservations BEGIN SELECT RAISE(ABORT,'injected release failure'); END;").unwrap();
    let error = db
        .finish_claim(&last)
        .expect_err("injected release failure must reject the receipt");
    assert!(
        error.to_string().contains("injected release failure"),
        "{error}"
    );
    assert!(
        discoverable(&db),
        "rolled-back receipt cannot hide recovery work"
    );
    assert!(
        !load_claim(&db.connection, job.job_id, 1)
            .unwrap()
            .unwrap()
            .1
    );
    assert_eq!(
        load(&db.connection, job.job_id)
            .unwrap()
            .unwrap()
            .recording
            .handoff(),
        Handoff::Pending
    );
    assert_eq!(
        db.connection
            .query_row("SELECT count(*) FROM reservations", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
    db.connection
        .execute_batch("DROP TRIGGER refuse_release")
        .unwrap();
    assert_eq!(
        db.finish_claim(&last).unwrap().recording.handoff(),
        Handoff::Ready202
    );
    assert!(
        !discoverable(&db),
        "completed handoff is no longer a retry candidate"
    );
    assert_eq!(
        db.connection
            .query_row("SELECT count(*) FROM reservations", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(db);
    assert_eq!(
        Store::open(f.db())
            .unwrap()
            .get(job.job_id)
            .unwrap()
            .unwrap()
            .recording
            .handoff(),
        Handoff::Ready202
    );
}

#[test]
fn damaged_claim_identity_blocks_startup() {
    let f = Fixture::new();
    let mut db = Database::open(&f.db(), false).unwrap();
    let job = db.accept(&input("a", "one", "data"), &context()).unwrap();
    db.begin_claim(&intent_for(&job, 0, 7)).unwrap();
    db.connection
        .execute("UPDATE claims SET source_identity='foreign'", [])
        .unwrap();
    drop(db);
    assert!(matches!(Store::open(f.db()), Err(StoreError::CorruptState)));
}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        loop {
            let path = std::env::temp_dir().join(format!(
                "file-mover-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture: {error}"),
            }
        }
    }
    fn db(&self) -> PathBuf {
        self.0.join("state.sqlite")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn input(generator: &str, id: &str, name: &str) -> Submission {
    Submission::new(
        generator,
        id,
        "/mnt/recordings/current",
        vec![
            FileSpec::new(name, None).unwrap(),
            FileSpec::new("telemetry/events", Some(u64::MAX)).unwrap(),
        ],
    )
    .unwrap()
}
fn context() -> AcceptanceContext {
    AcceptanceContext {
        source_root_id: "recordings".into(),
        source_root_path: "/mnt/recordings".into(),
        source_relative_directory: "current".into(),
        destination_path: "/mnt/archive".into(),
        destination_binding: None,
        policy: DeliveryPolicy {
            destination_id: "archive".into(),
            group_by_generator: true,
            delete_source_after_commit: false,
        },
        missing_retry_seconds: 300,
    }
}
fn sqlite_code(error: &StoreError) -> Option<rusqlite::ErrorCode> {
    match error {
        StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _)) => Some(error.code),
        _ => None,
    }
}

#[test]
fn qualified_sqlite_options_and_durable_settings() {
    let fixture = Fixture::new();
    let db = Database::open(&fixture.db(), false).unwrap();
    assert_eq!(rusqlite::version(), "3.53.2");
    let mode: String = db
        .connection
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    for (name, value) in [
        ("synchronous", 2),
        ("foreign_keys", 1),
        ("user_version", SCHEMA_VERSION),
        ("application_id", APPLICATION_ID),
    ] {
        let actual: i64 = db
            .connection
            .pragma_query_value(None, name, |r| r.get(0))
            .unwrap();
        assert_eq!(actual, value);
    }
    assert!(
        db.connection
            .query_row("SELECT \"not_a_column\"", [], |r| r.get::<_, String>(0))
            .is_err()
    );
    let extension = db
        .connection
        .query_row("SELECT load_extension('must-not-load')", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap_err();
    assert!(extension.to_string().contains("no such function"));
}

#[test]
fn acceptance_survives_reopen_without_authorizing_202() {
    let fixture = Fixture::new();
    let submission = input("a", "42", "video/camera");
    let saved = {
        let store = Store::open(fixture.db()).unwrap();
        store.accept(&submission, &context()).unwrap()
    };
    assert_eq!(saved.recording.handoff(), Handoff::Pending);
    let store = Store::open(fixture.db()).unwrap();
    assert_eq!(store.get(saved.job_id).unwrap(), Some(saved.clone()));
    assert_eq!(
        store.accept(&submission, &context()).unwrap().job_id,
        saved.job_id
    );
    assert_eq!(store.job_count().unwrap(), 1);
    assert_eq!(store.get(i64::MAX).unwrap(), None);
}

#[test]
fn replay_rejects_changed_details_and_keeps_original_context() {
    let fixture = Fixture::new();
    let store = Store::open(fixture.db()).unwrap();
    let submission = input("a", "42", "video/camera");
    let saved = store.accept(&submission, &context()).unwrap();
    let mut changed = context();
    changed.destination_path = "/mnt/new-archive".into();
    changed.policy.destination_id = "new-archive".into();
    changed.policy.group_by_generator = false;
    changed.policy.delete_source_after_commit = true;
    changed.missing_retry_seconds = 900;
    let replay = store.accept(&submission, &changed).unwrap();
    assert!(replay.replay);
    assert_eq!(replay.job_id, saved.job_id);
    assert_eq!(replay.context, saved.context);
    let changed_body = input("a", "42", "video/different");
    assert!(matches!(
        store.accept(&changed_body, &context()),
        Err(StoreError::Protocol(ProtocolError::ConflictingReplay))
    ));
    assert_eq!(store.job_count().unwrap(), 1);
}

#[test]
fn generator_scoped_ids_are_independent_when_sources_are_disjoint() {
    let fixture = Fixture::new();
    let store = Store::open(fixture.db()).unwrap();
    let first = store
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap();
    let mut other = context();
    other.source_relative_directory = "other".into();
    let second = store
        .accept(&input("b", "42", "video/camera"), &other)
        .unwrap();
    assert_ne!(first.job_id, second.job_id);
    assert_eq!(store.job_count().unwrap(), 2);
}

#[test]
fn source_reservations_survive_reopen_and_cross_generator_submissions() {
    let fixture = Fixture::new();
    {
        let store = Store::open(fixture.db()).unwrap();
        store
            .accept(&input("a", "42", "video/camera"), &context())
            .unwrap();
    }
    let store = Store::open(fixture.db()).unwrap();
    assert!(matches!(
        store.accept(&input("b", "43", "video/camera"), &context()),
        Err(StoreError::SourceReserved)
    ));
    let mut moved_root = context();
    moved_root.source_root_path = "/mnt/replaced".into();
    assert!(matches!(
        store.accept(&input("b", "44", "other"), &moved_root),
        Err(StoreError::SourceRootChanged)
    ));
    assert_eq!(store.job_count().unwrap(), 1);
}

#[test]
fn writer_lock_failure_does_not_accept_then_same_id_can_retry() {
    let fixture = Fixture::new();
    let store = Store::open(fixture.db()).unwrap();
    let blocker = Connection::open(fixture.db()).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let request = input("a", "42", "video/camera");
    let error = store.accept(&request, &context()).unwrap_err();
    assert_eq!(sqlite_code(&error), Some(rusqlite::ErrorCode::DatabaseBusy));
    assert_eq!(store.job_count().unwrap(), 0);
    blocker.execute_batch("ROLLBACK").unwrap();
    assert!(!store.accept(&request, &context()).unwrap().replay);
}

#[test]
fn read_only_database_refuses_new_acceptance() {
    let fixture = Fixture::new();
    drop(Store::open(fixture.db()).unwrap());
    let store = Store::open_read_only(fixture.db()).unwrap();
    let error = store
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap_err();
    assert_eq!(sqlite_code(&error), Some(rusqlite::ErrorCode::ReadOnly));
    assert_eq!(store.job_count().unwrap(), 0);
}

#[test]
fn actual_commit_failure_rolls_back_job_files_and_reservations() {
    let fixture = Fixture::new();
    let mut db = Database::open(&fixture.db(), false).unwrap();
    // Inserts succeed. A real deferred FK violation fails COMMIT, exercising
    // the boundary at which acceptance would otherwise be acknowledged.
    db.connection.execute_batch("CREATE TABLE commit_guard(value INTEGER REFERENCES jobs(job_id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_commit AFTER INSERT ON jobs BEGIN INSERT INTO commit_guard VALUES(-1); END;").unwrap();
    let error = db
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap_err();
    assert_eq!(
        sqlite_code(&error),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    );
    assert!(db.connection.is_autocommit());
    for table in ["jobs", "files", "reservations", "commit_guard"] {
        let count: i64 = db
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    db.connection
        .execute_batch("DROP TRIGGER fail_commit; DROP TABLE commit_guard;")
        .unwrap();
    drop(db);
    let store = Store::open(fixture.db()).unwrap();
    assert_eq!(store.job_count().unwrap(), 0);
    assert!(
        !store
            .accept(&input("a", "42", "video/camera"), &context())
            .unwrap()
            .replay
    );
}

#[test]
fn failure_mid_file_list_rolls_back_partial_acceptance() {
    let fixture = Fixture::new();
    let mut db = Database::open(&fixture.db(), false).unwrap();
    db.connection.execute_batch("CREATE TRIGGER fail_second_file BEFORE INSERT ON files WHEN NEW.file_index=1 BEGIN SELECT RAISE(ABORT,'injected second-file failure'); END;").unwrap();
    assert!(
        db.accept(&input("a", "42", "video/camera"), &context())
            .is_err()
    );
    for table in ["jobs", "files", "reservations"] {
        let count: i64 = db
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    db.connection
        .execute_batch("DROP TRIGGER fail_second_file")
        .unwrap();
    assert!(
        db.accept(&input("a", "42", "video/camera"), &context())
            .is_ok()
    );
}

#[test]
fn incompatible_and_foreign_schemas_are_not_replaced() {
    let fixture = Fixture::new();
    {
        let db = Database::open(&fixture.db(), false).unwrap();
        db.connection
            .pragma_update(None, "user_version", 99)
            .unwrap();
    }
    assert!(matches!(
        Store::open(fixture.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    let foreign = fixture.0.join("foreign.sqlite");
    {
        let db = Connection::open(&foreign).unwrap();
        db.execute_batch("CREATE TABLE valuable(value TEXT); INSERT INTO valuable VALUES('keep');")
            .unwrap();
    }
    assert!(matches!(
        Store::open(&foreign),
        Err(StoreError::UnsupportedSchema)
    ));
    let db = Connection::open(&foreign).unwrap();
    assert_eq!(
        db.query_row("SELECT value FROM valuable", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "keep"
    );
}

#[test]
fn owner_thread_serializes_concurrent_replays() {
    let fixture = Fixture::new();
    let store = Arc::new(Store::open(fixture.db()).unwrap());
    let mut threads = Vec::new();
    for _ in 0..16 {
        let store = Arc::clone(&store);
        threads.push(thread::spawn(move || {
            store
                .accept(&input("a", "42", "video/camera"), &context())
                .unwrap()
        }));
    }
    let receipts: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(receipts.iter().filter(|r| !r.replay).count(), 1);
    assert!(receipts.iter().all(|r| r.job_id == receipts[0].job_id));
    assert_eq!(store.job_count().unwrap(), 1);
}

#[test]
fn separate_process_reopens_committed_acceptance() {
    let fixture = Fixture::new();
    {
        let store = Store::open(fixture.db()).unwrap();
        store
            .accept(&input("a", "42", "video/camera"), &context())
            .unwrap();
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "tests::child_reopens_committed_acceptance",
            "--test-threads=1",
        ])
        .env("FILE_MOVER_TEST_DB", fixture.db())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
}

#[test]
fn abrupt_exit_recovers_committed_work_from_uncheckpointed_wal() {
    let fixture = Fixture::new();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "tests::child_reopens_committed_acceptance",
            "--test-threads=1",
        ])
        .env("FILE_MOVER_TEST_DB", fixture.db())
        .env("FILE_MOVER_TEST_ACCEPT_AND_EXIT", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        std::fs::metadata(fixture.0.join("state.sqlite-wal"))
            .unwrap()
            .len()
            > 32
    );
    let store = Store::open(fixture.db()).unwrap();
    let saved = store
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap();
    assert!(saved.replay);
    assert_eq!(store.job_count().unwrap(), 1);
    assert_eq!(saved.recording.handoff(), Handoff::Pending);
}

#[test]
fn incomplete_persisted_file_list_is_not_loaded_as_a_smaller_recording() {
    let fixture = Fixture::new();
    let mut db = Database::open(&fixture.db(), false).unwrap();
    let saved = db
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap();
    db.connection
        .execute(
            "DELETE FROM reservations WHERE job_id=?1 AND file_index=1",
            [saved.job_id],
        )
        .unwrap();
    db.connection
        .execute(
            "DELETE FROM files WHERE job_id=?1 AND file_index=1",
            [saved.job_id],
        )
        .unwrap();
    assert!(matches!(
        load(&db.connection, saved.job_id),
        Err(StoreError::CorruptState)
    ));
}

#[test]
fn invalid_source_context_does_not_reserve_or_accept() {
    let fixture = Fixture::new();
    let store = Store::open(fixture.db()).unwrap();
    let mut invalid = context();
    invalid.source_relative_directory = "../escape".into();
    assert!(
        store
            .accept(&input("a", "42", "video/camera"), &invalid)
            .is_err()
    );
    assert_eq!(store.job_count().unwrap(), 0);
    assert!(
        !store
            .accept(&input("a", "42", "video/camera"), &context())
            .unwrap()
            .replay
    );
}

#[test]
fn missing_reservation_blocks_startup_instead_of_allowing_a_second_owner() {
    let fixture = Fixture::new();
    let mut db = Database::open(&fixture.db(), false).unwrap();
    let saved = db
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap();
    db.connection
        .execute(
            "DELETE FROM reservations WHERE job_id=?1 AND file_index=0",
            [saved.job_id],
        )
        .unwrap();
    drop(db);
    assert!(matches!(
        Store::open(fixture.db()),
        Err(StoreError::CorruptState)
    ));
}

#[test]
#[ignore = "invoked by separate_process_reopens_committed_acceptance"]
fn child_reopens_committed_acceptance() {
    let path = std::env::var_os("FILE_MOVER_TEST_DB").expect("parent fixture");
    let store = Store::open(PathBuf::from(path)).unwrap();
    let saved = store
        .accept(&input("a", "42", "video/camera"), &context())
        .unwrap();
    if std::env::var_os("FILE_MOVER_TEST_ACCEPT_AND_EXIT").is_some() {
        assert!(!saved.replay);
        // Bypass Rust destructors, leaving the committed WAL uncheckpointed.
        std::process::exit(0);
    }
    assert!(saved.replay);
    assert_eq!(store.job_count().unwrap(), 1);
    assert_eq!(saved.recording.handoff(), Handoff::Pending);
}

#[test]
fn destination_policy_and_observation_survive_route_changes_and_restart() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let mut c = context();
    c.destination_binding = Some("policy-a".into());
    let input = input("g", "pinned", "data");
    let job = store.accept(&input, &c).unwrap();
    assert!(store.destination_observation(job.job_id).unwrap().is_none());
    store.require_destination_bindings().unwrap();
    store
        .pin_destination(job.job_id, "policy-a", "observed-a")
        .unwrap();
    drop(store);
    let store = Store::open(f.db()).unwrap();
    c.destination_path = "/other".into();
    c.destination_binding = Some("policy-b".into());
    let replay = store.accept(&input, &c).unwrap();
    assert!(replay.replay);
    assert_eq!(replay.context, job.context);
    assert_eq!(
        store
            .destination_observation(job.job_id)
            .unwrap()
            .as_deref(),
        Some("observed-a")
    );
    store
        .pin_destination(job.job_id, "policy-a", "observed-a")
        .unwrap();
    for (policy, pin) in [("policy-b", "observed-a"), ("policy-a", "replaced")] {
        assert!(matches!(
            store.pin_destination(job.job_id, policy, pin),
            Err(StoreError::DestinationBindingChanged)
        ));
    }
}
#[test]
fn schema_eight_jobs_refuses_unsupported_state() {
    let f = Fixture::new();
    {
        let mut db = Database::open(&f.db(), false).unwrap();
        db.accept(&input("g", "legacy", "data"), &context())
            .unwrap();
        db.connection
            .execute_batch("DROP TABLE source_ownership; DROP TABLE destination_bindings; PRAGMA user_version=8;")
            .unwrap();
    }
    assert_unsupported_unchanged(&f.db());
}
#[test]
fn destination_refusal_persists_immediate_review_after_an_outage() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let job = s
        .accept(&input("g", "refused", "data"), &context())
        .unwrap();
    s.delivery_deferred(job.job_id, 100).unwrap();
    s.destination_binding_refused(job.job_id, 101).unwrap();
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(
        s.status(job.job_id).unwrap().unwrap().delivery,
        Some((3, 101, "destination_binding_requires_review".into()))
    );
}

#[test]
fn source_space_admission_is_atomic_replay_first_and_deadline_bound() {
    use std::time::Instant;
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let body = input("g", "space", "data");
    for (gate, low) in [
        (NewJobAdmission::Unavailable, false),
        (
            NewJobAdmission::SourceSpace {
                expires_at: Instant::now() + Duration::from_secs(30),
                sufficient: false,
            },
            true,
        ),
        (
            NewJobAdmission::SourceSpace {
                expires_at: Instant::now() - Duration::from_secs(1),
                sufficient: true,
            },
            false,
        ),
    ] {
        let error = s
            .accept_with_admission(&body, &context(), gate)
            .err()
            .unwrap();
        assert!(if low {
            matches!(error, StoreError::SourceSpaceLow)
        } else {
            matches!(error, StoreError::SourceSpaceUnavailable)
        });
        assert_eq!(s.job_count().unwrap(), 0);
        let c = Connection::open(f.db()).unwrap();
        for table in ["jobs", "files", "reservations", "claims", "missing"] {
            assert_eq!(
                c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }
    assert!(!s.replay(&body).unwrap());
    let job = s
        .accept_with_admission(
            &body,
            &context(),
            NewJobAdmission::SourceSpace {
                expires_at: Instant::now() + Duration::from_secs(30),
                sufficient: true,
            },
        )
        .unwrap();
    assert!(s.replay(&body).unwrap());
    for gate in [
        NewJobAdmission::Unavailable,
        NewJobAdmission::CustodyRefused,
        NewJobAdmission::SourceSpace {
            expires_at: Instant::now() - Duration::from_secs(1),
            sufficient: false,
        },
    ] {
        assert_eq!(
            s.accept_with_admission(&body, &context(), gate)
                .unwrap()
                .job_id,
            job.job_id
        );
        assert!(matches!(
            s.accept_with_admission(&input("g", "space", "different"), &context(), gate),
            Err(StoreError::Protocol(_))
        ));
    }
    s.configure_limits(1, 1).unwrap();
    assert!(
        s.accept_with_admission(&body, &context(), NewJobAdmission::Unavailable)
            .unwrap()
            .replay
    );
    assert!(matches!(
        s.accept_with_admission(
            &input("g", "new", "other"),
            &context(),
            NewJobAdmission::Unrestricted
        ),
        Err(StoreError::AdmissionFull)
    ));
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert!(
        s.accept_with_admission(&body, &context(), NewJobAdmission::Unavailable)
            .unwrap()
            .replay
    );
}
#[test]
fn source_sample_that_expires_in_sqlite_queue_cannot_insert() {
    use std::time::Instant;
    let f = Fixture::new();
    let s = Arc::new(Store::open(f.db()).unwrap());
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch("BEGIN IMMEDIATE").unwrap();
    let expires_at = Instant::now() + Duration::from_millis(100);
    let pending = s.clone();
    let task = std::thread::spawn(move || {
        pending.accept_with_admission(
            &input("g", "queued", "data"),
            &context(),
            NewJobAdmission::SourceSpace {
                expires_at,
                sufficient: true,
            },
        )
    });
    std::thread::sleep(Duration::from_millis(200));
    c.execute_batch("ROLLBACK").unwrap();
    assert!(matches!(
        task.join().unwrap(),
        Err(StoreError::SourceSpaceUnavailable)
    ));
    assert_eq!(s.job_count().unwrap(), 0);
}

#[test]
fn concurrent_space_refusals_and_replays_never_create_duplicate_jobs() {
    let f = Fixture::new();
    let s = Arc::new(Store::open(f.db()).unwrap());
    let barrier = Arc::new(std::sync::Barrier::new(9));
    let mut tasks = Vec::new();
    for index in 0..8 {
        let s = s.clone();
        let b = barrier.clone();
        tasks.push(std::thread::spawn(move || {
            let body = input(
                "g",
                "racing-space",
                if index == 7 { "conflict" } else { "data" },
            );
            assert!(!s.replay(&body).unwrap());
            b.wait();
            let gate = if index == 0 {
                NewJobAdmission::SourceSpace {
                    expires_at: std::time::Instant::now() + Duration::from_secs(30),
                    sufficient: true,
                }
            } else {
                NewJobAdmission::Unavailable
            };
            s.accept_with_admission(&body, &context(), gate)
        }));
    }
    barrier.wait();
    for (i, t) in tasks.into_iter().enumerate() {
        let result = t.join().unwrap();
        if i == 0 {
            assert_eq!(result.unwrap().job_id, 1);
        } else if i == 7 {
            assert!(matches!(
                result,
                Err(StoreError::Protocol(_) | StoreError::SourceSpaceUnavailable)
            ));
        } else {
            match result {
                Ok(job) => assert_eq!(job.job_id, 1),
                Err(e) => assert!(matches!(e, StoreError::SourceSpaceUnavailable)),
            }
        }
    }
    assert_eq!(s.job_count().unwrap(), 1);
    assert!(
        s.accept_with_admission(
            &input("g", "racing-space", "data"),
            &context(),
            NewJobAdmission::Unavailable
        )
        .unwrap()
        .replay
    );
}

#[test]
fn sqlite_native_open_refuses_database_symlink() {
    let f = Fixture::new();
    let original = f.db();
    let store = Store::open(&original).unwrap();
    drop(store);
    let alias = original.with_file_name("alias.sqlite");
    std::os::unix::fs::symlink(&original, &alias).unwrap();
    assert!(Store::open(&alias).is_err());
    assert!(Store::open_read_only(&alias).is_err());
    assert_eq!(Store::open(original).unwrap().job_count().unwrap(), 0);
}

fn history_job(store: &Store, name: &str, phase: i64) -> Accepted {
    history_job_with(store, name, phase, false)
}
/// `moving`: accepted in move mode (`delete_source_after_commit`).
fn history_job_with(store: &Store, name: &str, phase: i64, moving: bool) -> Accepted {
    let mut c = context();
    c.policy.group_by_generator = false;
    c.policy.delete_source_after_commit = moving;
    c.destination_binding = Some("history-destination".into());
    let submission = Submission::new(
        "g",
        name,
        "/mnt/recordings/current",
        vec![FileSpec::new(name, None).unwrap()],
    )
    .unwrap();
    let job = store.accept(&submission, &c).unwrap();
    store.note_missing(job.job_id, 0, 100).unwrap();
    assert!(store.claim_blocked(job.job_id, 500).unwrap());
    store
        .reset_missing(
            job.job_id,
            &MissingResetRequest {
                command_id: "missing-reset".into(),
                review_epoch: 0,
                file_index: 0,
                retry_window_seconds: 10,
                actor: "test".into(),
                reason: "Inspected original recording".into(),
            },
            500,
        )
        .unwrap();
    let claim = intent_for(&job, 0, 3);
    store.begin_claim(&claim).unwrap();
    store.finish_claim(&claim).unwrap();
    store
        .pin_destination(job.job_id, "history-destination", "observed")
        .unwrap();
    review(store, job.job_id);
    store
        .resume_delivery(job.job_id, &resume_request(0), 120)
        .unwrap();
    store.delivery_deferred(job.job_id, 140).unwrap();
    let mut transfer = Transfer {
        job_id: job.job_id,
        recording_directory: job.job_id.to_string(),
        file_index: 0,
        attempt: 1,
        destination_root: c.destination_path,
        relative_name: name.into(),
        root: claim.root.clone(),
        area: claim.area.clone(),
        parent: claim.parent.clone(),
        staging_directory: claim.area.clone(),
        stage: ObjectIdentity {
            size: 0,
            ..claim.source.clone()
        },
        sha256: None,
        phase: TransferPhase::Intent,
    };
    store.save_transfer(&transfer).unwrap();
    transfer.attempt = 2;
    transfer.stage.inode += 1;
    store.save_transfer(&transfer).unwrap();
    transfer.stage.size = 3;
    transfer.sha256 = Some("a".repeat(64));
    for state in [
        TransferPhase::Copied,
        TransferPhase::Verified,
        TransferPhase::PublishIntent,
        TransferPhase::Published,
    ] {
        transfer.phase = state;
        store.save_transfer(&transfer).unwrap();
    }
    let mut manifest = ManifestRecord {
        job_id: job.job_id,
        bytes: "trusted persistence fixture".into(),
        sha256: "b".repeat(64),
        phase: 0,
        object: None,
    };
    store.save_manifest(&manifest).unwrap();
    for state in 1..=phase {
        manifest.phase = state;
        manifest.object = Some(ObjectIdentity {
            size: if state == 1 {
                0
            } else {
                manifest.bytes.len() as u64
            },
            ..claim.source.clone()
        });
        store.save_manifest(&manifest).unwrap();
    }
    store.get(job.job_id).unwrap().unwrap()
}

#[test]
fn history_clear_forgets_each_job_row_and_replay_without_reusing_ids() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let first = history_job(&s, "first", 4);
    let other = history_job(&s, "other", 4);
    let pending = s
        .accept(&input("g", "pending-clear", "pending"), &context())
        .unwrap();
    assert!(matches!(
        s.clear_completed_history(&[first.job_id]),
        Err(StoreError::InvalidContext)
    ));
    drop(s);
    let connection = Connection::open(f.db()).unwrap();
    let mut expected = retained_table_rows(&connection);
    for (table, rows) in &mut expected {
        let columns: Vec<String> = connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        if let Some(column) = columns.iter().position(|c| c == "job_id") {
            rows.retain(|row| row[column] != rusqlite::types::Value::Integer(first.job_id));
        }
    }
    drop(connection);
    let s = Store::open_for_history_clear(f.db()).unwrap();
    assert_eq!(
        s.clear_completed_history(&[first.job_id, pending.job_id, 9999, first.job_id])
            .unwrap(),
        1
    );
    assert!(s.get(first.job_id).unwrap().is_none());
    assert!(s.status(first.job_id).unwrap().is_none());
    assert!(s.retention(Some(first.job_id)).unwrap().is_none());
    assert!(!s.replay(first.recording.submission()).unwrap());
    assert_eq!(s.retention(None).unwrap().unwrap().jobs, 2);
    let c = Connection::open(f.db()).unwrap();
    assert_eq!(retained_table_rows(&c), expected);
    assert_eq!(
        c.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
    drop(c);
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert!(s.get(first.job_id).unwrap().is_none());
    assert!(
        s.get(other.job_id)
            .unwrap()
            .unwrap()
            .recording
            .is_committed()
    );
    let fresh = s
        .accept(first.recording.submission(), &first.context)
        .unwrap();
    assert!(!fresh.replay);
    assert!(fresh.job_id > pending.job_id);
    assert_eq!(fresh.recording.handoff(), Handoff::Pending);
}

#[test]
fn history_clear_skips_published_but_uncommitted_and_rejects_invalid_batches() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let jobs: Vec<_> = (0..=4)
        .map(|phase| history_job(&s, &format!("phase-{phase}"), phase))
        .collect();
    drop(s);
    let s = Store::open_for_history_clear(f.db()).unwrap();
    for ids in [
        vec![],
        vec![0],
        vec![-1],
        vec![jobs[4].job_id, 0],
        vec![jobs[4].job_id; 257],
    ] {
        assert!(matches!(
            s.clear_completed_history(&ids),
            Err(StoreError::InvalidContext)
        ));
        assert!(s.get(jobs[4].job_id).unwrap().is_some());
    }
    assert_eq!(
        s.clear_completed_history(&jobs.iter().map(|j| j.job_id).collect::<Vec<_>>())
            .unwrap(),
        1
    );
    for job in &jobs[..4] {
        assert!(s.get(job.job_id).unwrap().is_some());
    }
}

#[test]
fn history_clear_failure_rolls_back_prior_jobs_and_all_dependent_rows() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let first = history_job(&s, "rollback-one", 4);
    let second = history_job(&s, "rollback-two", 4);
    drop(s);
    let before = retained_table_rows(&Connection::open(f.db()).unwrap());
    let s = Store::open_for_history_clear(f.db()).unwrap();
    let second_id = second.job_id;
    // Inject only after supported-DDL validation, on the maintenance owner.
    s.call(move |db| {
        db.connection.execute_batch(&format!(
            "CREATE TRIGGER fail_clear BEFORE DELETE ON jobs WHEN OLD.job_id={second_id} \
             BEGIN SELECT RAISE(ABORT,'injected late clear failure'); END;"
        ))?;
        Ok(())
    })
    .unwrap();
    let error = s
        .clear_completed_history(&[first.job_id, second.job_id])
        .expect_err("injected late clear failure");
    assert!(error.to_string().contains("injected late clear failure"));
    s.call(|db| {
        db.connection.execute_batch("DROP TRIGGER fail_clear")?;
        Ok(())
    })
    .unwrap();
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert!(
        s.get(first.job_id)
            .unwrap()
            .unwrap()
            .recording
            .is_committed()
    );
    assert!(
        s.get(second.job_id)
            .unwrap()
            .unwrap()
            .recording
            .is_committed()
    );
    assert_eq!(
        retained_table_rows(&Connection::open(f.db()).unwrap()),
        before
    );
}

#[test]
fn history_clear_admission_never_creates_initializes_or_migrates_state() {
    let f = Fixture::new();
    assert!(Store::open_for_history_clear(f.db()).is_err());
    assert!(!f.db().exists());
    let c = Connection::open(f.db()).unwrap();
    assert!(matches!(
        Store::open_for_history_clear(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(
        c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(c);
    drop(Store::open(f.db()).unwrap());
    let c = Connection::open(f.db()).unwrap();
    c.pragma_update(None, "user_version", 10).unwrap();
    let before = retained_table_rows(&c);
    assert!(matches!(
        Store::open_for_history_clear(f.db()),
        Err(StoreError::UnsupportedSchema)
    ));
    assert_eq!(
        c.pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))
            .unwrap(),
        10
    );
    assert_eq!(retained_table_rows(&c), before);
}

fn assert_unsupported_unchanged(path: &Path) {
    let before = std::fs::read(path).unwrap();
    let version = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0)))
        .ok();
    for (call, error) in [
        ("Store::open", Store::open(path).err()),
        ("Store::open_read_only", Store::open_read_only(path).err()),
        (
            "Store::check_compatibility",
            Store::check_compatibility(path, false).err(),
        ),
    ] {
        assert!(
            matches!(
                error,
                Some(StoreError::UnsupportedSchema | StoreError::MigrationRequired)
            ),
            "call={call} schema_version={version:?} error={error:?}"
        );
        assert_eq!(
            std::fs::read(path).unwrap(),
            before,
            "call={call} version={version:?}"
        );
    }
}

#[test]
fn compatibility_checks_all_unsupported_versions_without_initializing() {
    let f = Fixture::new();
    assert!(Store::check_compatibility(f.db(), false).is_err());
    assert!(!f.db().exists());
    Store::check_compatibility(f.db(), true).unwrap();
    assert!(!f.db().exists());
    std::fs::write(f.db(), []).unwrap();
    assert!(Store::check_compatibility(f.db(), false).is_err());
    Store::check_compatibility(f.db(), true).unwrap();
    assert_eq!(std::fs::metadata(f.db()).unwrap().len(), 0);
    let recovery = f.db().with_file_name("state.sqlite-wal");
    std::fs::write(&recovery, b"retained recovery evidence").unwrap();
    assert!(Store::check_compatibility(f.db(), true).is_err());
    assert_eq!(
        std::fs::read(&recovery).unwrap(),
        b"retained recovery evidence"
    );
    std::fs::remove_file(recovery).unwrap();
    drop(Store::open(f.db()).unwrap());
    for version in (1..SCHEMA_VERSION).chain([SCHEMA_VERSION + 1, 99]) {
        let c = Connection::open(f.db()).unwrap();
        c.pragma_update(None, "user_version", version).unwrap();
        drop(c);
        assert_unsupported_unchanged(&f.db());
    }
}

#[test]
fn compatibility_rejects_foreign_corrupt_and_modified_current_schema() {
    for sql in [
        "PRAGMA application_id=42;",
        "CREATE TRIGGER unexpected AFTER INSERT ON jobs BEGIN SELECT 1; END;",
        "CREATE TRIGGER sqliteXblock AFTER INSERT ON jobs BEGIN SELECT RAISE(ABORT,'blocked'); END;",
        "DROP TABLE source_ownership;",
        "UPDATE metadata SET value='bad' WHERE key='instance_id';",
    ] {
        let f = Fixture::new();
        drop(Store::open(f.db()).unwrap());
        Store::check_compatibility(f.db(), false).unwrap();
        let c = Connection::open(f.db()).unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        let before = std::fs::read(f.db()).unwrap();
        assert!(Store::check_compatibility(f.db(), false).is_err(), "{sql}");
        assert_eq!(std::fs::read(f.db()).unwrap(), before);
    }
    let f = Fixture::new();
    std::fs::write(f.db(), b"not SQLite").unwrap();
    assert!(Store::check_compatibility(f.db(), true).is_err());
    assert_eq!(std::fs::read(f.db()).unwrap(), b"not SQLite");
}

// Fixture builders below exist only in this cfg(test) module. There is no
// production conversion method or CLI. They exercise the target DDL and reader
// before a guarded backup/apply path can be implemented.
fn schema_eleven_fixture(path: &Path, populated: bool) -> Connection {
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.pragma_update(None, "synchronous", "FULL").unwrap();
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
    c.execute_batch(include_str!("jobs_v11.sql")).unwrap();
    create_dependent_tables(&c).unwrap();
    initialize_instance(&c).unwrap();
    c.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    c.pragma_update(None, "user_version", 11).unwrap();
    if populated {
        c.execute_batch("INSERT INTO jobs VALUES(7,'g','11111111-2222-3333-4444-555555555555','/mnt/recordings/current','recordings','/mnt/recordings','current','archive','/mnt/archive',0,0,300,2);
            INSERT INTO files VALUES(7,0,'Data',NULL),(7,1,'telemetry/events','001');
            INSERT INTO reservations VALUES('recordings','current/Data',7,0),('recordings','current/telemetry/events',7,1);
            INSERT INTO missing VALUES(7,0,400,1);
            UPDATE sqlite_sequence SET seq=99 WHERE name='jobs';").unwrap();
    }
    c
}
fn rebuild_schema_twelve_fixture(c: &mut Connection) {
    let sequence: Option<i64> = c
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let (create, indexes) = include_str!("jobs.sql")
        .split_once("ALTER TABLE jobs_v12 RENAME TO jobs;")
        .unwrap();
    tx.execute_batch(create).unwrap();
    tx.execute_batch("INSERT INTO jobs_v12(job_id,generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count,identity_kind,recording_uuid,request_identity_version,request_identity_sha256)
        SELECT job_id,generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count,0,NULL,NULL,NULL FROM jobs;
        DROP TABLE jobs;
        ALTER TABLE jobs_v12 RENAME TO jobs;").unwrap();
    tx.execute_batch(indexes).unwrap();
    tx.execute(
        "DELETE FROM sqlite_sequence WHERE name IN ('jobs','jobs_v12')",
        [],
    )
    .unwrap();
    if let Some(sequence) = sequence {
        tx.execute(
            "INSERT INTO sqlite_sequence(name,seq) VALUES('jobs',?1)",
            [sequence],
        )
        .unwrap();
    }
    validate_schema_for(&tx, 12).unwrap();
    validate_job_sequence(&tx).unwrap();
    let broken: i64 = tx
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0);
    tx.pragma_update(None, "user_version", 12).unwrap();
    tx.commit().unwrap();
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
}

#[test]
fn schema_twelve_rebuilt_fixture_preserves_legacy_rows_indices_and_next_id() {
    let f = Fixture::new();
    let mut c = schema_eleven_fixture(&f.db(), true);
    let mut before = retained_table_rows(&c);
    let old_jobs = before.remove("jobs").unwrap();
    rebuild_schema_twelve_fixture(&mut c);
    let mut after = retained_table_rows(&c);
    let new_jobs = after.remove("jobs").unwrap();
    assert_eq!(before, after);
    assert_eq!(new_jobs.len(), old_jobs.len());
    for (old, new) in old_jobs.iter().zip(&new_jobs) {
        assert_eq!(old, &new[..13]);
        assert_eq!(
            new[13..],
            [
                rusqlite::types::Value::Integer(0),
                rusqlite::types::Value::Null,
                rusqlite::types::Value::Null,
                rusqlite::types::Value::Null
            ]
        );
    }
    drop(c);
    // Schema 12 needs the guarded receipt upgrade before normal startup.
    assert!(matches!(
        Store::check_compatibility(f.db(), false),
        Err(StoreError::MigrationRequired)
    ));
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_retry_receipts(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_job_problems(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_cancellations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    Store::check_compatibility(f.db(), false).unwrap();
    let store = Store::open(f.db()).unwrap();
    let job = store.get(7).unwrap().unwrap();
    assert_eq!(
        job.recording.submission().submission_id(),
        "11111111-2222-3333-4444-555555555555"
    );
    assert_eq!(
        job.recording.submission().files()[0].relative_path(),
        "Data"
    );
    assert_eq!(
        job.recording.submission().files()[1].expected_size(),
        Some(1)
    );
    assert_eq!(
        store.status(7).unwrap().unwrap().missing,
        vec![(0, 400, true)]
    );
    let replay = store
        .accept(job.recording.submission(), &job.context)
        .unwrap();
    assert!(replay.replay);
    assert_eq!(replay.job_id, 7);
    let mut other_context = context();
    other_context.source_relative_directory = "new".into();
    let new = Submission::new(
        "g",
        "next",
        "/mnt/recordings/new",
        vec![FileSpec::new("new-data", None).unwrap()],
    )
    .unwrap();
    assert_eq!(store.accept(&new, &other_context).unwrap().job_id, 100);
}

#[test]
fn schema_twelve_empty_rebuild_preserves_unallocated_and_cleared_sequences() {
    for high_water in [None, Some(99)] {
        let f = Fixture::new();
        let mut c = schema_eleven_fixture(&f.db(), false);
        if let Some(value) = high_water {
            c.execute("INSERT INTO sqlite_sequence VALUES('jobs',?1)", [value])
                .unwrap();
        }
        rebuild_schema_twelve_fixture(&mut c);
        let value: Option<i64> = c
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(value, high_water);
        drop(c);
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_retry_receipts(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_job_problems(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_cancellations(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_deletions(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_destination_deletions(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_source_cleanups(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_allocations(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_custody(f.db(), |_| Ok(()))
            .unwrap();
        let store = Store::open(f.db()).unwrap();
        assert_eq!(
            store
                .accept(&input("g", "new", "data"), &context())
                .unwrap()
                .job_id,
            high_water.unwrap_or(0) + 1
        );
    }
}

#[test]
fn schema_eleven_actual_layout_refuses_without_conversion_in_every_store_mode() {
    let f = Fixture::new();
    drop(schema_eleven_fixture(&f.db(), true));
    let before = std::fs::read(f.db()).unwrap();
    for error in [
        Store::open(f.db()).err(),
        Store::open_read_only(f.db()).err(),
        Store::open_for_history_clear(f.db()).err(),
        Store::check_compatibility(f.db(), true).err(),
    ] {
        assert!(
            matches!(error, Some(StoreError::MigrationRequired)),
            "{error:?}"
        );
        assert_eq!(std::fs::read(f.db()).unwrap(), before);
    }
}

fn insert_uuid_fixture(
    c: &Connection,
    generator: &str,
    uuid: rusqlite::types::Value,
    version: rusqlite::types::Value,
    digest: rusqlite::types::Value,
) -> rusqlite::Result<usize> {
    c.execute("INSERT INTO jobs(generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count,identity_kind,recording_uuid,request_identity_version,request_identity_sha256)
        VALUES(?1,NULL,'/mnt/recordings/uuid','recordings','/mnt/recordings','uuid','archive','/mnt/archive',0,0,300,1,1,?2,?3,?4)",params![generator,uuid,version,digest])
}

#[test]
fn schema_twelve_namespace_constraints_are_global_and_close_null_loopholes() {
    use rusqlite::types::Value::{Blob, Integer, Null, Text};
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let id = "11111111-2222-3333-4444-555555555555";
    store.accept(&input("g", id, "data"), &context()).unwrap();
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    let uuid = Blob(vec![
        0x11, 0x11, 0x11, 0x11, 0x22, 0x22, 0x33, 0x33, 0x44, 0x44, 0x55, 0x55, 0x55, 0x55, 0x55,
        0x55,
    ]);
    let digest = Blob(vec![0x22; 32]);
    insert_uuid_fixture(&c, "g", uuid.clone(), Integer(1), digest.clone()).unwrap();
    assert_schema_constraint(insert_uuid_fixture(
        &c,
        "different-generator",
        uuid,
        Integer(1),
        digest.clone(),
    ));
    for (uuid, version, digest) in [
        (Null, Integer(1), digest.clone()),
        (Blob(vec![0; 15]), Integer(1), digest.clone()),
        (Text("0".repeat(16)), Integer(1), digest.clone()),
        (Blob(vec![0; 16]), Null, digest.clone()),
        (Blob(vec![0; 16]), Integer(2), digest.clone()),
        (Blob(vec![0; 16]), Integer(1), Null),
        (Blob(vec![0; 16]), Integer(1), Blob(vec![0; 31])),
        (Blob(vec![0; 16]), Integer(1), Text("a".repeat(32))),
    ] {
        assert_schema_constraint(insert_uuid_fixture(&c, "g", uuid, version, digest));
    }
    assert_schema_constraint(c.execute(
        "UPDATE jobs SET recording_uuid=zeroblob(16) WHERE identity_kind=0",
        [],
    ));
    assert_schema_constraint(c.execute(
        "UPDATE jobs SET submission_id='legacy' WHERE identity_kind=1",
        [],
    ));
    assert_schema_constraint(c.execute("INSERT INTO jobs SELECT NULL,generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count,identity_kind,recording_uuid,request_identity_version,request_identity_sha256 FROM jobs WHERE identity_kind=0",[]));
}

#[test]
fn schema_twelve_invalid_uuid_digest_refuses_before_writable_store_admission() {
    use rusqlite::types::Value::{Blob, Integer};
    let f = Fixture::new();
    drop(Store::open(f.db()).unwrap());
    let c = Connection::open(f.db()).unwrap();
    insert_uuid_fixture(&c, "g", Blob(vec![1; 16]), Integer(1), Blob(vec![2; 32])).unwrap();
    let id = c.last_insert_rowid();
    c.execute("INSERT INTO files VALUES(?1,0,'data',NULL)", [id])
        .unwrap();
    c.execute(
        "INSERT INTO reservations VALUES('recordings','uuid/data',?1,0)",
        [id],
    )
    .unwrap();
    drop(c);
    let before = std::fs::read(f.db()).unwrap();
    for error in [
        Store::open(f.db()).err(),
        Store::open_read_only(f.db()).err(),
        Store::open_for_history_clear(f.db()).err(),
        Store::check_compatibility(f.db(), false).err(),
    ] {
        assert!(matches!(error, Some(StoreError::CorruptState)), "{error:?}");
        assert_eq!(std::fs::read(f.db()).unwrap(), before);
    }
}

#[test]
fn schema_twelve_sequence_corruption_refuses_without_repair() {
    for sql in [
        "DELETE FROM sqlite_sequence WHERE name='jobs'",
        "UPDATE sqlite_sequence SET seq=0 WHERE name='jobs'",
        "UPDATE sqlite_sequence SET seq='bad' WHERE name='jobs'",
        "INSERT INTO sqlite_sequence SELECT name,seq FROM sqlite_sequence WHERE name='jobs'",
    ] {
        let f = Fixture::new();
        let store = Store::open(f.db()).unwrap();
        store
            .accept(&input("g", "sequence", "data"), &context())
            .unwrap();
        drop(store);
        let c = Connection::open(f.db()).unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        let before = std::fs::read(f.db()).unwrap();
        assert!(
            matches!(Store::open(f.db()), Err(StoreError::CorruptState)),
            "{sql}"
        );
        assert_eq!(std::fs::read(f.db()).unwrap(), before);
    }
}

fn assert_schema_constraint(result: rusqlite::Result<usize>) {
    let error = result.unwrap_err();
    let rusqlite::Error::SqliteFailure(code, _) = error else {
        panic!("expected SQLite constraint failure: {error}");
    };
    assert_eq!(code.code, rusqlite::ErrorCode::ConstraintViolation);
}

#[test]
fn inspection_snapshots_committed_wal_for_both_supported_schemas_without_conversion() {
    for version in [11, 12] {
        let f = Fixture::new();
        let mut c = schema_eleven_fixture(&f.db(), true);
        if version == 12 {
            rebuild_schema_twelve_fixture(&mut c);
        }
        c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        c.execute(
            "INSERT INTO metadata VALUES('inspection-proof','committed WAL')",
            [],
        )
        .unwrap();
        let main = std::fs::read(f.db()).unwrap();
        let wal_path = format!("{}-wal", f.db().display());
        let wal = std::fs::read(&wal_path).unwrap();
        let inspected = StateInspection::open(f.db()).unwrap();
        assert_eq!(inspected.summary().schema_version, version);
        assert_eq!(inspected.summary().retained_jobs, 1);
        let backup = f.0.join("snapshot.sqlite");
        inspected.snapshot_into(backup.to_str().unwrap()).unwrap();
        inspected.verify_snapshot(&backup).unwrap();
        assert_eq!(std::fs::read(f.db()).unwrap(), main);
        assert_eq!(std::fs::read(&wal_path).unwrap(), wal);
        assert_eq!(
            c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
        let snapshot = Connection::open(&backup).unwrap();
        assert_eq!(
            snapshot
                .query_row(
                    "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            99
        );
        assert_eq!(
            snapshot
                .query_row(
                    "SELECT value FROM metadata WHERE key='inspection-proof'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "committed WAL"
        );
        snapshot
            .execute(
                "UPDATE metadata SET value='altered' WHERE key='inspection-proof'",
                [],
            )
            .unwrap();
        drop(snapshot);
        assert!(inspected.verify_snapshot(&backup).is_err());
        let bytes = std::fs::read(&backup).unwrap();
        assert!(inspected.snapshot_into(backup.to_str().unwrap()).is_err());
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        drop(inspected);
        if version == 11 {
            assert!(matches!(
                Store::open(f.db()),
                Err(StoreError::MigrationRequired)
            ));
        }
    }
}

#[test]
fn inspection_refuses_missing_empty_foreign_changed_and_unsupported_state() {
    for case in [
        "missing", "empty", "foreign", "old", "future", "trigger", "sequence", "uuid",
    ] {
        let f = Fixture::new();
        if case == "empty" {
            std::fs::write(f.db(), []).unwrap();
        } else if case != "missing" {
            let mut c = schema_eleven_fixture(&f.db(), true);
            match case {
                "foreign"=>c.pragma_update(None,"application_id",123).unwrap(),
                "old"=>c.pragma_update(None,"user_version",10).unwrap(),
                "future"=>c.pragma_update(None,"user_version",17).unwrap(),
                "trigger"=>c.execute_batch("CREATE TRIGGER sqliteXblock AFTER INSERT ON jobs BEGIN SELECT RAISE(ABORT,'blocked'); END;").unwrap(),
                "sequence"=>{c.execute("UPDATE sqlite_sequence SET seq=1 WHERE name='jobs'",[]).unwrap();},
                "uuid"=>{rebuild_schema_twelve_fixture(&mut c); insert_uuid_fixture(&c,"g",rusqlite::types::Value::Blob(vec![1;16]),rusqlite::types::Value::Integer(1),rusqlite::types::Value::Blob(vec![2;32])).unwrap();},
                _=>unreachable!(),
            }
        }
        let before = std::fs::read(f.db()).ok();
        assert!(StateInspection::open(f.db()).is_err(), "{case}");
        assert_eq!(std::fs::read(f.db()).ok(), before, "{case}");
    }
}

// Build genuine schema 11 from typed fixture values, never by relabeling a v12
// header. This reverse copy exists only in tests and is not a recovery tool.
fn migration_history_fixture(path: &Path) {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    store
        .prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    for phase in 0..=4 {
        history_job(&store, &format!("manifest-{phase}"), phase);
    }
    drop(store);
    let source = Connection::open(f.db()).unwrap();
    source
        .execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    let mut rows = retained_table_rows(&source);
    let mut target = schema_eleven_fixture(path, false);
    target.pragma_update(None, "foreign_keys", "OFF").unwrap();
    let tx = target.transaction().unwrap();
    for (table, values) in &mut rows {
        if table == "allocation_sequence" {
            assert_eq!(values.len(), 1);
            continue;
        }
        if table == "allocation_intents"
            || table.starts_with("retry_")
            || table == "job_problems"
            || table == "cancellations"
            || table.starts_with("deletion_")
            || table.starts_with("destination_deletion_")
            || table == "source_cleanups"
        {
            assert!(
                values.is_empty(),
                "schema 13/14 rows cannot be copied into schema 11"
            );
            continue;
        }
        tx.execute(&format!("DELETE FROM {table}"), []).unwrap();
        for row in values {
            if table == "jobs" {
                row.truncate(13);
            }
            let marks = vec!["?"; row.len()].join(",");
            tx.execute(
                &format!("INSERT INTO {table} VALUES({marks})"),
                rusqlite::params_from_iter(row.iter()),
            )
            .unwrap();
        }
    }
    tx.execute("UPDATE sqlite_sequence SET seq=99 WHERE name='jobs'", [])
        .unwrap();
    tx.commit().unwrap();
}
fn migration_snapshot(f: &Fixture) -> PathBuf {
    let snapshot = f.db().with_file_name("snapshot.sqlite");
    let state = StateInspection::open(f.db()).unwrap();
    state.snapshot_into(snapshot.to_str().unwrap()).unwrap();
    state.verify_snapshot(&snapshot).unwrap();
    snapshot
}
#[test]
fn explicit_migration_preserves_all_tables_manifest_phases_replay_and_high_water() {
    let f = Fixture::new();
    migration_history_fixture(&f.db());
    let snapshot = migration_snapshot(&f);
    let state = StateInspection::open(f.db()).unwrap();
    let summary = state.migrate_legacy(f.db(), &snapshot, |_| Ok(())).unwrap();
    assert_eq!(summary.schema_version, 12);
    let target = Connection::open(f.db()).unwrap();
    let original = Connection::open(&snapshot).unwrap();
    inspection::compare_rows(&target, &original, true).unwrap();
    validate_schema_for(&target, 12).unwrap();
    drop(target);
    let summary = StateInspection::open(f.db())
        .unwrap()
        .upgrade_retry_receipts(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_job_problems(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_cancellations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    assert_eq!(summary.schema_version, 13);
    let target = Connection::open(f.db()).unwrap();
    inspection::compare_rows(&target, &original, true).unwrap();
    drop(target);
    let store = Store::open(f.db()).unwrap();
    for id in 1..=5 {
        let job = store.get(id).unwrap().unwrap();
        assert_eq!(
            store
                .accept(job.recording.submission(), &job.context)
                .unwrap()
                .job_id,
            id
        );
        assert_eq!(store.manifest(id).unwrap().unwrap().phase, id - 1);
    }
    assert_eq!(
        store
            .accept(&input("g", "after-upgrade", "new"), &context())
            .unwrap()
            .job_id,
        100
    );
}
#[test]
fn explicit_migration_rolls_back_every_precommit_boundary_and_reports_postcommit_error() {
    for stage in [
        "before_create",
        "after_create",
        "after_copy",
        "after_drop",
        "after_rename",
        "after_indexes",
        "after_sequence",
        "after_validation",
        "before_commit",
        "after_commit",
    ] {
        let f = Fixture::new();
        migration_history_fixture(&f.db());
        let snapshot = migration_snapshot(&f);
        let state = StateInspection::open(f.db()).unwrap();
        assert!(
            state
                .migrate_legacy(f.db(), &snapshot, |at| if at == stage {
                    Err(std::io::Error::from_raw_os_error(5))
                } else {
                    Ok(())
                })
                .is_err(),
            "{stage}"
        );
        let source = StateInspection::open(f.db()).unwrap();
        assert_eq!(
            source.summary().schema_version,
            if stage == "after_commit" { 12 } else { 11 },
            "{stage}"
        );
        let original = Connection::open(&snapshot).unwrap();
        inspection::compare_rows(&source.connection, &original, stage == "after_commit").unwrap();
    }
}
#[test]
fn explicit_migration_preserves_empty_sequence_absence_and_cleared_high_water() {
    for high_water in [None, Some(99)] {
        let f = Fixture::new();
        let c = schema_eleven_fixture(&f.db(), false);
        if let Some(seq) = high_water {
            c.execute("INSERT INTO sqlite_sequence VALUES('jobs',?1)", [seq])
                .unwrap();
        }
        drop(c);
        let snapshot = migration_snapshot(&f);
        StateInspection::open(f.db())
            .unwrap()
            .migrate_legacy(f.db(), snapshot, |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_retry_receipts(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_job_problems(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_cancellations(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_deletions(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_destination_deletions(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_source_cleanups(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_allocations(f.db(), |_| Ok(()))
            .unwrap();
        StateInspection::open(f.db())
            .unwrap()
            .upgrade_custody(f.db(), |_| Ok(()))
            .unwrap();
        assert_eq!(
            Store::open(f.db())
                .unwrap()
                .accept(&input("g", "fresh", "new"), &context())
                .unwrap()
                .job_id,
            high_water.unwrap_or(0) + 1
        );
    }
}
#[test]
fn explicit_migration_refuses_changed_backup_or_source_before_conversion() {
    for change_source in [false, true] {
        let f = Fixture::new();
        drop(schema_eleven_fixture(&f.db(), true));
        let snapshot = migration_snapshot(&f);
        let state = StateInspection::open(f.db()).unwrap();
        let c = Connection::open(if change_source {
            f.db()
        } else {
            snapshot.clone()
        })
        .unwrap();
        c.execute("UPDATE missing SET deadline=401", []).unwrap();
        drop(c);
        assert!(state.migrate_legacy(f.db(), snapshot, |_| Ok(())).is_err());
        assert_eq!(
            StateInspection::open(f.db())
                .unwrap()
                .summary()
                .schema_version,
            11
        );
    }
}

fn uuid_input(
    generator: &str,
    paths: &[&str],
    sizes: Option<std::collections::BTreeMap<String, u64>>,
) -> Submission {
    Submission::from_producer(
        ProducerRequest::new(
            generator.into(),
            RecordingId::parse("ABCDEF01-2345-6789-abcd-0123456789ab").unwrap(),
            "/mnt/recordings/current".into(),
            paths.iter().map(|s| s.to_string()).collect(),
            sizes,
        )
        .unwrap(),
    )
}
#[test]
fn uuid_transaction_races_keep_winning_mapping_and_global_assertions() {
    let f = Fixture::new();
    let a = Arc::new(Store::open(f.db()).unwrap());
    let b = Arc::new(Store::open(f.db()).unwrap());
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut tasks = Vec::new();
    for i in 0..8 {
        let s = if i % 2 == 0 { a.clone() } else { b.clone() };
        let barrier = barrier.clone();
        tasks.push(std::thread::spawn(move || {
            let r = uuid_input(
                "g",
                if i % 2 == 0 { &["b", "a"] } else { &["a", "b"] },
                None,
            );
            barrier.wait();
            // Keep both writable connections: cross-connection acceptance is
            // the race under test. BUSY/LOCKED commits nothing, so retry the
            // identical request without changing the eventual winner/assertions.
            let until = std::time::Instant::now() + Duration::from_secs(10);
            let mut busy_retries = 0;
            loop {
                if busy_retries > 0 {
                    assert!(
                        std::time::Instant::now() < until,
                        "UUID race contender {i}: busy retry deadline expired after {busy_retries} retries"
                    );
                }
                match s.accept(&r, &context()) {
                    Ok(row) => break row,
                    Err(error) if error.is_busy_or_locked() => {
                        let remaining = until.saturating_duration_since(std::time::Instant::now());
                        assert!(
                            !remaining.is_zero(),
                            "UUID race contender {i}: busy retry deadline expired: {error}"
                        );
                        busy_retries += 1;
                        eprintln!("UUID race contender {i}: busy retry {busy_retries}: {error}");
                        std::thread::sleep(Duration::from_millis(20 + i as u64 * 3).min(remaining));
                    }
                    Err(error) => panic!("UUID race contender {i}: accept failed: {error}"),
                }
            }
        }));
    }
    // Reap every contender even when one fails, before fixture cleanup unwinds.
    let joined: Vec<_> = tasks.into_iter().map(|t| t.join()).collect();
    let rows: Vec<_> = joined.into_iter().map(|result| result.unwrap()).collect();
    for row in &rows {
        assert_eq!(row.job_id, rows[0].job_id);
        assert_eq!(
            row.recording.submission().files(),
            rows[0].recording.submission().files()
        );
    }
    assert_eq!(a.job_count().unwrap(), 1);
    for r in [
        uuid_input("other", &["b", "a"], None),
        uuid_input("g", &["other", "a"], None),
        uuid_input(
            "g",
            &["b", "a"],
            Some([("a".into(), 0), ("b".into(), 0)].into()),
        ),
    ] {
        assert!(matches!(
            a.accept(&r, &context()),
            Err(StoreError::Protocol(_))
        ));
    }
    let uuid = rows[0].recording.submission().submission_id();
    let legacy = Submission::new(
        "g",
        uuid,
        "/mnt/recordings/current",
        vec![FileSpec::new("legacy", None).unwrap()],
    )
    .unwrap();
    assert!(
        a.accept(&legacy, &context())
            .unwrap()
            .recording
            .submission()
            .producer()
            .is_none()
    );
    assert_eq!(a.job_count().unwrap(), 2);
    drop(a);
    drop(b);
    let s = Store::open(f.db()).unwrap();
    assert!(s.replay(&uuid_input("g", &["a", "b"], None)).unwrap());
}
#[test]
fn uuid_measured_facts_do_not_snapshot_expected_size_policy() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let r = uuid_input("g", &["data"], Some([("data".into(), 99)].into()));
    let j = s.accept(&r, &context()).unwrap();
    let claim = intent_for(&j, 0, 3);
    s.begin_claim(&claim).unwrap();
    s.finish_claim(&claim).unwrap();
    drop(s);
    let s = Store::open(f.db()).unwrap();
    let j = s.get(j.job_id).unwrap().unwrap();
    assert_eq!(j.recording.file_size(0), Some(3));
    assert_eq!(
        j.recording.submission().files()[0].expected_size(),
        Some(99)
    );
    assert_eq!(j.recording.handoff(), Handoff::Ready202);
    assert!(matches!(
        s.accept(&uuid_input("g", &["data"], None), &context()),
        Err(StoreError::Protocol(_))
    ));
}
#[test]
fn uuid_digest_and_complete_map_corruption_refuse_reopen_without_repair() {
    for sql in [
        "UPDATE jobs SET request_identity_sha256=zeroblob(32)",
        "UPDATE files SET expected_size=NULL WHERE file_index=0",
    ] {
        let f = Fixture::new();
        let s = Store::open(f.db()).unwrap();
        s.accept(
            &uuid_input(
                "g",
                &["a", "b"],
                Some([("a".into(), 1), ("b".into(), 2)].into()),
            ),
            &context(),
        )
        .unwrap();
        drop(s);
        let c = Connection::open(f.db()).unwrap();
        c.execute_batch(sql).unwrap();
        drop(c);
        let before = std::fs::read(f.db()).unwrap();
        assert!(Store::check_compatibility(f.db(), false).is_err());
        assert!(Store::open(f.db()).is_err());
        assert_eq!(std::fs::read(f.db()).unwrap(), before);
    }
}

#[test]
fn status_page_is_bounded_ascending_and_reports_more() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let ids: Vec<i64> = (0..5)
        .map(|i| {
            // Distinct files: concurrent jobs may not reserve the same source path.
            let submission = Submission::new(
                "g",
                format!("page-{i}"),
                "/mnt/recordings/current",
                vec![FileSpec::new(format!("data-{i}"), None).unwrap()],
            )
            .unwrap();
            s.accept(&submission, &context()).unwrap().job_id
        })
        .collect();
    let page = |after, limit| {
        let (rows, more) = s.status_page(after, limit, false).unwrap();
        (rows.into_iter().map(|(id, _)| id).collect::<Vec<_>>(), more)
    };
    assert_eq!(page(0, 2), (ids[..2].to_vec(), true));
    assert_eq!(page(ids[1], 2), (ids[2..4].to_vec(), true));
    assert_eq!(page(ids[3], 2), (ids[4..].to_vec(), false));
    assert_eq!(page(ids[4], 2), (vec![], false));
    assert_eq!(page(0, 5), (ids.clone(), false));
    for limit in [0, 257] {
        assert!(matches!(
            s.status_page(0, limit, false),
            Err(StoreError::InvalidContext)
        ));
    }
    // Page rows equal individual status reads.
    // Descending pages walk the same IDs in reverse.
    let (desc, more) = s.status_page(i64::MAX, 2, true).unwrap();
    assert_eq!(
        desc.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![ids[4], ids[3]]
    );
    assert!(more);
    let (desc, more) = s.status_page(ids[1], 2, true).unwrap();
    assert_eq!(
        desc.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![ids[0]]
    );
    assert!(!more);
    let (rows, _) = s.status_page(0, 256, false).unwrap();
    for (id, status) in rows {
        let single = s.status(id).unwrap().unwrap();
        assert_eq!(status.review_epoch, single.review_epoch);
        assert_eq!(status.transfers.len(), single.transfers.len());
    }
}

#[test]
fn change_listener_fires_for_writes_not_reads() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    s.set_change_listener(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    let submission = Submission::new(
        "g",
        "listener-1",
        "/mnt/recordings/current",
        vec![FileSpec::new("listener-data", None).unwrap()],
    )
    .unwrap();
    let job = s.accept(&submission, &context()).unwrap();
    let after_write = count.load(Ordering::SeqCst);
    assert!(after_write >= 1, "accept must notify");
    s.status(job.job_id).unwrap();
    s.status_page(0, 10, false).unwrap();
    assert_eq!(
        count.load(Ordering::SeqCst),
        after_write,
        "reads must not notify"
    );
}

#[test]
fn change_listener_completes_before_write_result_can_return() {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let (entered, notified) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let wait = Mutex::new(wait);
    let complete = Arc::new(AtomicBool::new(false));
    let done = complete.clone();
    s.set_change_listener(move || {
        entered.send(()).unwrap();
        wait.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        done.store(true, Ordering::SeqCst);
    });
    std::thread::scope(|threads| {
        struct Unblock(Option<mpsc::SyncSender<()>>);
        impl Drop for Unblock {
            fn drop(&mut self) {
                if let Some(send) = self.0.take() {
                    let _ = send.send(());
                }
            }
        }
        let release = Unblock(Some(release));
        let (returned, observed) = mpsc::sync_channel(1);
        let store = &s;
        let call = threads.spawn(move || {
            let result = store.accept(&input("listener", "ordering", "data"), &context());
            returned.send(()).unwrap();
            result
        });
        notified.recv_timeout(Duration::from_secs(5)).unwrap();
        // The listener is deliberately blocked, not awaited to make a racy
        // assertion pass. The original immediate-count control remains above.
        let premature = observed.recv_timeout(Duration::from_millis(100));
        drop(release);
        call.join().unwrap().unwrap();
        assert!(
            matches!(premature, Err(mpsc::RecvTimeoutError::Timeout)),
            "write result returned before its listener completed"
        );
        assert!(complete.load(Ordering::SeqCst));
    });
}

#[test]
fn change_listener_rollback_notification_precedes_error_reply_without_committing_rows() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    s.set_change_listener(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    let result = s.call::<()>(|db| {
        let tx = db.connection.transaction()?;
        tx.execute(
            "INSERT INTO metadata VALUES('listener-rollback','attempted')",
            [],
        )?;
        Err(StoreError::ReviewConflict) // Drop rolls the write back before notify.
    });
    assert!(matches!(result, Err(StoreError::ReviewConflict)));
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "rollback must notify before returning"
    );
    let rows = s
        .call(|db| {
            Ok(db.connection.query_row(
                "SELECT count(*) FROM metadata WHERE key='listener-rollback'",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "the verification read must not notify"
    );
}

fn retry_occurrence(
    s: &Store,
    job_id: i64,
    epoch: Option<u32>,
    key: char,
    occurrence: u16,
) -> RetryOccurrence {
    RetryOccurrence {
        job_id,
        context_key: key.to_string().repeat(64),
        principal: "a".repeat(64),
        instance_id: s.instance_id().unwrap(),
        review_epoch: epoch,
        reason: "Inspected destination permissions".into(),
        occurrence,
    }
}
fn retry_rows(path: &Path, key: char) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM retry_contexts WHERE context_key=?1",
            [key.to_string().repeat(64)],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn admin_retry_accepts_reviewed_job_and_replays_exact_receipts() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    let ok = |outcome, replay| RetryResult { outcome, replay };
    // Not in review yet: the frozen epoch matches but the job is ineligible.
    assert_eq!(
        s.admin_retry(&retry_occurrence(&s, j.job_id, Some(0), 'e', 0), 100)
            .unwrap(),
        ok(RetryOutcome::Failed, false)
    );
    review(&s, j.job_id);
    let first = retry_occurrence(&s, j.job_id, Some(0), 'a', 0);
    assert_eq!(
        s.admin_retry(&first, 120).unwrap(),
        ok(RetryOutcome::Accepted, false)
    );
    assert_eq!(s.delivery_candidates(120, 1).unwrap(), vec![j.job_id]);
    // Exact replay returns the stored outcome, not a second scheduling.
    assert_eq!(
        s.admin_retry(&first, 121).unwrap(),
        ok(RetryOutcome::Accepted, true)
    );
    // [42,42]: the second occurrence of the same frozen review fails.
    let second = retry_occurrence(&s, j.job_id, Some(0), 'a', 1);
    assert_eq!(
        s.admin_retry(&second, 122).unwrap(),
        ok(RetryOutcome::Failed, false)
    );
    assert_eq!(
        s.admin_retry(&second, 123).unwrap(),
        ok(RetryOutcome::Failed, true)
    );
    // The job fails into review again (epoch 1). The old request replays its
    // original outcome and does not authorize another retry.
    drop(s);
    let s = Store::open(f.db()).unwrap();
    review(&s, j.job_id);
    assert_eq!(
        s.admin_retry(&first, 999).unwrap(),
        ok(RetryOutcome::Accepted, true)
    );
    assert!(s.delivery_candidates(999, 1).unwrap().is_empty());
    // A new context frozen at the old epoch is stale.
    assert_eq!(
        s.admin_retry(&retry_occurrence(&s, j.job_id, Some(0), 'b', 0), 999)
            .unwrap(),
        ok(RetryOutcome::Failed, false)
    );
    // A new deliberate retry at the current epoch is accepted.
    assert_eq!(
        s.admin_retry(&retry_occurrence(&s, j.job_id, Some(1), 'c', 0), 999)
            .unwrap(),
        ok(RetryOutcome::Accepted, false)
    );
    // Same key and position with a different projection is a conflict.
    let mut conflict = first.clone();
    conflict.reason = "different reason".into();
    assert!(matches!(
        s.admin_retry(&conflict, 999),
        Err(StoreError::ActionConflict)
    ));
    // Null epochs and missing jobs skip without storing anything.
    assert_eq!(
        s.admin_retry(&retry_occurrence(&s, j.job_id, None, 'd', 0), 999)
            .unwrap(),
        ok(RetryOutcome::Skipped, false)
    );
    assert_eq!(
        s.admin_retry(&retry_occurrence(&s, 999_999, Some(0), 'd', 0), 999)
            .unwrap(),
        ok(RetryOutcome::Skipped, false)
    );
    assert_eq!(retry_rows(&f.db(), 'd'), 0);
    // Another installation's context is refused outright.
    let mut foreign = retry_occurrence(&s, j.job_id, Some(1), 'f', 0);
    foreign.instance_id = "0".repeat(32);
    assert!(matches!(
        s.admin_retry(&foreign, 999),
        Err(StoreError::ReviewConflict)
    ));
    assert!(s.job_id_high_water().unwrap() >= j.job_id);
}

#[test]
fn admin_retry_receipt_capacity_refuses_without_eviction() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    let keys: Vec<char> = "0123456789abcdef".chars().collect();
    let mut first = None;
    for n in 0..MAX_RETRY_CONTEXTS_PER_JOB {
        let mut o = retry_occurrence(&s, j.job_id, Some(0), 'a', 0);
        o.context_key = format!("{:064x}", n + 1);
        assert_eq!(
            s.admin_retry(&o, 100).unwrap().outcome,
            RetryOutcome::Failed
        );
        first.get_or_insert(o);
    }
    let mut extra = retry_occurrence(&s, j.job_id, Some(0), keys[0], 0);
    extra.context_key = format!("{:064x}", 9999);
    assert!(matches!(
        s.admin_retry(&extra, 100),
        Err(StoreError::ReceiptCapacity)
    ));
    // Existing receipts still replay.
    assert!(s.admin_retry(first.as_ref().unwrap(), 100).unwrap().replay);
}

#[test]
fn admin_retry_skips_committed_jobs_and_clear_removes_only_their_receipts() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let done = history_job(&s, "retry-done", 4);
    let other = history_job(&s, "retry-other", 4);
    let o = retry_occurrence(&s, done.job_id, Some(0), 'a', 0);
    assert_eq!(
        s.admin_retry(&o, 100).unwrap().outcome,
        RetryOutcome::Skipped
    );
    assert!(s.admin_retry(&o, 101).unwrap().replay);
    let kept = retry_occurrence(&s, other.job_id, Some(0), 'b', 0);
    assert_eq!(
        s.admin_retry(&kept, 100).unwrap().outcome,
        RetryOutcome::Skipped
    );
    drop(s);
    let s = Store::open_for_history_clear(f.db()).unwrap();
    assert_eq!(s.clear_completed_history(&[done.job_id]).unwrap(), 1);
    drop(s);
    assert_eq!(
        retry_rows(&f.db(), 'a'),
        0,
        "cleared job's receipts are forgotten"
    );
    assert_eq!(
        retry_rows(&f.db(), 'b'),
        1,
        "other jobs keep their receipts"
    );
    let s = Store::open(f.db()).unwrap();
    // The cleared job now silently skips; nothing is recorded for it.
    let again = s.admin_retry(&o, 102).unwrap();
    assert_eq!(
        (again.outcome, again.replay),
        (RetryOutcome::Skipped, false)
    );
    assert!(s.admin_retry(&kept, 102).unwrap().replay);
}

#[test]
fn schema_twelve_requires_the_guarded_receipt_upgrade() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    review(&s, j.job_id);
    drop(s);
    // Reconstruct a schema-12 database: same rows, no receipt tables.
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "DROP TABLE destination_deletion_targets;",
        "DROP TABLE deletion_targets;",
        "DROP TABLE deletion_passes;",
        "DROP TABLE cancellations;",
        "DROP TABLE job_problems;",
        "DROP TABLE retry_outcomes;",
        "DROP TABLE retry_contexts;",
        "PRAGMA user_version=12;",
    ))
    .unwrap();
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 12);
    let retained = state.summary().retained_jobs;
    let mut stages = Vec::new();
    let summary = state
        .upgrade_retry_receipts(f.db(), |stage| {
            stages.push(stage);
            Ok(())
        })
        .unwrap();
    assert_eq!(summary.schema_version, 13);
    assert_eq!(summary.retained_jobs, retained);
    assert_eq!(
        stages,
        [
            "before_create",
            "after_create",
            "before_commit",
            "after_commit"
        ]
    );
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let summary = StateInspection::open(f.db())
        .unwrap()
        .upgrade_job_problems(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_cancellations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    assert_eq!(summary.schema_version, 14);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(s.status(j.job_id).unwrap().unwrap().delivery.unwrap().0, 3);
    // A fault before commit leaves schema 12 intact.
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "DROP TABLE destination_deletion_targets;",
        "DROP TABLE deletion_targets;",
        "DROP TABLE deletion_passes;",
        "DROP TABLE cancellations;",
        "DROP TABLE job_problems;",
        "DROP TABLE retry_outcomes;",
        "DROP TABLE retry_contexts;",
        "PRAGMA user_version=12;",
    ))
    .unwrap();
    drop(c);
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        state
            .upgrade_retry_receipts(f.db(), |stage| if stage == "before_commit" {
                Err(std::io::Error::other("injected"))
            } else {
                Ok(())
            })
            .is_err()
    );
    assert_eq!(
        StateInspection::open(f.db())
            .unwrap()
            .summary()
            .schema_version,
        12
    );
}

#[test]
fn admin_retry_duplicate_after_acceptance_fails_across_commit_and_restart() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let job = history_job(&s, "retry-dup", 4);
    let first = retry_occurrence(&s, job.job_id, Some(0), 'a', 0);
    drop(s);
    // Occurrence 0 was accepted while the job was in review; delivery then
    // committed and the service restarted before occurrence 1 was processed.
    let c = Connection::open(f.db()).unwrap();
    c.execute(
        "INSERT INTO retry_contexts VALUES(?1,?2,?3,?4,0,?5)",
        params![
            job.job_id,
            first.context_key,
            first.principal,
            first.instance_id,
            first.reason
        ],
    )
    .unwrap();
    c.execute(
        "INSERT INTO retry_outcomes VALUES(?1,?2,0,'accepted')",
        params![job.job_id, first.context_key],
    )
    .unwrap();
    drop(c);
    let s = Store::open(f.db()).unwrap();
    let mut second = first.clone();
    second.occurrence = 1;
    let r = s.admin_retry(&second, 200).unwrap();
    assert_eq!((r.outcome, r.replay), (RetryOutcome::Failed, false));
    drop(s);
    let s = Store::open(f.db()).unwrap();
    let r = s.admin_retry(&second, 201).unwrap();
    assert_eq!((r.outcome, r.replay), (RetryOutcome::Failed, true));
    // A different context for the committed job still skips.
    let other = retry_occurrence(&s, job.job_id, Some(0), 'b', 1);
    assert_eq!(
        s.admin_retry(&other, 202).unwrap().outcome,
        RetryOutcome::Skipped
    );
}

#[test]
fn snapshot_verification_covers_retry_receipts() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    review(&s, j.job_id);
    let o = retry_occurrence(&s, j.job_id, Some(0), 'a', 0);
    assert_eq!(
        s.admin_retry(&o, 120).unwrap().outcome,
        RetryOutcome::Accepted
    );
    drop(s);
    for (n, tamper) in [
        "UPDATE retry_contexts SET reason='altered'",
        "UPDATE retry_outcomes SET outcome='failed'",
        "DELETE FROM retry_outcomes",
        "DELETE FROM retry_outcomes; DELETE FROM retry_contexts",
    ]
    .iter()
    .enumerate()
    {
        let state = StateInspection::open(f.db()).unwrap();
        let backup = f.0.join(format!("receipts-{n}.sqlite"));
        state.snapshot_into(backup.to_str().unwrap()).unwrap();
        state.verify_snapshot(&backup).unwrap();
        let c = Connection::open(&backup).unwrap();
        c.execute_batch(tamper).unwrap();
        drop(c);
        assert!(state.verify_snapshot(&backup).is_err(), "{tamper}");
    }
}

#[test]
fn job_problems_record_latest_cause_and_are_cleared_with_history() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    assert_eq!(s.status(j.job_id).unwrap().unwrap().problem, None);
    s.record_problem(
        j.job_id,
        ProblemStage::Delivery,
        "staging_directory_create errno=17; inspect storage",
        Some(1),
        100,
    )
    .unwrap();
    let p = s.status(j.job_id).unwrap().unwrap().problem.unwrap();
    assert_eq!(
        (p.stage, p.diagnostic.as_str(), p.file_index, p.recorded_at),
        (
            ProblemStage::Delivery,
            "staging_directory_create errno=17; inspect storage",
            Some(1),
            100
        )
    );
    // A newer problem replaces it; there is one row per job.
    s.record_problem(j.job_id, ProblemStage::Claim, "errno=13", None, 120)
        .unwrap();
    let p = s.status(j.job_id).unwrap().unwrap().problem.unwrap();
    assert_eq!(
        (p.stage, p.file_index, p.recorded_at),
        (ProblemStage::Claim, None, 120)
    );
    // Unsafe or unbounded text is refused, never stored.
    for bad in ["", "line\nbreak", "caf\u{e9}", &"x".repeat(241)] {
        assert!(matches!(
            s.record_problem(j.job_id, ProblemStage::Claim, bad, None, 130),
            Err(StoreError::InvalidContext)
        ));
    }
    assert!(
        s.record_problem(j.job_id, ProblemStage::Claim, "x", Some(256), 130)
            .is_err()
    );
    // Unknown jobs are ignored without creating rows.
    s.record_problem(999_999, ProblemStage::Claim, "errno=13", None, 130)
        .unwrap();
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    let rows: i64 = c
        .query_row("SELECT count(*) FROM job_problems", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    // The database CHECK also refuses non-printable text written directly.
    assert!(
        c.execute("UPDATE job_problems SET diagnostic=?1", ["tab\there"],)
            .is_err()
    );
    drop(c);
    // Clearing a completed job's history removes its problem record.
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let done = history_job(&s, "problem-done", 4);
    s.record_problem(done.job_id, ProblemStage::Delivery, "errno=5", Some(0), 140)
        .unwrap();
    drop(s);
    let s = Store::open_for_history_clear(f.db()).unwrap();
    assert_eq!(s.clear_completed_history(&[done.job_id]).unwrap(), 1);
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    let rows: i64 = c
        .query_row(
            "SELECT count(*) FROM job_problems WHERE job_id=?1",
            [done.job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn schema_thirteen_requires_the_guarded_problem_upgrade_and_snapshots_cover_it() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    review(&s, j.job_id);
    s.record_problem(j.job_id, ProblemStage::Delivery, "errno=13", Some(0), 100)
        .unwrap();
    drop(s);
    // Backups compare the problem rows too.
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("problems.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    let c = Connection::open(&backup).unwrap();
    c.execute("UPDATE job_problems SET diagnostic='errno=5'", [])
        .unwrap();
    drop(c);
    assert!(state.verify_snapshot(&backup).is_err());
    drop(state);
    // Reconstruct schema 13: same rows, no problem table.
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "DROP TABLE destination_deletion_targets;",
        "DROP TABLE deletion_targets;",
        "DROP TABLE deletion_passes;",
        "DROP TABLE cancellations;",
        "DROP TABLE job_problems;",
        "PRAGMA user_version=13;",
    ))
    .unwrap();
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 13);
    // The receipt step refuses a database that is not schema 12.
    assert!(matches!(
        state.upgrade_retry_receipts(f.db(), |_| Ok(())),
        Err(StoreError::UnsupportedSchema)
    ));
    // A fault before commit leaves schema 13 intact.
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        state
            .upgrade_job_problems(f.db(), |stage| if stage == "before_commit" {
                Err(std::io::Error::other("injected"))
            } else {
                Ok(())
            })
            .is_err()
    );
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 13);
    let retained = state.summary().retained_jobs;
    let mut stages = Vec::new();
    let summary = state
        .upgrade_job_problems(f.db(), |stage| {
            stages.push(stage);
            Ok(())
        })
        .unwrap();
    assert_eq!(summary.schema_version, 14);
    assert_eq!(summary.retained_jobs, retained);
    assert_eq!(
        stages,
        [
            "before_create",
            "after_create",
            "before_commit",
            "after_commit"
        ]
    );
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_cancellations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    let s = Store::open(f.db()).unwrap();
    let status = s.status(j.job_id).unwrap().unwrap();
    assert_eq!(status.delivery.unwrap().0, 3);
    assert_eq!(status.problem, None);
}

trait CancelForTest {
    fn cancel_job_for_test(&self, id: i64, principal: &str, now: i64) -> CancelOutcome;
}
impl CancelForTest for Store {
    fn cancel_job_for_test(&self, id: i64, principal: &str, now: i64) -> CancelOutcome {
        self.admin_cancel(id, principal, now).unwrap()
    }
}

fn cancel_state(s: &Store, id: i64) -> Option<(CancelState, Option<i64>)> {
    s.status(id)
        .unwrap()
        .unwrap()
        .cancellation
        .map(|c| (c.state, c.stopped_at))
}

#[test]
fn admin_cancel_outcomes_settlement_and_stopped_work() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    let principal = "a".repeat(64);
    assert_eq!(
        s.cancel_job_for_test(j.job_id, &principal, 100),
        CancelOutcome::Accepted
    );
    assert_eq!(
        cancel_state(&s, j.job_id),
        Some((CancelState::Pending, None))
    );
    // A still-pending duplicate fails; it never re-requests or undoes anything.
    assert_eq!(
        s.cancel_job_for_test(j.job_id, &principal, 101),
        CancelOutcome::Failed
    );
    // Missing jobs skip.
    assert_eq!(
        s.cancel_job_for_test(999_999, &principal, 101),
        CancelOutcome::Skipped
    );
    // No delivery pickup, no retry, no operator resume while pending.
    assert!(s.delivery_candidates(1_000, 64).unwrap().is_empty());
    assert!(s.cancellation_requested(j.job_id).unwrap());
    review(&s, j.job_id);
    assert!(matches!(
        s.resume_delivery(j.job_id, &resume_request(0), 120),
        Err(StoreError::Cancelled)
    ));
    let retry = retry_occurrence(&s, j.job_id, Some(0), 'c', 0);
    assert_eq!(
        s.admin_retry(&retry, 120).unwrap().outcome,
        RetryOutcome::Failed
    );
    // Settlement waits while a claim is in flight, then confirms the stop.
    assert_eq!(s.settle_cancellations(130, || true, |_| false).unwrap(), 0);
    assert_eq!(
        cancel_state(&s, j.job_id),
        Some((CancelState::Pending, None))
    );
    assert_eq!(s.settle_cancellations(130, || false, |_| false).unwrap(), 1);
    assert_eq!(
        cancel_state(&s, j.job_id),
        Some((CancelState::Cancelled, Some(130)))
    );
    assert_eq!(s.settle_cancellations(140, || false, |_| false).unwrap(), 0);
    // Once cancelled, a repeat skips (lost-response replay is harmless).
    assert_eq!(
        s.cancel_job_for_test(j.job_id, &principal, 150),
        CancelOutcome::Skipped
    );
    assert!(s.delivery_candidates(1_000, 64).unwrap().is_empty());
    // Survives restart.
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(
        cancel_state(&s, j.job_id),
        Some((CancelState::Cancelled, Some(130)))
    );
    // Bad input is refused before storage.
    assert!(matches!(
        s.admin_cancel(j.job_id, "", 1),
        Err(StoreError::InvalidContext)
    ));
    assert!(matches!(
        s.admin_cancel(j.job_id, "x", -1),
        Err(StoreError::InvalidContext)
    ));
}

#[test]
fn admin_cancel_refuses_new_claims_and_reset_missing() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = s
        .accept(&input("g", "operator", "data"), &context())
        .unwrap();
    // First file claimed before the request; the second is refused after it.
    let first = intent_for(&j, 0, 3);
    s.begin_claim(&first).unwrap();
    s.finish_claim(&first).unwrap();
    assert_eq!(
        s.admin_cancel(j.job_id, "operator", 100).unwrap(),
        CancelOutcome::Accepted
    );
    let second = intent_for(&j, 1, u64::MAX);
    assert!(matches!(s.begin_claim(&second), Err(StoreError::Cancelled)));
    s.note_missing(j.job_id, 1, 100).unwrap();
    assert!(matches!(
        s.reset_missing(
            j.job_id,
            &MissingResetRequest {
                command_id: "reset".into(),
                review_epoch: 0,
                file_index: 1,
                retry_window_seconds: 10,
                actor: "test".into(),
                reason: "Inspected original recording".into(),
            },
            500,
        ),
        Err(StoreError::Cancelled)
    ));
    // The claimed file stays exactly as it was (cancel never moves files).
    let status = s.status(j.job_id).unwrap().unwrap();
    assert_eq!(
        status.job.recording.file_phase(0),
        Some(mover_core::FilePhase::Claimed)
    );
}

#[test]
fn delivery_candidate_recheck_matches_the_candidate_list() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let ready = history_job(&s, "recheck-ready", 0);
    let done = history_job(&s, "recheck-done", 4);
    assert_eq!(
        s.delivery_candidates(10_000, 64).unwrap(),
        vec![ready.job_id]
    );
    assert!(s.is_delivery_candidate(ready.job_id, 10_000).unwrap());
    assert!(!s.is_delivery_candidate(done.job_id, 10_000).unwrap());
    assert!(!s.is_delivery_candidate(999_999, 10_000).unwrap());
    // A pending cancellation removes it from both.
    s.admin_cancel(ready.job_id, "operator", 100).unwrap();
    assert!(s.delivery_candidates(10_000, 64).unwrap().is_empty());
    assert!(!s.is_delivery_candidate(ready.job_id, 10_000).unwrap());
    assert!(s.is_delivery_candidate(ready.job_id, -1).is_err());
}

#[test]
fn settlement_waits_only_for_jobs_still_being_delivered() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let busy = history_job(&s, "settle-busy", 0);
    let idle = history_job(&s, "settle-idle", 0);
    for id in [busy.job_id, idle.job_id] {
        assert_eq!(
            s.admin_cancel(id, "operator", 100).unwrap(),
            CancelOutcome::Accepted
        );
    }
    // A worker is still on `busy`: only `idle` is confirmed stopped.
    let b = busy.job_id;
    assert_eq!(
        s.settle_cancellations(110, || false, move |id| id == b)
            .unwrap(),
        1
    );
    assert_eq!(
        cancel_state(&s, busy.job_id),
        Some((CancelState::Pending, None))
    );
    assert_eq!(
        cancel_state(&s, idle.job_id),
        Some((CancelState::Cancelled, Some(110)))
    );
    // A claim in flight still defers everything.
    assert_eq!(s.settle_cancellations(115, || true, |_| false).unwrap(), 0);
    // Once the worker has stopped, the remaining job settles.
    assert_eq!(s.settle_cancellations(120, || false, |_| false).unwrap(), 1);
    assert_eq!(
        cancel_state(&s, busy.job_id),
        Some((CancelState::Cancelled, Some(120)))
    );
}

#[test]
fn delivery_that_committed_first_drops_the_pending_request() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let done = history_job(&s, "cancel-race", 4);
    // Completed jobs skip.
    assert_eq!(
        s.admin_cancel(done.job_id, "operator", 100).unwrap(),
        CancelOutcome::Skipped
    );
    // A request accepted while delivery was finishing (simulated row).
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    c.execute(
        "INSERT INTO cancellations VALUES(?1,'Pending','operator',100,NULL)",
        [done.job_id],
    )
    .unwrap();
    drop(c);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(s.settle_cancellations(200, || false, |_| false).unwrap(), 1);
    assert_eq!(
        cancel_state(&s, done.job_id),
        None,
        "delivered, not cancelled"
    );
    // History clear removes any cancellation row with the job.
    s.admin_cancel(done.job_id, "operator", 300).unwrap();
    drop(s);
    let s = Store::open_for_history_clear(f.db()).unwrap();
    assert_eq!(s.clear_completed_history(&[done.job_id]).unwrap(), 1);
}

#[test]
fn schema_fourteen_requires_the_guarded_cancellation_upgrade_and_snapshots_cover_it() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    s.admin_cancel(j.job_id, "operator", 100).unwrap();
    drop(s);
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("cancellations.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    let c = Connection::open(&backup).unwrap();
    c.execute("UPDATE cancellations SET principal='someone-else'", [])
        .unwrap();
    drop(c);
    assert!(state.verify_snapshot(&backup).is_err());
    drop(state);
    // Reconstruct schema 14 without any cancellation.
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "DROP TABLE destination_deletion_targets;",
        "DROP TABLE deletion_targets;",
        "DROP TABLE deletion_passes;",
        "DELETE FROM cancellations;",
        "DROP TABLE cancellations;",
        "PRAGMA user_version=14;",
    ))
    .unwrap();
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        state
            .upgrade_cancellations(f.db(), |stage| if stage == "before_commit" {
                Err(std::io::Error::other("injected"))
            } else {
                Ok(())
            })
            .is_err()
    );
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 14);
    let mut stages = Vec::new();
    let summary = state
        .upgrade_cancellations(f.db(), |stage| {
            stages.push(stage);
            Ok(())
        })
        .unwrap();
    assert_eq!(summary.schema_version, 15);
    assert_eq!(
        stages,
        [
            "before_create",
            "after_create",
            "before_commit",
            "after_commit"
        ]
    );
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    let s = Store::open(f.db()).unwrap();
    assert_eq!(cancel_state(&s, j.job_id), None);
    assert_eq!(s.delivery_candidates(1_000, 64).unwrap(), vec![j.job_id]);
}

#[test]
fn admin_clear_forgets_only_delivered_or_cancelled_jobs_and_waits_for_workers() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let done = history_job(&s, "clear-done", 4);
    let pending = history_job(&s, "clear-pending", 2);
    let cancelled = history_job(&s, "clear-cancelled", 1);
    s.record_problem(done.job_id, ProblemStage::Delivery, "errno=13", Some(0), 10)
        .unwrap();
    assert_eq!(
        s.admin_cancel(cancelled.job_id, "operator", 100).unwrap(),
        CancelOutcome::Accepted
    );
    // Missing and unfinished jobs skip; a pending cancellation is not eligible.
    assert_eq!(
        s.admin_clear(999_999, |_| false).unwrap(),
        ClearOutcome::Skipped
    );
    assert_eq!(
        s.admin_clear(pending.job_id, |_| false).unwrap(),
        ClearOutcome::Skipped
    );
    assert_eq!(
        s.admin_clear(cancelled.job_id, |_| false).unwrap(),
        ClearOutcome::Skipped
    );
    // A worker that may still be on the job defers the clear; nothing changes.
    assert_eq!(
        s.admin_clear(done.job_id, |id| id == 1).unwrap(),
        ClearOutcome::Busy
    );
    assert!(s.status(done.job_id).unwrap().is_some());
    assert_eq!(
        s.admin_clear(done.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(s.status(done.job_id).unwrap().is_none());
    // Repeats skip; later actions on the old ID skip as missing.
    assert_eq!(
        s.admin_clear(done.job_id, |_| false).unwrap(),
        ClearOutcome::Skipped
    );
    assert_eq!(
        s.admin_cancel(done.job_id, "operator", 200).unwrap(),
        CancelOutcome::Skipped
    );
    // Once its cancellation is settled, the cancelled job can be cleared too.
    s.settle_cancellations(150, || false, |_| false).unwrap();
    assert_eq!(
        s.admin_clear(cancelled.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(s.status(cancelled.job_id).unwrap().is_none());
    // The unrelated in-progress job is untouched; IDs are never reused.
    assert!(s.status(pending.job_id).unwrap().is_some());
    assert!(s.job_id_high_water().unwrap() >= cancelled.job_id);
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    for table in [
        "files",
        "claims",
        "transfers",
        "manifests",
        "job_problems",
        "cancellations",
        "reservations",
    ] {
        let n: i64 = c
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE job_id IN (?1,?2)"),
                [done.job_id, cancelled.job_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
}

#[test]
fn offline_clear_now_includes_completed_cancellations() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    s.admin_cancel(j.job_id, "operator", 100).unwrap();
    drop(s);
    // Pending (not yet settled) is not eligible.
    let s = Store::open_for_history_clear(f.db()).unwrap();
    assert_eq!(s.clear_completed_history(&[j.job_id]).unwrap(), 0);
    drop(s);
    let s = Store::open(f.db()).unwrap();
    s.settle_cancellations(120, || false, |_| false).unwrap();
    drop(s);
    let s = Store::open_for_history_clear(f.db()).unwrap();
    assert_eq!(s.clear_completed_history(&[j.job_id]).unwrap(), 1);
}

fn digest_of(s: &Store, id: i64) -> String {
    s.deletion_preview(id, DeletionScope::Source)
        .unwrap()
        .unwrap()
        .1
}

#[test]
fn history_forget_reservation_release_is_atomic_with_all_job_linkage() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = s
        .accept(&input("g", "ledger-clear", "data"), &context())
        .unwrap();
    let id = j.job_id;
    let first = intent_for(&j, 0, 7);
    s.begin_claim(&first).unwrap();
    s.finish_claim(&first).unwrap();
    s.note_missing(id, 1, 100).unwrap();
    assert_eq!(s.admin_clear(id, |_| false).unwrap(), ClearOutcome::Skipped);
    s.admin_cancel(id, "test", 100).unwrap();
    assert_eq!(s.admin_clear(id, |_| false).unwrap(), ClearOutcome::Skipped);
    assert_eq!(s.settle_cancellations(101, || false, |_| false).unwrap(), 1);
    assert_eq!(s.admin_clear(id, |_| true).unwrap(), ClearOutcome::Busy);
    assert_eq!(s.missing_retry_jobs().unwrap(), vec![(id, 0)]);
    // Fail at the final jobs delete, AFTER every child delete in forget().
    // Reordering child deletes cannot bypass the rollback proof: the whole
    // transaction must restore the cancelled job and its discovery ledger.
    s.call(|db| {
        db.connection.execute_batch("CREATE TRIGGER refuse_job_forget BEFORE DELETE ON jobs BEGIN SELECT RAISE(ABORT,'injected history rollback'); END;")?;
        Ok(())
    }).unwrap();
    let error = s
        .admin_clear(id, |_| false)
        .expect_err("injected history rollback must reject the clear");
    assert!(
        error.to_string().contains("injected history rollback"),
        "{error}"
    );
    assert!(s.get(id).unwrap().is_some());
    assert_eq!(s.claim_intent(id, 0).unwrap(), Some((first, true)));
    assert_eq!(s.missing_retry_jobs().unwrap(), vec![(id, 0)]);
    assert_eq!(
        s.call(move |db| Ok(db.connection.query_row(
            "SELECT count(*) FROM reservations WHERE job_id=?1",
            [id],
            |row| row.get::<_, i64>(0),
        )?))
        .unwrap(),
        2
    );
    s.call(|db| {
        db.connection
            .execute_batch("DROP TRIGGER refuse_job_forget")?;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.admin_clear(id, |_| false).unwrap(), ClearOutcome::Cleared);
    assert!(s.get(id).unwrap().is_none());
    assert!(s.missing_retry_jobs().unwrap().is_empty());
    let counts = s
        .call(move |db| {
            [
                "jobs",
                "files",
                "claims",
                "reservations",
                "missing",
                "cancellations",
            ]
            .into_iter()
            .map(|table| {
                Ok(db.connection.query_row(
                    &format!("SELECT count(*) FROM {table} WHERE job_id=?1"),
                    [id],
                    |row| row.get::<_, i64>(0),
                )?)
            })
            .collect::<Result<Vec<_>>>()
        })
        .unwrap();
    assert_eq!(counts, vec![0; 6]);
    assert_eq!(s.job_id_high_water().unwrap(), id);
    drop(s);
    assert_eq!(Store::open(f.db()).unwrap().job_count().unwrap(), 0);
}

#[test]
fn deletion_passes_target_only_retained_copies_of_stopped_jobs() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let done = history_job(&s, "delete-done", 4);
    let running = history_job(&s, "delete-running", 2);
    let proof = |c: char| c.to_string().repeat(64);
    // Unfinished work and missing jobs have no preview and skip.
    assert!(
        s.deletion_preview(running.job_id, DeletionScope::Source)
            .unwrap()
            .is_none()
    );
    assert!(
        s.deletion_preview(999_999, DeletionScope::Source)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        s.start_deletion(
            999_999,
            DeletionScope::Source,
            "op",
            &proof('a'),
            &"0".repeat(64),
            10
        )
        .unwrap(),
        DeletionStart::Skipped
    );
    let (targets, digest) = s
        .deletion_preview(done.job_id, DeletionScope::Source)
        .unwrap()
        .unwrap();
    // Source action: only the retained copy. Destination action: a delivered
    // job has none (its superseded attempt is cleaned up automatically).
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].kind, DeleteKind::RetainedSource);
    assert_eq!(targets[0].file_index, Some(0));
    assert_eq!(targets[0].relative_path, "delete-done");
    // A confirmation for a different selection is stale; nothing starts.
    assert_eq!(
        s.start_deletion(
            done.job_id,
            DeletionScope::Source,
            "op",
            &proof('a'),
            &"0".repeat(64),
            10
        )
        .unwrap(),
        DeletionStart::Stale
    );
    let started = s
        .start_deletion(
            done.job_id,
            DeletionScope::Source,
            "op",
            &proof('a'),
            &digest,
            10,
        )
        .unwrap();
    let pending = DeletionView {
        pass: 1,
        completion_pending: true,
        deleted_count: 0,
        failed_count: 0,
    };
    assert_eq!(started, DeletionStart::Started(pending));
    // Active pass: any request observes it; no second pass; clear waits.
    assert_eq!(
        s.start_deletion(
            done.job_id,
            DeletionScope::Source,
            "op",
            &proof('b'),
            &digest,
            11
        )
        .unwrap(),
        DeletionStart::Pass(pending)
    );
    assert!(
        s.deletion_preview(done.job_id, DeletionScope::Source)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        s.admin_clear(done.job_id, |_| false).unwrap(),
        ClearOutcome::Skipped
    );
    let (job, index, intent) = s.next_deletion_target().unwrap().unwrap();
    assert_eq!((job, index, intent.job_id), (done.job_id, 0, done.job_id));
    s.finish_deletion_target(done.job_id, 0, true, None, 20)
        .unwrap();
    assert!(s.next_deletion_target().unwrap().is_none());
    let finished = DeletionView {
        pass: 1,
        completion_pending: false,
        deleted_count: 1,
        failed_count: 0,
    };
    assert_eq!(
        s.status(done.job_id).unwrap().unwrap().deletion,
        Some(finished)
    );
    assert!(s.retained_copy_released(done.job_id, 0).unwrap());
    // Deleted copies no longer count as retained source bytes.
    assert_eq!(
        s.retention(Some(done.job_id))
            .unwrap()
            .unwrap()
            .source_reserved_bytes,
        0
    );
    // The same confirmation replays the finished pass; it never starts another.
    assert_eq!(
        s.start_deletion(
            done.job_id,
            DeletionScope::Source,
            "op",
            &proof('a'),
            &digest,
            30
        )
        .unwrap(),
        DeletionStart::Pass(finished)
    );
    // A fresh confirmation with nothing left is valid no-work.
    let empty = digest_of(&s, done.job_id);
    assert_eq!(
        s.start_deletion(
            done.job_id,
            DeletionScope::Source,
            "op",
            &proof('c'),
            &empty,
            31
        )
        .unwrap(),
        DeletionStart::NoWork
    );
    // Results count only confirmed outcomes; finishing twice is refused.
    assert!(
        s.finish_deletion_target(done.job_id, 0, true, None, 40)
            .is_err()
    );
    assert!(
        s.finish_deletion_target(done.job_id, 0, false, Some("bad\ntext"), 40)
            .is_err()
    );
    // Clear now forgets the job and its deletion records.
    assert_eq!(
        s.admin_clear(done.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(s.status(running.job_id).unwrap().is_some());
}

#[test]
fn failed_targets_are_retried_only_by_a_fresh_confirmation() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    s.admin_cancel(j.job_id, "op", 100).unwrap();
    // Pending cancellation: not stopped yet.
    assert!(
        s.deletion_preview(j.job_id, DeletionScope::Source)
            .unwrap()
            .is_none()
    );
    s.settle_cancellations(110, || false, |_| false).unwrap();
    let (targets, digest) = s
        .deletion_preview(j.job_id, DeletionScope::Source)
        .unwrap()
        .unwrap();
    assert_eq!(targets.len(), 2);
    s.start_deletion(
        j.job_id,
        DeletionScope::Source,
        "op",
        &"a".repeat(64),
        &digest,
        120,
    )
    .unwrap();
    s.finish_deletion_target(j.job_id, 0, true, None, 121)
        .unwrap();
    s.finish_deletion_target(j.job_id, 1, false, Some("discard.unlink errno=13"), 122)
        .unwrap();
    let first = s.status(j.job_id).unwrap().unwrap().deletion.unwrap();
    assert_eq!(
        (
            first.pass,
            first.deleted_count,
            first.failed_count,
            first.completion_pending
        ),
        (1, 1, 1, false)
    );
    // No automatic retry: nothing is pending.
    assert!(s.next_deletion_target().unwrap().is_none());
    // A fresh confirmation covers only the remaining (failed) copy.
    let (remaining, digest) = s
        .deletion_preview(j.job_id, DeletionScope::Source)
        .unwrap()
        .unwrap();
    assert_eq!(
        remaining.iter().map(|t| t.file_index).collect::<Vec<_>>(),
        vec![Some(1)]
    );
    s.start_deletion(
        j.job_id,
        DeletionScope::Source,
        "op",
        &"b".repeat(64),
        &digest,
        130,
    )
    .unwrap();
    let second = s.status(j.job_id).unwrap().unwrap().deletion.unwrap();
    assert_eq!(
        (
            second.pass,
            second.deleted_count,
            second.failed_count,
            second.completion_pending
        ),
        (2, 0, 0, true)
    );
    s.finish_deletion_target(j.job_id, 1, true, None, 131)
        .unwrap();
    let second = s.status(j.job_id).unwrap().unwrap().deletion.unwrap();
    assert_eq!(
        (second.deleted_count, second.completion_pending),
        (1, false)
    );
}

#[test]
fn schema_fifteen_requires_the_guarded_deletion_upgrade_and_snapshots_cover_it() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    s.admin_cancel(j.job_id, "op", 100).unwrap();
    s.settle_cancellations(110, || false, |_| false).unwrap();
    let digest = digest_of(&s, j.job_id);
    s.start_deletion(
        j.job_id,
        DeletionScope::Source,
        "op",
        &"a".repeat(64),
        &digest,
        120,
    )
    .unwrap();
    drop(s);
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("deletions.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    let c = Connection::open(&backup).unwrap();
    c.execute(
        "UPDATE deletion_targets SET state='Deleted' WHERE file_index=0",
        [],
    )
    .unwrap();
    drop(c);
    assert!(state.verify_snapshot(&backup).is_err());
    drop(state);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "DROP TABLE destination_deletion_targets;",
        "DROP TABLE deletion_targets;",
        "DROP TABLE deletion_passes;",
        "PRAGMA user_version=15;",
    ))
    .unwrap();
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        state
            .upgrade_deletions(f.db(), |stage| if stage == "before_commit" {
                Err(std::io::Error::other("injected"))
            } else {
                Ok(())
            })
            .is_err()
    );
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 15);
    let summary = state.upgrade_deletions(f.db(), |_| Ok(())).unwrap();
    assert_eq!(summary.schema_version, 16);
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    let s = Store::open(f.db()).unwrap();
    assert_eq!(s.status(j.job_id).unwrap().unwrap().deletion, None);
}

#[test]
fn schema_sixteen_requires_the_guarded_destination_deletion_upgrade_and_snapshots_cover_it() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    // A delivered job: a confirmed source pass, and an automatic cleanup row
    // for its superseded attempt.
    let done = history_job(&s, "upgrade-done", 4);
    let digest = digest_of(&s, done.job_id);
    s.start_deletion(
        done.job_id,
        DeletionScope::Source,
        "op",
        &"a".repeat(64),
        &digest,
        120,
    )
    .unwrap();
    let work = s.next_automatic_cleanup().unwrap().unwrap();
    s.finish_automatic_cleanup(&work, false, Some("destination_discard.unlink errno=5"))
        .unwrap();
    drop(s);
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("destination-deletions.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    let c = Connection::open(&backup).unwrap();
    assert_eq!(
        c.execute(
            "UPDATE destination_deletion_targets SET state='Deleted' WHERE attempt=1 AND pass IS NULL",
            [],
        )
        .unwrap(),
        1
    );
    drop(c);
    assert!(state.verify_snapshot(&backup).is_err());
    drop(state);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "DROP TABLE destination_deletion_targets;",
        "PRAGMA user_version=16;",
    ))
    .unwrap();
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        state
            .upgrade_destination_deletions(f.db(), |stage| if stage == "before_commit" {
                Err(std::io::Error::other("injected"))
            } else {
                Ok(())
            })
            .is_err()
    );
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 16);
    let summary = state
        .upgrade_destination_deletions(f.db(), |_| Ok(()))
        .unwrap();
    assert_eq!(summary.schema_version, 17);
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_source_cleanups(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    // The source pass survived; the new table starts empty, so the
    // superseded attempt is offered for automatic cleanup again.
    let s = Store::open(f.db()).unwrap();
    assert!(s.next_destination_deletion().unwrap().is_none());
    assert!(s.next_deletion_target().unwrap().is_some());
    assert!(s.next_automatic_cleanup().unwrap().is_some());
}

#[test]
fn superseded_attempts_are_cleaned_automatically_and_actions_stay_separate() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let done = history_job(&s, "auto-done", 4);
    // The manual destination action offers nothing for a delivered job.
    let (none, destination) = s
        .deletion_preview(done.job_id, DeletionScope::Destination)
        .unwrap()
        .unwrap();
    assert!(none.is_empty());
    // Proofs are scoped: the source selection's fingerprint never starts the
    // destination action (and the reverse).
    let source = digest_of(&s, done.job_id);
    assert_ne!(source, destination);
    assert_eq!(
        s.start_deletion(
            done.job_id,
            DeletionScope::Destination,
            "op",
            &"a".repeat(64),
            &source,
            10
        )
        .unwrap(),
        DeletionStart::Stale
    );
    assert_eq!(
        s.start_deletion(
            done.job_id,
            DeletionScope::Source,
            "op",
            &"b".repeat(64),
            &destination,
            10
        )
        .unwrap(),
        DeletionStart::Stale
    );
    // Automatic cleanup: the superseded attempt 1, never the published 2.
    let before = s
        .retention(Some(done.job_id))
        .unwrap()
        .unwrap()
        .destination_reserved_bytes;
    let work = s.next_automatic_cleanup().unwrap().unwrap();
    assert_eq!(
        (
            work.job_id,
            work.kind,
            work.file_index,
            work.attempt,
            work.delivered
        ),
        (done.job_id, DeleteKind::DestinationStaging, 0, 1, true)
    );
    assert_eq!(work.published.len(), 1);
    assert_eq!(work.published[0].attempt, 2);
    assert!(s.automatic_cleanup_eligible(&work).unwrap());
    s.finish_automatic_cleanup(&work, true, None).unwrap();
    assert!(s.finish_automatic_cleanup(&work, true, None).is_err());
    assert!(!s.automatic_cleanup_eligible(&work).unwrap());
    assert!(s.next_automatic_cleanup().unwrap().is_none());
    assert_eq!(
        before
            - s.retention(Some(done.job_id))
                .unwrap()
                .unwrap()
                .destination_reserved_bytes,
        3
    );
    // Automatic rows never count as a confirmed pass.
    assert_eq!(s.status(done.job_id).unwrap().unwrap().deletion, None);

    // Race, clear first: the attempt is discovered, then history clear forgets
    // the job before the worker starts; the recheck refuses (nothing touched).
    let raced = history_job(&s, "auto-raced", 4);
    let work = s.next_automatic_cleanup().unwrap().unwrap();
    assert_eq!(work.job_id, raced.job_id);
    assert_eq!(
        s.admin_clear(raced.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(!s.automatic_cleanup_eligible(&work).unwrap());
    assert!(s.finish_automatic_cleanup(&work, true, None).is_err());
    // Race, cleanup first: while the worker holds the job busy, clear is
    // refused; once the result is saved, clear goes ahead.
    let held = history_job(&s, "auto-held", 4);
    let work = s.next_automatic_cleanup().unwrap().unwrap();
    assert!(s.automatic_cleanup_eligible(&work).unwrap());
    let busy = held.job_id;
    assert_eq!(
        s.admin_clear(held.job_id, move |j| j == busy).unwrap(),
        ClearOutcome::Busy
    );
    s.finish_automatic_cleanup(&work, false, Some("destination_discard.unlink errno=5"))
        .unwrap();
    // A failed cleanup is not retried automatically.
    assert!(s.next_automatic_cleanup().unwrap().is_none());
    assert_eq!(
        s.admin_clear(held.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
}

#[test]
fn an_older_confirmation_never_starts_a_later_pass() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = ready_job(&s);
    s.admin_cancel(j.job_id, "op", 100).unwrap();
    s.settle_cancellations(110, || false, |_| false).unwrap();
    assert!(!s.retained_copy_released(j.job_id, 0).unwrap());
    // Confirmation A starts pass 1; custody is released as soon as targeted.
    let a = digest_of(&s, j.job_id);
    s.start_deletion(
        j.job_id,
        DeletionScope::Source,
        "op",
        &"a".repeat(64),
        &a,
        120,
    )
    .unwrap();
    assert!(s.retained_copy_released(j.job_id, 0).unwrap());
    s.finish_deletion_target(j.job_id, 0, false, Some("discard.unlink errno=13"), 121)
        .unwrap();
    s.finish_deletion_target(j.job_id, 1, false, Some("discard.unlink errno=13"), 121)
        .unwrap();
    // Fresh confirmation B retries the same objects (pass 2) and fails again.
    let b = digest_of(&s, j.job_id);
    assert_ne!(a, b, "the selection fingerprint binds the pass version");
    s.start_deletion(
        j.job_id,
        DeletionScope::Source,
        "op",
        &"b".repeat(64),
        &b,
        130,
    )
    .unwrap();
    s.finish_deletion_target(j.job_id, 0, false, None, 131)
        .unwrap();
    s.finish_deletion_target(j.job_id, 1, false, None, 131)
        .unwrap();
    // Replaying A is stale: it never starts pass 3.
    assert_eq!(
        s.start_deletion(
            j.job_id,
            DeletionScope::Source,
            "op",
            &"a".repeat(64),
            &a,
            140
        )
        .unwrap(),
        DeletionStart::Stale
    );
    assert!(s.next_deletion_target().unwrap().is_none());
    assert_eq!(
        s.status(j.job_id).unwrap().unwrap().deletion.unwrap().pass,
        2
    );
    // Replaying B returns pass 2's result.
    assert!(matches!(
        s.start_deletion(
            j.job_id,
            DeletionScope::Source,
            "op",
            &"b".repeat(64),
            &b,
            141
        )
        .unwrap(),
        DeletionStart::Pass(DeletionView {
            pass: 2,
            completion_pending: false,
            failed_count: 2,
            ..
        })
    ));
}

#[test]
fn move_mode_cleans_committed_move_jobs_with_intent_before_effect() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let copy = history_job(&s, "move-copy", 4);
    let unfinished = history_job_with(&s, "move-unfinished", 3, true);
    let moving = history_job_with(&s, "move-done", 4, true);
    // Only the committed move job is offered (copy jobs and jobs whose
    // manifest is not committed never are).
    let work = s.next_source_cleanup(100, 16).unwrap().unwrap();
    assert_eq!((work.job_id, work.files.clone()), (moving.job_id, vec![0]));
    assert_eq!(work.published.len(), 1);
    assert_eq!(work.manifest.phase, 4);
    assert!(s.source_cleanup_eligible(&work, 100).unwrap());
    let status = s.status(moving.job_id).unwrap().unwrap();
    assert_eq!(
        status.source_cleanup,
        Some(SourceCleanupView {
            removed: 0,
            pending: 1,
            failed: 0,
            next_attempt_at: None,
            last_error: None
        })
    );
    assert_eq!(s.status(copy.job_id).unwrap().unwrap().source_cleanup, None);
    // Intent before effect: replay treats the copy as released from then on.
    assert!(!s.retained_copy_released(moving.job_id, 0).unwrap());
    // Removed cannot be recorded without authorized intent.
    assert!(
        s.finish_source_cleanup(moving.job_id, &[(0, None)], 101)
            .is_err()
    );
    s.authorize_source_cleanup(moving.job_id, 0, 101).unwrap();
    assert!(s.retained_copy_released(moving.job_id, 0).unwrap());
    let before = s
        .retention(Some(moving.job_id))
        .unwrap()
        .unwrap()
        .source_reserved_bytes;
    assert!(before > 0);
    s.finish_source_cleanup(moving.job_id, &[(0, None)], 102)
        .unwrap();
    let job = s.get(moving.job_id).unwrap().unwrap();
    assert_eq!(
        job.recording.file_phase(0),
        Some(mover_core::FilePhase::SourceRemoved)
    );
    assert_eq!(
        s.retention(Some(moving.job_id))
            .unwrap()
            .unwrap()
            .source_reserved_bytes,
        0
    );
    assert_eq!(
        s.status(moving.job_id)
            .unwrap()
            .unwrap()
            .source_cleanup
            .unwrap()
            .removed,
        1
    );
    // Done: nothing more offered; recording a result twice is refused.
    assert!(s.next_source_cleanup(200, 16).unwrap().is_none());
    assert!(
        s.finish_source_cleanup(moving.job_id, &[(0, None)], 103)
            .is_err()
    );
    // The manual action no longer offers the removed copy.
    let (manual, _) = s
        .deletion_preview(moving.job_id, DeletionScope::Source)
        .unwrap()
        .unwrap();
    assert!(manual.is_empty());
    drop(unfinished);
}

#[test]
fn move_mode_failures_keep_authorization_distinct_and_back_off() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let j = history_job_with(&s, "move-fail", 4, true);
    assert_eq!(
        (1..=9).map(backoff_seconds).collect::<Vec<_>>(),
        vec![30, 60, 120, 240, 480, 960, 1920, 3600, 3600]
    );
    // Failure before authorization (set verification): custody still required.
    s.finish_source_cleanup(
        j.job_id,
        &[(0, Some("delivered recording changed".into()))],
        100,
    )
    .unwrap();
    assert!(!s.retained_copy_released(j.job_id, 0).unwrap());
    let view = s.status(j.job_id).unwrap().unwrap().source_cleanup.unwrap();
    assert_eq!((view.failed, view.next_attempt_at), (1, Some(130)));
    assert_eq!(
        view.last_error.as_deref(),
        Some("delivered recording changed")
    );
    assert!(
        s.next_source_cleanup(129, 16).unwrap().is_none(),
        "backing off"
    );
    let work = s.next_source_cleanup(130, 16).unwrap().unwrap();
    // Failure after authorization: the copy may be gone, replay must not
    // require it; the flag never goes back.
    s.authorize_source_cleanup(work.job_id, 0, 130).unwrap();
    s.finish_source_cleanup(j.job_id, &[(0, Some("discard.unlink errno=5".into()))], 131)
        .unwrap();
    assert!(s.retained_copy_released(j.job_id, 0).unwrap());
    let view = s.status(j.job_id).unwrap().unwrap().source_cleanup.unwrap();
    assert_eq!(view.next_attempt_at, Some(131 + 60));
    s.finish_source_cleanup(j.job_id, &[(0, Some("again".into()))], 200)
        .unwrap();
    assert!(s.retained_copy_released(j.job_id, 0).unwrap(), "monotonic");
    // A confirmed deletion pass blocks automatic cleanup while active.
    let digest = digest_of(&s, j.job_id);
    s.start_deletion(
        j.job_id,
        DeletionScope::Source,
        "op",
        &"a".repeat(64),
        &digest,
        300,
    )
    .unwrap();
    assert!(s.next_source_cleanup(10_000, 16).unwrap().is_none());
}

#[test]
fn move_mode_admission_recheck_loses_to_history_clear() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    // Clear first: discovered, then forgotten before the worker starts.
    let raced = history_job_with(&s, "move-raced", 4, true);
    let work = s.next_source_cleanup(100, 16).unwrap().unwrap();
    assert_eq!(work.job_id, raced.job_id);
    assert_eq!(
        s.admin_clear(raced.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(!s.source_cleanup_eligible(&work, 100).unwrap());
    assert!(s.authorize_source_cleanup(raced.job_id, 0, 100).is_err());
    // Cleanup first: while the job is busy, clear is refused.
    let held = history_job_with(&s, "move-held", 4, true);
    let work = s.next_source_cleanup(100, 16).unwrap().unwrap();
    assert!(s.source_cleanup_eligible(&work, 100).unwrap());
    s.authorize_source_cleanup(held.job_id, 0, 100).unwrap();
    let busy = held.job_id;
    assert_eq!(
        s.admin_clear(held.job_id, move |j| j == busy).unwrap(),
        ClearOutcome::Busy
    );
    s.finish_source_cleanup(held.job_id, &[(0, None)], 101)
        .unwrap();
    assert_eq!(
        s.admin_clear(held.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
}

#[test]
fn schema_seventeen_requires_the_guarded_source_cleanup_upgrade_and_snapshots_cover_it() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let j = history_job_with(&s, "move-upgrade", 4, true);
    s.authorize_source_cleanup(j.job_id, 0, 100).unwrap();
    drop(s);
    let state = StateInspection::open(f.db()).unwrap();
    let backup = f.0.join("source-cleanups.sqlite");
    state.snapshot_into(backup.to_str().unwrap()).unwrap();
    state.verify_snapshot(&backup).unwrap();
    let c = Connection::open(&backup).unwrap();
    assert_eq!(
        c.execute("UPDATE source_cleanups SET attempts=7", [])
            .unwrap(),
        1
    );
    drop(c);
    assert!(state.verify_snapshot(&backup).is_err());
    drop(state);
    let c = Connection::open(f.db()).unwrap();
    c.execute_batch(include_str!("../tests/fixtures/schema20_to19.sql"))
        .unwrap();
    c.execute_batch(concat!(
        "DROP TABLE allocation_intents;",
        "DROP TABLE allocation_sequence;",
        "DROP TABLE source_cleanups;",
        "PRAGMA user_version=17;",
    ))
    .unwrap();
    drop(c);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    let state = StateInspection::open(f.db()).unwrap();
    assert!(
        state
            .upgrade_source_cleanups(f.db(), |stage| if stage == "before_commit" {
                Err(std::io::Error::other("injected"))
            } else {
                Ok(())
            })
            .is_err()
    );
    let state = StateInspection::open(f.db()).unwrap();
    assert_eq!(state.summary().schema_version, 17);
    let summary = state.upgrade_source_cleanups(f.db(), |_| Ok(())).unwrap();
    assert_eq!(summary.schema_version, 18);
    assert!(matches!(
        Store::open(f.db()),
        Err(StoreError::MigrationRequired)
    ));
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_allocations(f.db(), |_| Ok(()))
        .unwrap();
    StateInspection::open(f.db())
        .unwrap()
        .upgrade_custody(f.db(), |_| Ok(()))
        .unwrap();
    // The table starts empty: the file is offered again.
    let s = Store::open(f.db()).unwrap();
    assert!(s.next_source_cleanup(100, 16).unwrap().is_some());
}

fn named_job(s: &Store, id: &str, names: &[&str]) -> i64 {
    let files = names
        .iter()
        .map(|n| FileSpec::new(*n, None).unwrap())
        .collect();
    let submission = Submission::new("g", id, "/mnt/recordings/current", files).unwrap();
    s.accept(&submission, &context()).unwrap().job_id
}

#[test]
fn file_name_search_matches_nested_paths_newest_first_in_bounded_chunks() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let a = named_job(&s, "a", &["2026/Run-7/take.wav", "notes.txt"]);
    let b = named_job(&s, "b", &["other.wav"]);
    let c = named_job(&s, "c", &["run-7.WAV", "run-7-copy.wav", "x"]);
    let search =
        |q: &str, before: i64, until: i64| s.search_file_paths(q.into(), before, until).unwrap();
    // Nested folder and file name, case ignored, newest first, each job once.
    let all = search("run-7", i64::MAX, 0);
    assert_eq!(all.matches, vec![c, a]);
    assert_eq!((all.scanned_jobs, all.continue_before), (3, None));
    assert_eq!(search(".wav", i64::MAX, 0).matches, vec![c, b, a]);
    assert!(search("absent", i64::MAX, 0).matches.is_empty());
    // `before` excludes newer jobs; `until` stops the scan.
    assert_eq!(search("run-7", c, 0).matches, vec![a]);
    let upper = search("run-7", i64::MAX, b);
    assert_eq!((upper.matches, upper.scanned_jobs), (vec![c], 2));
    // A chunk stops at the next job boundary once its row budget is reached:
    // job c (3 rows) is scanned whole, then the chunk ends.
    let first = s
        .search_file_paths_bounded("wav".into(), i64::MAX, 0, 1, 1 << 20)
        .unwrap();
    assert_eq!(
        first,
        FileSearchChunk {
            matches: vec![c],
            scanned_jobs: 1,
            continue_before: Some(c)
        }
    );
    let second = s
        .search_file_paths_bounded("wav".into(), c, 0, 1, 1 << 20)
        .unwrap();
    assert_eq!(second.continue_before, Some(b));
    let third = s
        .search_file_paths_bounded("wav".into(), b, 0, 1, 1 << 20)
        .unwrap();
    assert_eq!(
        third,
        FileSearchChunk {
            matches: vec![a],
            scanned_jobs: 1,
            continue_before: None
        }
    );
    // Likewise for the byte budget.
    let bytes = s
        .search_file_paths_bounded("nothing".into(), i64::MAX, 0, 1000, 5)
        .unwrap();
    assert_eq!((bytes.scanned_jobs, bytes.continue_before), (1, Some(c)));
    // Invalid ranges and an empty needle are refused.
    for (q, before, until) in [("", i64::MAX, 0), ("x", 5, 5), ("x", 5, -1)] {
        assert!(s.search_file_paths(q.into(), before, until).is_err());
    }
    // The scan walks the primary key backwards and never sorts.
    let db = Database::open(&f.db(), true).unwrap();
    let plan: Vec<String> = db
        .connection
        .prepare(&format!("EXPLAIN QUERY PLAN {}", search::SEARCH_SQL))
        .unwrap()
        .query_map(params![i64::MAX, 0], |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(plan.iter().all(|p| !p.contains("TEMP B-TREE")), "{plan:?}");
    assert!(
        plan.iter().any(|p| p.contains("sqlite_autoindex_files_1")),
        "{plan:?}"
    );
}

#[test]
fn source_cleanup_leftover_warning_survives_restart_without_failure_or_retry() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    s.prepare_source_ownership("/mnt/recordings", "binding", "observed", "receipt")
        .unwrap();
    let job = history_job_with(&s, "leftover-warning", 4, true);
    let work = s.next_source_cleanup(100, 16).unwrap().unwrap();
    assert_eq!(work.job_id, job.job_id);
    let intent = s.claim_intent(job.job_id, 0).unwrap().unwrap().0;
    let expected = vec![PrivateLeftover {
        file_index: 0,
        folder_path: format!("{}/.file-mover/{}", intent.root_path, intent.private_name),
    }];
    // The warning must never bypass authorization before removal.
    assert!(
        s.finish_source_cleanup(job.job_id, &[(0, Some(PRIVATE_LEFTOVERS.into()))], 101)
            .is_err()
    );
    s.authorize_source_cleanup(job.job_id, 0, 101).unwrap();
    s.finish_source_cleanup(job.job_id, &[(0, Some(PRIVATE_LEFTOVERS.into()))], 102)
        .unwrap();
    let status = s.status(job.job_id).unwrap().unwrap();
    assert_eq!(status.private_leftovers, expected);
    let cleanup = status.source_cleanup.unwrap();
    assert_eq!(
        (cleanup.removed, cleanup.pending, cleanup.failed),
        (1, 0, 0)
    );
    assert_eq!(cleanup.last_error, None);
    assert_eq!(cleanup.next_attempt_at, None);
    assert!(s.next_source_cleanup(200, 16).unwrap().is_none());
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(
        s.status(job.job_id).unwrap().unwrap().private_leftovers,
        expected
    );
    // Group 50 clear forgets warnings together with all other job linkage.
    assert_eq!(
        s.admin_clear(job.job_id, |_| false).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(s.status(job.job_id).unwrap().is_none());
    drop(s);
    let c = Connection::open(f.db()).unwrap();
    for table in ["source_cleanups", "deletion_targets"] {
        let count: i64 = c
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE job_id=?1"),
                [job.job_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[test]
fn startup_validation_loads_each_job_once_without_per_file_claim_queries() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let job = ready_job(&store);
    drop(store);
    let store = Store::open(f.db()).unwrap();
    assert_eq!(
        store
            .call(|_| Ok((
                JOB_LOADS.with(std::cell::Cell::get),
                CONTENT_VALIDATIONS.with(std::cell::Cell::get),
                CLAIM_POINT_LOADS.with(std::cell::Cell::get)
            )))
            .unwrap(),
        (1, 1, 0)
    );
    drop(store);
    let before = JOB_LOADS.with(std::cell::Cell::get);
    let points = CLAIM_POINT_LOADS.with(std::cell::Cell::get);
    let mut visited = Vec::new();
    let state =
        StateInspection::open_current_with(f.db(), |accepted, manifest, transfers, instance| {
            assert_eq!(instance.len(), 32);
            assert!(manifest.is_none());
            assert_eq!(accepted.recording.handoff(), Handoff::Ready202);
            assert_eq!(transfers.len(), 2);
            assert!(transfers.iter().all(Option::is_none));
            visited.push(accepted.job_id);
            Ok(())
        })
        .unwrap();
    assert_eq!(visited, vec![job.job_id]);
    assert_eq!(JOB_LOADS.with(std::cell::Cell::get) - before, 1);
    assert_eq!(CLAIM_POINT_LOADS.with(std::cell::Cell::get), points);
    drop(state);
    assert!(matches!(
        StateInspection::open_current_with(f.db(), |_, _, _, _| Err(StoreError::CorruptState)),
        Err(StoreError::CorruptState)
    ));
}

#[test]
fn streamed_startup_keeps_last_claim_and_request_digest_corruption_refusals() {
    for column in ["source_identity", "request_identity_sha256"] {
        let f = Fixture::new();
        let store = Store::open(f.db()).unwrap();
        let job = if column == "source_identity" {
            ready_job(&store)
        } else {
            store
                .accept(&uuid_input("g", &["a", "b"], None), &context())
                .unwrap()
        };
        drop(store);
        let c = Connection::open(f.db()).unwrap();
        if column == "source_identity" {
            c.execute(
                "UPDATE claims SET source_identity='invalid' WHERE job_id=?1 AND file_index=1",
                [job.job_id],
            )
            .unwrap();
        } else {
            // Preserve strict UUID digest validation in the combined pass.
            c.execute(
                "UPDATE jobs SET request_identity_sha256=zeroblob(32) WHERE job_id=?1",
                [job.job_id],
            )
            .unwrap();
        }
        drop(c);
        assert!(Store::open(f.db()).is_err());
        assert!(StateInspection::open_current_with(f.db(), |_, _, _, _| Ok(())).is_err());
    }
}

#[test]
fn batch_transfer_loading_matches_latest_point_lookup_and_refuses_bad_latest_identity() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let mut context = context();
    context.policy.group_by_generator = false;
    let input = Submission::new(
        "g",
        "batch",
        "/mnt/recordings/current",
        vec![FileSpec::new("data", None).unwrap()],
    )
    .unwrap();
    let job = store.accept(&input, &context).unwrap();
    let intent = intent_for(&job, 0, 3);
    store.begin_claim(&intent).unwrap();
    store.finish_claim(&intent).unwrap();
    let mut transfer = Transfer {
        job_id: job.job_id,
        recording_directory: job.job_id.to_string(),
        file_index: 0,
        attempt: 1,
        destination_root: context.destination_path,
        relative_name: "data".into(),
        root: intent.root.clone(),
        area: intent.area.clone(),
        parent: intent.parent.clone(),
        staging_directory: intent.area.clone(),
        stage: ObjectIdentity {
            size: 0,
            ..intent.source.clone()
        },
        sha256: None,
        phase: TransferPhase::Intent,
    };
    store.save_transfer(&transfer).unwrap();
    transfer.attempt = 2;
    transfer.stage.inode += 1;
    store.save_transfer(&transfer).unwrap();
    drop(store);
    let c = Connection::open(f.db()).unwrap();
    let job = load(&c, job.job_id).unwrap().unwrap();
    let batch = loaded::transfers(&c, &job).unwrap();
    assert_eq!(batch[0], load_transfer(&c, job.job_id, 0).unwrap());
    assert_eq!(batch[0].as_ref().unwrap().attempt, 2);
    c.execute(
        "UPDATE transfers SET root_identity='invalid' WHERE job_id=?1 AND attempt=1",
        [job.job_id],
    )
    .unwrap();
    assert!(
        load(&c, job.job_id).is_ok(),
        "old attempts have the same latest-only rule"
    );
    c.execute(
        "UPDATE transfers SET root_identity='invalid' WHERE job_id=?1 AND attempt=2",
        [job.job_id],
    )
    .unwrap();
    assert!(load(&c, job.job_id).is_err());
}

fn populate_settled_claim_history(f: &Fixture, jobs: i64, files: usize) {
    let mut db = Database::open(&f.db(), false).unwrap();
    let request = |id: i64| {
        ProducerRequest::new(
            "g".into(),
            RecordingId::from_bytes((id as u128).to_be_bytes()),
            if id == 1 {
                "/mnt/recordings/current".into()
            } else {
                format!("/mnt/recordings/job-{id}")
            },
            (0..files).map(|i| format!("file-{i:03}")).collect(),
            None,
        )
        .unwrap()
    };
    let submission = Submission::from_producer(request(1));
    let job = db.accept(&submission, &context()).unwrap();
    for index in 0..files {
        let intent = intent_for(&job, index, 7);
        db.begin_claim(&intent).unwrap();
        db.finish_claim(&intent).unwrap();
    }
    // Fully claimed history avoids a quadratic scan of millions of live
    // reservation rows by the existing writer startup validation. Identities
    // are synthetic data only, as in intent_for; no custody is exercised.
    let columns: Vec<String> = db
        .connection
        .prepare("PRAGMA table_info(jobs)")
        .unwrap()
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    let select: Vec<String> = columns
        .iter()
        .map(|column| match column.as_str() {
            "job_id" => "?1".into(),
            "recording_uuid" => "?2".into(),
            "request_identity_sha256" => "?3".into(),
            "source_directory" => "printf('/mnt/recordings/job-%d',?1)".into(),
            "source_relative_directory" => "printf('job-%d',?1)".into(),
            _ => format!("\"{column}\""),
        })
        .collect();
    let sql = format!(
        "INSERT INTO jobs ({}) SELECT {} FROM jobs WHERE job_id=1",
        columns.join(","),
        select.join(",")
    );
    let tx = db.connection.transaction().unwrap();
    for id in 2..=jobs {
        let request = request(id);
        tx.execute(
            &sql,
            params![
                id,
                request.recording_id().as_bytes().as_slice(),
                request_digest(&request)
            ],
        )
        .unwrap();
        tx.execute("INSERT INTO files SELECT ?1,file_index,relative_path,expected_size FROM files WHERE job_id=1", [id]).unwrap();
        tx.execute("INSERT INTO claims SELECT ?1,c.file_index,c.root_path,printf('job-%d/',?1)||f.relative_path,printf('%d-%d',?1,c.file_index),c.root_identity,c.parent_identity,c.area_identity,c.source_identity,c.done FROM claims c JOIN files f ON f.job_id=c.job_id AND f.file_index=c.file_index WHERE c.job_id=1", [id]).unwrap();
    }
    tx.commit().unwrap();
}

/// Stated read-pool qualification bound: database rows only, no payload files.
#[test]
#[ignore = "retention-scale qualification: 10,000 jobs / 2,560,000 files; run explicitly with --ignored"]
fn read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation() {
    use crate::read::{Budget, Query, Reader, Snapshot};
    use std::time::Instant;
    let f = Fixture::new();
    populate_settled_claim_history(&f, 10_000, 256);
    let started = Instant::now();
    let writer = Store::open(f.db()).unwrap();
    let validation = started.elapsed();
    let phases = writer
        .call(|_| Ok(VALIDATION_TIMES.with(std::cell::Cell::get)))
        .unwrap();
    eprintln!(
        "READ_STARTUP_PHASES aggregates={:?} foreign_keys={:?} identities={:?} \
         allocations={:?} typed_jobs={:?}",
        phases[0], phases[1], phases[2], phases[3], phases[4]
    );
    assert_eq!(
        writer
            .call(|_| Ok(JOB_LOADS.with(std::cell::Cell::get)))
            .unwrap(),
        10_000
    );
    assert_eq!(
        writer
            .call(|_| Ok(CLAIM_POINT_LOADS.with(std::cell::Cell::get)))
            .unwrap(),
        0
    );
    writer.configure_limits(10_000, u64::MAX).unwrap();
    let context = writer.read_context().unwrap();
    assert_eq!(writer.job_count().unwrap(), 10_000);
    assert_eq!(
        writer
            .call(|_| Ok(CONTENT_VALIDATIONS.with(std::cell::Cell::get)))
            .unwrap(),
        1
    );
    let before = CONTENT_VALIDATIONS.with(std::cell::Cell::get);
    for count in [1, 2, 8] {
        let started = Instant::now();
        let mut readers: Vec<_> = (0..count)
            .map(|_| Reader::open(&context).unwrap())
            .collect();
        for reader in &mut readers {
            assert!(matches!(
                reader
                    .query(
                        Query::Status(10_000),
                        &Budget::new(Instant::now() + Duration::from_secs(1))
                    )
                    .unwrap(),
                Snapshot::Status(Some(_))
            ));
        }
        eprintln!(
            "READ_STARTUP jobs=10000 files=2560000 readers={count} writer_validation={validation:?} reader_open_and_smoke={:?}",
            started.elapsed()
        );
    }
    assert_eq!(CONTENT_VALIDATIONS.with(std::cell::Cell::get), before);
    assert_eq!(
        writer
            .call(|_| Ok(CONTENT_VALIDATIONS.with(std::cell::Cell::get)))
            .unwrap(),
        1
    );
    drop(writer);
    let started = Instant::now();
    let mut visited = 0;
    let inspection = StateInspection::open_current_with(f.db(), |_, _, _, _| {
        visited += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(visited, 10_000);
    eprintln!(
        "READ_PREFLIGHT jobs=10000 files=2560000 typed_inspection={:?} scope=store-only-not-full-daemon",
        started.elapsed()
    );
    drop(inspection);
    {
        let connection = Connection::open(f.db()).unwrap();
        connection
            .execute("UPDATE jobs SET file_count=255 WHERE job_id=10000", [])
            .unwrap();
    }
    assert!(
        Store::open(f.db()).is_err(),
        "last retained job must still receive full writer validation"
    );
    assert!(StateInspection::open_current_with(f.db(), |_, _, _, _| Ok(())).is_err());
    {
        let c = Connection::open(f.db()).unwrap();
        c.execute("UPDATE jobs SET file_count=256 WHERE job_id=10000", [])
            .unwrap();
        c.execute(
            "UPDATE claims SET source_identity='invalid' WHERE job_id=10000 AND file_index=255",
            [],
        )
        .unwrap();
    }
    assert!(
        Store::open(f.db()).is_err(),
        "typed corruption in the last file must still refuse"
    );
    assert!(StateInspection::open_current_with(f.db(), |_, _, _, _| Ok(())).is_err());
}

#[test]
fn ready_replay_hints_are_bounded_writer_reads_not_acceptance_or_receipts() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let request = input("hint", "one", "data");
    let hint = |submission: Submission| {
        let (send, recv) = mpsc::sync_channel(1);
        assert!(store.try_ready_replay_hint(submission, move |ready| {
            let _ = send.try_send(ready);
        }));
        recv.recv_timeout(Duration::from_secs(5)).unwrap()
    };
    assert!(!hint(request.clone()));
    assert_eq!(store.job_count().unwrap(), 0, "a hint cannot accept a job");
    let mut accepted = store.accept(&request, &context()).unwrap();
    assert!(!hint(request.clone()));
    for index in 0..2 {
        // Legacy claims must match any declared size (telemetry is u64::MAX).
        let size = accepted.recording.submission().files()[index]
            .expected_size()
            .unwrap_or(3);
        let intent = intent_for(&accepted, index, size);
        store.begin_claim(&intent).unwrap();
        accepted = store.finish_claim(&intent).unwrap();
    }
    assert_eq!(accepted.recording.handoff(), Handoff::Ready202);
    assert!(hint(request));
    assert!(!hint(input("hint", "one", "changed")));
    assert_eq!(store.job_count().unwrap(), 1);
}

#[test]
fn queued_hint_permits_survive_caller_abandonment_until_writer_completion() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let (reached, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    store
        .commands
        .send(Command::Run(Box::new(move |_| {
            let _ = reached.send(());
            let _ = wait.recv();
            None
        })))
        .unwrap();
    struct Release(Option<mpsc::SyncSender<()>>);
    impl Drop for Release {
        fn drop(&mut self) {
            if let Some(s) = self.0.take() {
                let _ = s.send(());
            }
        }
    }
    let release = Release(Some(release));
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..replay_hint::LIMIT {
        assert!(store.try_ready_replay_hint(input("hint", "missing", "data"), |_| ()));
    }
    assert!(!store.try_ready_replay_hint(input("hint", "missing", "data"), |_| ()));
    drop(release);
    store.job_count().unwrap(); // FIFO barrier after all hint callbacks complete.
    let (send, recv) = mpsc::sync_channel(1);
    assert!(
        store.try_ready_replay_hint(input("hint", "missing", "data"), move |r| {
            let _ = send.try_send(r);
        })
    );
    assert!(!recv.recv_timeout(Duration::from_secs(5)).unwrap());
}

#[test]
fn cancellation_settlement_retries_busy_then_recovers_without_repeating_effects() {
    let f = Fixture::new();
    let store = Store::open(f.db()).unwrap();
    let job = store
        .accept(&input("a", "busy-cancel", "data"), &context())
        .unwrap();
    assert_eq!(
        store.admin_cancel(job.job_id, "test-admin", 1).unwrap(),
        CancelOutcome::Accepted
    );
    let blocker = Connection::open(f.db()).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut busy = 0;
    let changed = retry_pre_effect(
        &std::sync::atomic::AtomicBool::new(false),
        Duration::from_secs(5),
        || store.settle_cancellations(2, || false, |_| false),
        |error| {
            assert!(error.is_busy_or_locked());
            busy += 1;
            // The first real writer timeout is required before releasing it.
            blocker.execute_batch("ROLLBACK").unwrap();
        },
    )
    .unwrap();
    assert_eq!(busy, 1);
    assert_eq!(changed, 1);
    assert_eq!(
        store
            .status(job.job_id)
            .unwrap()
            .unwrap()
            .cancellation
            .unwrap()
            .state,
        CancelState::Cancelled
    );
    assert_eq!(
        store.settle_cancellations(3, || false, |_| false).unwrap(),
        0
    );
}

mod allocation_recovery;
mod allocations;
mod claim_allocations;
mod custody_cleanup;
mod custody_facts;
mod custody_foundation;
mod custody_review;
mod destination_allocations;
mod migration_wal;
mod retry_discovery;
mod writer_scheduling;

mod retained_cost;
