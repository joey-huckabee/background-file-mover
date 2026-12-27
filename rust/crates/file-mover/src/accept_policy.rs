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
        || matches!(error.raw_os_error(), Some(1 | 12 | 23 | 24 | 64 | 71 | 92 | 95
            | 100 | 101 | 102 | 103 | 105 | 111 | 112 | 113))
}

#[derive(Default)]
pub(crate) struct Warnings {
    last: Option<std::time::Instant>,
}
impl Warnings {
    fn due(&mut self, now: std::time::Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last).as_secs() < 30)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
    pub(crate) fn report(&mut self, error: &io::Error, listener: &'static str) {
        if error.kind() != io::ErrorKind::WouldBlock
            && retryable(error)
            && self.due(std::time::Instant::now())
        {
            crate::logging::diagnostic_line!(
                Warn,
                "listener_accept_retry",
                None,
                None,
                Some(crate::logging::Detail::error(error)),
                eprintln!(
                    "Listener accept retry: listener={listener} errno={:?}",
                    error.raw_os_error()
                )
            );
        }
    }
}

/// Keep ownership local until both fallible descriptor operations succeed.
#[derive(Default)]
pub(crate) struct TlsHandoff {
    #[cfg(feature = "nfs-qualification")]
    injected: bool,
}
impl TlsHandoff {
    fn fault(&mut self, audience: &str, operation: &str) -> io::Result<()> {
        #[cfg(feature = "nfs-qualification")]
        if !self.injected
            && std::env::var("FILE_MOVER_QUALIFICATION_TLS_FD_FAULT")
                .ok()
                .as_deref()
                == Some(&format!("{audience}_{operation}"))
        {
            self.injected = true;
            return Err(io::Error::from_raw_os_error(24));
        }
        let _ = (audience, operation);
        Ok(())
    }
    pub(crate) fn prepare(
        &mut self,
        stream: tokio::net::TcpStream,
        audience: &'static str,
    ) -> io::Result<(std::net::TcpStream, std::sync::Arc<std::net::TcpStream>)> {
        self.fault(audience, "into_std")?;
        let stream = stream.into_std()?;
        self.fault(audience, "clone")?;
        let socket = std::sync::Arc::new(stream.try_clone()?);
        Ok((stream, socket))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_accept_errors_retry_without_losing_the_next_connection() {
        for errno in [
            1, 4, 11, 12, 23, 24, 64, 71, 92, 95, 100, 101, 102, 103, 104, 105, 111, 112, 113,
        ] {
            assert_eq!(
                classify::<u8>(Err(io::Error::from_raw_os_error(errno)), false).unwrap(),
                None
            );
            assert_eq!(classify(Ok(7), false).unwrap(), Some(7));
        }
        for errno in [9, 13, 22, 65] {
            let error =
                classify::<u8>(Err(io::Error::from_raw_os_error(errno)), false).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(errno));
        }
    }
    #[test]
    fn shutdown_drops_the_accepted_connection_without_admitting_it() {
        struct Connection(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Connection {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        assert!(
            classify(Ok(Connection(dropped.clone())), true)
                .unwrap()
                .is_none()
        );
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            classify::<u8>(Err(io::Error::from_raw_os_error(4)), true).unwrap(),
            None
        );
    }
    #[test]
    fn retry_warnings_are_rate_limited_and_idle_wouldblock_is_silent() {
        let mut warnings = Warnings::default();
        warnings.report(&io::Error::from(io::ErrorKind::WouldBlock), "control");
        assert!(warnings.last.is_none());
        let now = std::time::Instant::now();
        assert!(warnings.due(now));
        assert!(!warnings.due(now + std::time::Duration::from_secs(29)));
        assert!(warnings.due(now + std::time::Duration::from_secs(30)));
    }
}
