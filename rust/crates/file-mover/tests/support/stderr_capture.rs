//! Test-parent-only bounded drain: daemon logging/ownership are unchanged.
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Result},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    process::ChildStderr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};
const CAP: usize = 65536;
#[derive(Default)]
struct Tail {
    bytes: VecDeque<u8>,
    omitted: usize,
    eof: bool,
    error: Option<&'static str>,
}
pub(super) struct Capture {
    tail: Arc<Mutex<Tail>>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}
impl Capture {
    pub(super) fn start(stderr: ChildStderr) -> Result<Self> {
        // Independent nonblocking read description; daemon write flags unchanged.
        let file = File::options()
            .read(true)
            .custom_flags(0x800)
            .open(format!("/proc/self/fd/{}", stderr.as_raw_fd()))?;
        Self::from_file(file)
    }
    fn from_file(mut file: File) -> Result<Self> {
        let tail = Arc::new(Mutex::new(Tail::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let state = tail.clone();
        let stopping = stop.clone();
        let join = std::thread::Builder::new()
            .name("api-stderr".into())
            .spawn(move || {
                let mut bytes = [0; 4096];
                let mut final_reads = 0;
                loop {
                    let finishing = stopping.load(Ordering::Acquire);
                    if finishing {
                        final_reads += 1;
                        if final_reads > 16 {
                            break;
                        }
                    }
                    match file.read(&mut bytes) {
                        Ok(0) => {
                            state.lock().unwrap().eof = true;
                            break;
                        }
                        Ok(n) => {
                            let mut tail = state.lock().unwrap();
                            tail.bytes.extend(&bytes[..n]);
                            let excess = tail.bytes.len().saturating_sub(CAP);
                            tail.bytes.drain(..excess);
                            tail.omitted += excess;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => (),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if finishing {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => {
                            state.lock().unwrap().error = Some("read_error");
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            tail,
            stop,
            join: Mutex::new(Some(join)),
        })
    }
    pub(super) fn finish(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.lock().unwrap().take()
            && join.join().is_err()
        {
            self.tail.lock().unwrap_or_else(|p| p.into_inner()).error =
                Some("capture_thread_panicked");
        }
    }
    pub(super) fn bytes(&self) -> Vec<u8> {
        self.tail
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .bytes
            .iter()
            .copied()
            .collect()
    }
    pub(super) fn summary(&self) -> String {
        let tail = self.tail.lock().unwrap_or_else(|p| p.into_inner());
        format!(
            "capture_eof={} capture_omitted={} capture_error={}",
            tail.eof,
            tail.omitted,
            tail.error.unwrap_or("none")
        )
    }
    pub(super) fn complete_bytes(&self) -> Vec<u8> {
        self.finish();
        let tail = self.tail.lock().unwrap_or_else(|p| p.into_inner());
        assert!(
            tail.eof && tail.omitted == 0 && tail.error.is_none(),
            "complete stderr unavailable: eof={} omitted={} error={:?}",
            tail.eof,
            tail.omitted,
            tail.error
        );
        tail.bytes.iter().copied().collect()
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.finish();
    }
}

#[test]
fn drains_more_than_pipe_capacity_and_keeps_bounded_newest_tail() {
    use std::{
        process::{Command, Stdio},
        time::Instant,
    };
    let mut child = Command::new("/bin/sh")
        .args(["-c", "head -c 262144 /dev/zero >&2; printf END >&2"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let capture = Capture::start(child.stderr.take().unwrap()).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stderr writer blocked");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    capture.finish();
    let tail = capture.tail.lock().unwrap();
    assert!(tail.eof && tail.omitted > 0 && tail.bytes.len() <= CAP);
    assert!(
        tail.bytes
            .iter()
            .copied()
            .collect::<Vec<_>>()
            .ends_with(b"END")
    );
}
#[test]
fn finish_never_waits_for_a_descendant_held_stderr_eof() {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let (reader, _held_writer) = UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    let owned: OwnedFd = reader.into();
    let capture = Capture::from_file(File::from(owned)).unwrap();
    let started = std::time::Instant::now();
    capture.finish();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!capture.tail.lock().unwrap().eof);
}
