//! Discovery equivalence, actual writer queue ordering and an opt-in scale benchmark.
use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

// Exact pre-fix algorithm retained ONLY as a test oracle / benchmark baseline.
fn legacy_in(db: &Database) -> Result<Vec<(i64, u32)>> {
    let ids = {
        let mut statement = db
            .connection
            .prepare("SELECT job_id FROM missing UNION SELECT job_id FROM claims ORDER BY 1")?;
        let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    let mut out = Vec::new();
    for id in ids {
        if let Some(job) = load(&db.connection, id)?
            && job.recording.handoff() != Handoff::Ready202
        {
            out.push((id, missing_resets::epoch(&db.connection, id)?));
        }
    }
    Ok(out)
}

fn job(store: &Store, label: &str) -> Accepted {
    let (submission, context) = request(label);
    store.accept(&submission, &context).unwrap()
}
fn request(label: &str) -> (Submission, AcceptanceContext) {
    let mut context = context();
    context.source_relative_directory = label.into();
    (
        Submission::new(
            "g",
            label,
            format!("/mnt/recordings/{label}"),
            vec![
                FileSpec::new("first", None).unwrap(),
                FileSpec::new("second", None).unwrap(),
            ],
        )
        .unwrap(),
        context,
    )
}
fn equivalent(store: &Store) -> Vec<(i64, u32)> {
    let old = store.call(|db| legacy_in(db)).unwrap();
    let new = store.missing_retry_jobs().unwrap();
    assert_eq!(new, old);
    new
}
fn loads(store: &Store) -> usize {
    store
        .call(|_| Ok(JOB_LOADS.with(std::cell::Cell::get)))
        .unwrap()
}

#[test]
fn sql_discovery_matches_old_missing_partial_intent_block_reset_and_cancellation_cases() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let untouched = job(&s, "accepted-only");
    let absent = job(&s, "first-absence");
    s.note_missing(absent.job_id, 0, 100).unwrap();
    let partial = job(&s, "partial-without-missing-row");
    let intent = intent_for(&partial, 0, 7);
    s.begin_claim(&intent).unwrap();
    s.finish_claim(&intent).unwrap();
    let uncertain = job(&s, "unfinished-intent");
    s.begin_claim(&intent_for(&uncertain, 0, 7)).unwrap();
    let blocked = job(&s, "blocked-with-uncertain-intent");
    s.note_missing(blocked.job_id, 1, 100).unwrap();
    s.begin_claim(&intent_for(&blocked, 0, 7)).unwrap();
    assert!(s.claim_blocked(blocked.job_id, 401).unwrap());
    let reset = job(&s, "reviewed-reset");
    s.note_missing(reset.job_id, 0, 100).unwrap();
    let mut reset_input = reset_request(0);
    reset_input.file_index = 0;
    s.reset_missing(reset.job_id, &reset_input, 401).unwrap();
    let mut uuid_context = context();
    uuid_context.source_relative_directory = "uuid-missing".into();
    let uuid = s
        .accept(
            &Submission::from_producer(
                ProducerRequest::new(
                    "g".into(),
                    RecordingId::from_bytes([42; 16]),
                    "/mnt/recordings/uuid-missing".into(),
                    vec!["first".into(), "second".into()],
                    None,
                )
                .unwrap(),
            ),
            &uuid_context,
        )
        .unwrap();
    s.note_missing(uuid.job_id, 0, 100).unwrap();
    let cancelling = job(&s, "cancel-pending-recovery");
    s.begin_claim(&intent_for(&cancelling, 0, 7)).unwrap();
    s.admin_cancel(cancelling.job_id, "test", 100).unwrap();
    let cancelled = job(&s, "cancelled-partial");
    let receipt = intent_for(&cancelled, 0, 7);
    s.begin_claim(&receipt).unwrap();
    s.finish_claim(&receipt).unwrap();
    s.admin_cancel(cancelled.job_id, "test", 100).unwrap();
    s.settle_cancellations(200, || false, |_| false).unwrap();
    assert_eq!(
        s.status(cancelling.job_id)
            .unwrap()
            .unwrap()
            .cancellation
            .unwrap()
            .state,
        CancelState::Pending
    );
    assert_eq!(
        s.status(cancelled.job_id)
            .unwrap()
            .unwrap()
            .cancellation
            .unwrap()
            .state,
        CancelState::Cancelled
    );
    let ready = job(&s, "all-receipts");
    for index in 0..2 {
        let intent = intent_for(&ready, index, 7);
        s.begin_claim(&intent).unwrap();
        s.finish_claim(&intent).unwrap();
    }
    s.admin_cancel(ready.job_id, "test", 201).unwrap();
    s.settle_cancellations(202, || false, |_| false).unwrap();
    let found = equivalent(&s);
    assert_eq!(
        found,
        vec![
            (absent.job_id, 0),
            (partial.job_id, 0),
            (uncertain.job_id, 0),
            (blocked.job_id, 0),
            (reset.job_id, 1),
            (uuid.job_id, 0),
            (cancelling.job_id, 0),
            (cancelled.job_id, 0)
        ]
    );
    assert!(
        !found
            .iter()
            .any(|(id, _)| *id == untouched.job_id || *id == ready.job_id)
    );
    // SQL filtering is only discovery, never permission for a new claim.
    assert!(!s.claim_admissible(blocked.job_id, || 402).unwrap());
    assert!(!s.claim_admissible(cancelling.job_id, || 402).unwrap());
    assert!(!s.claim_admissible(cancelled.job_id, || 402).unwrap());
    drop(s);
    let s = Store::open(f.db()).unwrap();
    assert_eq!(equivalent(&s), found, "same recovery set after restart");
}

#[test]
fn uncertain_last_receipt_stays_discoverable_until_receipt_and_reservations_commit_together() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let j = job(&s, "last-receipt");
    let first = intent_for(&j, 0, 7);
    let last = intent_for(&j, 1, 7);
    s.begin_claim(&first).unwrap();
    s.finish_claim(&first).unwrap();
    s.begin_claim(&last).unwrap();
    s.admin_cancel(j.job_id, "test", 100).unwrap();
    s.call(|db| {
        db.connection.execute_batch("CREATE TRIGGER refuse_release BEFORE DELETE ON reservations BEGIN SELECT RAISE(ABORT,'test'); END;")?;
        Ok(())
    }).unwrap();
    assert!(s.finish_claim(&last).is_err());
    assert_eq!(equivalent(&s), vec![(j.job_id, 0)]);
    assert_eq!(
        s.claim_intent(j.job_id, 1).unwrap(),
        Some((last.clone(), false))
    );
    assert_eq!(s.settle_cancellations(101, || false, |_| false).unwrap(), 0);
    s.call(|db| {
        db.connection.execute_batch("DROP TRIGGER refuse_release")?;
        Ok(())
    })
    .unwrap();
    // Receipt reconciliation remains allowed despite the pending cancellation.
    s.finish_claim(&last).unwrap();
    assert!(equivalent(&s).is_empty());
    assert_eq!(s.settle_cancellations(102, || false, |_| false).unwrap(), 1);
}

#[test]
fn settled_history_uses_zero_typed_loads_and_bounded_header_pages() {
    let f = Fixture::new();
    populate_settled_claim_history(&f, 70, 2);
    let s = Store::open(f.db()).unwrap();
    let before = loads(&s);
    let mut cursors = Vec::new();
    assert!(
        s.missing_retry_jobs_with_page_hook(|last| cursors.push(last))
            .unwrap()
            .is_empty()
    );
    assert_eq!(cursors, vec![32, 64, 70]);
    assert_eq!(
        loads(&s),
        before,
        "completed claims must never be reconstructed during discovery"
    );
}

fn owner_commands(s: &Store) -> usize {
    s.call(|_| Ok(OWNER_COMMANDS.with(std::cell::Cell::get)))
        .unwrap()
}

#[test]
fn one_page_discovery_matches_main_single_owner_round_trip_and_exact_pages_need_no_empty_call() {
    for jobs in [0, 29, 32, 33, 64, 70] {
        let f = Fixture::new();
        if jobs != 0 {
            populate_settled_claim_history(&f, jobs, 2);
        }
        let s = Store::open(f.db()).unwrap();
        let before = owner_commands(&s);
        assert!(s.missing_retry_jobs().unwrap().is_empty());
        // The measurement query itself is an owner command; no other clients
        // use this Store. This counts the ACTUAL production dispatch path.
        let calls = owner_commands(&s) - before - 1;
        let expected = (jobs as usize).div_ceil(32).max(1);
        assert_eq!(
            calls, expected,
            "jobs={jobs}: extra owner round trips admit unrelated writes"
        );
    }
}

#[test]
fn reservation_screen_uses_job_file_primary_key_not_a_ledger_scan() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let pending = job(&s, "query-plan");
    let plan = s
        .call(move |db| {
            let mut statement = db.connection.prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                missing_retry::DISCOVERY_CANDIDATE,
            ))?;
            let descriptions = statement
                .query_map([pending.job_id], |row| row.get::<_, String>(3))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(descriptions)
        })
        .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("SEARCH r") && line.contains("job_id=? AND file_index=?")),
        "{plan:?}"
    );
    assert!(!plan.iter().any(|line| line.contains("SCAN r")), "{plan:?}");
}

#[test]
fn reservation_screen_handles_source_directory_equal_to_the_root() {
    let f = Fixture::new();
    let s = Store::open(f.db()).unwrap();
    let mut root_context = context();
    root_context.source_relative_directory.clear();
    let input = Submission::new(
        "g",
        "at-root",
        "/mnt/recordings",
        vec![
            FileSpec::new("root-first", None).unwrap(),
            FileSpec::new("root-second", None).unwrap(),
        ],
    )
    .unwrap();
    let j = s.accept(&input, &root_context).unwrap();
    let intent = intent_for(&j, 0, 7);
    s.begin_claim(&intent).unwrap();
    assert_eq!(equivalent(&s), vec![(j.job_id, 0)]);
    s.finish_claim(&intent).unwrap();
    assert_eq!(equivalent(&s), vec![(j.job_id, 0)]);
}

// Enqueue a complete command directly so the test knows it is already behind
// the paused owner command. No scheduler sleeps or second SQLite writer.
type Timed<T> = mpsc::Receiver<(Instant, Result<T>)>;

fn queued_scope(s: &Store) -> Timed<(String, i64)> {
    let (tx, rx) = mpsc::sync_channel(1);
    s.commands
        .send(Command::Run(Box::new(move |db| {
            let answer = (|| {
                let instance: String = db.connection.query_row(
                    "SELECT value FROM metadata WHERE key='instance_id'",
                    [],
                    |r| r.get(0),
                )?;
                let high: i64 = db.connection.query_row(
                    "SELECT seq FROM sqlite_sequence WHERE name='jobs'",
                    [],
                    |r| r.get(0),
                )?;
                Ok((instance, high))
            })();
            let complete: Completion = Box::new(move || {
                tx.send((Instant::now(), answer)).unwrap();
            });
            Some(complete)
        })))
        .unwrap();
    rx
}
fn queued_accept(s: &Store, label: &str) -> Timed<Accepted> {
    let (submission, context) = request(label);
    let (tx, rx) = mpsc::sync_channel(1);
    s.commands
        .send(Command::Run(Box::new(move |db| {
            let answer = db.accept(&submission, &context);
            let complete: Completion = Box::new(move || {
                tx.send((Instant::now(), answer)).unwrap();
            });
            Some(complete)
        })))
        .unwrap();
    rx
}
fn pause_next_page(s: &Store) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (reached, at_page) = mpsc::sync_channel(1);
    let (resume, go) = mpsc::sync_channel(1);
    s.call(move |_| {
        missing_retry::PAGE_PAUSE.with(|hook| *hook.borrow_mut() = Some((reached, go)));
        Ok(())
    })
    .unwrap();
    (at_page, resume)
}

#[test]
fn queued_scope_and_accept_run_before_second_discovery_page_and_new_jobs_wait_next_round() {
    let f = Fixture::new();
    populate_settled_claim_history(&f, 70, 2);
    let s = Store::open(f.db()).unwrap();
    let (at_page, resume) = pause_next_page(&s);
    std::thread::scope(|threads| {
        let (page_tx, page_rx) = mpsc::sync_channel(1);
        let (next_tx, next_rx) = mpsc::sync_channel(1);
        let store = &s;
        let work = threads.spawn(move || {
            store.missing_retry_jobs_with_page_hook(|last| {
                if last == 32 {
                    page_tx.send(()).unwrap();
                    next_rx.recv_timeout(Duration::from_secs(30)).unwrap();
                }
            })
        });
        at_page.recv_timeout(Duration::from_secs(30)).unwrap();
        let scope = queued_scope(&s);
        let accepted = queued_accept(&s, "appended-during-round");
        resume.send(()).unwrap();
        page_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(
            scope
                .recv_timeout(Duration::from_secs(30))
                .unwrap()
                .1
                .unwrap()
                .1,
            70
        );
        let added = accepted
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .1
            .unwrap();
        assert_eq!(added.job_id, 71);
        // A missing job above the captured high-water enters the NEXT round.
        s.note_missing(added.job_id, 0, 100).unwrap();
        // Also clear a not-yet-visited settled job: the page cursor tolerates holes.
        s.admin_cancel(60, "test", 100).unwrap();
        s.settle_cancellations(101, || false, |_| false).unwrap();
        assert_eq!(s.admin_clear(60, |_| false).unwrap(), ClearOutcome::Cleared);
        next_tx.send(()).unwrap();
        assert!(work.join().unwrap().unwrap().is_empty());
        assert_eq!(equivalent(&s), vec![(added.job_id, 0)]);
    });
}

#[test]
#[ignore = "10K256 discovery/queued-command benchmark; run explicitly with --ignored --nocapture"]
fn retry_discovery_ten_thousand_settled_jobs_benchmark() {
    let f = Fixture::new();
    let built = Instant::now();
    populate_settled_claim_history(&f, 10_000, 256);
    // Same settled cancellation shape as the manager fixture; no live writer.
    {
        let c = Connection::open(f.db()).unwrap();
        c.execute(
            "INSERT INTO cancellations SELECT job_id,'Cancelled','fixture',1,1 FROM jobs",
            [],
        )
        .unwrap();
    }
    let build = built.elapsed();
    let opening = Instant::now();
    let s = Store::open(f.db()).unwrap();
    eprintln!(
        "RETRY_DISCOVERY_SETUP jobs=10000 files=2560000 build={build:?} writer_validation={:?}",
        opening.elapsed()
    );
    for legacy in [true, false] {
        let before = loads(&s);
        let (reached, at_page) = mpsc::sync_channel(1);
        let (resume, go) = mpsc::sync_channel(1);
        let (done, finished) = mpsc::sync_channel(1);
        std::thread::scope(|threads| {
            let worker = if legacy {
                s.commands
                    .send(Command::Run(Box::new(move |db| {
                        reached.send(()).unwrap();
                        go.recv_timeout(Duration::from_secs(30)).unwrap();
                        let answer = legacy_in(db);
                        let complete: Completion = Box::new(move || {
                            done.send((Instant::now(), answer)).unwrap();
                        });
                        Some(complete)
                    })))
                    .unwrap();
                None
            } else {
                s.call(move |_| {
                    missing_retry::PAGE_PAUSE.with(|hook| *hook.borrow_mut() = Some((reached, go)));
                    Ok(())
                })
                .unwrap();
                let store = &s;
                Some(threads.spawn(move || {
                    let answer = store.missing_retry_jobs();
                    done.send((Instant::now(), answer)).unwrap();
                }))
            };
            at_page.recv_timeout(Duration::from_secs(30)).unwrap();
            let scope = queued_scope(&s);
            let accepted = queued_accept(
                &s,
                if legacy {
                    "bench-before"
                } else {
                    "bench-after"
                },
            );
            // Both requests are queued before release; exclude the rendezvous.
            let released = Instant::now();
            resume.send(()).unwrap();
            let (ended, answer) = finished.recv_timeout(Duration::from_secs(1200)).unwrap();
            assert!(answer.unwrap().is_empty());
            let (scope_at, scope_answer) = scope.recv_timeout(Duration::from_secs(1200)).unwrap();
            scope_answer.unwrap();
            let (accept_at, accept_answer) =
                accepted.recv_timeout(Duration::from_secs(1200)).unwrap();
            accept_answer.unwrap();
            if let Some(worker) = worker {
                worker.join().unwrap();
            }
            let typed_loads = loads(&s) - before;
            if legacy {
                assert!(scope_at >= ended && accept_at >= scope_at);
            } else {
                assert!(
                    scope_at < ended && accept_at < ended,
                    "queued commands must interleave before discovery ends"
                );
                assert_eq!(typed_loads, 0);
            }
            eprintln!(
                "RETRY_DISCOVERY mode={} jobs=10000 files=2560000 discovery={:?} scope_queued_latency={:?} accept_queued_latency={:?} typed_loads={} scope_over_2s={} accept_over_10s={} scope=store-only-queue-not-HTTP",
                if legacy {
                    "before-exact-old-algorithm"
                } else {
                    "after-paged-filtered"
                },
                ended.duration_since(released),
                scope_at.duration_since(released),
                accept_at.duration_since(released),
                typed_loads,
                scope_at.duration_since(released) > Duration::from_secs(2),
                accept_at.duration_since(released) > Duration::from_secs(10)
            );
        });
    }
}
