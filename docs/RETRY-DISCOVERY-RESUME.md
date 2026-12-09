# Resume checkpoint — PR #142, 2026-12-09

**RESUMED by the user on 2026-12-09.** The reboot checkpoint below is preserved;
see the resumed investigation at the end for the subsequent correction.

## Repository / PR state

- Active branch: `fix/bounded-retry-discovery`, PR #142.
- Main baseline for the comparison: a7589ed (#140 merged).
- Latest implementation by this agent: 15f9b965, bounded logging-OFF test-side
  progress capture and removal of the `same_item_push` test vector.
- Coordinator has subsequently pushed fmt; pull/rebase before editing/pushing.
- No uncommitted implementation work existed when checkpointing began.
- Cargo cannot be run here. Coordinator runs fmt/clippy, WSL namespace tests
  with gate SQLite flags, both SLES modes and manager acceptance. Never force
  push. PR bodies end with the Cloudroom footer.
- #142 remains BLOCKED despite prior reviewer approval and green CI. Do not
  describe the remaining sustained-load regression as fixed.

## Active request to resume

Use the new progress evidence to identify and fix the retry-claim **throughput
regression**, preserving writer yielding, SQL candidate filtering, pass-end idle
discovery, custody/recovery semantics and all load-test assertions. Keep the
10K256 benchmark in the same range. Push to #142; coordinator will run five
isolated load repetitions, the full API suite and the benchmark.

## Implementation already present

`mover-store/src/missing_retry.rs` screens candidates using the existing
all-files-or-empty reservation invariant, probing canonical file 0 through the
source-path primary key. It visits at most 32 headers per owner command and
releases the writer between pages, with a captured high-water bounding a round.
The whole `missing_retry_jobs()` call completes synchronously before returning
to the claim consumer. See `docs/RETRY-DISCOVERY.md` for safety proof and commands.

`file-mover/src/missing_retry.rs` timestamps idle discovery at pass END through
`DiscoveryCompleted`. Correction 4012c8ed registers all discovered jobs before
any visit can exhaust the 16-child-operation budget. The shared production
visit loop has budget/due/backoff/epoch regressions. This fixed a real scheduling
gap but did NOT resolve the load failure. Due retry jobs can trigger a pass
before the 2-second idle discovery interval. The claim loop still permits one
producer between due passes. Do not silently restore the old unbounded writer
command or start-timestamp schedule.

The load fixture retains at most **29 jobs**, so it uses one nonempty 32-header
page (plus the terminating empty page). A hypothesis that producer dispatch
restarts an unfinished multi-page round is not supported by this fixture/code.

## Latest coordinator evidence (15f9b96, fmt pending at report time)

Clippy is clean. The user confirmed that the fifth run passed: the batch was
**2 FAIL / 3 pass**.
Failures are the unchanged `late_claim.expect("no timer-driven late handoff
during load")` at api.rs about 7984, NOT a 10-second late-claim stall assertion.
Main passes the isolated comparison. No confirmations were attempted in failures
because not all four timer-only handoffs completed before the 45-second window.

**Failed run 1:** progress tail 173 rows, omitted 0. Late files written at load
~2.020 s. Claimed-file count: first at load 7.278 s; 6 at 16.126 s; 12 at
31.018 s; 14 at 35.426 s. It remains 14 through load 44.197 s. Handoffs at end
are `[true,true,false,true]`: late job 4 is the unfinished one. Only its first
status sample was pasted: at load 2.030 s all four files Pending, no attempts,
condition AwaitingClaims, missing file 0 with last_seen_at null, no problem.
The full later per-job status rows were NOT supplied yet.

Last thread samples:
- load 35.530 s: writer D / folio_wait_bit_common, utime 60 / stime 17 ticks;
  claim thread S / hrtimer_nanosleep, utime 24 / stime 18.
- load 40.556 s: writer D / jbd2_log_wait_commit, utime 65 / stime 18;
  claim thread S / futex_do_wait, utime 25 / stime 19.

**Failed run 4:** progress tail 160 rows, omitted 0. Late write load ~2.017 s.
First claim at 6.726 s; 4 at 9.539 s; 8 at 18.516 s; 12 at 29.032 s;
13 at 36.236 s; 14 at 40.089 s; 15 at 43.001 s. At load 44.039 s the handoffs
are `[false,true,true,true]`: late job 2 is unfinished. Again only the very first
job-4 status sample was supplied, not the final incomplete job's later rows.

Last thread samples:
- load 35.505 s: writer D / jbd2_log_wait_commit, utime 46 / stime 11;
  claim thread S / futex_do_wait, utime 18 / stime 17.
- load 40.609 s: writer S / futex_do_wait, utime 49 / stime 12;
  claim thread S / hrtimer_nanosleep, utime 20 / stime 17.

Coordinator reading: late claims are moving but too slowly under producer
pressure; remaining handoff misses the window. Account for this evidence rather
than repeat a lost-job/discovery-never-runs claim. Writer samples show real
storage/commit waits, not the CPU-bound 10K history scan previously diagnosed.
Cumulative CPU includes earlier work and does not time a particular function.

## Useful next investigation (not yet performed)

- Read the late-status timeline for the actual unfinished jobs (run 1 job 4,
  run 4 job 2) to distinguish backoff/settling/budget continuation, unfinished
  receipt and writer-queue waits. Ask for those exact rows if needed.
- Trace the production `Retry::pass` / `visit_discovered` / `visit` timing and
  `Handle::next` in producer_dispatch.rs, not a fabricated scheduler model.
  Check whether a budget continuation or settling wake is delayed by discovery
  despite its own due time, and count required child exchanges/pass overhead.
- Compare main and #142 writer-command interleaving and durability waits.
  The observed jbd2/folio sleeps could mean delivery/claim persistence competes
  for storage; do not assert that cause or alter SQLite durability without
  evidence/authorization. No further product fix has been selected.
- The progress tail is test-side only: selected already-fetched statuses at
  1 s plus changes; /proc comm/stat/wchan every 5 s; 256 rows, 4 KiB per row,
  printed under SUSTAINED_FAILURE. No extra status request, sleep, server
  logger or product telemetry protocol was added. Keep logging OFF because
  debug logging has previously masked failures.

## Deferred sequence / boundaries

After #142 is approved locally and merged, merge main into #141 normally
(no force push), then coordinator rebuilds matching gates and runs 228/modern,
debug/release, strict large-history acceptance. #141's first-refusal criterion
and measurement-only retry behavior must remain unchanged.

Reviewer P3 follow-ups belong to the NEXT change, not #142: document remaining
cost for thousands of genuinely unfinished jobs; protect the reservation
invariant with comments/tests next to finish_claim deletion and history.rs.
Then B stop-timeout drop-in, then C TLS/admin suites under systemd, separate PRs.
No real-host installation, sysctl/core policy change, production NFS/deletion or
release is authorized. The approved user instructions and AGENTS.md still apply.

## Resumed investigation / submitted correction

Two concrete per-pass costs have now been isolated in code and covered by
regressions (execution pending):

1. Main has one owner command per small-history discovery. Before this follow-up,
   #142 has three: high-water, data page, empty terminal page. Under queued durable
   writes each is a new queue barrier. The correction captures high-water inside
   page one and proves completion from a short page/reaching the fence. A 29-job
   round now has one owner command, while larger rounds still yield after each
   32 headers. A test counts actual owner commands for 0/29/32/33/64/70 jobs.
2. The visit loop used the pass-start instant for every due check, even after
   discovery or a previous child's work had taken the clock past a job's due
   time. This existed on main too, but extra queue waits amplify its cost. The
   correction samples monotonic time at each job dispatch. An injected-clock
   regression shows the frozen path visits one job (8 operations), whereas the
   live path visits two due jobs in the same 16-op pass, for both discovery-delay
   and earlier-child-delay cases.

Idle discovery still uses pass END. SQL filtering, writer yielding, the 16-op
budget, custody/settling/backoff checks and load-test assertions stay intact.
The logs establish storage waits and slow progress; they do not individually
attribute a wall-time total to either code path. The coordinator must still run
five isolated load tests, full API and the 10K256 benchmark before claiming
acceptance. No Cargo execution is available in this environment.
