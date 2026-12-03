# Large-history startup preflight cost — candidate follow-up

Analysis dated 2026-12-03; **no product change approved or implemented here**.
The coordinator has measured a substantial **product startup-validation cost**
on the existing implementation. This warrants a separate follow-up PR selected
by the user; it is not a claim of a deadlock or an authorization to optimize.

## Measured product finding (coordinator, 2026-12-03)

Existing ignored test
`read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation`, WSL,
gate SQLite build flags, debug test profile, **modern manager lab running
concurrently**:

| Jobs / files | Reader count | Writer validation | Reader open + smoke queries |
|---|---:|---:|---:|
| 10,000 / 2,560,000 | 1 | 588.684335341 s | 50.348922 ms |
| Same state | 2 | Same single writer measurement | 93.750893 ms |
| Same state | 8 | Same single writer measurement | 353.903293 ms |

Test passed; total test elapsed **993.59 s**, including fixture construction and
other checks. The writer opened **once**: the repeated printed duration is not
three runs. Reader durations are totals for each group of sequential opens and
one status smoke query per reader, not per-reader latency or the complete
service `ReadStore` startup. WSL debug evidence only, not SLES qualification.
Concurrent load makes this a contention-influenced, upper-ish observation,
**not a statistical upper bound** or an isolated baseline.

The measured product issue is **~9.81 minutes for one writer open** at this
history size; reader opening remains sub-second even for eight readers. The
measurement does not time complete daemon preflight, prove which phase exceeded
the lab wait, or establish release-build performance. Do not multiply this one
number by the number of sweeps and report that as a measured daemon duration.

## What the writer-validation timer includes

The test times `Store::open` (see
[the existing measurement](../rust/crates/mover-store/src/tests.rs)). The daemon's
`writer_full_validation` timer likewise surrounds `Store::open`, after its
compatibility and account preflights. `Store::start` spawns the single SQLite
owner and waits for `Database::open` to finish; thread scheduling/open overhead
is included. In this existing-state path it performs:

1. Read-only identity/schema-version/application-ID checks and SQLite setup;
   writable WAL selection, synchronous=FULL, foreign keys, build-option checks,
   and parent-directory sync. There is no schema migration.
2. `validate_identities`: load every job. Each `load_state` reads its header,
   destination assertion and ordered file list, validates paths/expected sizes,
   reconstructs UUID/request framing and SHA-256 identity, then makes **one claim
   and one latest-transfer lookup per file**, validates/reconstructs claim and
   transfer state, and reads the manifest.
3. `validate_job_sequence`, then `validate_contents`: count/check job-file-claim
   and reservation relationships, run `pragma_foreign_key_check`, and **load
   every job again**, repeating the per-file work above. The content-validation
   counter being one does not mean there is only one job-load sweep.

For this fully claimed fixture, two load sweeps alone issue **10.24M per-file
claim/transfer lookups**, including empty transfer results; completed claims do
not bypass validation. Iteration count scales with retained files, not payload
bytes. With bounded files/job and indexed point lookups this is roughly linear
row-processing work, with index lookup, statement preparation, decoding,
allocation and hashing costs per row. It is not one cheap table scan. Existing
primary keys support these lookups; no missing index is established. Relational
queries (especially nonempty live reservations) can have worse scaling, so this
is not a universal O(files) guarantee for every database shape.

Amortized over the retained file count, this run cost **~230 microseconds/file**
(or ~58.9 ms/job). This is aggregate writer-open wall time divided by rows,
**not** a measured duration for an individual SQL lookup or evidence that one
particular check consumes that time. Store::open does not itself run the
preflight `PRAGMA integrity_check` or the full `validate_schema` comparison:
those are separate operations elsewhere in startup. The timer label must not
be read as covering every startup check.

## Daemon preflight repeats the work

At 10,000 jobs × 256 files (2,560,000 files), one full job-load sweep issues
2,560,000 `load_claim` and 2,560,000 `load_transfer` point lookups: **5.12M**
per-file SQL lookups, plus job headers, file lists, bindings, identities and
manifest queries. `load_state` reconstructs and validates each Recording,
including request digests and completed claims. Cancelled history still takes
this path. See [load_state](../rust/crates/mover-store/src/lib.rs).

Before account setup and the eventual writer open, daemon
`check_state_compatibility` performs these five sweeps:

| Sweep | Call path | Additional work |
|---|---|---|
| 1 | `Store::check_compatibility` → `Database::open(path, true)` → `validate_identities` → `load` for every job | Current-schema/identity checks |
| 2 | The same `Database::open` → `validate_contents` → `load` for every job | Relational consistency and foreign-key checks; `check_compatibility` also runs `PRAGMA integrity_check` |
| 3 | `StateInspection::open` → `validate_identities` → `load` for every job | Schema validation |
| 4 | The same `StateInspection::open` → `validate_contents` → `load` for every job | Another `PRAGMA integrity_check`, sequence and foreign-key checks |
| 5 | `mover_fs::validate_inspected_state` → `StateInspection::visit_jobs` → `load` for every job | Manifest validation and another per-file transfer lookup for the visitor |

Sources: [daemon compatibility preflight](../rust/crates/file-mover/src/lib.rs),
[store validation](../rust/crates/mover-store/src/lib.rs),
[inspection traversal](../rust/crates/mover-store/src/inspection.rs),
[manifest inspection](../rust/crates/mover-fs/src/backup.rs).
The next explicit `snapshot.visit_jobs` in compatibility preflight loads jobs
again to check destination binding and legacy handoff rules. It is outside the
five-sweep estimate. Two later account-scope inspections and the writer open add
more work for admin-enabled startup. Thus **25.6M is only the five sweeps' baseline
claim/transfer lookups, not total startup SQL work**.

The fixture in run `systemd-20261203T051432Z-d03acd34` omitted destination-binding
rows. It could not pass the subsequent destination-enrollment check even if the
five sweeps finished. The harness now creates those assertions, while leaving
observations NULL. Its 1,200-second startup wait remains unchanged. The absence
of `writer_full_validation` timing does not prove a stall in that phase: that
line is emitted only after the later `Store::open` returns. No automatic migration
runs for this current-schema state.

A candidate follow-up would build **one guarded, consistent validated snapshot**
and reuse its typed job/claim/transfer results for identity, contents, manifest,
compatibility and account-scope checks. SQL integrity/schema/foreign-key checks
remain explicit; no validation or effect-authorizing decision may be skipped.
Any reuse must respect the same instance guard, database identity and snapshot
lifetime, and must expire before writes invalidate its assumptions. Streaming
per-job validation can bound memory rather than retaining 2.56M typed objects.
The writer's authoritative state remains separate; reuse across connection/open
boundaries needs its own safety argument and tests.

Within a sweep, fetch each job's claims/transfers in indexed batches, ordered by
file index (and attempt for transfers), rather than preparing one statement per
file. Existing `(job_id,file_index)` primary keys already support claim lookup;
this is **not a demonstrated missing-index defect**. Inspect `EXPLAIN QUERY PLAN`
and measured work before proposing any new index/schema change. Preserve latest
transfer selection, identity/digest validation and all corruption refusals.

Before implementation: repeat the existing measurement without concurrent load
and in release, then measure complete daemon preflight separately. Harness-only `/proc`
samples show thread CPU ticks, I/O counters, kernel stacks and wait channels;
they cannot attribute CPU work to an exact Rust function. Compare debug/release,
valid and corrupt-last-job controls, bounded memory, and the complete 10K256
startup/online-clear acceptance. The user decides whether to authorize a product
optimization after the measurements; none is included in PR #139.


## Proposed #139 accounting — user decision pending

**Recommendation: explicitly defer SD-WD-HISTORY-10K256 for the partial merge**,
with the product finding above linked and a separate follow-up selected by the
user. Do not keep rerunning the expensive case as an unbounded merge prerequisite,
raise its 1,200-second bound, or treat a smaller fixture as equivalent evidence.
No harness exclusion or acceptance-rule change is implemented by this note.

If approved, a new explicit partial-mode exclusion should record **each omitted
large-history case/profile/artifact as `not_run`**, with reason `known product
startup-cost limit; coordinator 2026-12-03 READ_STARTUP writer=588.684335341s;
10K256 acceptance deferred pending product follow-up`. This is not a pass or a
measured complete-daemon limit. A suitable overall label is **PARTIAL: watchdog
abort and large-history unqualified**. A complete qualification run must still
require the original case, and CTL-011/012 and large-history/watchdog activation
remain open. Partial documentation/harness merge is not watchdog enablement or
target approval. Preserve previous timed-out runs as FAILED; never relabel them.

A separately labelled small-history smoke case (for example 100 jobs × 256
files) could exercise fixture construction, startup, authenticated online clear,
private status polling and corrupt-last-job refusal within the unchanged bound.
It would not prove 10K256 startup or maximum-history writer freshness. The
existing "must pass before watchdog activation" large-history obligation would
remain unmet. Deferral is preferable to silently lowering the qualification
scale; both changing the accounting and adding a reduced smoke case need the
user's decision.

Candidate product options remain: (a) reuse one streaming validated snapshot
across compatible preflight consumers, (b) batch indexed claim/latest-transfer
reads and reuse prepared statements within a sweep, or (c) combine these after
isolated phase/SQL measurements. Preserve every integrity, identity, custody and
corruption refusal; no new reader full scans, bypassed validation or change to
writer action serialization. Any index/schema proposal requires query-plan
proof and separate compatibility review. Changes belong in a separate product
PR, not the #139 systemd harness.
