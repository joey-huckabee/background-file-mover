use super::*;
use std::sync::{Barrier, Mutex, atomic::AtomicUsize};

fn enqueue(queue: &mut Queue<&'static str>, name: &'static str, now: Instant) -> Ticket {
    queue
        .enqueue(name, now, now + Duration::from_secs(10))
        .unwrap()
}
fn run(queue: &mut Queue<&'static str>, now: Instant) -> &'static str {
    let dispatch = queue.take(now);
    assert!(dispatch.expired.is_empty());
    let started = dispatch.started.expect("queued work must start");
    assert_eq!(started.ticket.phase(), Phase::Started);
    assert!(queue.finish(&started.ticket));
    assert_eq!(started.ticket.phase(), Phase::Finished);
    started.payload
}

#[test]
fn normal_fifo_and_one_active_plus_five_waiting() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let a = enqueue(&mut queue, "a", now);
    let active = queue.take(now).started.unwrap();
    assert_eq!(active.payload, "a");
    for name in ["b", "c", "d", "e", "f"] {
        enqueue(&mut queue, name, now);
    }
    assert_eq!(queue.waiting(), WAITING);
    assert!(matches!(
        queue.enqueue("overflow", now, a.deadline()),
        Err(EnqueueError::Full("overflow"))
    ));
    assert!(
        queue.take(now).started.is_none(),
        "a second producer must not run"
    );
    assert!(queue.finish(&active.ticket));
    let seen: Vec<_> = (0..WAITING).map(|_| run(&mut queue, now)).collect();
    assert_eq!(seen, ["b", "c", "d", "e", "f"]);
    assert!(queue.take(now).started.is_none());
}

#[test]
fn one_replay_credit_then_oldest_normal_even_under_replay_flood() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let n1 = enqueue(&mut queue, "new-1", now);
    enqueue(&mut queue, "new-2", now);
    let r1 = enqueue(&mut queue, "replay-1", now);
    let r2 = enqueue(&mut queue, "replay-2", now);
    let r3 = enqueue(&mut queue, "replay-3", now);
    for ticket in [&r1, &r2, &r3] {
        assert!(queue.mark_ready_replay(ticket, now));
    }
    assert_eq!(run(&mut queue, now), "replay-1");
    assert_eq!(n1.phase(), Phase::Queued);
    let r4 = enqueue(&mut queue, "replay-4", now);
    assert!(queue.mark_ready_replay(&r4, now));
    let order: Vec<_> = (0..5).map(|_| run(&mut queue, now)).collect();
    assert_eq!(
        order,
        ["new-1", "replay-2", "new-2", "replay-3", "replay-4"]
    );
}

#[test]
fn late_hints_preserve_enqueue_order_within_replay_class() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let first = enqueue(&mut queue, "older", now);
    let second = enqueue(&mut queue, "younger", now);
    assert!(first.sequence() < second.sequence());
    assert!(queue.mark_ready_replay(&second, now));
    assert!(queue.mark_ready_replay(&first, now));
    assert_eq!(run(&mut queue, now), "older");
    assert_eq!(run(&mut queue, now), "younger");
}

#[test]
fn normal_dispatches_do_not_accumulate_replay_credit() {
    let now = Instant::now();
    let mut queue = Queue::new();
    for _ in 0..10 {
        enqueue(&mut queue, "normal", now);
        assert_eq!(run(&mut queue, now), "normal");
    }
    enqueue(&mut queue, "waiting-normal", now);
    for name in ["replay-a", "replay-b", "replay-c"] {
        let ticket = enqueue(&mut queue, name, now);
        assert!(queue.mark_ready_replay(&ticket, now));
    }
    assert_eq!(run(&mut queue, now), "replay-a");
    assert_eq!(run(&mut queue, now), "waiting-normal");
}

#[test]
fn replay_only_dispatch_does_not_refill_credit_when_normal_arrives() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let replay = enqueue(&mut queue, "replay-only", now);
    assert!(queue.mark_ready_replay(&replay, now));
    assert_eq!(run(&mut queue, now), "replay-only");
    enqueue(&mut queue, "normal", now);
    let replay = enqueue(&mut queue, "later-replay", now);
    assert!(queue.mark_ready_replay(&replay, now));
    assert_eq!(run(&mut queue, now), "normal");
    assert_eq!(run(&mut queue, now), "later-replay");
}

#[test]
fn cancellation_and_expiry_do_not_replenish_spent_credit() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let replay = enqueue(&mut queue, "spend-credit", now);
    assert!(queue.mark_ready_replay(&replay, now));
    assert_eq!(run(&mut queue, now), "spend-credit");
    let cancel = enqueue(&mut queue, "cancelled-normal", now);
    assert_eq!(queue.cancel(&cancel), Some("cancelled-normal"));
    let expires = queue
        .enqueue("expired-normal", now, now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        queue.expire(now + Duration::from_secs(1)),
        ["expired-normal"]
    );
    assert_eq!(expires.phase(), Phase::Expired);
    let later = now + Duration::from_secs(1);
    enqueue(&mut queue, "normal", later);
    let replay = enqueue(&mut queue, "replay", later);
    assert!(queue.mark_ready_replay(&replay, later));
    assert_eq!(run(&mut queue, later), "normal");
    assert_eq!(run(&mut queue, later), "replay");
}

#[test]
fn expiry_uses_original_deadline_and_never_runs_retired_work() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let a = enqueue(&mut queue, "eight-seconds", now);
    let b = queue
        .enqueue("short-request", now, now + Duration::from_secs(2))
        .unwrap();
    assert_eq!(a.deadline(), now + QUEUE_WAIT);
    assert_eq!(b.deadline(), now + Duration::from_secs(2));
    assert!(
        queue
            .expire(now + Duration::from_secs(2) - Duration::from_nanos(1))
            .is_empty()
    );
    assert_eq!(
        queue.expire(now + Duration::from_secs(2)),
        ["short-request"]
    );
    assert!(!queue.mark_ready_replay(&b, now));
    assert_eq!(b.phase(), Phase::Expired);
    let dispatch = queue.take(now + QUEUE_WAIT);
    assert_eq!(dispatch.expired, ["eight-seconds"]);
    assert!(dispatch.started.is_none());
    assert_eq!(a.phase(), Phase::Expired);
    assert!(queue.take(now + Duration::from_secs(20)).started.is_none());
    assert!(matches!(
        queue.enqueue("already-expired", now, now),
        Err(EnqueueError::Expired("already-expired"))
    ));
}

#[test]
fn source_space_deferral_requeues_at_tail_without_extending_request_deadline() {
    let now = Instant::now();
    let original_until = now + Duration::from_secs(10);
    let mut queue = Queue::new();
    let original = queue.enqueue("probe", now, original_until).unwrap();
    let active = queue.take(now).started.unwrap();
    enqueue(&mut queue, "other", now);
    assert!(queue.finish(&active.ticket));
    let again = queue
        .enqueue("probe-again", now + Duration::from_secs(7), original_until)
        .unwrap();
    assert!(again.sequence() > original.sequence());
    assert_eq!(again.deadline(), original_until);
    assert_eq!(run(&mut queue, now + Duration::from_secs(7)), "other");
    assert_eq!(queue.expire(original_until), ["probe-again"]);
    assert!(!queue.mark_ready_replay(&again, original_until));
}

#[test]
fn cancellation_wins_before_take_but_never_cancels_started_processing() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let cancelled = enqueue(&mut queue, "cancel-first", now);
    assert_eq!(queue.cancel(&cancelled), Some("cancel-first"));
    assert_eq!(cancelled.phase(), Phase::Cancelled);
    assert!(!queue.mark_ready_replay(&cancelled, now));
    let started = enqueue(&mut queue, "start-first", now);
    let work = queue.take(now).started.unwrap();
    assert!(queue.cancel(&started).is_none());
    assert!(!queue.mark_ready_replay(&started, now));
    assert_eq!(started.phase(), Phase::Started);
    assert!(queue.expire(now + Duration::from_secs(100)).is_empty());
    assert_eq!(
        started.phase(),
        Phase::Started,
        "caller timeout must not end active custody"
    );
    assert!(queue.finish(&work.ticket));
    assert!(!queue.finish(&work.ticket));
}

#[test]
fn foreign_and_stale_tickets_cannot_classify_cancel_or_finish_other_work() {
    let now = Instant::now();
    let mut a = Queue::new();
    let mut b = Queue::new();
    let own = enqueue(&mut a, "own", now);
    let foreign = enqueue(&mut b, "foreign", now);
    assert_eq!(own.sequence(), foreign.sequence());
    assert!(!a.mark_ready_replay(&foreign, now));
    assert!(a.cancel(&foreign).is_none());
    let first = a.take(now).started.unwrap();
    assert!(!a.finish(&foreign));
    assert!(a.finish(&first.ticket));
    let second = enqueue(&mut a, "second", now);
    let work = a.take(now).started.unwrap();
    assert!(!a.finish(&first.ticket));
    assert_eq!(second.phase(), Phase::Started);
    assert!(a.finish(&work.ticket));
}

#[test]
fn stop_drains_unstarted_requests_but_retains_active_slot_until_real_exit() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let active = enqueue(&mut queue, "active", now);
    let work = queue.take(now).started.unwrap();
    let normal = enqueue(&mut queue, "normal", now);
    let replay = enqueue(&mut queue, "replay", now);
    assert!(queue.mark_ready_replay(&replay, now));
    assert_eq!(queue.stop(), ["normal", "replay"]);
    assert_eq!(normal.phase(), Phase::Stopping);
    assert_eq!(replay.phase(), Phase::Stopping);
    assert_eq!(active.phase(), Phase::Started);
    assert!(matches!(
        queue.enqueue("after-stop", now, active.deadline()),
        Err(EnqueueError::Stopping("after-stop"))
    ));
    assert!(queue.take(now).started.is_none());
    assert!(queue.finish(&work.ticket));
    assert!(queue.stop().is_empty());
    assert!(queue.take(now).started.is_none());
}

#[test]
fn dropping_owner_retires_waiters_without_claiming_active_work_finished() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let active = enqueue(&mut queue, "active", now);
    let work = queue.take(now).started.unwrap();
    let waiter = enqueue(&mut queue, "waiting", now);
    drop(queue);
    assert_eq!(waiter.phase(), Phase::Stopping);
    assert_eq!(active.phase(), Phase::Started);
    assert_eq!(work.payload, "active");
}

#[test]
fn ticket_sequence_exhaustion_never_reuses_an_identity() {
    let now = Instant::now();
    let mut queue = Queue::new();
    queue.next = Some(u64::MAX);
    let last = enqueue(&mut queue, "last", now);
    assert_eq!(last.sequence(), u64::MAX);
    assert!(matches!(
        queue.enqueue("overflow", now, last.deadline()),
        Err(EnqueueError::Exhausted("overflow"))
    ));
    assert_eq!(run(&mut queue, now), "last");
}

#[test]
fn handler_can_expire_waiters_while_actual_processing_is_blocked() {
    let now = Instant::now();
    let mut queue = Queue::new();
    let active = enqueue(&mut queue, "active", now);
    let work = queue.take(now).started.unwrap();
    let waiting = enqueue(&mut queue, "waiting", now);
    let queue = Mutex::new(queue);
    let reached = Barrier::new(2);
    let release = Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            reached.wait();
            release.wait(); // Represents processing outside the scheduler lock.
            assert_eq!(work.payload, "active");
            assert!(queue.lock().unwrap().finish(&work.ticket));
        });
        reached.wait();
        let (expired, blocked) = {
            let mut queue = queue.lock().unwrap();
            let expired = queue.expire(now + QUEUE_WAIT);
            let blocked = queue.take(now + QUEUE_WAIT).started.is_none();
            (expired, blocked)
        };
        // Release before assertions so a failed assertion cannot strand the child.
        release.wait();
        assert_eq!(expired, ["waiting"]);
        assert!(blocked);
        assert_eq!(waiting.phase(), Phase::Expired);
    });
    assert_eq!(active.phase(), Phase::Finished);
}

#[test]
fn cancelling_payload_returns_ownership_instead_of_dropping_under_queue_lock() {
    struct Payload(Arc<AtomicUsize>);
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let now = Instant::now();
    let mut queue = Queue::new();
    let ticket = queue
        .enqueue(Payload(drops.clone()), now, now + QUEUE_WAIT)
        .unwrap_or_else(|_| panic!("first payload must enqueue"));
    let retired = queue.cancel(&ticket).unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(retired);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}
