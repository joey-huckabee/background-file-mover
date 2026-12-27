# Retained-byte accounting measurement

This opt-in test-only tier measures the remaining per-claim capacity scan. It
makes no product change or performance acceptance claim. Any optimization needs
a separate user decision. Activation stays OFF; no new crates or dependencies.

Two ignored tests run at **0**, **16,384** and **2,560,000** retained source-claim
rows. The settled history is synthetic logical custody, not physical payload
files, consistent with the existing 10K256 fixture. Destination transfer rows
are zero; both source and destination checks are labeled, not conflated. This
is not a destination-heavy or NAS durability measurement.

- `retained_bytes_owner_and_claim_progress_benchmark` times 31 calls to the real
  `check_retained_bytes` **inside the SQLite owner**, excluding queue wait and
  caller transport. Prints nearest-rank p50/p99 (p99 is the max of 31 samples),
  cache-warm and including normal allocations/decoding in the function. It then
  drives 256 synthetic begin/finish claim facts with capacity enabled, on the
  claim lane. A concurrent regular-lane probe performs exactly one committed
  metadata transaction per successful call. The recorded differences are
  completed **probe commits between claim completions**, not total changes,
  notifications, all runtime commits or per-inode fsyncs. This deliberately
  loaded store-only control has no filesystem effects; the probe can affect
  timing. The stop guard ends it on test unwind.
- `retained_bytes_real_job_delivery_benchmark` uses the real executable, source
  enrollment, existing history population/checkpoint helper and 256 real new
  files. It measures startup separately, time to whole-set HTTP 202, and total
  time to Committed, and verifies all new destination bytes on completion.
  It uses the existing Python3/SQLite history helper in WSL, not a gate/runtime
  dependency. The ordinary fixture's ten-second startup check remains; only
  this ignored measurement has a 1,200-second startup observation window. The
  measured job has an explicit 1,800-second observation window. `None` means
  not observed within that window, not a pass. Client transport failures and
  admission HTTP counts are reported; daemon/HTTP timeouts are unchanged.
  Repeated UUID requests and 100-ms status polling are measurement overhead,
  and the 202 time is an end-to-end upper bound on the whole claim handoff.

No WAL snapshot is pinned, auto-checkpoint disabled, SQLite durability relaxed,
test state moved to tmpfs, or test-thread default changed by these tests. Run
these benchmarks **alone**, as measurements, on the same idle disk/host and
compiler profile as the comparison. The explicit single test thread below
prevents concurrent benchmarks, not a proposed relaxation of ordinary suites.
Keep the SQLite gate flags and audited executable consistent.

From `rust/` in WSL (with the gate SQLite environment already set):

```sh
cargo test -p mover-store --release --lib retained_bytes_owner_and_claim_progress_benchmark -- --ignored --nocapture --test-threads=1
cargo build -p file-mover --release
FILE_MOVER_TEST_EXECUTABLE="$PWD/target/release/file-mover" cargo test -p file-mover --release --test api retained_bytes_real_job_delivery_benchmark -- --ignored --nocapture --test-threads=1
```

Both default to all three sizes. For a bounded smoke or individual rerun, prefix
with `FILE_MOVER_TEST_RETAINED_ROWS=0`, `=16384`, or `=2560000`. Build qualification
with `--features nfs-qualification` consistently on build and API test if desired;
these tests use no fault selector. Record profile/head, flags, host/disk, all
three rows, repeated-sample distribution, and any failed/incomplete observations.
Do not infer a product fix or release closure from these measurements.

## Evidence

Coordinator scale results pending. Worker compilation and bounded zero-history
smoke results are supplemental and recorded below after execution. The worker
has not run the 2.56M-row fixture or any NAS/VM suite for this change.

Worker supplemental smoke (x86_64 cloud Linux, **debug**, gate SQLite flags,
zero-history only; not target-host or SLES evidence): source owner p50/p99
**68/103 us**, destination **83/107 us**; synthetic 256-claim wall **15,288 ms**,
512 completed probe commits, between-claim p50/p99 **2/2**. This store control uses
the begin/finish claim-fact API, not the current filesystem allocation protocol;
its command/commit count must not be presented as the daemon's per-file budget.

Real-daemon qualification zero-history smoke: startup **128 ms**, HTTP 202
**55,491 ms**, Committed **55,523 ms**; admission replies **5 x 503, 1 x 202**,
no transport failures, all 256 destination payloads verified. These observations
are reported without improving/relaxing the product: the bounded producer
requests can return 503 while the job progresses. Release/native large-history
measurements are still needed; this is not a claim of acceptable latency.

Nearest-rank control **1/1**, both ignored zero-history smokes **1/1 each**,
production/qualification workspace all-test-target compile and Clippy, fmt/diff
and both trace checks passed. No full API run or larger retention benchmark was
run for this measurement-only PR. Existing suites and deadlines are unchanged.
