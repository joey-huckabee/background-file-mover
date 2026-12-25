# Stop-latency diagnostics

This increment adds evidence, not a shutdown-policy fix. The harness's signal
stop deadline remains **5 seconds**, and the fixture's configured shutdown
budget is unchanged. Neither the exit-1 form nor the SIGTERM-timeout form of the
stop failure is attributed by this change; the release block remains open.

## Daemon receipts

The SIGTERM and Ctrl-C handlers request the existing shutdown, then emit only:

```text
file-mover: stop_signal_received signal=SIGTERM
file-mover: stop_signal_received signal=SIGINT
```

The qualification-only SIGTERM receiver retains its existing PID/sequence
receipt and emits this receipt too. These mark handler processing, not every
kernel signal delivery (standard signals can coalesce). Operator stop requests
do not fabricate signal receipts. Requesting stop still latches the original
`first_stop` before the receipt; repeated requests never restart its deadline.

Immediately before the existing waits/drops, the daemon attempts one line:

```text
file-mover: shutdown_stage stage=claim_join elapsed_ms=4999
```

All times use monotonic elapsed milliseconds from that same `first_stop`.
The normal cleanup order is:

| Scope | Stages |
| --- | --- |
| Async serve cleanup | `connections`, `tls_executor`, `password_verifier`, `account_control`, `admin_ingress`, `endpoints`, `native_ingress`, `worker_drop` |
| `Worker::drop` | `worker_drain`, `readers`, `claim_queue_stop`, `status_join`, `claim_join`, `delivery_joins`, `worker_fields` |
| Serve cleanup return | `done` |
| Daemon return after outer teardown | `exit` |

`worker_drain` precedes the existing qualification pause. `worker_fields` is
**not** completion: automatic field destruction still follows (source-space
monitor, writer ownership, lifecycle server and logging). A gap there can be
compared with the deadline's thread sample. `done` means the explicit serve
cleanup returned, not that process exit or outer runtime/notifier destruction
has finished, and not that the lifecycle result is successful. Early-error
unwinding need not traverse the normal serve cleanup sequence; worker teardown
still emits its applicable stages. No wait/join/drop order or failure result is
changed.

Writes are best-effort and bounded to 512 bytes. Pipes/terminals use a separate
nonblocking descriptor; journal sockets use DONTWAIT/NOSIGNAL per send. Inherited
flags are never changed, no retry or fsync is added, and write errors cannot
become a new failure exit. A regular-file stderr retains its shared offset and
uses one write; an operator-provided filesystem sink can still delay that I/O.
No diagnostic thread or queue is added. Lost/partial output is not a completion
proof; the strict sanitizer rejects malformed receipt lines.

## Deadline thread sample

At the existing five-second deadline, before SIGKILL, the harness samples only
`/proc/PID/task/TID/comm`, the state field of `stat`, and `wchan`. It never reads
cmdline, environ, stacks, memory, descriptors or payloads. The sample appears
directly in the timeout panic even when private raw-stderr capture is disabled.
It is a changing observation, not an atomic kernel snapshot or custody evidence.

The collector enumerates at most 256 entries, retains at most 64 threads, caps
each file read (64/4096/256 bytes) and rendered data (8192 bytes), and checks a
100 ms loop budget. That is not a hard bound on an individual procfs syscall.
Truncation, vanished tasks, read errors and capture duration are reported.
ENOENT and ESRCH during enumeration/open/read mean a task disappeared, not a
panic. The `stat` comm string is discarded, including embedded parentheses.

Names and kernel wait symbols use closed allowlists; unknown values are
redacted, not echoed. TIDs and states are typed fields. Sanitized stderr keeps
only the fixed stage/signal formats with bounded numeric fields and safe thread
records; arbitrary body/path/credential words remain redacted. Its last-32-line
window retains up to 4096 ASCII bytes of the newest evidence. Existing private
raw capture stays opt-in, private and disabled in CI as before.

Sampling is failure-only overhead **after** deadline expiry, not an additional
grace/retry window. The harness still fails if the child exits during collection;
kill(ESRCH) is reaped so that race does not discard the exit diagnostics.

## Controls and coordinator commands

Controls cover fixed receipt grammar and first-stop stability; caps, malformed
stat/unknown-value redaction and disappearing-task errors; socket/pipe pressure,
broken sockets, unchanged descriptor flags and regular-file offset; and the
existing private capture/log-file controls. The OFF logging test still compares
all original stdout/stderr bytes exactly. It additionally requires one signal
receipt and the complete ordered stage sequence, removing **only validated**
records when comparing the original bytes across default/explicit OFF modes.

With the usual native gate flags/executable prerequisites:

```sh
cargo test -p file-mover --lib shutdown_trace
cargo test -p mover-fs --lib shutdown_diagnostic_tests
cargo test -p file-mover --test api stop_diagnostics
cargo test -p file-mover --test api logging_off_preserves_exact_readiness
```

Repeat with `--features nfs-qualification` for the corresponding artifacts.
Full native/SLES runs remain required. The normal-stop stage sequence is compiled
here; its real-daemon execution remains coordinator work. No test deadline,
service budget, release criterion, dependency, schema, trace status or gate is
relaxed.

## Worker verification (2026-12-25, supplemental)

Production and nfs-qualification workspace/all-test-target compile and Clippy
`-D warnings` passed with gate SQLite flags. Under x86-64 emulation: lifecycle
controls **5/5 per build**, sanitizer/thread-snapshot/private-capture controls
**6/6 per build**, bounded descriptor-write controls **3/3 per build**, existing
private log-file integration target **3/3 per build** (non-root UID 1003), and
the qualification receiver's existing receipt control **1/1**. These selected
runs had no skips or failed tests; they are not a full API/TLS/SLES pass.

Rustfmt, diff, new-Rust 100-column, 199/199 trace mapping and trace-decision
checks passed. The enhanced real-daemon OFF-output/stage-order test was compiled,
not executed here: the coordinator's native executable/namespace fixture is
still required. No attribution or native stop-latency result is inferred.

## Follow-up: final exit and partial proc visibility

The final `stage=exit` receipt is emitted immediately before the daemon `run()`
returns, after runtime, qualification signal receiver and notifier teardown.
It uses the same first-stop instant and does not imply successful exit.
Unreadable individual proc fields now appear as `unavailable`; other fields in
that thread row remain visible. Disappearing tasks (ENOENT/ESRCH) are still skipped.

When load diagnostics are off, the API fixture pipes daemon stderr without reading
it until stop. More than the pipe capacity (commonly 64 KiB) of stderr could block
an `eprintln!`, visible as `wchan=pipe_write`. This is a candidate only; neither the
SIGTERM hang nor the exit-1 stop failure has been attributed to it. This follow-up
does not change pipe draining, deadlines, activation or release criteria.

Follow-up worker checks: production/qualification workspace all-test-target
compile and Clippy passed; diagnostic controls 6/6 per build; production real-daemon
OFF-output/stage-order control 1/1; fmt and both trace checks passed. The first OFF
invocation lacked FILE_MOVER_TEST_EXECUTABLE and failed in fixture setup; the
corrected invocation passed. These are supplemental, not full native/SLES suites.
