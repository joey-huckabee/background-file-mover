//! Qualification-only receipt of SIGTERM while shutdown_drain blocks the reactor.
//! Production uses the existing reactor task. This receiver owns and joins its
//! thread; it never advances or replaces the lifecycle's first shutdown deadline.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

pub struct Receiver {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn receipt(pid: u32, sequence: u64) -> String {
    format!("file-mover: lab_signal_received pid={pid} signal=SIGTERM sequence={sequence}")
}

impl Receiver {
    pub fn start(lifecycle: Arc<file_mover::control::Lifecycle>) -> std::io::Result<Option<Self>> {
        if std::env::var("FILE_MOVER_QUALIFICATION_PAUSE")
            .ok()
            .as_deref()
            != Some("shutdown_drain")
        {
            return Ok(None);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("lab-signal".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                runtime.block_on(async {
                    let mut signals = match tokio::signal::unix::signal(
                        tokio::signal::unix::SignalKind::terminate(),
                    ) {
                        Ok(signals) => signals,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                    if ready.send(Ok(())).is_err() {
                        return;
                    }
                    let mut sequence = 0;
                    while !stopping.load(Ordering::Acquire) {
                        match tokio::time::timeout(Duration::from_millis(25), signals.recv()).await
                        {
                            Ok(Some(())) => {
                                sequence += 1;
                                eprintln!("{}", receipt(std::process::id(), sequence));
                                lifecycle.signal_stop_received(
                                    file_mover::control::StopSignal::Terminate,
                                );
                            }
                            Ok(None) => break,
                            Err(_) => {}
                        }
                    }
                });
            })?;
        let receiver = Self {
            stop,
            thread: Some(thread),
        };
        started
            .recv()
            .map_err(|_| std::io::Error::other("qualification signal receiver exited"))??;
        Ok(Some(receiver))
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // Never panic during teardown, including an existing unwinding panic.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn receipt_is_fixed_and_pid_scoped() {
        assert_eq!(
            super::receipt(41, 2),
            "file-mover: lab_signal_received pid=41 signal=SIGTERM sequence=2"
        );
    }
}
