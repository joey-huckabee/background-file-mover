//! Drive the real SQLite-owner thread, with its regular admission lane full.
use super::*;
use std::sync::mpsc;
use std::time::Duration;

fn record(db: &mut Database, label: &str, events: &mpsc::Sender<String>) {
    // Real autocommit writes, using the fixture's ordinary SQLite flags.
    db.connection
        .execute("INSERT INTO writer_fairness VALUES(?1)", [label])
        .unwrap();
    events.send(label.to_owned()).unwrap();
}
fn enqueue_claim(store: Arc<Store>, index: usize, events: mpsc::Sender<String>) {
    let next = store.clone();
    store
        .commands
        .send_in(
            Command::Run(Box::new(move |db| {
                record(db, &format!("claim-{index}"), &events);
                if index < 3 {
                    // Test-only replenishment before the owner can dequeue
                    // again: prove ordinary commits progress under contention.
                    enqueue_claim(next, index + 1, events);
                }
                None
            })),
            true,
        )
        .unwrap();
}
#[test]
fn actual_writer_bounds_claim_wait_and_services_regular_commits_between_claims() {
    let f = Fixture::new();
    let store = Arc::new(Store::open(f.db()).unwrap());
    store
        .call(|db| {
            db.connection
                .execute_batch("CREATE TABLE writer_fairness(label TEXT NOT NULL)")?;
            Ok(())
        })
        .unwrap();
    let (started, running) = mpsc::sync_channel(0);
    let (release, blocked) = mpsc::sync_channel(0);
    store
        .commands
        .send_in(
            Command::Run(Box::new(move |_| {
                started.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(30)).unwrap();
                None
            })),
            false,
        )
        .unwrap();
    running.recv_timeout(Duration::from_secs(30)).unwrap();
    let (events, observed) = mpsc::channel();
    for index in 0..writer_queue::REGULAR_CAPACITY {
        let events = events.clone();
        store
            .commands
            .send_in(
                Command::Run(Box::new(move |db| {
                    record(db, &format!("regular-{index}"), &events);
                    None
                })),
                false,
            )
            .unwrap();
    }
    // A replay hint still refuses nonblockingly when its ordinary lane is full;
    // it cannot consume the reserved source-claim slot.
    assert!(!store.try_ready_replay_hint(input("fair", "missing", "data"), |_| ()));
    let (queued, admitted) = mpsc::channel();
    *store.commands.claim_observer.lock().unwrap() = Some(queued);
    let claims = store.clone();
    let events = events.clone();
    let claim = std::thread::spawn(move || {
        // Exercise the public scope and Store::call, not just lane selection.
        let _turn = claims.claim_turn();
        let next = claims.clone();
        claims
            .call(move |db| {
                record(db, "claim-0", &events);
                enqueue_claim(next, 1, events);
                Ok(())
            })
            .unwrap();
    });
    admitted
        .recv_timeout(Duration::from_secs(30))
        .expect("full regular lane blocked claim admission");
    release.send(()).unwrap();
    let actual = (0..writer_queue::REGULAR_CAPACITY + 4)
        .map(|_| observed.recv_timeout(Duration::from_secs(30)).unwrap())
        .collect::<Vec<_>>();
    claim.join().unwrap();
    let mut expected = Vec::new();
    for index in 0..4 {
        expected.push(format!("claim-{index}"));
        expected.push(format!("regular-{index}"));
    }
    expected.extend((4..writer_queue::REGULAR_CAPACITY).map(|i| format!("regular-{i}")));
    assert_eq!(actual, expected);
    // The same order must be committed, not merely reported before SQL ran.
    let committed = store
        .call(|db| {
            Ok(db
                .connection
                .prepare("SELECT label FROM writer_fairness ORDER BY rowid")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?)
        })
        .unwrap();
    assert_eq!(committed, expected);
}
