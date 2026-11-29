//! Nonblocking per-job replay/removal exclusion, independent of delivery reads.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
#[derive(Clone, Default)]
pub(crate) struct Gate(Arc<Mutex<BTreeMap<i64, State>>>);
enum State {
    Readers(usize),
    Removing,
}
pub(crate) struct Lease {
    gate: Gate,
    job: i64,
}
impl Gate {
    pub(crate) fn validate(&self, job: i64) -> Option<Lease> {
        self.acquire(job, false)
    }
    pub(crate) fn remove(&self, job: i64) -> Option<Lease> {
        self.acquire(job, true)
    }
    fn acquire(&self, job: i64, remove: bool) -> Option<Lease> {
        let mut jobs = self.0.lock().expect("source removal gate");
        match jobs.get_mut(&job) {
            Some(State::Removing) => return None,
            Some(State::Readers(_)) if remove => return None,
            Some(State::Readers(count)) => *count += 1,
            None => {
                jobs.insert(
                    job,
                    if remove {
                        State::Removing
                    } else {
                        State::Readers(1)
                    },
                );
            }
        }
        Some(Lease {
            gate: self.clone(),
            job,
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut jobs = self.gate.0.lock().expect("source removal gate");
        match jobs.get_mut(&self.job).expect("owned removal lease") {
            State::Readers(count) if *count > 1 => *count -= 1,
            _ => {
                jobs.remove(&self.job);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_shares_but_removal_excludes_and_entries_are_reclaimed() {
        let gate = Gate::default();
        let a = gate.validate(1).unwrap();
        let b = gate.validate(1).unwrap();
        assert!(gate.remove(1).is_none());
        let other = gate.remove(2).unwrap();
        assert!(gate.validate(2).is_none());
        drop(a);
        assert!(gate.remove(1).is_none());
        drop(b);
        let removal = gate.remove(1).unwrap();
        assert!(gate.validate(1).is_none());
        assert!(gate.remove(1).is_none());
        drop(removal);
        assert!(gate.validate(1).is_some());
        drop(other);
        assert!(gate.0.lock().unwrap().is_empty());
    }
}
