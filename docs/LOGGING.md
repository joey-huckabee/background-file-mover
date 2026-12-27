# Rust logging and operational observations

The [reviewed logging design](LOGGING-DESIGN.md) is implemented for qualification.
See the [operator guide's Logging section](RUST-OPERATOR-GUIDE.md#logging) for
settings, custody, rotation and failure behavior. Logging is default OFF with
exact legacy stdout/stderr and no logger resources. Enablement requires a file;
enabled events use journal severity prefixes and a private rotating file.

No new dependencies or shell commands are used by runtime logging. Records are
bounded and lossy, with fixed public event codes, numeric context and validated
operation/errno diagnostics; secrets and
arbitrary request/error/config values are never rendered into enabled logs.
Full/slow sinks stay off claim/copy/delivery loops. This does not reserve free
space or isolate physical storage: the user permits a shared disk.

Coordinator local WSL test and OFF/info performance results are recorded in
[increment 172](RUST-INCREMENT-172.md). The user accepted the delivery benchmark
as #115's performance proof on 2026-11-25. Sustained load is recorded as “no
slowdown observed; too noisy to bound at 2%”, not a separate quantitative gate. The coordinator reports fmt/Clippy clean
before these review fixes. Fresh Rust checks, both SLES modes and remaining
validation are pending. Local results are not a claimed target pass. See also [current operator statuses](RUST-OPERATOR-GUIDE.md),
[lifecycle handling](RUST-RESTART-RUNBOOK.md) and [release closure](RUST-RELEASE-CLOSURE.md).
All release gates remain open; production NFS and operational deployment remain
disabled/unapproved. Logging never supplies transfer/deletion/recovery authority.

## Local performance comparison

In the Rust workspace, with the gate-provided matching executable and SQLite
flags, run the existing `timer_retries_do_not_starve_under_sustained_sender_load`
API test with `FILE_MOVER_TEST_LOGGING_LEVEL=off`, `info` and `debug`, and with
`FILE_MOVER_TEST_SUSTAINED_SENDERS=0` and `6`. The logging selector is a test
helper that writes the fixture config, not a runtime environment override.

Run `logging_fixed_work_delivery_benchmark -- --ignored --nocapture` at the same
three levels. It transfers the same eight 1 MiB jobs and reports fixed-work
elapsed time/bytes per second. Alternate at least five OFF/info pairs under the
same host/cache/storage conditions; compare late-file handoff elapsed time and
fixed-work completion time. Info elapsed/OFF elapsed must be at most 1.02 in the
delivery benchmark, with uncertainty reported. The user's 2026-11-25 acceptance
uses that benchmark; sustained timing remains supporting regression evidence.
Preserve failed and inconclusive runs;
do not infer transfer throughput from raw producer request rate. Debug and
saturated-sink tests provide stress evidence, not replacements for info acceptance.
No performance result has been measured in the cloud worker environment.

## Readiness log loss investigation (2026-12-27)

Coordinator reported qualification CI run
[52069506170](https://github.com/joey-huckabee/background-file-mover/actions/runs/52069506170)
at #200 `314ab353`: the private-file test served/delivered job 1 but failed its
`service_ready` assertion. This exposes a **product logging-loss race**, not a
reason to loosen that assertion or retry the test.

Code-path findings:

- `Worker::start` starts logging before its delivery/claim threads. `start` installs
  the dispatch globally before opening the file thread and waits up to 500 ms
  for its preparation acknowledgement. Normal readiness is later, in
  `serve_inner`, after the Worker and listeners are ready. A file preparation
  timeout/failure can let the service proceed without a usable file sink, by
  the existing fail-open policy; `logging_file_unavailable` diagnoses it. That
  case cannot explain a healthy same-invocation file with later delivery lines:
  the timed-out gate disables further file appends.
- `service_ready` originally used the **same** dispatcher and file/stderr queues
  as other events. It was neither stderr-only nor a separately installed sink.
  Info is enabled at the test's Debug threshold. Ordinary repeated `(code, job)`
  events are coalesced for one second, but this is the invocation's first and
  only readiness call. The problem is the shared limiter's **try_lock-and-drop**:
  an unrelated worker debug event can hold the mutex at that exact call and
  discard readiness before either sink receives it. A full queue is another
  possible generic loss path.
- The test uses `Fixture::uninitialized`, whose port retry flag is false, then
  `start`, so #197/#200 port reselection is not active in this test. Even on the
  retry-enabled path, the loopback bind occurs in `ingress::serve_configured`
  before Worker/logger startup; an EADDRINUSE attempt cannot write the leveled
  file. The guarded file opens in append mode, has an exclusive writer lock and
  rotates only at its configured size, far beyond this tiny fixture. It does
  not truncate/reopen away a single readiness line.

A deterministic control held the actual limiter mutex while another thread
emitted readiness, then drained the file sink: **main produced zero records**
(`readiness was silently discarded`, 0.00 s test time). The fix gives this one
fixed Info event a reserved per-sink atomic mailbox and a per-dispatch one-shot
bit. It bypasses limiter contention, coalescing and ordinary queue capacity;
writers service it before their next ordinary queue read, including during
normal shutdown drain. No producer waits for the limiter, filesystem or sink.
The event may precede older ordinary diagnostics in output order.

OFF and below-Info filtering remain unchanged. Logging still cannot guarantee a
record after a broken/blocked file sink, abrupt process death, exhausted shutdown
drain or eventual archive rotation. The mailbox prevents silent policy loss to
worker contention/queue pressure; it is not a durable audit or readiness authority.
No queue, logger thread, dependency, filesystem sync or shutdown budget is added.
The reported CI did not record the exact limiter state at that call, so its
precise interleaving is not independently proven; the matching product defect is
reproduced and fixed. The coordinator's CI rerun outcome has not been supplied.

Controls pin limiter contention without blocking the emitter, a saturated debug
queue with exactly one priority readiness event in each sink, level filtering,
and the original real-service private-file assertion. The latter now additionally
requires exactly one readiness line with the serving daemon's PID. No wait,
retry, log deletion, port adjustment or relaxed assertion is added to that test.

Worker supplemental validation: logging controls **12/12 in each build**, matching
production and qualification real-service private-log controls **1/1 each**, and
qualification file-mover library **204/204** passed. Production/qualification
workspace all-test-target compile and Clippy, Rustfmt, new-Rust-line 100-column
check, diff and both trace checks passed with gate SQLite flags. An initial full
library attempt lacked FILE_MOVER_TLS_FIXTURES and failed five prerequisite
guards (199 passed/5 failed); fresh disposable fixtures were supplied before the
204/204 run, with required-fixture mode and no optional skips. No SLES/VM, NAS,
full API matrix or release qualification is claimed by these worker results.
