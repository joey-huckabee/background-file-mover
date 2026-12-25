//! Bounded writer-side scheduling hint; never authorizes a handoff receipt.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) const LIMIT: usize = 5;
struct Permit(Arc<AtomicUsize>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Store {
    /// Nonblocking enqueue only. The callback runs after the read transaction on
    /// the writer owner: it must be bounded, nonblocking and never call Store.
    /// At most five queued/running hints survive until actual callback completion,
    /// even if the original HTTP request has already expired or disconnected.
    pub fn try_ready_replay_hint(
        &self,
        submission: Submission,
        reply: impl FnOnce(bool) + Send + 'static,
    ) -> bool {
        if self
            .hints
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                (used < LIMIT).then_some(used + 1)
            })
            .is_err()
        {
            return false;
        }
        let permit = Permit(self.hints.clone());
        self.commands
            .try_send(Command::Run(Box::new(move |db| {
                let _permit = permit;
                let ready = (|| -> Result<bool> {
                    let tx = db.connection.transaction()?;
                    let ready = match identity_lookup(&tx, &submission)? {
                        Some(id) => {
                            let job = load(&tx, id)?.ok_or(StoreError::CorruptState)?;
                            job.recording.replay(&submission)?;
                            job.recording.handoff() == mover_core::Handoff::Ready202
                        }
                        None => false,
                    };
                    tx.commit()?;
                    Ok(ready)
                })()
                .unwrap_or(false);
                reply(ready);
                None // Read-only advisory callback, no deferred Store::call reply.
            })))
            .is_ok()
    }
}
