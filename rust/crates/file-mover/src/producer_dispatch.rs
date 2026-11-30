//! Async-facing producer queue and sole claim-consumer capability.
use crate::{
    Response, Store, Work,
    control::Lifecycle,
    error,
    producer_admission::{Phase, Queue, Started, Ticket},
};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

struct Shared {
    queue: Mutex<Queue<Work>>,
    wake: Condvar,
    lifecycle: Arc<Lifecycle>,
}
#[derive(Clone)]
pub(crate) struct Handle(Arc<Shared>, Arc<Store>);
struct Pending {
    handle: Handle,
    ticket: Ticket,
    reply: oneshot::Receiver<Response>,
}
fn busy() -> Response {
    error(503, "service_busy", true, None)
}
fn stopping() -> Response {
    error(503, "service_stopping", true, None)
}
fn pending() -> Response {
    error(503, "handoff_pending", true, None)
}
fn expire_replies(work: Vec<Work>) {
    for (_, _, reply, _) in work {
        let _ = reply.send(busy());
    }
}
pub(crate) struct Exit(Handle);
impl Drop for Exit {
    fn drop(&mut self) {
        if !self
            .0
            .0
            .lifecycle
            .stop
            .load(std::sync::atomic::Ordering::Acquire)
        {
            self.0.0.lifecycle.request_failure("claim_thread_exited");
        }
        self.0.stop();
    }
}
impl Handle {
    pub(crate) fn exit_guard(&self) -> Exit {
        Exit(self.clone())
    }
    pub(crate) fn new(store: Arc<Store>, lifecycle: Arc<Lifecycle>) -> Self {
        Self(
            Arc::new(Shared {
                queue: Mutex::new(Queue::new()),
                wake: Condvar::new(),
                lifecycle,
            }),
            store,
        )
    }
    fn enqueue(
        &self,
        work: Work,
        reply: oneshot::Receiver<Response>,
        until: Instant,
    ) -> Result<Pending, Response> {
        use crate::producer_admission::EnqueueError;
        let submission = work.0.clone();
        let (result, expired) = {
            let mut queue = self.0.queue.lock().expect("producer queue");
            let expired = queue.expire(Instant::now());
            let result = if self
                .0
                .lifecycle
                .stop
                .load(std::sync::atomic::Ordering::Acquire)
            {
                Err(EnqueueError::Stopping(work))
            } else {
                queue.enqueue(work, Instant::now(), until)
            };
            (result, expired)
        };
        expire_replies(expired);
        let ticket = match result {
            Ok(ticket) => ticket,
            Err(EnqueueError::Stopping(_)) => return Err(stopping()),
            Err(_) => return Err(busy()),
        };
        let weak = Arc::downgrade(&self.0);
        let hint_ticket = ticket.clone();
        self.1.try_ready_replay_hint(submission, move |ready| {
            if ready && let Some(shared) = weak.upgrade() {
                shared
                    .queue
                    .lock()
                    .expect("producer queue")
                    .mark_ready_replay(&hint_ticket, Instant::now());
                shared.wake.notify_one();
            }
        });
        self.0.wake.notify_one();
        Ok(Pending {
            handle: self.clone(),
            ticket,
            reply,
        })
    }
    pub(crate) async fn submit(
        &self,
        submission: mover_core::Submission,
        context: mover_store::AcceptanceContext,
        lease: Option<crate::reload::Lease>,
        until: Instant,
    ) -> Response {
        if let Some(lease) = &lease
            && !lease.queue()
        {
            return error(403, "caller_not_authorized", false, None);
        }
        let (reply, result) = oneshot::channel();
        let request = match self.enqueue((submission, context, reply, lease), result, until) {
            Ok(request) => request,
            Err(error) => return error,
        };
        request.wait(until).await
    }
    /// One non-waiting dispatch, used after the caller has serviced due timers.
    /// Selection and lifecycle admission remain serialized under the queue lock.
    #[cfg(test)]
    fn poll(&self) -> Option<Started<Work>> {
        self.poll_before(None)
    }
    fn poll_before(&self, until: Option<Instant>) -> Option<Started<Work>> {
        let (dispatch, stopped) = {
            let mut queue = self.0.queue.lock().expect("producer queue");
            // Lock contention must not turn an on-time poll into a dequeue
            // after the timer deadline either.
            if until.is_some_and(|until| Instant::now() >= until) {
                return None;
            }
            let dispatch = self
                .0
                .lifecycle
                .while_running(|| queue.take(Instant::now()));
            (
                dispatch,
                self.0
                    .lifecycle
                    .stop
                    .load(std::sync::atomic::Ordering::Acquire),
            )
        };
        if let Some(dispatch) = dispatch {
            expire_replies(dispatch.expired);
            if dispatch.started.is_some() {
                return dispatch.started;
            }
        }
        if stopped {
            self.stop();
        }
        None
    }
    /// Wait only until the next timer opportunity, never dequeue after that
    /// deadline. A ready request or classification wake must not extend it.
    pub(crate) fn next(&self, wait: Duration) -> Option<Started<Work>> {
        let until = Instant::now() + wait.min(Duration::from_millis(100));
        loop {
            // Check BEFORE polling, including after every wake. Checking only
            // below poll lets ready producers bypass an elapsed timer deadline.
            if Instant::now() >= until {
                return None;
            }
            if let Some(work) = self.poll_before(Some(until)) {
                return Some(work);
            }
            if self
                .0
                .lifecycle
                .stop
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return None;
            }
            let queue = self.0.queue.lock().expect("producer queue");
            if Instant::now() >= until {
                return None;
            }
            if queue.waiting() != 0 {
                continue;
            }
            drop(
                self.0
                    .wake
                    .wait_timeout(queue, until.saturating_duration_since(Instant::now()))
                    .expect("producer queue wake"),
            );
        }
    }
    pub(crate) fn finish(&self, ticket: &Ticket) {
        assert!(self.0.queue.lock().expect("producer queue").finish(ticket));
        self.0.wake.notify_one();
    }
    pub(crate) fn stop(&self) {
        self.0.lifecycle.request_stop();
        let work = self.0.queue.lock().expect("producer queue").stop();
        for (_, _, reply, _) in work {
            let _ = reply.send(stopping());
        }
        self.0.wake.notify_all();
    }
}
impl Pending {
    async fn wait(self, until: Instant) -> Response {
        let mut request = self;
        let queue_until = tokio::time::Instant::from_std(request.ticket.deadline().min(until));
        match tokio::time::timeout_at(queue_until, &mut request.reply).await {
            Ok(Ok(reply)) => return reply,
            Ok(Err(_)) => return pending(),
            Err(_) => (),
        }
        let expired = request
            .handle
            .0
            .queue
            .lock()
            .expect("producer queue")
            .expire(Instant::now().max(request.ticket.deadline().min(until)));
        expire_replies(expired);
        match request.ticket.phase() {
            Phase::Expired | Phase::Cancelled => busy(),
            Phase::Stopping => stopping(),
            Phase::Queued => busy(), // The monotonic deadline has elapsed.
            Phase::Started | Phase::Finished => {
                tokio::time::timeout_at(tokio::time::Instant::from_std(until), &mut request.reply)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_else(pending)
            }
        }
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        let cancelled = self
            .handle
            .0
            .queue
            .lock()
            .expect("producer queue")
            .cancel(&self.ticket);
        drop(cancelled); // Payloads and leases drop outside the mutex.
        self.handle.0.wake.notify_one();
    }
}

#[cfg(test)]
mod tests;
