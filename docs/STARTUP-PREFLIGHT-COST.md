# Large-history startup preflight cost — candidate follow-up

Analysis dated 2026-12-03; **no product change approved or implemented here**.
The coordinator is measuring the existing implementation. This note describes
code-derived work, not a measured startup duration or proven hang.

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

Before implementation: measure existing writer/read-pool timings with the
explicit ignored `read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation`
test, then measure complete daemon preflight separately. Harness-only `/proc`
samples show thread CPU ticks, I/O counters, kernel stacks and wait channels;
they cannot attribute CPU work to an exact Rust function. Compare debug/release,
valid and corrupt-last-job controls, bounded memory, and the complete 10K256
startup/online-clear acceptance. The user decides whether to authorize a product
optimization after the measurements; none is included in PR #139.
