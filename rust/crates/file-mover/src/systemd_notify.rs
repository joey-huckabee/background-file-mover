//! Best-effort lifecycle notifications only. No watchdog and no custody.
use std::{
    ffi::OsString,
    io,
    os::{
        linux::net::SocketAddrExt,
        unix::{
            ffi::OsStrExt,
            net::{SocketAddr, UnixDatagram},
        },
    },
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
const STARTING: u8 = 0;
const READY: u8 = 1;
const STOPPING: u8 = 2;
const FAILED: u8 = 3;
const POLL: Duration = Duration::from_millis(10);
const RETRY: Duration = Duration::from_millis(100);
const DRAIN: Duration = Duration::from_millis(250);
const READY_BYTES: &[u8] = b"READY=1\nSTATUS=Ready";
const STOP_BYTES: &[u8] = b"STOPPING=1\nSTATUS=Stopping";
const FAILED_BYTES: &[u8] = b"STOPPING=1\nSTATUS=Stopping after service failure";
struct Shared {
    phase: AtomicU8,
    quit: AtomicBool,
    deadline: OnceLock<Instant>,
}
#[derive(Clone)]
pub(crate) struct Publisher(Arc<Shared>);
impl Publisher {
    pub(crate) fn ready(&self) {
        let _ = self
            .0
            .phase
            .compare_exchange(STARTING, READY, Ordering::AcqRel, Ordering::Acquire);
    }
    pub(crate) fn stopping(&self, failed: bool, first_stop: Instant, budget: u32) {
        let _ = self
            .0
            .deadline
            .set(first_stop + Duration::from_secs(budget.into()));
        self.0
            .phase
            .fetch_max(if failed { FAILED } else { STOPPING }, Ordering::AcqRel);
    }
}
pub(crate) struct Guard {
    pub(crate) publisher: Publisher,
    thread: Option<JoinHandle<()>>,
}
fn address(value: &std::ffi::OsStr) -> io::Result<SocketAddr> {
    let bytes = value.as_bytes();
    if bytes.len() < 2 || bytes.len() > 108 || bytes.contains(&0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    match bytes[0] {
        b'@' => SocketAddr::from_abstract_name(&bytes[1..]),
        b'/' => SocketAddr::from_pathname(std::path::Path::new(value)),
        _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
    }
}
fn warning() {
    // Never echo the environment, endpoint, OS error or arbitrary status text.
    crate::logging::diagnostic_line!(
        Warn,
        "systemd_notify_unavailable",
        None,
        None,
        eprintln!(
            "file-mover: systemd notification unavailable; lifecycle delivery is best effort"
        )
    );
}
pub(crate) fn start(value: Option<OsString>) -> Option<Guard> {
    let value = value?; // Unset creates no socket, thread, warning or registry.
    let endpoint = match address(&value) {
        Ok(endpoint) => endpoint,
        Err(_) => {
            warning();
            return None;
        }
    };
    match Guard::spawn(move || {
        let socket = UnixDatagram::unbound()?;
        socket.set_nonblocking(true)?;
        socket.connect_addr(&endpoint)?;
        Ok(socket)
    }) {
        Ok(guard) => Some(guard),
        Err(_) => {
            warning();
            None
        }
    }
}
impl Guard {
    fn spawn(
        connect: impl FnMut() -> io::Result<UnixDatagram> + Send + 'static,
    ) -> io::Result<Self> {
        let publisher = Publisher(Arc::new(Shared {
            phase: AtomicU8::new(STARTING),
            quit: AtomicBool::new(false),
            deadline: OnceLock::new(),
        }));
        let shared = publisher.0.clone();
        let thread = thread::Builder::new()
            .name("mover-notify".into())
            .spawn(move || run(shared, connect))?;
        Ok(Self {
            publisher,
            thread: Some(thread),
        })
    }
}
fn run(shared: Arc<Shared>, mut connect: impl FnMut() -> io::Result<UnixDatagram>) {
    let mut socket: Option<UnixDatagram> = None;
    let (mut ready_sent, mut stop_sent, mut warned) = (false, false, false);
    let mut retry_at = Instant::now();
    loop {
        let phase = shared.phase.load(Ordering::Acquire);
        let quit = shared.quit.load(Ordering::Acquire);
        let bytes = match phase {
            READY if !ready_sent && !stop_sent => Some(READY_BYTES),
            STOPPING if !stop_sent => Some(STOP_BYTES),
            FAILED if !stop_sent => Some(FAILED_BYTES),
            _ => None,
        };
        if let Some(bytes) = bytes
            && (quit || Instant::now() >= retry_at)
        {
            match socket.as_ref() {
                None => match connect() {
                    Ok(connected) => {
                        socket = Some(connected);
                        // Connect/path lookup may have stalled. Re-read phase
                        // before sending; a superseded Ready must not escape.
                        continue;
                    }
                    Err(_) => {
                        if !warned {
                            warning();
                            warned = true;
                        }
                        retry_at = Instant::now() + RETRY;
                    }
                },
                Some(_) if shared.phase.load(Ordering::Acquire) != phase => continue,
                Some(connected) => match connected.send(bytes) {
                    Ok(n) if n == bytes.len() => {
                        if phase == READY {
                            ready_sent = true;
                        } else {
                            stop_sent = true;
                        }
                    }
                    _ => {
                        if !warned {
                            warning();
                            warned = true;
                        }
                        socket = None;
                        retry_at = Instant::now() + RETRY;
                    }
                },
            }
        }
        if quit {
            break;
        } // One best-effort final stop attempt, never an unbounded flush.
        thread::sleep(POLL);
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.publisher.0.phase.fetch_max(STOPPING, Ordering::AcqRel);
        self.publisher.0.quit.store(true, Ordering::Release);
        let until = (Instant::now() + DRAIN).min(
            self.publisher
                .0
                .deadline
                .get()
                .copied()
                .unwrap_or_else(|| Instant::now() + DRAIN),
        );
        if let Some(handle) = self.thread.take() {
            while !handle.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(1));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
            // Otherwise process exit ends this auxiliary sender. It owns only
            // its socket/phase record, never a Store/InstanceGuard/payload lease.
        }
    }
}
pub(crate) fn child(mut command: Command) -> Command {
    for name in ["NOTIFY_SOCKET", "WATCHDOG_USEC", "WATCHDOG_PID"] {
        command.env_remove(name);
    }
    command
}

#[cfg(test)]
mod tests;
