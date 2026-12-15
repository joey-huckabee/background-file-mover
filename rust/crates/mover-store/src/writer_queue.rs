//! One SQLite owner, two bounded lanes. No transaction or effect authority here.
use std::{
    cell::Cell,
    marker::PhantomData,
    rc::Rc,
    sync::mpsc::{self, Receiver as Channel, SyncSender, TryRecvError},
};

pub(super) const REGULAR_CAPACITY: usize = 31;
thread_local! {
    static CLAIM: Cell<bool> = const { Cell::new(false) };
}

/// Runtime claim dispatcher scope. Not Send: priority cannot escape its thread.
/// It changes queue selection only, never transaction/deadline/custody checks.
#[must_use]
pub struct ClaimTurn {
    previous: bool,
    _thread: PhantomData<Rc<()>>,
}
impl ClaimTurn {
    pub(super) fn enter() -> Self {
        Self {
            previous: CLAIM.with(|claim| claim.replace(true)),
            _thread: PhantomData,
        }
    }
}
impl Drop for ClaimTurn {
    fn drop(&mut self) {
        CLAIM.with(|claim| claim.set(self.previous));
    }
}
pub(super) fn is_claim() -> bool {
    CLAIM.with(Cell::get)
}

pub(super) struct Sender<T> {
    regular: SyncSender<T>,
    claim: SyncSender<T>,
    wake: SyncSender<()>,
    #[cfg(test)]
    pub(super) claim_observer: std::sync::Mutex<Option<mpsc::Sender<()>>>,
}
pub(super) struct Receiver<T> {
    regular: Channel<T>,
    claim: Channel<T>,
    wake: Channel<()>,
    next_claim: bool,
}
pub(super) fn channel<T>() -> (Sender<T>, Receiver<T>) {
    // Preserve the previous total queued-command bound of 32. The single
    // serialized claim dispatcher always has a reserved admission place.
    let (regular, regular_receiver) = mpsc::sync_channel(REGULAR_CAPACITY);
    let (claim, claim_receiver) = mpsc::sync_channel(1);
    let (wake, wake_receiver) = mpsc::sync_channel(1);
    (
        Sender {
            regular,
            claim,
            wake,
            #[cfg(test)]
            claim_observer: std::sync::Mutex::new(None),
        },
        Receiver {
            regular: regular_receiver,
            claim: claim_receiver,
            wake: wake_receiver,
            next_claim: true,
        },
    )
}
impl<T> Sender<T> {
    pub(super) fn send(&self, command: T) -> Result<(), mpsc::SendError<T>> {
        self.send_in(command, is_claim())
    }
    pub(super) fn try_send(&self, command: T) -> Result<(), mpsc::TrySendError<T>> {
        // Advisory replay hints never inherit claim-dispatch admission.
        self.regular.try_send(command)?;
        let _ = self.wake.try_send(());
        Ok(())
    }
    pub(super) fn send_in(&self, command: T, claim: bool) -> Result<(), mpsc::SendError<T>> {
        if claim {
            self.claim.send(command)?;
        } else {
            self.regular.send(command)?;
        }
        #[cfg(test)]
        if claim {
            let observer = self.claim_observer.lock().unwrap();
            if let Some(observer) = observer.as_ref() {
                let _ = observer.send(());
            }
        }
        // Coalesced wake only; the payload stays in its bounded lane. A full
        // wake channel already guarantees a receiver wake; closure drops both
        // payload receivers and their one-shot replies.
        let _ = self.wake.try_send(());
        Ok(())
    }
}
impl<T> Receiver<T> {
    pub(super) fn receive(&mut self) -> Result<T, mpsc::RecvError> {
        loop {
            for claim in [self.next_claim, !self.next_claim] {
                let command = if claim {
                    self.claim.try_recv()
                } else {
                    self.regular.try_recv()
                };
                match command {
                    Ok(command) => {
                        // Never drain one lane while the other is waiting.
                        self.next_claim = !claim;
                        return Ok(command);
                    }
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => (),
                }
            }
            // This retains the actual owner's watchdog idle-wait coverage.
            // Publish-before-wake prevents a lost wake between either try_recv
            // and this blocking receive. No lifetime polling when untracked.
            crate::liveness::receive(&self.wake)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claim_scope_is_nested_thread_local_and_restored_on_unwind() {
        assert!(!is_claim());
        {
            let _outer = ClaimTurn::enter();
            assert!(is_claim());
            {
                let _inner = ClaimTurn::enter();
                assert!(is_claim());
            }
            assert!(is_claim());
            assert!(!std::thread::spawn(is_claim).join().unwrap());
        }
        assert!(!is_claim());
        let result = std::panic::catch_unwind(|| {
            let _turn = ClaimTurn::enter();
            panic!("injected scope unwind");
        });
        assert!(result.is_err());
        assert!(!is_claim());
    }
    #[test]
    fn regular_capacity_keeps_hints_nonblocking_and_reserves_claim_admission() {
        let (sender, mut receiver) = channel();
        for value in 0..REGULAR_CAPACITY {
            sender.try_send(value).unwrap();
        }
        assert!(matches!(
            sender.try_send(100),
            Err(mpsc::TrySendError::Full(100))
        ));
        sender.send_in(200, true).unwrap();
        assert_eq!(receiver.receive().unwrap(), 200);
        assert_eq!(receiver.receive().unwrap(), 0);
        sender.try_send(100).unwrap();
        drop(receiver);
        assert!(matches!(
            sender.try_send(300),
            Err(mpsc::TrySendError::Disconnected(300))
        ));
    }
    #[test]
    fn idle_wakes_and_owner_exit_disconnect_both_lanes() {
        let (sender, mut receiver) = channel();
        let worker = std::thread::spawn(move || receiver.receive().unwrap());
        sender.send_in(7, true).unwrap();
        assert_eq!(worker.join().unwrap(), 7);
        assert!(sender.send_in(8, false).is_err());
        assert!(sender.send_in(9, true).is_err());
        let (sender, mut receiver) = channel::<u8>();
        drop(sender);
        assert!(receiver.receive().is_err());
    }
}
