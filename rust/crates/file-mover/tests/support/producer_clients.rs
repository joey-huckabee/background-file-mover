//! Test-side wire-client budget. Confirmations replace one of the six producer
//! clients; they must not become a seventh contender outside the admitted FIFO.
use std::{
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
const CLIENTS: usize = 6;
#[derive(Default)]
struct State {
    active: usize,
    confirming: bool,
}
#[derive(Default)]
pub(super) struct Clients {
    state: Mutex<State>,
    wake: Condvar,
}
pub(super) struct Connection<'a>(&'a Clients);
pub(super) struct Confirmation<'a>(&'a Clients);
impl Clients {
    pub(super) fn confirmations(&self) -> Confirmation<'_> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        assert!(!state.confirming, "one confirmation coordinator");
        state.confirming = true;
        Confirmation(self)
    }
    fn try_take(confirmation: bool, state: &mut State) -> bool {
        let maximum = if state.confirming && !confirmation {
            CLIENTS - 1
        } else {
            CLIENTS
        };
        if state.active >= maximum {
            return false;
        }
        state.active += 1;
        true
    }
    pub(super) fn connection(
        &self,
        confirmation: bool,
        until: Instant,
        abort: &AtomicBool,
    ) -> Option<Connection<'_>> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if abort.load(Ordering::Relaxed) || Instant::now() >= until {
                return None;
            }
            if Self::try_take(confirmation, &mut state) {
                return Some(Connection(self));
            }
            let wait = until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(50));
            state = self.wake.wait_timeout(state, wait).unwrap().0;
        }
    }
}
impl Drop for Connection<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        assert!(state.active > 0);
        state.active -= 1;
        self.0.wake.notify_all();
    }
}
impl Drop for Confirmation<'_> {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .confirming = false;
        self.0.wake.notify_all();
    }
}
#[test]
fn confirmation_reuses_a_released_slot_without_eviction_or_a_seventh_client() {
    let clients = Clients::default();
    let abort = AtomicBool::new(false);
    let until = Instant::now() + Duration::from_secs(5);
    let mut held: Vec<_> = (0..CLIENTS)
        .map(|_| clients.connection(false, until, &abort).unwrap())
        .collect();
    let reservation = clients.confirmations();
    {
        let mut state = clients.state.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(state.active, CLIENTS);
        assert!(!Clients::try_take(true, &mut state));
    }
    held.pop();
    {
        let mut state = clients.state.lock().unwrap_or_else(|p| p.into_inner());
        assert!(
            !Clients::try_take(false, &mut state),
            "background must leave the released confirmation slot"
        );
    }
    let connection = clients.connection(true, until, &abort).unwrap();
    assert_eq!(
        clients
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active,
        CLIENTS
    );
    drop(connection);
    drop(reservation);
    let normal = clients.connection(false, until, &abort).unwrap();
    assert_eq!(
        clients
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active,
        CLIENTS
    );
    drop(normal);
    drop(held);
    assert_eq!(
        clients
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active,
        0
    );
}
#[test]
fn aborted_or_expired_client_wait_never_consumes_a_slot() {
    let clients = Clients::default();
    assert!(
        clients
            .connection(false, Instant::now(), &AtomicBool::new(false))
            .is_none()
    );
    assert!(
        clients
            .connection(
                false,
                Instant::now() + Duration::from_secs(1),
                &AtomicBool::new(true)
            )
            .is_none()
    );
    assert_eq!(
        clients
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active,
        0
    );
}
