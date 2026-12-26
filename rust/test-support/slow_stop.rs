pub const THREAD_NAMES: &[&str] = &[
    "unavailable",
    "file-mover",
    "qualification-d",
    "qualification-r",
    "mover-sqlite",
    "mover-read-moni",
    "mover-read-0",
    "mover-read-1",
    "mover-read-2",
    "mover-read-3",
    "mover-read-4",
    "mover-read-5",
    "mover-read-6",
    "mover-read-7",
    "mover-status",
    "mover-local-cla",
    "mover-local-del",
    "mover-delivery-",
    "mover-source-sp",
    "mover-source-bo",
    "mover-lifecycle",
    "mover-account",
    "mover-notify",
    "mover-log-stder",
    "mover-log-file",
    "mover-tls-loade",
    "mover-tls-ipc",
    "mover-tls-execu",
    "admin-verifier",
    "lab-signal",
    "tokio-runtime-w",
];
pub const KERNEL_WAITS: &[&str] = &[
    "unavailable",
    "0",
    "do_epoll_wait",
    "ep_poll",
    "futex_do_wait",
    "futex_wait_queue_me",
    "futex_wait_queue",
    "futex_wait",
    "futex_wait_multiple",
    "do_futex",
    "hrtimer_nanosleep",
    "do_nanosleep",
    "pipe_read",
    "pipe_write",
    "wait_woken",
    "do_wait",
    "kernel_wait4",
    "wait_for_completion",
    "wait_for_completion_killable",
    "wait_for_completion_io",
    "wait_for_completion_state",
    "bit_wait",
    "bit_wait_io",
    "folio_wait_bit_common",
    "filemap_fdatawait_range",
    "io_schedule",
    "schedule",
    "schedule_timeout",
    "schedule_hrtimeout_range_clock",
    "jbd2_log_wait_commit",
    "jbd2_complete_transaction",
    "wait_on_page_bit_common",
    "wait_on_page_bit",
    "wait_on_buffer",
    "__wait_on_buffer",
    "balance_dirty_pages",
    "balance_dirty_pages_ratelimited",
    "nfs_wait_bit_killable",
    "nfs_wait_on_request",
    "nfs_wait_on_seqid",
    "rpc_wait_bit_killable",
    "rpc_wait_for_completion_task",
    "xprt_wait_for_buffer_space",
    "__skb_wait_for_more_packets",
    "unix_stream_read_generic",
    "unix_stream_data_wait",
    "inet_csk_accept",
    "do_sys_poll",
    "poll_schedule_timeout",
    "do_select",
    "sk_wait_data",
];

fn number(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}
fn fields(text: &str, keys: &[&str]) -> bool {
    let values = text.split(' ').collect::<Vec<_>>();
    values.len() == keys.len()
        && values.iter().zip(keys).all(|(v, k)| {
            v.strip_prefix(&format!("{k}=")).is_some_and(|n| match *k {
                "truncated" => matches!(n, "true" | "false"),
                _ => number(n),
            })
        })
}
/// Closed grammar: never replay arbitrary child output on successful tests.
pub fn valid(line: &str) -> bool {
    if line.len() > 10000 || !line.is_ascii() {
        return false;
    }
    let Some(rest) = line.strip_prefix("file-mover-test: slow_stop threshold_s=5 ") else {
        return false;
    };
    let Some((head, rest)) = rest
        .split_once(" stop_threads ")
        .or_else(|| rest.split_once(" stop_threads="))
    else {
        return false;
    };
    if !fields(head, &["pid", "elapsed_ms"]) {
        return false;
    }
    let Some((threads, pressure)) = rest.rsplit_once(" io_pressure=[") else {
        return false;
    };
    let Some(pressure) = pressure.strip_suffix(']') else {
        return false;
    };
    let psi = if pressure == "unavailable" {
        true
    } else {
        let tokens = pressure.split(' ').collect::<Vec<_>>();
        tokens.len() == 8
            && tokens
                .iter()
                .zip([
                    "some_avg10",
                    "some_avg60",
                    "some_avg300",
                    "some_total",
                    "full_avg10",
                    "full_avg60",
                    "full_avg300",
                    "full_total",
                ])
                .all(|(token, key)| {
                    token.strip_prefix(&format!("{key}=")).is_some_and(|v| {
                        if key.ends_with("total") {
                            number(v)
                        } else {
                            !v.is_empty()
                                && v.len() <= 20
                                && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                                && v.parse::<f64>().is_ok_and(|n| n.is_finite())
                        }
                    })
                })
    };
    if !psi {
        return false;
    }
    if matches!(threads, "unavailable=gone" | "unavailable=read_error") {
        return true;
    }
    let Some(threads) = threads.strip_prefix('[') else {
        return false;
    };
    let Some((rows, tail)) = threads.rsplit_once("] ") else {
        return false;
    };
    if !fields(tail, &["truncated", "vanished", "errors", "capture_ms"]) {
        return false;
    }
    rows.is_empty()
        || rows.split("; ").all(|row| {
            let f = row.split(' ').collect::<Vec<_>>();
            f.len() == 5
                && f[0] == "stop_thread"
                && f[1].strip_prefix("tid=").is_some_and(number)
                && f[2]
                    .strip_prefix("comm=")
                    .is_some_and(|v| THREAD_NAMES.contains(&v) || v == "[redacted]")
                && f[3].strip_prefix("state=").is_some_and(|v| {
                    v == "unavailable" || (v.len() == 1 && "RSDZTtXxKWPI".contains(v))
                })
                && f[4]
                    .strip_prefix("wchan=")
                    .is_some_and(|v| KERNEL_WAITS.contains(&v) || v == "[redacted]")
        })
}
pub fn emit(line: &str) {
    use std::io::Write;
    if valid(line) {
        let _ = writeln!(std::io::stderr(), "\n{line}");
    }
}
