# Large-history startup preflight cost — candidate follow-up

Analysis dated 2026-12-03; user decision dated 2026-12-04: **Defer + fix next**.
Single-pass preflight/no repeated full validation is authorized as the next
separate PR from main after #139 merges. No product implementation is included here.
The coordinator has measured a substantial **product startup-validation cost**
on the existing implementation. The authorized follow-up is separate from
#139; this measurement is not a claim of a deadlock.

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
startup/online-clear acceptance. The product optimization is now authorized as
the next PR after #139 merges (2026-12-04 decision); none is implemented here.


## Approved #139 deferral — 2026-12-04

User decision **SD-HISTORY-DEFER-20261204: "Defer + fix next"**. The harness
records large-history/10K256 as `not_run` on both systemd 228 and modern, for
every selected debug/release profile and both production/qualification artifacts.
Unselected profiles are not credited. Every row has decision date 2026-12-04,
`acceptance_evidence=false`, and the exact reason:

> known product startup limit; writer_full_validation ~589 s measured + 5 preflight sweeps; evidence in docs/STARTUP-PREFLIGHT-COST.md

No new flag is required: deferral is explicit in the current matrix policy,
and is checked against the full expected not_run set. The expensive fixture is
not constructed. Existing 1,200-second waits and the original 10K256 dataset
remain unchanged for the follow-up rerun. No smaller substitute is counted.
Prior timed-out reports remain FAILED and are never rewritten.

With abort cases excluded, successful ordinary runs report **PARTIAL: watchdog
abort and large-history unqualified**, with `acceptance_evidence=false`.
Single-profile runs also identify the unselected artifact profile as unqualified.
If abort cases run, history still forces PARTIAL. Any ordinary case failure or
missing/duplicate/altered deferral record fails the run; none can become PASSED.
Full qualification, CTL-011/012 and watchdog activation remain open. The deferral
allows the partial #139 merge; it is not deployment or watchdog enablement.

**Next after #139 merges:** create a fresh branch from main for the startup-speed
PR: single-pass preflight/no repeated full validation, preserving every existing
identity, contents, manifest, schema, integrity and custody check. Record
before/after READ_STARTUP measurements (including contention/profile limits),
then re-enable and rerun the original large-history acceptance on both managers
and required profiles. User decision 2026-12-08 retains its display-read check:
restore authenticated admin HTTPS display polling (not native ingress); the
current dormant private --status poll is not a substitute. No startup bound increase is authorized. Streaming typed
validation and indexed batched claim/latest-transfer reads are candidates as
described above; an index/schema change still needs query-plan evidence and
compatibility review. Do not start this product PR before #139 merges.

## Implementation A1 — product slice (2026-12-08, after #139)

See [increment 174](RUST-INCREMENT-174.md). Current-state writer open now performs
one typed full-state pass instead of two; current daemon preflight performs one
streamed typed pass, with manifest/compatibility checks consuming those same
records. Account setup derives scope from this already inspected state. The
writer still independently validates its connection; no unguarded validation
cache is transferred across it. All original checks remain explicit.
Claims and latest transfers are batched per job using existing primary keys;
no new index/schema or crate is added. The host SQLite plan smoke check uses
the complete `(job_id,file_index,attempt)` lookup for each selected latest row;
this is not evidence from the pinned SLES SQLite build. Coordinator results
at b6be093 and the subsequent precedence-fix validation status are recorded below.

This is intentionally split from harness re-enable: **SD-WD-HISTORY-10K256 stays
not_run in A1**. The following harness PR restores authenticated display reads
through admin HTTPS and removes the deferral before manager acceptance. Neither
the 1,200-second wait nor the original maximum-history obligation is reduced.

The coordinator measured these on **idle WSL with gate SQLite flags**. Baseline
is **main f8575f4**; after is **b6be093** (32a2e153 plus coordinator's
`prepare_cached` → `prepare` correction and cargo fmt). rusqlite's statement-cache
feature is disabled; the implementation uses plain prepare with per-job batches,
not a new cache dependency. These are WSL development results, not SLES/manager
qualification. The later refusal-precedence fix has not yet been rerun.

| Measurement, 10K jobs / 2.56M files | Idle main f8575f4 | b6be093 |
|---|---:|---:|
| READ_STARTUP writer, debug | 515.6 s | 57.5 s |
| READ_STARTUP writer, release | 160.7 s | 16.1 s |
| READ_PREFLIGHT store-only inspection, debug | Not separately measured | 76.1 s |
| READ_PREFLIGHT store-only inspection, release | Not separately measured | 22.1 s |
| DAEMON_PREFLIGHT compatibility routine, debug | Not separately measured | 74.7 s |
| DAEMON_PREFLIGHT compatibility routine, release | Not separately measured | 22.5 s |
| Corrupt final job refused, daemon preflight, debug | Not separately measured | 23.5 s |
| Corrupt final job refused, daemon preflight, release | Not separately measured | 8.3 s |

Writer open improved by approximately **9.0× debug / 10.0× release** in these
reported comparisons. These are measurements, not statistical performance bounds.
The earlier 588.684335341 s concurrent-load debug result remains historical
above; it is not the idle paired baseline. Updated reader-group timings were
not supplied, so none are inferred. DAEMON_PREFLIGHT times the actual compatibility
routine, not full daemon startup or credential setup; READ_PREFLIGHT is narrower.
The earlier manager startup timeout is not an isolated baseline for either.

Coordinator at b6be093: fmt/clippy OK; mover-store 122 pass, file-mover lib 161
pass, TLS 35 pass, API 155 pass / one deterministic failure (2/2 reproductions).
The three new store regressions pass in debug and release. The API failure was
`populated_unenrolled_state_refuses_service_startup_and_preserves_source`: a
streamed per-job policy error masked the higher-priority SourceEnrollmentRequired.
Its existing expectation is unchanged.

The follow-up keeps two bounded deferred refusals (first manifest and first
job-policy error), while typed corruption still aborts the scan. After the
scan it preserves main's order: source pairing → manifest validation → source
enrollment → first job-policy refusal. Job traversal is explicitly by job ID,
as the old visit_jobs pass was. Logical manifest refusals must wait for pairing;
they still outrank source enrollment and policy, and later typed corruption
still outranks them. No second sweep or cached job set is introduced. A new API
regression combines absent/bad pairing, source enrollment, malformed manifest,
missing destination binding and incomplete legacy handoff, preserving files and
asserting which error wins. That regression and the original failing API test
await coordinator execution on the follow-up; no new-head suite pass is claimed.

The scale tests also check final-row corruption; successful timing alone is
not acceptance. No full-manager/READY/online-clear pass is inferred here.
The new daemon_preflight lab diagnostic includes compatibility/account-scope
checks and guard revalidation, before credentials/bootstrap, and is emitted only
with NOTIFY_SOCKET and FILE_MOVER_LAB_STARTUP_TIMINGS=1. Existing historical
reports are not rewritten; new binaries require fresh gates and three timing
fields in new manager reports.

### Exact local WSL commands (existing gate SQLite environment)

Run the expensive scale measurements sequentially, without a concurrent lab or
full suite if possible. They create millions of synthetic rows and need disk
space/time. Keep the existing namespace and SQLite build flags; do not change
the product busy timeout or protocol deadlines. From the repository root:

```bash
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib startup_validation_loads_each_job_once -- --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib streamed_startup_keeps_last_claim -- --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib batch_transfer_loading_matches -- --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation -- --ignored --nocapture --test-threads=1
cargo build --manifest-path rust/Cargo.toml -p file-mover
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p file-mover --test api daemon_preflight_at_ten_thousand_jobs_keeps_corrupt_last_row_refusal -- --ignored --nocapture --test-threads=1
```

If using CARGO_TARGET_DIR, point FILE_MOVER_TEST_EXECUTABLE to that build's
file-mover instead. It must be built from this PR, never a stale #139 executable.
The ignored API benchmark requires host python3 and uses only the disposable
Fixture's state; it never accepts an operational database/config path. Its
DAEMON_PREFLIGHT scope is the actual check_state_compatibility routine, including
stored-manifest/pairing/scope checks, **without admin credentials or full daemon
startup**. READ_PREFLIGHT is a narrower store-only measurement. Preserve these
labels when reporting numbers. Repeat with `--release` (also use the release
executable) to establish release behavior; do not mix profiles in comparisons.

## A2 harness acceptance re-enabled after #140

Product #140 merged at a7589ed (coordinator gates green, reviewer approved).
The separate Python/docs follow-up now removes the history exclusion and
restores admin HTTPS `GET /api/v2/admin/jobs?limit=1` display polling concurrent
with authenticated online clear. The original 10K256 scale, corrupt-final-job
control, 1,200-second bound, writer freshness and /proc observations are retained.
No smaller substitute is counted.
[Manager run commands](SYSTEMD-LIFECYCLE-LAB.md#run-commands--powershell-sequential-fixtures)
reuse #140 artifacts; no Rust changes are made in A2. Before/after product
measurements above are not new manager acceptance. Full case results and all
remaining watchdog/TLS-admin qualification obligations await reviewed evidence.
