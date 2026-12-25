//! A per-job custody refusal is not a daemon storage failure.
use crate::control::Lifecycle;
use mover_store::StoreError;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Write {
    Problem,
    BindingRefusal,
    Capacity,
    Deferral,
    Retry,
    RetainedDeletion,
    DestinationCleanup,
    SourceCleanup,
}
impl Write {
    fn code(self) -> &'static str {
        match self {
            Self::Problem => "delivery_problem_persist_failed",
            Self::BindingRefusal => "destination_refusal_persist_failed",
            Self::Capacity => "delivery_capacity_persist_failed",
            Self::Deferral => "delivery_deferral_persist_failed",
            Self::Retry => "delivery_retry_persist_failed",
            Self::RetainedDeletion => "retained_deletion_persist_failed",
            Self::DestinationCleanup => "destination_cleanup_persist_failed",
            Self::SourceCleanup => "source_cleanup_persist_failed",
        }
    }
    /// False ends this work item. Only genuine storage failures stop the daemon;
    /// a quarantine refusal preserves facts without scheduling replacement work.
    pub(crate) fn persist(
        self,
        lifecycle: &Lifecycle,
        job: i64,
        result: Result<(), StoreError>,
    ) -> bool {
        match result {
            Ok(()) => true,
            Err(StoreError::Quarantined) => false,
            Err(error) => {
                crate::logging::route_detailed(
                    crate::logging::Level::Error,
                    self.code(),
                    Some(job),
                    None,
                    || Some(crate::logging::Detail::error(&error)),
                    || eprintln!("Job {job} {}: {error}", self.code()),
                );
                lifecycle.request_failure(self.code());
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicBool};

    #[test]
    fn every_job_persistence_refusal_skips_without_stopping_or_clearing_real_failures() {
        for write in [
            Write::Problem,
            Write::BindingRefusal,
            Write::Capacity,
            Write::Deferral,
            Write::Retry,
            Write::RetainedDeletion,
            Write::DestinationCleanup,
            Write::SourceCleanup,
        ] {
            let lifecycle = Lifecycle::new(Arc::new(AtomicBool::new(false)), 5);
            assert!(write.persist(&lifecycle, 1, Ok(())), "{write:?}");
            assert!(!write.persist(&lifecycle, 1, Err(StoreError::Quarantined)));
            assert!(!lifecycle.stop.load(std::sync::atomic::Ordering::Acquire));
            assert!(lifecycle.result().is_ok());
            lifecycle.request_shutdown();
            assert!(lifecycle.result().is_ok(), "{write:?} poisoned clean stop");

            let failed = Lifecycle::new(Arc::new(AtomicBool::new(false)), 5);
            assert!(!write.persist(&failed, 1, Err(StoreError::CorruptState)));
            assert!(failed.stop.load(std::sync::atomic::Ordering::Acquire));
            let original = failed
                .result()
                .expect_err("real failure must stop")
                .to_string();
            assert!(original.contains(write.code()), "{original}");
            assert!(!write.persist(&failed, 1, Err(StoreError::Quarantined)));
            failed.request_shutdown();
            assert_eq!(
                failed.result().expect_err("failure is sticky").to_string(),
                original
            );
        }
    }
}
