# R04-5a.1: custody schema and reservation foundation

This first implementation slice follows the approved
[retirement design](ALLOCATION-RETIREMENT-DESIGN.md) and
[quarantine/NFS companion](ALLOCATION-QUARANTINE-NFS-DESIGN.md). It does **not**
enable quarantine, retirement, local absence proof or NFS settlement. R04-5a,
R04-5b and R04-6 remain open; no release gate closes.

## Changes and safety boundary

Schema 20 preserves every reservation's four fields, keyed by job/file instead
of source root/path. A separate `active_source_reservations` table retains the
exclusive root/path permit and references its reservation fact. Ordinary admission
inserts both in the same transaction. Completing claims and clearing history still
remove reservation facts normally; the active permits cascade with those facts.
There is no early release, quarantine exclusion, extra owner round trip or extra
admission COMMIT in this slice. An active conflict still returns `SourceReserved`
(the existing HTTP 409 `source_reserved`). The later derived NFS hold must be
checked after active permits, so `recording_blocked` cannot mask that conflict.
Quarantine will preserve reservation facts and skip discovery by its marker.

The empty custody audit, member, quarantine, work-stop, claim-object fence and
qualified source-path release tables reserve the reviewed schema structure.
Their record payloads are **not yet supported typed protocols**. This binary
refuses any nonempty future-protocol table listed above or consumed custody sequence with
`UnsupportedSchema`, before effects. Typed records, eligibility, complete actor
fences and commands must ship together in later slices; raw SQL insertion cannot
activate an unguarded quarantine through this foundation. Missing, mismatched or
orphan active permits are corruption. Normal startup requires explicit migration
of schema 19, and schema-19 executables must refuse schema 20.

The existing offline, caller-excluded, verified-backup migration now chains through
19 → 20. The rekey and permit seed commit atomically. Before COMMIT it verifies
old logical rows and the active-permit projection against the predecessor.
Backup verification compares **both** rekeyed reservation facts and active permits;
a schema-19 predecessor projects its original reservations as its permits. The
full CLI migration crash controls also compare both explicitly, not just the
old static table list. The disposable reverse SQL under test fixtures only builds
predecessor controls; it is never an operational downgrade command.

Generic allocation fencing preserves a diagnostic naming an allocation still
pending for that job, or
a native problem recorded at/after that intent began. An unrelated stale problem
is replaced with the allocation-specific diagnostic. The allocation journal
remains the authoritative effect gate; diagnostic timing grants no permission.

## Remaining build order

1. Schema/backup foundation merged as #164 (`d0709024`).
2. Add versioned typed custody records and shared eligibility/marker guards,
   including committed cleanup prohibitions, counted-job/pending-row predicates,
   narrow claim-object fencing and derived pre-quarantine NFS source-path holds.
   Preserve active-permit refusal priority and all ordinary custody checks.
3. Add cancellation-first offline preview, UUID-first audit replay and local
   absence observation/COMMIT, plus the approved quarantine transaction and
   crash/refusal matrix. No automatic delete, adopt or resume.
4. Complete R04-5a exact-artifact evidence. R04-5b's NFS absence/settlement proof
   remains invalid until target NAS/mount qualification; R04-6 remains separate.

Each slice is a separate reviewable PR. No intermediate slice claims the complete
quarantine safety valve or operator workflow.

## Validation

Focused controls cover the 19 → 20 snapshot, four transaction cut points, unchanged
reservation fields, active-permit corruption and backup tampering, corrupt
predecessor refusal, and unsupported future custody facts. A fence regression
preserves original diagnostics and the first generic fence. The existing full
migration/backup chain additionally checks both reservation inventories.

Coordinator commands (use the usual gate SQLite environment):

```sh
cargo test -p mover-store --lib
cargo test -p mover-fs --lib backup::tests
cargo test -p file-mover --test api
cargo test -p file-mover --features nfs-qualification --test api
```

The ignored `schema_nineteen_executable_refuses_twenty_without_state_changes`
control requires `FILE_MOVER_SCHEMA19_EXECUTABLE` and
`FILE_MOVER_TEST_EXECUTABLE` (current schema-20 executable). Run the full migration
CLI crash/backup controls with the existing production and qualification artifact
variables. Same-host READ_STARTUP, retry discovery and sustained-load evidence
remain coordinator work; no new performance result is claimed here.

Worker checks (2026-12-20, supplemental, not SLES qualification): Rust 1.99.0,
x86-64 cross compilation from ARM64, bundled SQLite with the gate flags.
Workspace/all-test-target `--no-run` and Clippy `-D warnings` passed in both
production and nfs-qualification modes; rustfmt and both trace checks passed.
Under x86-64 emulation the final store run had **193 pass, 1 fail, 6 ignored**,
with two process-self-exec tests excluded because this emulator cannot execute
those child invocations. All migration/custody/fence/index controls passed.
The failure was the unchanged `change_listener_fires_for_writes_not_reads`
assertion `accept must notify`; its immediate isolated rerun passed 1/1. The
owner sends the operation reply before invoking its listener, while the test
reads the listener counter immediately after `accept`. Do not count this as a
clean full-suite pass or claim a native regression attribution; coordinator
execution is still needed. No listener assertion or production ordering changed.

The filesystem backup subset passed 4/4 executable controls, with two predecessor
artifact controls ignored. An earlier attempt including the three CLI controls
refused for missing `FILE_MOVER_TEST_EXECUTABLE`; those controls are **not run**
here and remain required with coordinator artifacts, including the new custody
crash stages. No failed/superseded run counts as qualification evidence.

For a same-binary schema-19/20 startup comparison, run:

```sh
cargo test -p mover-store --release read_startup_allocation_abba_at_ten_thousand_jobs -- --ignored --nocapture
cargo test -p mover-store --release retry_discovery_ten_thousand_settled_jobs_benchmark -- --ignored --nocapture
```

## Coordinator results and API fixture corrections

At `59317b7e`, the coordinator reported native store **196/196**, filesystem
**84/84** and TLS **39/39**. Retry discovery was **549 ms**. Same-host startup:
main **17.39 / 17.97 s**, candidate **17.31 / 17.49 s** (no measured regression).
These component results do not supersede the failed API/CI runs: production and
qualification both exposed two deterministic API fixture assumptions.

Historical correction at `99324999` (the overbroad preservation rule is narrowed
in the final-review section below): the shared `start_fenced` helper required
every restart's `last_problem` to start
with `allocation `. That contradicts the reviewed preservation rule: if the
stopped invocation already recorded a native failure, the operator should retain
its syscall/stage/errno, file and timestamp. Reconciliation is a custody fence,
not a new filesystem failure that should erase that cause. The helper now captures
the stopped store's problem read-only and requires those exact fields in the live
operator response and the same typed problem after stopping again. Only a job
without a prior problem must get the generic `allocation …` diagnostic. Both
branches still require ReviewRequired and the authoritative allocation effect
refusal; unrelated jobs must still progress. This changes the test contract
explicitly, without reverting the preservation behavior or changing product text.

The incompatible-header matrix still labelled version 20 as future. Since 20 is
now current, it correctly passed compatibility and reached the deliberately
unavailable source root, producing ENOENT rather than a schema refusal. The
fixture was not a valid current-service startup scenario. The matrix now uses
`SCHEMA_VERSION + 1` for future state and every version below the current schema;
all four effect entry points must report MigrationRequired for **11–19**, and
UnsupportedSchema for older/foreign/future headers. A positive current-schema
compatibility check precedes each header mutation. Database/no-bootstrap
invariants and refusal deadlines remain unchanged. Native API reruns of these
corrections remain coordinator work; compile checks are not execution evidence.

## Qualification migration checkpoint setup (2026-12-20)

At `99324999`, coordinator production CI and two local API runs passed **194/194**;
store **196**, filesystem **84** and TLS **39** also passed. Qualification instead
failed the migration CLI crash control at `before_create`, with only the build
banner before its ten-second timeout. The original 11→12 checkpoint names and
new `custody_*` names were present; they were not renamed or skipped.

The old wait charged **all fresh-backup setup** to checkpoint arrival, including
hashing the exact executable in `BackupOutput::finish` before `VERIFIED.json` is
published. A supplemental native ARM CLI reproduction observed that hash's open
executable descriptor and advancing offset before the checkpoint; the original
full matrix eventually timed out at `custody_after_create` after earlier cells
succeeded. A disposable 400 MiB executable (the same ELF with an inert appended
suffix) reproduced the reported first-cell symptom: original wait failed
`before_create` at **10.08 s**, banner only. The revised first-cell control passed
with that same executable at **32.60 s**. These are worker reproduction results,
not SLES-artifact qualification; no process sample exists for the coordinator's
original CI timeout, so its precise blocked instruction is not directly proven.

The test now bounds fresh verified-backup setup separately at **60 seconds**,
then starts the **unchanged ten-second checkpoint limit**, exactly once, on
receipt publication. It checks the deadline before accepting a marker, requires
the complete ready line to match the child PID and selected stage, and refuses a
checkpoint before the fresh receipt exists. Child-exit failures include captured
output; timeouts identify backup setup versus checkpoint arrival. Live-owner
exclusion, SIGKILL, original/committed schema checks, preserved rows and permit
comparisons and all fourteen crash cells remain required. States still needing
conversion refuse reuse of an existing backup; a committed schema-20 state must
succeed only as an explicit `converted:false`, `conversion_required:false` no-op.
Both paths must preserve the source database, snapshot and VERIFIED.json bytes.
The previous final-cell assertion incorrectly required that valid no-op to fail.
No production migration code, executable hashing or custody proof changed.

The native reproduction used an isolated worktree with only two temporary ARM
`st_nlink` width conversions. Those conversions and the enlarged executable are
not shipped. Both normal and enlarged-artifact runs use synthetic unavailable
payload roots and disposable state; they do not qualify NFS or deployment.

The final revised full CLI crash test passed **1/1**, executing all **fourteen**
cells in **139.50 s** on the supplemental native ARM fixture. Both production and
nfs-qualification workspace/all-test-target compile checks and Clippy
`-D warnings` passed at this change; rustfmt and trace checks passed. Exact SLES
qualification reruns remain coordinator work. The separately reported one-off
qualification HTTP reset was not attributed or changed by this test-only fix.


## Final review: diagnostic association (2026-12-20)

At `51cff68d`, coordinator qualification API passed **195/195 twice**, production
API **194/194 three times total**, qualification filesystem **87/87**, and CI was
green. The final review identified that preserving *any* earlier problem could
leave a stale capacity failure visible after a later allocation became uncertain.
Those results describe that predecessor, not execution of this final correction.

Reconciliation now retains an existing `allocation ` fence, or a native problem
whose recorded timestamp is at or after the fenced intent began. Otherwise it
replaces the stale problem with the allocation-specific fence. Equal timestamps
are retained as requested. Unknown timing cannot prove association and keeps
only an existing allocation fence. The problems module header and API fixture
follow this rule instead of assuming unconditional preservation.

Allocation records previously had no durable start timestamp. The unreleased
schema-20 foundation now includes optional `allocation_problem_starts` diagnostic
metadata. An INSERT trigger samples SQLite `unixepoch()` in the existing prepare
transaction; an attach trigger removes it, and deletion cascades it with the
intent. P1 groups use their first intent's timestamp. No extra writer command or
COMMIT is added, and completed history retains no timing rows. Predecessor intents
have unknown timing; migration does not invent a start time. Known timing rows
are validated against pending intents and compared in backup verification. The
read-only inspection accessor reports an optional timestamp, never custody proof.
Earlier disposable schema-20 fixtures must be recreated: their older DDL is
refused, not silently upgraded or relabelled. Schema 20 has not been released.

Store controls cover stale, equal/newer, unknown-timing and earlier-fence cases,
restart persistence, pending-only lifecycle and backup tampering. `start_fenced`
checks association against the units still fenced after recovery (resolved units
are excluded), keeps its authoritative effect refusal checks, and compares the
operator response with the persisted problem. The quarantine design's missing
"or" before "change their per-job counts" is also corrected.

Worker verification of the final-review correction: both-mode workspace/all-test
compile checks and Clippy `-D warnings`, rustfmt and both trace checks passed.
The emulated full store run passed **196/196 executable tests**, with six ignored
and the same two self-exec controls excluded. The final timing accessor/corruption
controls then passed **2/2** on the rebuilt binary. These supplemental counts are
not a native SLES qualification result. Native API/gate and performance reruns
are needed because this correction changes the unreleased schema-20 DDL and
allocation prepare/attach bookkeeping; predecessor performance numbers above
are not new measurements of this correction.

The rebuilt non-CLI filesystem backup subset also passed **4/4**, with its
predecessor-artifact controls ignored and CLI controls still reserved for native
artifact runs. No trace status or release gate is closed by these corrections.


The next [typed selection/identity slice](CUSTODY-SELECTION-REVIEW.md) retains
future-record refusal and narrows allocation-fence preservation to a still-pending
named allocation in the same job. An old resolved/foreign marker cannot qualify
through the ordinary-error time rule. No command or quarantine activation is
claimed by that follow-up.
