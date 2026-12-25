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
    fn refusal_code(self) -> &'static str {
        match self {
            Self::Problem => "quarantined_problem_result_not_persisted",
            Self::BindingRefusal => "quarantined_binding_result_not_persisted",
            Self::Capacity => "quarantined_capacity_result_not_persisted",
            Self::Deferral => "quarantined_deferral_result_not_persisted",
            Self::Retry => "quarantined_retry_result_not_persisted",
            Self::RetainedDeletion => "quarantined_retained_deletion_result_not_persisted",
            Self::DestinationCleanup => "quarantined_destination_cleanup_result_not_persisted",
            Self::SourceCleanup => "quarantined_source_cleanup_result_not_persisted",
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
        self.persist_with(lifecycle, job, result, |level, stage, job| {
            crate::logging::route_detailed(
                level,
                self.refusal_code(),
                Some(job),
                None,
                || crate::logging::Detail::from_diagnostic(stage),
                || {
                    eprintln!(
                        "Job {job} {} stage={stage}; result left unrecorded; preserve custody",
                        self.refusal_code()
                    )
                },
            );
        })
    }
    fn persist_with(
        self,
        lifecycle: &Lifecycle,
        job: i64,
        result: Result<(), StoreError>,
        skipped: impl FnOnce(crate::logging::Level, &'static str, i64),
    ) -> bool {
        match result {
            Ok(()) => true,
            Err(StoreError::Quarantined) => {
                let level = match self {
                    Self::RetainedDeletion | Self::DestinationCleanup | Self::SourceCleanup => {
                        crate::logging::Level::Warn
                    }
                    _ => crate::logging::Level::Info,
                };
                skipped(level, self.code(), job);
                false
            }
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

    #[test]
    fn quarantine_reports_job_and_stage_without_payload_and_warns_after_cleanup() {
        use crate::logging::Level::{Info, Warn};
        let mut codes = std::collections::BTreeSet::new();
        for (write, level, stage) in [
            (Write::Problem, Info, "delivery_problem_persist_failed"),
            (
                Write::BindingRefusal,
                Info,
                "destination_refusal_persist_failed",
            ),
            (Write::Capacity, Info, "delivery_capacity_persist_failed"),
            (Write::Deferral, Info, "delivery_deferral_persist_failed"),
            (Write::Retry, Info, "delivery_retry_persist_failed"),
            (
                Write::RetainedDeletion,
                Warn,
                "retained_deletion_persist_failed",
            ),
            (
                Write::DestinationCleanup,
                Warn,
                "destination_cleanup_persist_failed",
            ),
            (Write::SourceCleanup, Warn, "source_cleanup_persist_failed"),
        ] {
            assert!(codes.insert(write.refusal_code()), "stages would coalesce");
            assert!(write.refusal_code().len() <= 64);
            assert!(
                write
                    .refusal_code()
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_')
            );
            let lifecycle = Lifecycle::new(Arc::new(AtomicBool::new(false)), 5);
            let mut reports = Vec::new();
            assert!(!write.persist_with(
                &lifecycle,
                71,
                Err(StoreError::Quarantined),
                |level, stage, job| reports.push((level, stage, job)),
            ));
            assert_eq!(reports, vec![(level, stage, 71)]);
            assert!(!lifecycle.stop.load(std::sync::atomic::Ordering::Acquire));
            assert!(lifecycle.result().is_ok());
            assert!(write.persist_with(&lifecycle, 71, Ok(()), |_, _, _| {
                panic!("successful result reported as quarantine")
            }));
            assert!(!write.persist_with(
                &lifecycle,
                71,
                Err(StoreError::CorruptState),
                |_, _, _| panic!("storage failure reported as quarantine"),
            ));
            assert!(lifecycle.result().is_err());
        }
    }
}
