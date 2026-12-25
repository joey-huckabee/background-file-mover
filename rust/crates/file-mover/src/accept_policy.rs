//! Connection-local accept failures do not invalidate a configured listener.
use std::io;

pub(crate) fn classify<T>(result: io::Result<T>, stopping: bool) -> io::Result<Option<T>> {
    if stopping {
        return Ok(None); // Caller drops any just-accepted stream and drains normally.
    }
    match result {
        Ok(stream) => Ok(Some(stream)),
        Err(error) if retryable(&error) => Ok(None),
        Err(error) => Err(error),
    }
}
fn retryable(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        | io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
        | io::ErrorKind::OutOfMemory)
        // Linux accept(2) pending connection errors and temporary resource pressure.
        // EBADF/EINVAL and unknown errors remain fatal, as do endpoint validators.
        || matches!(error.raw_os_error(), Some(12 | 23 | 24 | 64 | 65 | 71 | 92 | 95
            | 100 | 101 | 102 | 103 | 105 | 111 | 112 | 113))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_accept_errors_retry_without_losing_the_next_connection() {
        for errno in [
            4, 11, 12, 23, 24, 64, 65, 71, 92, 95, 100, 101, 102, 103, 104, 105, 111, 112, 113,
        ] {
            assert_eq!(
                classify::<u8>(Err(io::Error::from_raw_os_error(errno)), false).unwrap(),
                None
            );
            assert_eq!(classify(Ok(7), false).unwrap(), Some(7));
        }
        for errno in [9, 13, 22] {
            let error =
                classify::<u8>(Err(io::Error::from_raw_os_error(errno)), false).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(errno));
        }
    }
    #[test]
    fn shutdown_discards_accept_result_but_keeps_existing_lifecycle_failure() {
        assert_eq!(classify(Ok(7), true).unwrap(), None);
        assert_eq!(
            classify::<u8>(Err(io::Error::from_raw_os_error(4)), true).unwrap(),
            None
        );
        let lifecycle = crate::control::Lifecycle::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            5,
        );
        lifecycle.request_failure("instance_guard_invalid");
        lifecycle.request_shutdown();
        let _ = classify::<u8>(Err(io::Error::from_raw_os_error(4)), true).unwrap();
        assert!(lifecycle.result().is_err());
    }
}
