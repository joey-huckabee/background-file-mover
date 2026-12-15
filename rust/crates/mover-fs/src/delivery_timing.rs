//! Opt-in qualification telemetry only. Never transfer authority or stdout/stderr IPC.
#[must_use]
pub struct Span {
    #[cfg(feature = "nfs-qualification")]
    active: Option<Active>,
}
#[cfg(feature = "nfs-qualification")]
struct Active {
    stage: &'static str,
    job: i64,
    file: i64,
    allocation: i64,
    began: std::time::Instant,
    unix_us: u64,
}
#[inline]
pub fn span(stage: &'static str, job: i64, file: i64, allocation: i64) -> Span {
    #[cfg(feature = "nfs-qualification")]
    {
        Span {
            active: output::sink().map(|_| Active {
                stage,
                job,
                file,
                allocation,
                began: std::time::Instant::now(),
                unix_us: output::unix_us(),
            }),
        }
    }
    #[cfg(not(feature = "nfs-qualification"))]
    {
        let _ = (stage, job, file, allocation);
        Span {}
    }
}
#[inline]
pub fn point(stage: &'static str) {
    #[cfg(feature = "nfs-qualification")]
    if output::sink().is_some() {
        output::record(stage, 0, -1, 0, output::unix_us(), None);
    }
    #[cfg(not(feature = "nfs-qualification"))]
    let _ = stage;
}
impl Drop for Span {
    fn drop(&mut self) {
        #[cfg(feature = "nfs-qualification")]
        if let Some(active) = &self.active {
            output::record(
                active.stage,
                active.job,
                active.file,
                active.allocation,
                active.unix_us,
                Some(active.began.elapsed().as_micros().min(u64::MAX as u128) as u64),
            );
        }
    }
}
#[cfg(feature = "nfs-qualification")]
mod output {
    use crate::*;
    use std::{
        os::unix::net::UnixDatagram,
        sync::{
            OnceLock,
            atomic::{AtomicUsize, Ordering},
        },
        time::{SystemTime, UNIX_EPOCH},
    };
    const LIMIT: usize = 4096;
    static SINK: OnceLock<Option<UnixDatagram>> = OnceLock::new();
    static ROWS: AtomicUsize = AtomicUsize::new(0);
    pub(super) fn unix_us() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros()
            .min(u64::MAX as u128) as u64
    }
    fn open(path: &str) -> Option<UnixDatagram> {
        let dir = root(path).ok()?;
        let owner = owned_directory(&dir, true).ok()?;
        if fs::fstatfs(&dir).ok()?.f_type == 0x6969 {
            return None;
        }
        let stat = fs::statat(&dir, "events.sock", AtFlags::SYMLINK_NOFOLLOW).ok()?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::Socket
            || stat.st_uid != owner.uid
            || stat.st_mode & 0o7777 != 0o600
        {
            return None;
        }
        let socket = UnixDatagram::unbound().ok()?;
        socket.set_nonblocking(true).ok()?;
        socket
            .connect(std::path::Path::new(path).join("events.sock"))
            .ok()?;
        Some(socket)
    }
    pub(super) fn sink() -> Option<&'static UnixDatagram> {
        SINK.get_or_init(|| {
            std::env::var("FILE_MOVER_QUALIFICATION_DELIVERY_TIMINGS")
                .ok()
                .and_then(|path| open(&path))
        })
        .as_ref()
    }
    pub(super) fn record(
        stage: &'static str,
        job: i64,
        file: i64,
        allocation: i64,
        started: u64,
        elapsed: Option<u64>,
    ) {
        let Some(sink) = sink() else {
            return;
        };
        let row = ROWS.fetch_add(1, Ordering::Relaxed);
        if row > LIMIT {
            return;
        }
        let role = if std::thread::current().name() == Some("mover-sqlite") {
            "sqlite_owner"
        } else {
            "worker_or_coordinator"
        };
        let value = serde_json::json!({"version":1,"pid":std::process::id(),"row":row,"role":role,
            "stage":if row == LIMIT { "profile_cap" } else { stage },
            "job":job,"file":file,"allocation":allocation,
            "started_unix_us":started,"elapsed_us":elapsed});
        if let Ok(bytes) = serde_json::to_vec(&value) {
            // Advisory nonblocking datagram: no new I/O fsyncs, worker stdout/
            // stderr frames, sleeps, custody, transfer errors or protocol waits.
            let _ = sink.send(&bytes);
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        #[test]
        fn telemetry_uses_only_a_private_local_socket_and_rejects_other_objects() {
            let path = std::env::temp_dir().join(format!(
                "delivery-profile-{}-{}",
                std::process::id(),
                unix_us()
            ));
            std::fs::create_dir(&path).unwrap();
            let directory = Directory(path);
            std::fs::set_permissions(&directory.0, std::fs::Permissions::from_mode(0o700)).unwrap();
            let path = directory.0.join("events.sock");
            let receiver = UnixDatagram::bind(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            receiver
                .set_read_timeout(Some(std::time::Duration::from_millis(100)))
                .unwrap();
            let sender = open(directory.0.to_str().unwrap()).unwrap();
            sender.send(b"control").unwrap();
            let mut bytes = [0; 8];
            assert_eq!(receiver.recv(&mut bytes).unwrap(), 7);
            assert_eq!(&bytes[..7], b"control");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(open(directory.0.to_str().unwrap()).is_none());
            std::fs::remove_file(&path).unwrap();
            std::fs::write(&path, b"not a socket").unwrap();
            assert!(open(directory.0.to_str().unwrap()).is_none());
        }
    }
}

#[cfg(all(test, not(feature = "nfs-qualification")))]
mod tests {
    use super::*;
    #[test]
    fn production_span_has_no_clock_or_endpoint_state() {
        assert_eq!(std::mem::size_of::<Span>(), 0);
        drop(span("control", 1, 0, 0));
        point("control");
    }
}
