//! Opt-in observations only. No timing assertion or product optimization.
use super::*;
use std::{
    sync::atomic::{AtomicBool, AtomicUsize},
    time::{Duration, Instant},
};

struct StopOnDrop<'a>(&'a AtomicBool);
impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
fn percentile(values: &mut [Duration], percent: usize) -> Duration {
    assert!(!values.is_empty() && (1..=100).contains(&percent));
    values.sort_unstable();
    values[(values.len() * percent).div_ceil(100) - 1]
}
fn selected_rows() -> Vec<usize> {
    match std::env::var("FILE_MOVER_TEST_RETAINED_ROWS") {
        Ok(value) => {
            let rows: usize = value.parse().expect("retained rows must be an integer");
            assert!([0, 16_384, 2_560_000].contains(&rows));
            vec![rows]
        }
        Err(std::env::VarError::NotPresent) => vec![0, 16_384, 2_560_000],
        Err(error) => panic!("retained rows: {error}"),
    }
}

#[test]
fn retained_cost_percentiles_use_nearest_rank() {
    let mut values: Vec<_> = (1..=31).map(Duration::from_millis).collect();
    assert_eq!(percentile(&mut values, 50), Duration::from_millis(16));
    assert_eq!(percentile(&mut values, 99), Duration::from_millis(31));
}

#[test]
#[ignore = "retained-byte owner/claim benchmark; run explicitly, alone, with gate SQLite flags"]
fn retained_bytes_owner_and_claim_progress_benchmark() {
    for rows in selected_rows() {
        let f = Fixture::new();
        if rows > 0 {
            populate_settled_claim_history(&f, (rows / 256) as i64, 256);
        }
        let store = Store::open(f.db()).unwrap();
        let actual = store
            .call(|db| {
                Ok(db
                    .connection
                    .query_row("SELECT count(*) FROM claims", [], |r| r.get::<_, i64>(0))?)
            })
            .unwrap();
        assert_eq!(usize::try_from(actual).unwrap(), rows);
        for destination in [false, true] {
            let mut holds = Vec::new();
            for _ in 0..31 {
                holds.push(
                    store
                        .call(move |db| {
                            let began = Instant::now();
                            check_retained_bytes(&db.connection, 7, u64::MAX, destination, 0)?;
                            Ok(began.elapsed())
                        })
                        .unwrap(),
                );
            }
            let p50 = percentile(&mut holds, 50).as_micros();
            let p99 = percentile(&mut holds, 99).as_micros();
            eprintln!(
                "RETAINED_OWNER source_rows={rows} destination_rows=0 destination={destination} \
                 samples=31 owner_hold_p50_us={p50} owner_hold_p99_us={p99}"
            );
        }
        store.configure_limits(20_000, u64::MAX).unwrap();
        let submission = Submission::new(
            "bench",
            "new-job",
            "/mnt/recordings/current",
            (0..256)
                .map(|index| FileSpec::new(format!("new-{index:03}"), None).unwrap())
                .collect(),
        )
        .unwrap();
        let accepted = store.accept(&submission, &context()).unwrap();
        let stop = AtomicBool::new(false);
        let commits = AtomicUsize::new(0);
        let (started, ready) = std::sync::mpsc::sync_channel(0);
        std::thread::scope(|threads| {
            let _stop_on_unwind = StopOnDrop(&stop);
            let probe = threads.spawn(|| {
                started.send(()).unwrap();
                while !stop.load(Ordering::Acquire) {
                    // Exactly one committed transaction per successful call. This
                    // is NOT total_changes/change-listener or all runtime commits.
                    store
                        .call(|db| {
                            let tx = db.connection.transaction()?;
                            tx.execute(
                                "INSERT INTO metadata VALUES('retained_bench','1') \
                                 ON CONFLICT(key) DO UPDATE SET value=CAST(value AS INTEGER)+1",
                                [],
                            )?;
                            tx.commit()?;
                            Ok(())
                        })
                        .unwrap();
                    commits.fetch_add(1, Ordering::AcqRel);
                }
            });
            ready.recv().unwrap();
            let clock = Instant::now();
            let mut gaps = Vec::new();
            let mut previous = commits.load(Ordering::Acquire);
            {
                let _lane = store.claim_turn();
                for index in 0..256 {
                    let intent = intent_for(&accepted, index, 7);
                    store.begin_claim(&intent).unwrap();
                    store.finish_claim(&intent).unwrap();
                    let current = commits.load(Ordering::Acquire);
                    gaps.push(current - previous);
                    previous = current;
                }
            }
            let elapsed = clock.elapsed();
            stop.store(true, Ordering::Release);
            probe.join().unwrap();
            gaps.sort_unstable();
            eprintln!(
                "RETAINED_CLAIM source_rows={rows} files=256 claim_wall_ms={} \
                 probe_commits={} probe_commits_between_claims_p50={} \
                 probe_commits_between_claims_p99={} filesystem_effects=false",
                elapsed.as_millis(),
                commits.load(Ordering::Acquire),
                gaps[127],
                gaps[253]
            );
        });
    }
}
