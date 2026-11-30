//! Only for explicitly audited, idempotent operations before payload effects.
//! Never wrap result/problem persistence or repeat an uncertain filesystem step.
use crate::{Result, StoreError};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

impl StoreError {
    /// Match SQLite primary codes, including extended BUSY/LOCKED variants.
    /// Error strings and unrelated I/O/protocol failures never imply retry.
    pub fn is_busy_or_locked(&self) -> bool {
        matches!(self, Self::Sqlite(rusqlite::Error::SqliteFailure(e, _))
            if matches!(e.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked))
    }
}

/// Bounded retry on BUSY/LOCKED only. Each attempt must start a fresh operation
/// and transaction. This bounds retries, not time spent blocked in a Store call.
/// `on_busy` runs for every BUSY/LOCKED, including the final exhausted attempt.
/// A requested shutdown interrupts backoff and returns WorkerStopped.
pub fn retry_pre_effect<T>(
    stop: &AtomicBool,
    budget: Duration,
    mut operation: impl FnMut() -> Result<T>,
    mut on_busy: impl FnMut(&StoreError),
) -> Result<T> {
    let started = Instant::now();
    let mut delay = Duration::from_millis(100);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(StoreError::WorkerStopped);
        }
        let error = match operation() {
            Ok(value) => return Ok(value),
            Err(error) if error.is_busy_or_locked() => error,
            Err(error) => return Err(error),
        };
        on_busy(&error);
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(error);
        }
        let pause = Instant::now() + delay.min(remaining);
        while Instant::now() < pause {
            if stop.load(Ordering::Relaxed) {
                return Err(StoreError::WorkerStopped);
            }
            std::thread::sleep(
                pause
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20)),
            );
        }
        if started.elapsed() >= budget {
            return Err(error);
        }
        delay = (delay * 2).min(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sqlite(code: i32) -> StoreError {
        StoreError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ))
    }
    #[test]
    fn only_busy_and_locked_primary_codes_are_retryable() {
        for code in [5, 6, 5 | (2 << 8), 6 | (1 << 8)] {
            assert!(sqlite(code).is_busy_or_locked());
        }
        for error in [
            sqlite(10),
            sqlite(13),
            StoreError::CorruptState,
            StoreError::WorkerStopped,
        ] {
            assert!(!error.is_busy_or_locked());
        }
    }
    #[test]
    fn exhausted_busy_budget_reports_last_error_and_nonbusy_is_not_retried() {
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        let mut reports = 0;
        let result: Result<()> = retry_pre_effect(
            &stop,
            Duration::ZERO,
            || {
                calls += 1;
                Err(sqlite(5))
            },
            |_| reports += 1,
        );
        assert!(result.unwrap_err().is_busy_or_locked());
        assert_eq!((calls, reports), (1, 1));
        let result: Result<()> = retry_pre_effect(
            &stop,
            Duration::from_secs(5),
            || {
                calls += 1;
                Err(StoreError::CorruptState)
            },
            |_| panic!("nonbusy error was retried"),
        );
        assert!(matches!(result, Err(StoreError::CorruptState)));
        assert_eq!(calls, 2);
    }
    #[test]
    fn shutdown_aborts_backoff_without_another_operation() {
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        let result: Result<()> = retry_pre_effect(
            &stop,
            Duration::from_secs(5),
            || {
                calls += 1;
                Err(sqlite(6))
            },
            |_| stop.store(true, Ordering::Relaxed),
        );
        assert!(matches!(result, Err(StoreError::WorkerStopped)));
        assert_eq!(calls, 1);
    }
}
