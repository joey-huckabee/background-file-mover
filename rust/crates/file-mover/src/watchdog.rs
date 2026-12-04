//! Fixed startup registry and read-only health evaluation. No effects/SQL.
use mover_store::liveness::{Probe, Progress};
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Reactor,
    Claim,
    Timer,
    Observer,
    Writer,
    Control,
    SourceSpace,
    Delivery(u8),
    Reader(u8),
    Tls(u8),
}
pub(crate) struct Registry {
    expected: OnceLock<Vec<Key>>,
    building: Mutex<Vec<(Key, Probe)>>,
    sealed: OnceLock<Vec<(Key, Probe)>>,
}
impl Registry {
    pub(crate) fn new() -> Self {
        Self {
            expected: OnceLock::new(),
            building: Mutex::new(Vec::new()),
            sealed: OnceLock::new(),
        }
    }
    pub(crate) fn configure(&self, c: &crate::Config) -> bool {
        let mut keys = vec![
            Key::Reactor,
            Key::Claim,
            Key::Timer,
            Key::Observer,
            Key::Writer,
            Key::Control,
        ];
        for index in 0..c.delivery_concurrency {
            keys.push(Key::Delivery(index as u8));
        }
        for index in 0..c.database_readers {
            keys.push(Key::Reader(index));
        }
        if c.source_space_admission.enabled {
            keys.push(Key::SourceSpace);
        }
        if c.native_ingress.as_ref().is_some_and(|n| n.https()) || c.admin_ingress.is_some() {
            keys.extend([Key::Tls(0), Key::Tls(1)]);
        }
        keys.len() <= 32 && self.expected.set(keys).is_ok()
    }
    pub(crate) fn register(&self, key: Key) -> Result<Progress, ()> {
        let mut entries = self.building.lock().unwrap_or_else(|p| p.into_inner());
        if self.sealed.get().is_some()
            || entries.len() >= 32
            || entries.iter().any(|(k, _)| *k == key)
            || !self.expected.get().is_some_and(|keys| keys.contains(&key))
        {
            return Err(());
        }
        let (progress, probe) = mover_store::liveness::pair();
        entries.push((key, probe));
        Ok(progress)
    }
    pub(crate) fn seal(&self) -> bool {
        let mut entries = self.building.lock().unwrap_or_else(|p| p.into_inner());
        if self.sealed.get().is_some() {
            return true;
        }
        if !self.expected.get().is_some_and(|keys| {
            keys.len() == entries.len()
                && keys.iter().all(|key| entries.iter().any(|(k, _)| k == key))
        }) {
            return false;
        }
        self.sealed.set(std::mem::take(&mut *entries)).is_ok()
    }
    pub(crate) fn stale_component(&self, now: Instant, freshness: Duration) -> Option<Key> {
        self.sealed
            .get()?
            .iter()
            .find(|(_, p)| !p.fresh(now, freshness))
            .map(|(key, _)| *key)
    }
    #[cfg(test)]
    pub(crate) fn test_keys(&self, keys: &[Key]) {
        assert!(self.expected.set(keys.to_vec()).is_ok());
    }
    pub(crate) fn health(&self, now: Instant, freshness: Duration) -> Health {
        let Some(entries) = self.sealed.get() else {
            return Health::Stale;
        };
        if entries.iter().any(|(_, p)| !p.fresh(now, freshness)) {
            return Health::Stale;
        }
        if entries
            .iter()
            .any(|(_, p)| p.supervised_pending(now, freshness))
        {
            Health::Degraded
        } else {
            Health::Fresh
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Health {
    Fresh,
    Degraded,
    Stale,
}
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    pub interval: Duration,
    pub heartbeat: Duration,
    pub freshness: Duration,
}
impl Timing {
    pub(crate) fn parse(
        usec: Option<&std::ffi::OsStr>,
        pid: Option<&std::ffi::OsStr>,
        own_pid: u32,
    ) -> Result<Option<Self>, ()> {
        let Some(usec) = usec else {
            return Ok(None);
        };
        if let Some(pid) = pid {
            let pid: u32 = pid.to_str().ok_or(())?.parse().map_err(|_| ())?;
            if pid == 0 {
                return Err(());
            }
            if pid != own_pid {
                return Ok(None);
            }
        }
        let micros: u64 = usec.to_str().ok_or(())?.parse().map_err(|_| ())?;
        if micros == 0 {
            return Err(());
        }
        let interval = Duration::from_micros(micros);
        if Instant::now().checked_add(interval).is_none() {
            return Err(());
        }
        Ok(Some(Self {
            interval,
            heartbeat: interval / 4,
            freshness: interval / 2,
        }))
    }
}
/// Qualification-only parent-loop faults, armed only after READY/positive control.
pub(crate) fn fault(_point: &'static str) {
    #[cfg(feature = "nfs-qualification")]
    {
        if _point == "watchdog_reactor" {
            let _ = mover_fs::qualification_reactor_pause();
            return;
        }
        if std::env::var("FILE_MOVER_QUALIFICATION_PAUSE")
            .ok()
            .as_deref()
            != Some(_point)
        {
            return;
        }
        if let Some(path) = std::env::var_os("FILE_MOVER_QUALIFICATION_RENDEZVOUS") {
            let path = std::path::Path::new(&path);
            if path.join("arm").is_file() && !path.join("go").exists() {
                let _ = mover_fs::qualification_pause(_point);
            }
        }
    }
}
#[cfg(test)]
mod tests;
