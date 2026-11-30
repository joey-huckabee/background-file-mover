//! Advisory runtime liveness, never authority for a database or payload effect.
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
static ENABLED: AtomicBool = AtomicBool::new(false);
struct Clock {
    born: Instant,
    tick: AtomicU64,
    started: AtomicBool,
    exited: AtomicBool,
    child_since: AtomicU64,
}
/// Non-cloneable owner capability. Move it to the component that does the work.
pub struct Progress(Arc<Clock>);
/// Read-only view; monitoring cannot manufacture progress.
#[derive(Clone)]
pub struct Probe(Arc<Clock>);
pub fn pair() -> (Progress, Probe) {
    ENABLED.store(true, Ordering::Relaxed);
    let clock = Arc::new(Clock {
        born: Instant::now(),
        tick: AtomicU64::new(0),
        started: AtomicBool::new(false),
        exited: AtomicBool::new(false),
        child_since: AtomicU64::new(0),
    });
    (Progress(clock.clone()), Probe(clock))
}
impl Progress {
    pub fn tick(&self) {
        self.0.tick.store(
            self.0.born.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            Ordering::Release,
        );
        self.0.started.store(true, Ordering::Release);
    }
    fn child(&self, waiting: bool) {
        self.0.child_since.store(
            if waiting {
                (self.0.born.elapsed().as_nanos().min((u64::MAX - 1) as u128) as u64) + 1
            } else {
                0
            },
            Ordering::Release,
        );
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        self.0.exited.store(true, Ordering::Release);
    }
}
impl Probe {
    pub fn fresh(&self, now: Instant, maximum: Duration) -> bool {
        self.0.started.load(Ordering::Acquire)
            && !self.0.exited.load(Ordering::Acquire)
            && now
                .saturating_duration_since(self.0.born)
                .saturating_sub(Duration::from_nanos(self.0.tick.load(Ordering::Acquire)))
                < maximum
    }
    pub fn supervised_pending(&self, now: Instant, maximum: Duration) -> bool {
        let since = self.0.child_since.load(Ordering::Acquire);
        since != 0
            && now
                .saturating_duration_since(self.0.born)
                .saturating_sub(Duration::from_nanos(since - 1))
                >= maximum
    }
}
#[derive(Default)]
struct Current {
    primary: Option<Progress>,
    secondary: Option<Progress>,
    secondary_active: bool,
    child_depth: usize,
}
thread_local! { static CURRENT: RefCell<Current> = RefCell::new(Current::default()); }
pub fn install(progress: Option<Progress>) {
    if let Some(progress) = progress {
        progress.tick();
        CURRENT.with(|c| c.borrow_mut().primary = Some(progress));
    }
}
pub fn install_secondary(progress: Option<Progress>) {
    if let Some(progress) = progress {
        progress.tick();
        CURRENT.with(|c| c.borrow_mut().secondary = Some(progress));
    }
}
pub fn secondary_active(active: bool) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let _ = CURRENT.try_with(|c| {
        let mut c = c.borrow_mut();
        c.secondary_active = active;
        if active && let Some(p) = &c.secondary {
            p.tick();
        }
    });
}
pub fn secondary_checkpoint() {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let _ = CURRENT.try_with(|c| {
        if let Some(p) = &c.borrow().secondary {
            p.tick();
        }
    });
}
pub fn pulse() {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let _ = CURRENT.try_with(|c| {
        let c = c.borrow();
        if let Some(p) = &c.primary {
            p.tick();
        }
        if c.secondary_active
            && let Some(p) = &c.secondary
        {
            p.tick();
        }
    });
}
/// Whether this thread currently owns an active progress capability.
/// A registry in another thread does not make an untracked wait observable.
pub fn tracked() -> bool {
    ENABLED.load(Ordering::Relaxed)
        && CURRENT
            .try_with(|c| {
                let c = c.borrow();
                c.primary.is_some() || (c.secondary_active && c.secondary.is_some())
            })
            .unwrap_or(false)
}
/// Idle waiting is counted only when the actual receiver returns its timeout.
pub fn receive<T>(
    receiver: &std::sync::mpsc::Receiver<T>,
) -> Result<T, std::sync::mpsc::RecvError> {
    if !tracked() {
        return receiver.recv();
    }
    loop {
        pulse();
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(value) => return Ok(value),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(std::sync::mpsc::RecvError);
            }
        }
    }
}
pub struct ChildWait;
pub fn supervising() -> ChildWait {
    if ENABLED.load(Ordering::Relaxed) {
        let _ = CURRENT.try_with(|c| {
            let mut c = c.borrow_mut();
            if c.child_depth == 0 {
                if let Some(p) = &c.primary {
                    p.child(true);
                }
                if c.secondary_active
                    && let Some(p) = &c.secondary
                {
                    p.child(true);
                }
            }
            c.child_depth += 1;
        });
    }
    ChildWait
}
impl Drop for ChildWait {
    fn drop(&mut self) {
        if !ENABLED.load(Ordering::Relaxed) {
            return;
        }
        let _ = CURRENT.try_with(|c| {
            let mut c = c.borrow_mut();
            c.child_depth = c.child_depth.saturating_sub(1);
            if c.child_depth == 0 {
                if let Some(p) = &c.primary {
                    p.child(false);
                    p.tick();
                }
                if c.secondary_active
                    && let Some(p) = &c.secondary
                {
                    p.child(false);
                    p.tick();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_owner_progress_refreshes_and_owner_exit_is_terminal() {
        let (owner, probe) = pair();
        assert!(!probe.fresh(Instant::now(), Duration::from_secs(60)));
        owner.tick();
        assert!(probe.fresh(Instant::now(), Duration::from_secs(60)));
        assert!(!probe.fresh(
            Instant::now() + Duration::from_secs(61),
            Duration::from_secs(60)
        ));
        drop(owner);
        assert!(!probe.fresh(Instant::now(), Duration::from_secs(60)));
    }
    #[test]
    fn producer_progress_without_timer_permission_cannot_refresh_timer_witness() {
        let (primary, p) = pair();
        let (timer, t) = pair();
        std::thread::spawn(move || {
            install(Some(primary));
            install_secondary(Some(timer));
            secondary_active(false);
            let before = t.0.tick.load(Ordering::Acquire);
            pulse();
            assert!(p.fresh(Instant::now(), Duration::from_secs(60)));
            assert_eq!(t.0.tick.load(Ordering::Acquire), before);
            secondary_active(true);
            pulse();
            assert!(t.fresh(Instant::now(), Duration::from_secs(60)));
        })
        .join()
        .unwrap();
    }
    #[test]
    fn supervised_wait_is_live_but_degraded_without_fabricated_completion() {
        let (owner, probe) = pair();
        std::thread::spawn(move || {
            install(Some(owner));
            let _wait = supervising();
            // Inject the start age only in this private unit test; no runtime hook.
            probe.0.child_since.store(1, Ordering::Release);
            let now = Instant::now() + Duration::from_secs(61);
            let elapsed = now.saturating_duration_since(probe.0.born).as_nanos() as u64;
            probe.0.tick.store(elapsed, Ordering::Release);
            assert!(probe.fresh(now, Duration::from_secs(60)));
            assert!(probe.supervised_pending(now, Duration::from_secs(60)));
        })
        .join()
        .unwrap();
    }
}
