# R04-1: durable allocation schema foundation

User approval: 2026-12-14, [R04 design](DURABLE-ALLOCATION-DESIGN.md), fence
resolution option (a), operator-acknowledged retirement. This PR implements the
first of six slices. Claim allocation still uses the existing ordering. No new
allocation writer command, filesystem effect, adoption, deletion or acknowledgement
command ships here. RC-06 remains Missing and all eight FR gates remain Open.

## Stored facts and validation

Schema 19 adds `allocation_sequence` (singleton, next ID initially 1) and
`allocation_intents`. The checked SQL is
[allocations.sql](../rust/crates/mover-store/src/allocations.sql). Sequence must
exceed all retained IDs; snapshots include its consumed high-water value.
Prepared=0 has no receipt; Receipted=1, Attached=2 and Retiring=3 require one.
Retiring is claim-private only. Kind/index/attempt combinations and bounds are
checked by SQL and typed validation. IDs/phase transitions are not allocated by
any product command yet; the non-reuse transaction rules ship with integration.

[Typed codecs](../rust/crates/mover-store/src/allocations.rs) use strict versioned
UTF-8 byte-length framing (`A1;`, `O1;`, `R1;`), existing `ObjectIdentity` encoding,
and a SHA-256 binding of authorization plus observation (`D1;`). No Serde or other
crate is added. Unknown versions, trailing fields, noncanonical lengths/numbers,
invalid UTF-8 boundaries, oversized records, traversal and invalid modes refuse.
Authorization holds instance, worker epoch, existing binding and pin bytes;
filesystem interpretation/validation of those existing encodings remains with the
filesystem layer, not a new parallel parser in mover-store.

Observation holds kind/job/index/attempt, exact root and relative names,
root/parent/namespace identities and modes, plus claim source name/identity/size
and size-policy admission context (assertion and enabled flag). Recording paths
must match the legacy ID or UUID component; staging names and layout parent paths
must match the job. Cross-table validation checks job membership, bindings/pins,
receipt digest, synced outcome, exclusive-create mode and stable identity linkage
to normal custody. Mutable size, mtime and link count are not inode identity.
Intermediate Attached layout directories trace attached descendant observations
to normal transfer directory facts. No validator opens payload files or infers
ownership from a name. Attached does not assert permanent object existence:
legitimate cleanup/discard remains governed by existing normal receipts.

A successful create with a failed/unknown sync cannot encode a positive receipt;
it remains Prepared and fenced. No filesystem recovery is enabled in this slice.
All nonempty allocation journals refuse effect-capable Store opens and daemon
current-state preflight with `AllocationRecoveryRequired`, after structural
validation. Guarded offline inspection/backup still validates them. This temporary
foundation fence prevents an old effect path ignoring future journal rows;
R04-2…4 will replace it with the reviewed allocation/recovery integration.

## Upgrade and compatibility

Fresh state is 19. Normal startup refuses supported older 11–18 with
`MigrationRequired`; unsupported versions still refuse. The existing
[`--migrate-state` procedure](OFFLINE-STATE-MIGRATION.md) holds the instance/lifetime
guards, validates pairing/paths, publishes a fresh verified WAL-aware backup, then
runs the additive 18→19 transaction. It creates only the new empty tables/indexes
and sequence singleton, validates old and new state, updates the header and commits.
No old orphan gains a row or ownership retroactively. No operational conversion is
authorized by the implementation approval.

Checkpoint failures before commit roll back definitions and header. An error
after commit is reported as an error; authoritative reinspection finds 19. It must
never be treated as a rollback. Snapshot comparison checks every journal field and
sequence. Comparing a migrated database to its older snapshot allows only an
empty journal and untouched `(singleton=1,next_id=1)`, never consumed IDs.

Schema-18 source's strict version gate rejects 19; the schema-reference control
also rejects the new definitions. The optional executable test below requires the
coordinator's actual audited schema-18 artifact: no predecessor execution is
claimed without that run. Reverting binaries is not a safe rollback conversion;
never restore stale state over active custody.

## Controls and validation to run

New [store tests](../rust/crates/mover-store/src/tests/allocations.rs) cover codecs,
all four kinds, exact names/pins, authority/digest/receipt mismatch, attachment
identity, malformed last journal row, sequence corruption, the inactive foundation,
populated migration/snapshot preservation, corruption before apply and transaction
faults including commit acknowledgement loss. Historical upgrade fixtures now
remove the new tables when constructing older schemas. The existing guarded CLI
test exercises both the full chain and the direct 18→19 entry point with a verified
backup. Existing before-READY corrupted-last-job controls remain unchanged.

Portable worker checks: 226/226 Python tests, both trace checks (199/199 mapped)
and contract-candidate checks passed. Python SQLite prepared the new schema and
validation query; its plan uses the allocation journal as the outer cursor and
indexed lookups into jobs/files. This is a SQL smoke check, not Rust qualification.

Coordinator execution, fmt/clippy and both SLES gates are **pending**. Cargo is not
available to the worker. New Rust files were formatted with standalone rustfmt;
the coordinator must run the project's pinned formatter and full checks.

From the WSL clone, retain the same gate SQLite flags/environment used for
#140/#142. Then run:

```sh
cargo fmt --manifest-path rust/Cargo.toml --check
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib allocations -- --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" cargo test --manifest-path rust/Cargo.toml -p mover-fs --lib migration_cli_previews_converts_once -- --nocapture
FILE_MOVER_TEST_EXECUTABLE="$PWD/rust/target/debug/file-mover" FILE_MOVER_SCHEMA18_EXECUTABLE="/absolute/path/to/audited-schema18-file-mover" cargo test --manifest-path rust/Cargo.toml -p mover-fs --lib schema_eighteen_executable_refuses_nineteen -- --ignored --nocapture
cargo test --manifest-path rust/Cargo.toml -p mover-store --lib read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib read_startup_at_ten_thousand_jobs_does_not_repeat_content_validation -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib retry_discovery_ten_thousand_settled_jobs_benchmark -- --ignored --nocapture --test-threads=1
cargo test --manifest-path rust/Cargo.toml -p file-mover --test api sustained_sender_load::timer_retries_do_not_starve_under_sustained_sender_load -- --nocapture --test-threads=1
```

Build/set `FILE_MOVER_TEST_EXECUTABLE` to the matching profile first using the
existing coordinator workflow. The predecessor test is ignored by default and requires both artifacts when
explicitly selected; an ignored test is never artifact-refusal evidence. Also run
the ordinary API/TLS/lib suites and both required SLES modes before merge.

## Performance scope

The empty journal adds singleton/max-ID/empty outer-cursor validation, with no
job/file reconstruction or repeated preflight sweep. `allocation_jobs` supports
streaming by job and bounds attachment-directory caching to one job, while
`allocation_pending` supports later pending inspection. This does not alter
#142 candidate filtering, writer yielding, retry operation budgets or pass-end
discovery scheduling. No claims/receipts are written to this journal yet.

Re-run the READ_STARTUP, retry-discovery benchmark and sustained-load controls
above; record results before claiming #140/#142 performance preservation. Their
previous results are baselines in [startup cost](STARTUP-PREFLIGHT-COST.md) and
[retry discovery](RETRY-DISCOVERY.md), not results for this PR. Future allocation
transactions must be measured separately during R04-2/R04-3 sustained load.


## First coordinator run and test repairs

Coordinator local WSL debug run after the compile/logging match and fmt fix
(`fcedf6ce`): fmt/clippy clean; mover-store **137/139**, mover-fs **80/81**.
The three failures were new test assumptions, not established product defects:

- Dangling allocation job corruption was blocked by SQLite FK enforcement before
  validation. The fixture now explicitly disables FKs while injecting corruption;
  the persisted-state validator must still reject it via `foreign_key_check`.
- Unsupported-version coverage still included current schema 19 and omitted 18.
  The range now follows `SCHEMA_VERSION`, and failures name both call and version.
- The direct 18→19 CLI control opened a backup snapshot as live WAL state.
  `VACUUM INTO` snapshots are DELETE-mode; the test now reads their metadata
  read-only after the migration command's full pre-publication verification.
  The live-state WAL requirement and original snapshot bytes are unchanged.

Reruns of these repairs and full suites remain pending; these first partial
suite counts are not passing qualification evidence.

| Measurement | Prior recorded result | R04-1 local result |
| --- | --- | --- |
| 10K×256 writer validation, release | #140: 16.1 s | 18.56 s (**+15.3%**) |
| 10K×256 writer validation, debug | #140: 57.5 s | 61.0 s (**+6.1%**) |
| Settled retry discovery, release | #142: 580 ms | 547 ms |
| Scope queued behind discovery, release | #142: 1.6 ms | 1.66 ms |
| Accept queued behind discovery, release | #142: 93 ms | 82.6 ms |

The startup increase is observed, not explained. Host variance is possible;
the coordinator is rerunning main on the same host before attributing any
regression. Empty-journal query shape alone is not proof of unchanged timing.
Sustained-load and final SLES evidence remain pending.

## Same-host startup gap and phase investigation

Coordinator same-host release baseline (10K×256, readers=1): main `91f01da`
writer validation **16.73 s**, versus #157 **18.56 s**: **+1.83 s / +10.9%**.
This supersedes host variance as an explanation; the gap remains an unresolved
performance finding until the added measurements attribute it or a rerun proves
it removed. The earlier #140 comparison above is retained as historical context.

Code comparison finds no new per-job validation in the empty-journal path:
`load_records` and the typed loop are unchanged. Added work is one allocation
validation call before that loop, one inactive-journal check after it, and the
extra empty table in the existing global FK check. The initial allocation check
unnecessarily prepared the nine-table linkage statement even when empty.
It now uses one singleton/high-water query and returns on **NULL** max-ID before
preparing any linkage. Nonpositive corrupt IDs are distinct from NULL and still
refuse. A regression deliberately omits jobs/files tables, proving that empty
validation does not prepare linkage; it also injects ID zero and requires refusal.

Worker SQL-only experiment, ARM64 Python / SQLite 3.40.1 (not the qualified
rusqlite 3.53.2 build): with the full empty schema and statement cache disabled,
median over three batches of 1,000 calls was **73.795 µs/call** for the initial
three probes plus empty linkage, versus **10.480 µs/call** for the new combined
probe. This verifies removable constant work but **does not explain 1.83 seconds**
on WSL. No claim that this optimization resolves the whole regression is made.

The ordinary READ_STARTUP test now prints `READ_STARTUP_PHASES` once, splitting
aggregate invariant SQL, global FK checking, ID/instance collection, allocation
validation and typed job reconstruction. Clocks and storage are `cfg(test)` only;
production adds no timing calls or logging. Successful validation/refusal behavior
and the one-pass/last-row corruption controls are unchanged.

Run the ordinary release measurement above, then this additional ignored control:

```sh
cargo test --manifest-path rust/Cargo.toml -p mover-store --release --lib read_startup_allocation_abba_at_ten_thousand_jobs -- --ignored --nocapture --test-threads=1
```

Keep the same gate SQLite flags and logging off. It builds one synthetic 10K×256
fixture, then validates **19, 18, 18, 19** in the same binary/connection, printing
`READ_ALLOCATION_ABBA` with the same phases. The 18 cases remove only the empty
allocation tables/indexes and use the unchanged schema-18 typed-validation path;
the 19 cases recreate the empty foundation. Each pass asserts exactly one content
validation, 10,000 typed job loads and zero per-file claim lookups. No payload
files or real state are involved. Four validation passes make this a few-minute
release measurement, not an ordinary unit test.

This separates added SQL/schema work from total typed reconstruction. It does
not emulate the old binary's compiler/code layout or qualify an old artifact.
Coordinator phase/ABBA results are pending; retain the same-host main measurement
when comparing them. Full reruns at `d98def7d` are also pending at this checkpoint.
