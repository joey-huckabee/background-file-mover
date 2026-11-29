//! Bounded producer scheduling, without Store, filesystem or HTTP authority.
//!
//! Foundation for PRODUCER-ADMISSION-DESIGN.md; not yet wired to the service.
//! The eventual adapter must serialize calls under one short mutex, wake handlers
//! on retirement, and invoke `take` inside lifecycle admission. Returned payloads
//! must be dropped/replied to outside that mutex. No operation here performs I/O.
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

pub const WAITING: usize = 5;
pub const QUEUE_WAIT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Queued,
    Started,
    Finished,
    Expired,
    Cancelled,
    Stopping,
}

#[derive(Debug)]
struct Identity {
    sequence: u64,
    until: Instant,
    phase: AtomicU8,
}

/// Process-local scheduling identity, never a job ID or a handoff receipt.
#[derive(Clone, Debug)]
pub struct Ticket(Arc<Identity>);
impl Ticket {
    pub fn sequence(&self) -> u64 {
        self.0.sequence
    }
    pub fn deadline(&self) -> Instant {
        self.0.until
    }
    pub fn phase(&self) -> Phase {
        match self.0.phase.load(Ordering::Acquire) {
            0 => Phase::Queued,
            1 => Phase::Started,
            2 => Phase::Finished,
            3 => Phase::Expired,
            4 => Phase::Cancelled,
            5 => Phase::Stopping,
            _ => unreachable!("invalid admission phase"),
        }
    }
    fn set(&self, phase: Phase) {
        self.0.phase.store(phase as u8, Ordering::Release);
    }
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Debug)]
pub enum EnqueueError<T> {
    Full(T),
    Expired(T),
    Stopping(T),
    Exhausted(T),
}

struct Entry<T> {
    ticket: Ticket,
    payload: T,
    replay: bool,
}

/// Started work must remain owned through actual processing/child exit, even
/// after the requesting handler disconnects. `finish` is explicit for this reason.
pub struct Started<T> {
    pub ticket: Ticket,
    pub payload: T,
}

pub struct Dispatch<T> {
    pub started: Option<Started<T>>,
    /// Known unstarted expiries; notify callers/drop payloads after unlocking.
    pub expired: Vec<T>,
}

/// Five waiting entries plus at most one Started ticket. There is no retired
/// ticket history: clients own their individual phase marker. This type has no
/// internal threads, waiters, Store handle, or authorization callback.
pub struct Queue<T> {
    waiting: VecDeque<Entry<T>>,
    active: Option<Ticket>,
    next: Option<u64>,
    replay_credit: bool,
    stopped: bool,
}
impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> Queue<T> {
    pub fn new() -> Self {
        Self {
            waiting: VecDeque::with_capacity(WAITING),
            active: None,
            next: Some(0),
            replay_credit: true,
            stopped: false,
        }
    }
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }
    /// The caller supplies the original ten-second request deadline, including
    /// any source-space deferral. Enqueueing again never extends that deadline.
    pub fn enqueue(
        &mut self,
        payload: T,
        now: Instant,
        request_until: Instant,
    ) -> Result<Ticket, EnqueueError<T>> {
        if self.stopped {
            return Err(EnqueueError::Stopping(payload));
        }
        let until = (now + QUEUE_WAIT).min(request_until);
        if now >= until {
            return Err(EnqueueError::Expired(payload));
        }
        if self.waiting.len() == WAITING {
            return Err(EnqueueError::Full(payload));
        }
        let Some(sequence) = self.next else {
            return Err(EnqueueError::Exhausted(payload));
        };
        self.next = sequence.checked_add(1);
        let ticket = Ticket(Arc::new(Identity {
            sequence,
            until,
            phase: AtomicU8::new(Phase::Queued as u8),
        }));
        self.waiting.push_back(Entry {
            ticket: ticket.clone(),
            payload,
            replay: false,
        });
        Ok(ticket)
    }
    /// Accept only a positive authoritative writer hint. This changes priority,
    /// never permission to return 202. Late/foreign/expired hints are ignored.
    pub fn mark_ready_replay(&mut self, ticket: &Ticket, now: Instant) -> bool {
        if now >= ticket.deadline() {
            return false;
        }
        if let Some(entry) = self.waiting.iter_mut().find(|e| e.ticket.same(ticket)) {
            entry.replay = true;
            true
        } else {
            false
        }
    }
    /// Retire an observed disconnect/cancel only if processing has not started.
    /// Cancelling Started work cannot release the active slot or undo custody.
    pub fn cancel(&mut self, ticket: &Ticket) -> Option<T> {
        let index = self.waiting.iter().position(|e| e.ticket.same(ticket))?;
        let entry = self.waiting.remove(index).expect("located waiting ticket");
        entry.ticket.set(Phase::Cancelled);
        Some(entry.payload)
    }
    /// Must also be called by the handler's deadline wakeup: expiration cannot
    /// depend on an idle claim thread. Work retired here can never be taken later.
    pub fn expire(&mut self, now: Instant) -> Vec<T> {
        let mut expired = Vec::new();
        let mut index = 0;
        while index < self.waiting.len() {
            if now >= self.waiting[index].ticket.deadline() {
                let entry = self.waiting.remove(index).expect("located expiry");
                entry.ticket.set(Phase::Expired);
                expired.push(entry.payload);
            } else {
                index += 1;
            }
        }
        expired
    }
    /// One dispatch only; the service adapter must allow one due timer pass
    /// after processing before calling this again. Unknown hints remain normal.
    pub fn take(&mut self, now: Instant) -> Dispatch<T> {
        let expired = self.expire(now);
        let started = if self.stopped || self.active.is_some() {
            None
        } else {
            let normal = self.waiting.iter().position(|e| !e.replay);
            let replay = self.waiting.iter().position(|e| e.replay);
            let index = match (normal, replay) {
                (Some(n), Some(r)) => Some(if self.replay_credit { r } else { n }),
                (Some(n), None) => Some(n),
                (None, Some(r)) => Some(r),
                (None, None) => None,
            };
            index.map(|index| {
                let entry = self.waiting.remove(index).expect("selected waiting ticket");
                // Normal dispatch replenishes exactly one credit. A replay
                // consumes it even when no normal waits; credits never accrue.
                self.replay_credit = !entry.replay;
                entry.ticket.set(Phase::Started);
                self.active = Some(entry.ticket.clone());
                Started {
                    ticket: entry.ticket,
                    payload: entry.payload,
                }
            })
        };
        Dispatch { started, expired }
    }
    /// Call only after actual processing exit. Wrong/stale tickets never release
    /// another request's slot. Client cancellation alone must not call this.
    pub fn finish(&mut self, ticket: &Ticket) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.same(ticket))
        {
            self.active
                .take()
                .expect("matched active ticket")
                .set(Phase::Finished);
            true
        } else {
            false
        }
    }
    /// The service adapter calls Lifecycle::request_stop first. Drain unstarted
    /// work with service_stopping; an active request retains its slot until exit.
    pub fn stop(&mut self) -> Vec<T> {
        self.stopped = true;
        self.waiting
            .drain(..)
            .map(|entry| {
                entry.ticket.set(Phase::Stopping);
                entry.payload
            })
            .collect()
    }
}
impl<T> Drop for Queue<T> {
    fn drop(&mut self) {
        // No handler is left believing this owner can still dispatch its ticket.
        // Drop the queue outside the adapter mutex, just like retired payloads.
        drop(self.stop());
    }
}

#[cfg(test)]
mod tests;
