# Bounded retry discovery

User-approved product fix, 2026-12-08. At **8fd63a9c**, the coordinator reported
successful local validation and all GitHub SLES gates passing on 2026-12-10;
the reviewer approved with no correctness findings. Results below are from the
coordinator, not execution in the implementation environment. This is separate
from #141: its strict systemd acceptance is unchanged and must be rerun after
this product change merges and matching gates are rebuilt.

## Finding

The coordinator's #141 228 debug run `systemd-20261208T171324Z-482c52a5` passed
12/14 cases. In both 10K256 cases, confirmation never succeeded during the 300 s
measurement: 40 probes returned only `storage_unavailable` (~2.9 s including
transport) or `service_busy` (~0.9 s). No success was observed through about
308 s after the harness's READY observation. Cleanup was clean. This is censored
availability evidence, not a measured duration of a single SQLite command.

On main a7589ed, `Store::missing_retry_jobs` performs a UNION over missing and
claim rows, then reconstructs every job in one writer command before testing
Ready202. At 10,000 settled jobs / 2,560,000 files this repeatedly reconstructs
all the history, returning no work. `Retry::pass` recorded discovery time before
this call; a pass over 2 s became due again as soon as it returned. Admin scope
and producer acceptance share that writer and can wait behind the scan. Admin
scope expires after 2 s even when the database is healthy. The new benchmark
measures the exact old algorithm, rather than treating startup-validation CPU
as discovery duration.

## Change and safety argument

Discovery still runs on the authoritative writer. It now pages **visited job
headers**, at most 32 per owner command, ascending by ID through the round's
captured allocation high-water. Limiting only matching results could still walk
all history in one command. The synchronous caller releases the owner between
pages, so already queued scope/accept commands run before the next page. The
round is finite under continuous appends; later IDs enter the next round.
Clears can leave holes without reusing IDs. Candidate results are hints: current
writer state, cancellation and custody are rechecked by the unchanged visit and
claim paths before effects. This is not a snapshot or effect authorization.

Before typed reconstruction, SQL tests the existing durable reservation ledger.
Full startup validation proves each job has either one reservation per listed
file, or zero iff all claims are confirmed. `finish_claim` releases the whole
ledger transactionally with the last receipt. Cancellation does not release it.
Consequently, the indexed reservation for file index 0 is an authoritative
incomplete-handoff test. SQL also requires a missing or claim row, exactly as
before. No jobs are excluded simply because they are cancelled, blocked, expired
or have an unfinished claim intent. Eligible candidates still receive the old
typed reconstruction and Ready202/epoch checks.

Reservations are keyed by `(source_root_id, source_relative_path)`, **not job
ID**. The query obtains file 0 through `(job_id,file_index)` and probes its
canonical source path through that existing reservation primary key; it handles
an empty source-relative directory too. An `EXPLAIN QUERY PLAN` regression
requires that indexed lookup and rejects a reservation-table scan. No new index,
schema, migration, cache, dependency or persisted state is introduced. Settled
history costs indexed metadata probes per job, **zero typed loads and no scan
of all completed file/claim rows**. It is O(jobs), not literally zero cost.

A scope guard timestamps discovery on **pass completion**, including early error
returns. Idle discovery is next due 2 s after that point. Existing due retry jobs
can still cause earlier passes; their backoff, round-robin order, settle period,
16-child-operation limit and producer/timer alternation are unchanged. The
claim-active fence, cancellation/clear exclusion, actor queue, SQL busy timeout,
public deadlines and post-effect safety stops are unchanged. Page count bounds
work, not wall time: an already-blocked SQLite/kernel call cannot be interrupted
by this change. Retention-scale and sustained-load results at 8fd63a9c are
recorded below; manager acceptance remains a separate #141 run.

## Regressions validated at 8fd63a9c

- Equivalence with the exact old discovery algorithm for valid legacy and UUID
  jobs: first absence, partial claim without a missing row, unfinished intent,
  expired/blocked work, reviewed reset epoch, pending cancellation with recovery,
  settled cancellation with partial claims, and completed handoff; repeat after
  restart. Admission still refuses new claims for blocked/cancelled work.
- An injected last-receipt transaction failure keeps its unfinished intent and
  reservations discoverable. Reconciliation remains possible while cancellation
  is pending; only a committed final receipt removes the candidate.
- Settled history has zero typed discovery loads, visited-page cursors 32/64/70,
  and the source-path lookup uses the existing index, including a root directory.
- A pause in the **actual owner command** queues scope and acceptance behind the
  first page. They complete while discovery is held before page two. A concurrent
  append is visited next round; clearing a future page's row is safe. No extra
  writable Store or timing sleep is used.
- Pass-end scheduling resets an old discovery timestamp on an error-scope exit.
  Existing startup corruption and reservation-integrity controls remain intact;
  no before-READY check was removed or relaxed.

## Reproduction commands (WSL, existing namespace fixture)

Run from the repository root, using the same gate SQLite build flags. Keep the
host idle for the scale benchmark and run only one heavy benchmark at a time.
These commands do not accept a real state path; they build disposable fixtures.

```bash
export LIBSQLITE3_FLAGS='-USQLITE_THREADSAFE -DSQLITE_THREADSAFE=1 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_DQS=0 -USQLITE_DEFAULT_MEMSTATUS -DSQLITE_DEFAULT_MEMSTATUS=0 -DSQLITE_ENABLE_API_ARMOR'
cargo fmt --manifest-path rust/Cargo.toml --all -- --check
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib tests::retry_discovery:: -- --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p file-mover --lib missing_retry::tests:: -- --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib tests::retry_discovery::retry_discovery_ten_thousand_settled_jobs_benchmark -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml --release -p mover-store --lib tests::retry_discovery::retry_discovery_ten_thousand_settled_jobs_benchmark -- --ignored --nocapture --test-threads=1
```

The benchmark reuses the 10K256 startup fixture, with settled Cancelled rows as
in #141. It opens/validates once, then compares the retained **exact pre-fix
algorithm** and the production paged algorithm in the same build/database. It
queues the real scope SQL and a real `Database::accept` behind the already-active
owner operation in both modes. The artificial rendezvous time is excluded.
`RETRY_DISCOVERY` reports discovery wall time, queued scope/accept latencies,
typed-load count, `scope_over_2s` and `accept_over_10s`. Baseline requests must
finish after the entire old scan; new requests must finish before discovery
ends. New discovery wall time includes the interleaved commands. One extra
accepted, unclaimed job from the first mode has no discovery hint and does not
add typed work to the second mode. Cache/order effects remain a measurement
limit; repeat on an idle host if results are close.

This is **store-only** evidence, not HTTP or whole-service latency. A baseline
accept latency above 10 s demonstrates that writer queueing alone can consume
the current producer deadline; it does not measure TLS or claim-worker fairness.

## Coordinator results at 8fd63a9c (2026-12-10)

| Local check | Result |
| --- | --- |
| Isolated sustained sender load, logging OFF | 5/5 passed |
| mover-store | 129 passed |
| file-mover library | 165 passed |
| Full API suite | 158/158 passed |
| Clippy | Clean |
| GitHub SLES gates | All passed, as reported by the coordinator |
| Independent review | Approved; no correctness issues |

The 10K jobs / 2,560,000 files store-only benchmark reported:

| Profile, WSL gate SQLite flags | Old discovery / queued scope / queued accept | New discovery / queued scope / queued accept | New typed loads |
| --- | --- | --- | --- |
| Release | 24.9 s / 24.9 s / 25.1 s | 0.58 s / 1.6 ms / 93 ms | 0 |
| Debug | Not reported | 1.28 s / 4.0 ms / 83 ms | 0 |

The release baseline shows that the old writer command alone could exceed both
the 2-second operator reply deadline and the producer's 10-second deadline.
These are queued store-command timings, not HTTP latencies or guarantees on
other hosts. WSL performance and CI results do not qualify real-manager behavior
or authorize deployment. Earlier failed runs below remain historical evidence;
they do not describe the accepted 8fd63a9c result.

Once this product PR merges, merge main into #141 normally (no force push) and
rerun its strict 228 and modern matrices in debug and release with newly matching
gate artifacts. Do not waive a first confirmation refusal, clear skip, display
error, watchdog freshness miss or corrupted-last-row control.

## Remaining cost and invariant follow-up

The settled-history optimization does **not** make a large genuinely unfinished
backlog cheap. Every discovered candidate still receives typed reconstruction,
including file/claim state and request-identity validation, on each retry pass.
Those loads are paged, so queued writer commands can interleave, but the round's
aggregate cost remains proportional to candidate/file state. The synchronous
claim thread still completes discovery before visiting jobs. A 32-header command
is a work bound, not a latency bound; thousands of partial or uncertain jobs,
or slow storage, can still lengthen a round. Blocked and cancelled candidates
are not blindly filtered out, since uncertain claim recovery must be preserved.
The 10K256 settled benchmark does not measure that unfinished-backlog case.

The separate reservation-invariant follow-up adds comments at the actual
reservation deletes in `finish_claim` and `history.rs`, linked to store tests.
The protected invariant is that reservations may be removed only when every
claim is confirmed, or while forgetting the entire safely eligible job and its
recovery linkage atomically. Removing them from a retained incomplete/uncertain
job would silently hide it from the discovery screen.

The claim-receipt regression now asserts discovery before/after the first
receipt, through an unfinished final intent and failed final-receipt transaction,
and exclusion only after the whole handoff commits. The new history regression
checks incomplete/pending cancellation skips and busy refusal, injects failure
after claim/reservation deletion, proves rollback restores the recovery hint,
and then proves successful eligible clear removes all job linkage together.
These are DB-only tests, not new filesystem-deletion evidence; existing startup
validation and custody behavior are unchanged. At **1a6cd22** (including the
coordinator's cargo fmt and `expect_err` clippy fix), the coordinator reports the
full mover-store suite **130 passed, 0 failed, 3 ignored**, with **clippy clean**.
These follow-up results are separate from the accepted 8fd63a9c results above.

Reproduce both controls locally with the gate SQLite flags:

```bash
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib failed_last_receipt_rolls_back_claim_fact_and_reservation_release -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib history_forget_reservation_release_is_atomic_with_all_job_linkage -- --nocapture
```

After the #141 reruns, B (modern stop-timeout drop-in) and C (TLS/admin suites
under systemd) remain separate PRs. No real-host activation, core-policy/sysctl
change, production NFS/deletion or release is authorized by these results.

## Historical regression investigation (superseded by 8fd63a9c results)

### Scheduling regression at 252f632

Coordinator results: the sustained timer-load test failed 3/3 isolated runs on
252f632 and passed 2/2 on main a7589ed. The terminal assertion was no late
whole-set handoff during load. Store 128, file-mover library 162 and TLS 35
passed locally; four other full-API failures passed in isolation. Those results
were interim results only. The correction and final local reruns are recorded
in the 8fd63a9c result section above.

The load fixture retains at most 29 jobs (seed + four late + 24 producer jobs),
so it cannot be stuck traversing multiple nonempty 32-header pages. The relevant
code-level scheduling gap is in `Retry::pass`: it previously created `JobState`
only after the child-budget check in the visit loop. Candidates after an
exhausted budget had no cached state and hence no due timestamp. `due()` and
`wait()` inspect only cached states and the discovery timer. Moving that timer
to pass completion exposed the unrepresented backlog to another full idle
interval, including producer work before the next due check. Writer paging
cannot repair this claim-thread scheduling gap.

The visit loop now registers **all discovered candidates as due before any
visit can exhaust the budget**. Unvisited work therefore remains due for the
next timer opportunity, with the existing one-producer alternation between
passes. Existing jobs retain their actual backoff/settle deadlines; ordinary
rediscovery does not reset them. Reviewed epochs still wake a job immediately.
When no retry work is due, idle discovery remains scheduled from pass END.

The production registration/pruning/round-robin/due/budget loop is shared with
new deterministic regressions. A four-job case consumes the entire 16-operation
budget on each visited job and checks that the remaining discoveries keep the
next pass due immediately after completion. The pre-fix lazy registration fails
that assertion. Another regression proves backoff is retained and a reviewed
reset is visited. Filesystem visits are substituted in these unit tests; they
substitute filesystem visits and are not whole-service evidence by themselves.
The final 5/5 real sustained-load result is recorded above. Its assertions and
client pacing were unchanged.

### Interim failure after 4012c8ed and diagnostic capture

Coordinator rerun (including fmt): two isolated sustained-load passes and one
failure with the same no-late-handoff assertion; the backlog correction is
was therefore insufficient at that revision. The later dispatch-time and
queue-turn correction, and final passing results, are recorded below/above. The clippy
`same_item_push` failure is fixed by removing the fabricated producer/timer
string sequence from the unit test: it did not execute producer dispatch and
could not prove alternation. The actual budget/due assertions remain.

Code inspection establishes two useful exclusions: the 29-job fixture fits in
one nonempty header page, and `Store::missing_retry_jobs` loops through its
captured high-water synchronously before returning to producer dispatch.
Producer arrivals cannot restart a page round midway. Existing cached job due
times are independent of the idle-discovery timestamp, but the current pass
still finishes its discovery calls before visiting those jobs. Whether writer
queueing, overdue/settling work, an in-flight child or delivery/receipt timing
consumed the remaining window required observation before the subsequent
correction.

The logging-OFF load monitor now saves a bounded test-side progress tail: 256
rows, at most 4 KiB each, printed only under `SUSTAINED_FAILURE`. It reuses the
existing late-job status responses to capture per-job phase, release status,
missing/last-seen/deadline data, response latency and total claimed-file counts.
Snapshots use the existing monitor loop at 1 s intervals (plus claim/handoff
changes); they do not add a sleep. Every 5 s it also reads bounded `/proc` comm/stat/wchan for the test-owned main,
claim, writer, reader and observer threads (at most 32 task entries examined). CPU ticks
are cumulative, including startup. No environ/cmdline/stack, extra service
request, server logging, file write, wait or product counter is introduced.
Read failures are diagnostic omissions, not service failures. This captures the
ordering of status polls and child/receipt progress that the terminal panic
snapshot loses. Logging configuration and all safety/timing assertions stay
unchanged. A Rust regression checks tail bounds and oversized-row
omission; it is included in the final local API validation above. The diagnostic
change itself left store code and the scale benchmark unchanged. The progress
tail remains available for any future regression.

### Throughput correction (2026-12-09; validated at 8fd63a9c)

The user confirmed the fifth diagnostic run passed: **2 failures / 3 passes**.
In the failures, claims progressed throughout the window, reaching 14/16 and
15/16 by its end, with three handoffs observed. The remaining assertion is a
throughput/window miss, not proof discovery never ran. Writer samples include
`jbd2_log_wait_commit` / `folio_wait_bit_common`; the claim thread is waiting or
supervising, rather than CPU-spinning. These observations do not isolate an
individual pass's duration, but show why extra writer queue turns are costly.

Two code paths now have deterministic regressions:

- **Restore main's one writer queue turn for a one-page round.** #142 previously
  did a separate high-water command, the data page and an empty terminal page:
  three opportunities to wait behind delivery/producer persistence, versus
  main's one. High-water is now captured within the first page command; a short
  page or reaching its fence proves completion without another queue turn.
  Full pages still release the owner between commands, and holes/appends retain
  the same finite-round semantics. A test counts actual owner commands at
  0/29/32/33/64/70 jobs; 29 and 32 must take one, 33/64 two, and 70 three. The
  former three-turn implementation fails this check. The counter is test-only.
- **Use each job's actual dispatch time.** The visit loop previously compared
  all due times with a single instant captured before discovery. A deadline
  that elapsed during a queued store call or earlier child's work was skipped
  even if child budget remained. The next attempt then paid another producer
  opportunity and discovery round. This frozen-clock behavior also existed on
  main; #142's extra queue barriers increased the time it could hide. Production
  now samples monotonic time when each candidate is reached. The shared-loop
  test advances an injected clock for discovery/child delay: frozen checks visit
  one job/use 8 operations; current dispatch-time checks visit both jobs/use the
  same allowed 16. No extra child budget or priority is granted.

Pass-end idle discovery, filtering, backoff/settling and custody gates remain.
The scale benchmark setup and output definitions are unchanged; new discovery
has two fewer queue turns over 10K256, with no additional typed history work.
The coordinator's local timing and sustained-load results are recorded above.
The partial progress rows cannot prove that these two costs alone account for
every second of the earlier failed runs. #141 stays unchanged until the product
merge; its manager acceptance remains separate.
