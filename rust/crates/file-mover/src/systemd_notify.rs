//! Best-effort lifecycle and component-validated watchdog notifications; no custody.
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
/// Public, secret-free durations for the opt-in synthetic manager lab only.
pub(crate) enum StartupPhase {
    DaemonPreflight,
    WriterValidation,
    ReadPool,
}
pub(crate) fn startup_timing_line(phase: StartupPhase, elapsed: Duration) -> String {
    let phase = match phase {
        StartupPhase::DaemonPreflight => "daemon_preflight",
        StartupPhase::WriterValidation => "writer_full_validation",
        StartupPhase::ReadPool => "reader_pool_open",
    };
    format!(
        "file-mover: lab_startup_timing {phase}_us={}",
        elapsed.as_micros()
    )
}
const STARTING: u8 = 0;
const READY: u8 = 1;
const STOPPING: u8 = 2;
const FAILED: u8 = 3;
const RETRY: Duration = Duration::from_millis(100);
const DRAIN: Duration = Duration::from_millis(250);
const READY_BYTES: &[u8] = b"READY=1\nSTATUS=Ready";
const STOP_BYTES: &[u8] = b"STOPPING=1\nSTATUS=Stopping";
const FAILED_BYTES: &[u8] = b"STOPPING=1\nSTATUS=Stopping after service failure";
struct Shared {
    phase: AtomicU8,
    quit: AtomicBool,
    deadline: OnceLock<Instant>,
    wake: OnceLock<thread::Thread>,
    watch: Option<Watch>,
}
struct Watch {
    timing: crate::watchdog::Timing,
    registry: crate::watchdog::Registry,
}

#[derive(Clone)]
pub(crate) struct Publisher(Arc<Shared>);
impl Publisher {
    fn wake(&self) {
        if let Some(thread) = self.0.wake.get() {
            thread.unpark();
        }
    }
    pub(crate) fn configure(&self, config: &crate::Config) -> bool {
        self.0
            .watch
            .as_ref()
            .is_none_or(|w| w.registry.configure(config))
    }
    pub(crate) fn progress(
        &self,
        key: crate::watchdog::Key,
    ) -> Result<Option<mover_store::liveness::Progress>, ()> {
        self.0
            .watch
            .as_ref()
            .map_or(Ok(None), |w| w.registry.register(key).map(Some))
    }
    pub(crate) fn seal(&self) -> bool {
        self.0.watch.as_ref().is_none_or(|w| w.registry.seal())
    }
    pub(crate) fn ready(&self) {
        let _ = self
            .0
            .phase
            .compare_exchange(STARTING, READY, Ordering::AcqRel, Ordering::Acquire);
        self.wake();
    }
    pub(crate) fn stopping(&self, failed: bool, first_stop: Instant, budget: u32) {
        let _ = self
            .0
            .deadline
            .set(first_stop + Duration::from_secs(budget.into()));
        self.0
            .phase
            .fetch_max(if failed { FAILED } else { STOPPING }, Ordering::AcqRel);
        self.wake();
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
pub(crate) fn start(
    value: Option<OsString>,
    timing: Option<crate::watchdog::Timing>,
) -> Option<Guard> {
    let value = value?; // Unset creates no socket, thread, warning or registry.
    let endpoint = match address(&value) {
        Ok(endpoint) => endpoint,
        Err(_) => {
            warning();
            return None;
        }
    };
    match Guard::spawn_profile(
        move || {
            let socket = UnixDatagram::unbound()?;
            socket.set_nonblocking(true)?;
            socket.connect_addr(&endpoint)?;
            Ok(socket)
        },
        timing,
    ) {
        Ok(guard) => Some(guard),
        Err(_) => {
            warning();
            None
        }
    }
}
impl Guard {
    #[cfg(test)]
    fn spawn(
        connect: impl FnMut() -> io::Result<UnixDatagram> + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn_profile(connect, None)
    }
    fn spawn_profile(
        connect: impl FnMut() -> io::Result<UnixDatagram> + Send + 'static,
        timing: Option<crate::watchdog::Timing>,
    ) -> io::Result<Self> {
        let publisher = Publisher(Arc::new(Shared {
            phase: AtomicU8::new(STARTING),
            quit: AtomicBool::new(false),
            deadline: OnceLock::new(),
            wake: OnceLock::new(),
            watch: timing.map(|timing| Watch {
                timing,
                registry: crate::watchdog::Registry::new(),
            }),
        }));
        let shared = publisher.0.clone();
        let thread = thread::Builder::new()
            .name("mover-notify".into())
            .spawn(move || run(shared, connect))?;
        let _ = publisher.0.wake.set(thread.thread().clone());
        Ok(Self {
            publisher,
            thread: Some(thread),
        })
    }
}
#[derive(Clone, Copy)]
enum Message {
    Ready,
    Stop,
    Status,
    Heartbeat,
}
fn run(shared: Arc<Shared>, mut connect: impl FnMut() -> io::Result<UnixDatagram>) {
    use crate::watchdog::Health;
    let mut socket: Option<UnixDatagram> = None;
    let (mut ready_sent, mut stop_sent, mut warned) = (false, false, false);
    let mut retry_at = Instant::now();
    let mut next_heartbeat = Instant::now();
    let mut next_evaluate = Instant::now();
    let mut health = Health::Stale;
    let mut last_health = Health::Fresh;
    let mut pending_status: Option<&'static [u8]> = None;
    let mut heartbeat_pending = false;
    loop {
        let now = Instant::now();
        let phase = shared.phase.load(Ordering::Acquire);
        let quit = shared.quit.load(Ordering::Acquire);
        if phase == READY
            && ready_sent
            && let Some(watch) = &shared.watch
        {
            if now >= next_evaluate {
                health = watch.registry.health(now, watch.timing.freshness);
                next_evaluate = now + Duration::from_secs(1).min(watch.timing.interval / 8);
                if health != last_health {
                    pending_status = Some(match health {
                        Health::Fresh => b"STATUS=Ready",
                        Health::Degraded => b"STATUS=Supervised operation pending; supervisor live",
                        Health::Stale => b"STATUS=Critical loop progress stale",
                    });
                    if health == Health::Stale {
                        let component = watch.registry.stale_component(now, watch.timing.freshness);
                        crate::logging::diagnostic_line!(
                            Warn,
                            "systemd_progress_stale",
                            None,
                            None,
                            eprintln!(
                                "file-mover: critical loop {component:?} progress stale; watchdog heartbeat withheld"
                            )
                        );
                    }
                    last_health = health;
                }
            }
            if now >= next_heartbeat {
                next_heartbeat = now + watch.timing.heartbeat;
                heartbeat_pending = health != Health::Stale;
            }
            if health == Health::Stale {
                heartbeat_pending = false;
            }
        }
        let message = match phase {
            READY if !ready_sent && !stop_sent => Some((Message::Ready, READY_BYTES)),
            STOPPING if !stop_sent => Some((Message::Stop, STOP_BYTES)),
            FAILED if !stop_sent => Some((Message::Stop, FAILED_BYTES)),
            READY if ready_sent && !stop_sent => {
                pending_status.map(|b| (Message::Status, b)).or_else(|| {
                    heartbeat_pending.then_some((Message::Heartbeat, b"WATCHDOG=1".as_slice()))
                })
            }
            _ => None,
        };
        if let Some((kind, bytes)) = message
            && (quit || now >= retry_at)
        {
            match socket.as_ref() {
                None => match connect() {
                    Ok(connected) => {
                        socket = Some(connected);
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
                Some(_)
                    if matches!(kind, Message::Heartbeat)
                        && shared.watch.as_ref().is_none_or(|w| {
                            w.registry.health(Instant::now(), w.timing.freshness) == Health::Stale
                        }) =>
                {
                    heartbeat_pending = false;
                }
                Some(connected) => match connected.send(bytes) {
                    Ok(n) if n == bytes.len() => match kind {
                        Message::Ready => {
                            ready_sent = true;
                            if let Some(w) = &shared.watch {
                                next_heartbeat = Instant::now() + w.timing.heartbeat;
                            }
                        }
                        Message::Stop => {
                            stop_sent = true;
                            heartbeat_pending = false;
                            pending_status = None;
                        }
                        Message::Status => pending_status = None,
                        Message::Heartbeat => heartbeat_pending = false,
                    },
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
        }
        let mut until = message.map(|_| retry_at.max(Instant::now()));
        if phase == READY && ready_sent && shared.watch.is_some() {
            let timer = next_evaluate.min(next_heartbeat);
            until = Some(until.map_or(timer, |u| u.min(timer)));
        }
        match until {
            Some(until) => thread::park_timeout(
                until
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1)),
            ),
            None => thread::park(),
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.publisher.0.phase.fetch_max(STOPPING, Ordering::AcqRel);
        self.publisher.0.quit.store(true, Ordering::Release);
        self.publisher.wake();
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
    for name in [
        "NOTIFY_SOCKET",
        "WATCHDOG_USEC",
        "WATCHDOG_PID",
        "FILE_MOVER_LAB_STARTUP_TIMINGS",
        "FILE_MOVER_QUALIFICATION_REACTOR_RENDEZVOUS",
    ] {
        command.env_remove(name);
    }
    command
}

#[cfg(test)]
mod tests;
