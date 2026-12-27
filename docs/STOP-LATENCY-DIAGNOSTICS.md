# Stop-latency diagnostics

**User decision 2026-12-26:** every API Fixture signal stop now uses a
**5-second slow-stop threshold** and a **30-second hang deadline**, below the
daemon's unchanged 60-second fixture budget. At five seconds collect thread and
numeric I/O pressure evidence and emit one warning; keep waiting without failure.
At thirty seconds take fresh evidence, SIGKILL and fail. No tmpfs state relocation
or reduction in test concurrency is introduced. Activation remains OFF.

The #190 SIGTERM timeout is explained by the coordinator's single sample: a host
disk-write stall under parallel load (`mover-sqlite` in D at
`jbd2_log_wait_commit`, delivery join waiting) outlasted the test's five-second
deadline; the daemon's own 60-second budget was not exceeded. This is one sample,
not a measured distribution or proof about every stop failure. The distinct
**exit-1-on-SIGINT form remains unattributed and release-blocking**.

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

At the five-second warning and thirty-second failure boundaries, the harness samples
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

Sampling at five seconds does not fail or kill the child. At thirty seconds the
harness still fails if the child exits during collection;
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
here; its original real-daemon execution remained coordinator work. The later
user-approved harness deadline change is documented below; service budgets,
release criteria, dependencies, schema, trace statuses and gates are unchanged.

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


## Approved two-level harness policy (2026-12-26)

The fixed warning starts `file-mover-test: slow_stop threshold_s=5`, with numeric
PID/elapsed fields and sanitized thread records. `/proc/pressure/io`, when
available, is capped to 4096 input bytes and accepts only `some`/`full` records
with numeric avg10/avg60/avg300/total fields. Missing, unreadable or malformed
pressure data is reported as unavailable; no raw proc text is printed. Thread
sampling retains its existing bounds and privacy rules. The optional six-second
sample is not added. One central Fixture::stop_with_signal path applies the same
policy in production and qualification tests and for SIGINT and SIGTERM.

This user decision supersedes prior historical notes in this document promising
no deadline relaxation: five seconds is now diagnostic, thirty seconds is fatal.
Daemon shutdown budgets and success/exit-status assertions remain unchanged.

Worker checks for two-level stops: diagnostic controls **8/8 per build**,
qualification real-daemon OFF-output control **1/1**, production/qualification
workspace all-test-target compile and Clippy, fmt/diff and both trace checks
passed. Threshold controls use simulated elapsed durations; no physical 30-second
hang or disk-stall reproduction is claimed. Full native/SLES stress remains
coordinator evidence.


Warnings use non-panicking direct stderr writes, bypassing libtest capture.
Successful isolation parents re-emit only lines accepted by the same closed
slow_stop parser; no other successful child output is replayed. Child-log tail
bounds still apply, so lost/truncated logs are not proof that no slow stop occurred.
The TLS listener test fixture's ten-second --stop deadline is outside this API
fixture approval and remains unchanged; it is a known candidate for the same
policy under a separate decision.

Review-correction checks: passing simulated-threshold normal/isolated controls
**2/2 per build**, with exactly two validated warning lines present in redirected
results without --nocapture; diagnostic controls **8/8 per build**. The control
advances the test clock to five seconds rather than waiting or lowering runtime
thresholds. Both-mode workspace/all-test-target compile and Clippy, fmt and trace
checks passed. Full SLES runs remain coordinator evidence. No optional profile
warning counter was added.

## API fixture stderr drain (2026-12-27)

Ordinary API fixtures now start a parent-side background stderr reader immediately
after spawning each daemon. It retains only the newest 64 KiB plus dropped-byte,
EOF and fixed read/thread-error metadata. Diagnosed load fixtures retain their
existing capture; no second reader competes for that pipe. The daemon's logging
threads, settings and stdout behavior are unchanged.

The reader uses an independently reopened nonblocking pipe description and
bounded chunks. After daemon wait/reap, finish requests at most sixteen further
4-KiB nonblocking reads, then joins; it does not wait indefinitely for an orphaned
descendant's stderr EOF. Fixture unwind kills/reaps its own child before finishing
the reader. Captures are invocation-specific and finished before restart or root
cleanup. No product shutdown/stop deadline or ownership policy changes.

Stop failure reports use the captured tail through the existing sanitizer and
private, opt-in/non-CI raw-tail export. EOF, omitted bytes and fixed error metadata
are included. Startup failures retain a bounded diagnostic tail. Tests needing
whole-output privacy or exact OFF bytes require EOF, no omitted bytes and no
capture error; a truncated capture cannot silently prove absence of a secret.
The effect, payload and JSON privacy controls and the OFF-byte test use that
stricter complete-output accessor. Raw private data is never streamed into normal logs.

This mitigates the formerly unread-pipe candidate but does not attribute the
historical exit-1-on-SIGINT form or lift its release block. It does not change
5/30-second API stop thresholds, TLS fixture stop policy, activation or trace
status. No tmpfs move or test-thread reduction is introduced.

Worker checks (supplemental): production/qualification workspace all-test-target
compile and Clippy, fmt and both trace checks passed. Drain controls **2/2 per
build**, qualification stop diagnostics **10/10**, and focused OFF-output control
**1/1** passed. The final qualification full API run was **213 passed, 1 failed,
3 ignored** (290.26 s). The unchanged OFF-output assertion caught an extra
`Deletion discovery failed: WorkerStopped` line during shutdown; it passed on a
focused rerun. This is not a green full-suite claim or stop-failure attribution.
The earlier full run (212 passed, 2 failed, 3 ignored) exposed two old direct-pipe
consumers; those were adapted to complete capture before the final run.
