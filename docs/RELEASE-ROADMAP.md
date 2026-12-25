# Final-release readiness audit and roadmap

Original audit: **2026-12-12**, for the user's 2026-12-11 planning request.
**Progress refresh: 2026-12-13, main 87ac3acd**, after #143, #146–#153 below.
The original baseline was 5acb8286 (#141/#144 merged, #143 then unmerged);
that is retained as historical audit provenance, not today's merge status.
The frozen first-release scope remains [RUST-FIRST-RELEASE.md](RUST-FIRST-RELEASE.md).
The RC definitions and historical P01–P12/D01–D05 inventory remain in
[RUST-RELEASE-CLOSURE.md](RUST-RELEASE-CLOSURE.md). This document supersedes their
current scheduling/status, not their history or safety requirements.

## Pending user decisions

- **R02 / C:** decide whether the 25-check Python/OpenSSL subset suffices or
  retain the existing-Rust-suite manager adapter. #146 is subset-observed only;
  SD-GAP-TLS-ADMIN-SUITES stays open until a reviewed, explicit scope decision or
  its original acceptance is met.
- **R04 fences settled 2026-12-14:** the user selected operator-acknowledged
  retirement (option (a), mover deletes/adopts nothing automatically) and authorized
  the six-step [implementation sequence](DURABLE-ALLOCATION-DESIGN.md#scope-and-decisions).
  R04-1 is the schema foundation only; the acknowledgement command/audit/recovery
  design remains R04-5 work, not a permission to act on real state.
- **CLN-004 reporting scope:** decide treatment of orphan allocation directories
  (RC-06) and destination staging leftovers. They remain outside the implemented
  warning coverage, not approved requirement exclusions; #148 does not settle this.
- **R11 tooling:** approve a concrete fuzz/TSan/toolchain and any new dependency
  proposal before introducing it. #153 authorizes/delivers only the dependency-free
  authored corpus; third-party conformance, fuzzing and TSan are still open.
- **Target/release inputs:** D01–D05 inventory/predecessors/fault capability,
  non-WSL EC2/collector and production core-privacy/watchdog activation, target
  security/FIPS declaration and final dashboard trim remain below. Production
  NFS/source-deletion enablement, deployment and final release need separate approval.

## How far are we?

There is a substantial working, tested service: native producer mTLS, v2
custody/replay and manifests, separate authenticated dashboard/actions, copy/move
mode, bounded workers/admission, read pooling, logging, migrations and offline
packaging. This is **not yet a final-release candidate**. The largest remaining
work is storage authority/durability, live cleanup fault coverage, target
security/installation, migration/cutover and complete requirement verification.
It is not simply another UI feature or one final cargo run.

| Audit unit | Current count | Interpretation |
| --- | ---: | --- |
| FR gates Closed | **0** | No reviewed whole-gate closure evidence was found. |
| FR gates Ready-to-close | **0** | None needs *only* the exact-candidate P12 rerun. |
| FR gates Open | **8** | Each has a concrete missing obligation below. |
| RC families Done | **1** | RC-22 repeatable target-gate baseline; final-candidate checks and permanent evidence retention still apply. |
| RC families Partial | **16** | Working behavior/evidence exists, but listed cells remain. |
| RC families Missing | **2** | RC-06's required allocation-boundary deliverable and RC-24's whole-candidate rehearsal. |
| RC families Blocked | **5** | Required target input, fault capability or safety decision prevents completion. |

The roadmap still has **18 packages: 2 Done, 4 Partial, 1 implementation in
progress, and 11 Pending** (see the table). R01 and the bounded
R10 engineering package are delivered; that is not closure of CTL/CFG parents or
an FR gate. R02/R09/R11/R17 are Partial; R04 implementation is authorized;
the schema foundation is R04-1.
Sixteen packages remain not closed. The RC counts above are unchanged: #152 adds
a design, not RC-06's implementation/crash proof, and #153 adds one verification
tier, not RC-23's full-parent/final ledger.

The revised residual planning allowance is **26–52 additional small PRs across
16 unfinished packages**, under the explicit arithmetic below, not a release-date or upper-bound commitment. Six
remaining packages are primarily repository/lab driven; ten still have external
profile, target, safety or user prerequisites. Several repo/lab packages also need
user decisions listed above. Storage guarantees, expanded scope or new findings
can increase the range; these counts are not a feature-completion percentage.

## Evidence rules and audit method

- **Closed:** a reviewed FR closure record identifies all required cells, exact
  artifact/profile and user instructions. Passing an increment is insufficient.
- **Ready-to-close:** all substantive cells and decisions are satisfied; only
  P12's exact-candidate repetition/review remains. There are no such gates now.
- **RC Done:** its bounded family deliverable/baseline has evidence; remaining
  candidate repetition is explicit. **Partial:** known remaining executable
  work. **Missing:** the essential deliverable is absent. **Blocked:** a named
  external/safety prerequisite prevents completion, even when many cells pass.
- Tracked reports, named increment results, source paths and test/checker
  implementations are credited at their recorded scope. Coordinator-reported
  local runs are labelled as such. Ignored `rust/validation/` packs were **not**
  available in this checkout; no report was reconstructed or run declared passed
  by this audit. Old JSONs are not automatically current-candidate evidence.
- The audit inspected the frozen schemas/route checker; ingress/admin dispatch;
  claim allocation ordering; NFS build allowlist; cleanup implementation/tests;
  migration/install paths; CI and trace checkers. Source links below name the
  relevant code, not a claim of exhaustive proof. Cargo and manager/NAS tests
  were not run here.

Current checks run for this audit: the [contract checker](api/check_contract_candidate.py)
passes **19 operations, 75 definitions, 119 structural fixtures**, existing
semantic/manifest vectors and Rust fixture-copy checks. It explicitly does not
qualify all semantic annotations, OpenAPI conformance or runtime/security.
At this refresh, trace checks pass **199/199 mapped**: Tested 34, Partly tested 96,
Inspection 44, Deviation 6, Out of scope 11, Open 8. The
[L1 roll-up](TRACE-L1.md) is **Traced 0 / Partly traced 29 / Backlog 30**.
Mapping is not verification closure; the six deviations are retained approved backlog,
not six unanswered user ballots. No trace disposition is promoted by this refresh.

For the **historical 5acb8286 audit baseline**, [push CI run 48689667346](https://github.com/joey-huckabee/background-file-mover/actions/runs/48689667346)
at **5acb8286** reports successful production and nfs-qualification build-test
jobs; its
[merged PR](https://github.com/joey-huckabee/background-file-mover/pull/144)
and [retry-discovery record](RETRY-DISCOVERY.md) retain the scope. The generic
[RUST-SLES-EVIDENCE.json](RUST-SLES-EVIDENCE.json) and
[qualification counterpart](RUST-SLES-QUALIFICATION-EVIDENCE.json) are **October
2026** reports, not evidence for today's tree. Current CI upload retention is
**14 days**: RC-22 reports, exact source/pin/archive hashes, executable/ELF audits
and specialized run evidence must be copied to a durable, access-controlled
release evidence store before expiry. A surviving CI success badge or URL alone
is not permanent closure evidence.

### Recent delivered work is not lost in the open-gate count

- **Startup #140:** idle WSL/gate SQLite flags, 10K jobs / 2.56M files:
  writer validation release **160.7 → 16.1 s**, debug **515.6 → 57.5 s**;
  daemon preflight debug **74.7 s**, release **22.5 s**. These are product
  measurements, not physical NAS results: [startup record](STARTUP-PREFLIGHT-COST.md).
- **Retry discovery #142:** release discovery / queued scope / queued accept
  **24.9 s / 24.9 s / 25.1 s → 0.58 s / 1.6 ms / 93 ms**, zero settled typed
  loads; local sustained load 5/5 and API 158/158 at the reviewed head.
  [Results and unfinished-backlog limits](RETRY-DISCOVERY.md). #144 adds the
  reservation-invariant regressions; its coordinator store suite is 130 pass,
  0 fail, 3 ignored, clippy clean.
- **#141 on main:** strict large-history passed on both points in all four
  pinned manager/profile runs, PARTIAL 14/14 each. 228 runs were at `fd80c8d`,
  modern at `8446757`; later layout/evidence changes did not alter 228 unit
  rendering. [Exact run/gate record](SYSTEMD-LIFECYCLE-LAB.md#141-final-four-profile-acceptance-record-2026-12-10).
- **R01 Done — #143 merged at 7a94bc30:** combined large-history and all three incomplete-stop
  cases passed PARTIAL **17/17 × four profiles** at `b2d071f`. Gate IDs:
  production `20261211T012603Z-b911b4a6`, qualification
  `20261211T015521Z-0000219a-nfs-qualification`. Runs:
  `systemd-20261211T024214Z-0c6d7b23`,
  `systemd-20261211T041215Z-020bca42`,
  `systemd-20261211T053408Z-ade0989b`,
  `systemd-20261211T071642Z-58505d33`. Modern journals report no SIGABRT/core
  for these non-crash tests. [Retained combined-run record](SYSTEMD-LIFECYCLE-LAB.md).
  The remaining watchdog-abort and TLS/admin-suite gaps keep it PARTIAL.
  Non-crash absence of a core does not qualify the crash collector.

- **R02 Partial — #146 merged at 98b87756:** current merged-head cca9d62
  runs are PARTIAL on 228/modern × debug/release, each 2/2 artifact cases and
  25/25 checks per case, cleanup_errors empty. Fresh gates and exact run IDs are
  in the [subset table](SYSTEMD-LIFECYCLE-LAB.md#current-subset-evidence-merged-head-cca9d62).
  SD-TLS-ADMIN-SUBSET is subset-observed; the full Rust-suite adapter gap and
  user's scope decision remain open.
- **R09 Partial — #147/#148/#150 merged:** [config-only preflight and shared
  loader](CONFIG-ONLY-PREFLIGHT.md) are delivered: full API 161/161 on #150 (31ae989) and on #151 merged with
  main (includes #150's loader controls). [Automatic-cleanup warning controls](PRIVATE-LEFTOVERS-EVIDENCE.md)
  passed locally 3/3 with Node renderer checks. CLN-004 remains Partly tested;
  orphan allocation/destination staging scope and real-browser acceptance remain.
- **R10 Done (bounded package) — #151 merged:** typed shared scalar definitions,
  generated reference and drift guards are implemented/reviewed; coordinator
  fmt/clippy/config/API checks and both CI SLES gates
  ([49147577062](https://github.com/joey-huckabee/background-file-mover/actions/runs/49147577062),
  [49147581524](https://github.com/joey-huckabee/background-file-mover/actions/runs/49147581524))
  are recorded in the [R17 ledger](TRACE-MATRIX.md). CFG-011 remains Inspection; parent/release
  verification is not implied by package delivery.
- **R11 Partial — R11a #153 merged:** [14-case authored corpus](JSON-CORPUS-TIER.md),
  exact per-decoder categories, per-case positive controls and no-effect/no-echo
  checks. Coordinator corpus tests passed twice (2/2 each), fmt/clippy clean.
  This is local evidence, not fuzzing/third-party conformance/TSan qualification.
  Its CI qualification failure/rerun is retained in the flake note below.
- **R04 design merged — #152:** [durable intent/receipt/Retiring design](DURABLE-ALLOCATION-DESIGN.md)
  and four-class crash matrix are reviewed/merged. Option (a) and implementation
  were approved 2026-12-14. [R04-1](DURABLE-ALLOCATION-SCHEMA.md) introduces the
  schema foundation; [R04-2](DURABLE-CLAIM-ALLOCATION.md) claim integration is merged
  as #158, with coordinator results recorded there. [R04-3](DURABLE-DELIVERY-ALLOCATION.md)
  is merged as #159 (`e104499c`), with its results and limits recorded there.
  [R04-4 reconciliation/inspection](DURABLE-ALLOCATION-RECOVERY.md) is merged
  through #160/#161, on main at `22fa254f`. The interim R04-2→R04-4 no-release
  implementation hold is lifted; standing release/deployment authorization and
  all FR gates are unchanged. R04-5 acknowledgement and R04-6 exact-artifact/
  target evidence remain. RC-06 stays Missing. The unattributed qualification
  stop failure is recorded in [the flake ledger](TEST-FLAKE-ANALYSIS.md#2026-12-15-retiring-claim-recovery-unsuccessful-signal-stop-under-load);
  any recurrence is stop-blocking until attributed. **User decision 2026-12-19:
  release is blocked until this stop failure is explained. R04-6 exit requires
  "stop failure attributed", even if it never recurs.**

## FR-01–08: whole-gate audit

| Gate / status | Implemented and evidenced | What prevents closure (packages below) |
| --- | --- | --- |
| **FR-01 Open** — contracts/access | [Group 53 freeze](RUST-INCREMENT-121.md), [UUID/v2 runtime](RUST-INCREMENT-118.md), [native listener](RUST-INCREMENT-123.md), [reload](RUST-INCREMENT-124.md), [executor bounds](RUST-INCREMENT-125.md), [independent client evidence](NATIVE-TLS-CLIENT-EVIDENCE.json); dashboard reads/actions in increments 130–146, [search](RUST-INCREMENT-165.md), [producer admission design/implementation](PRODUCER-ADMISSION-DESIGN.md). Source: [ingress](../rust/crates/file-mover/src/ingress.rs), [TLS listener](../rust/crates/file-mover/src/ingress.rs), [admin](../rust/crates/file-mover/src/admin.rs). | Finish native-HTTPS RA-01–16 disposition against the **shipping** audience/credential/account profile, not the retired proxy description; complete adversarial and deployment/security cells, independent client limits and final route/doc audit. R02/R03/R12/R14/R17/R18. |
| **FR-02 Open** — capacity | Actual source-fill/restoration in [increment 38](RUST-INCREMENT-38.md), [capacity/backoff report](RUST-NFS-CAPACITY-BACKOFF-EVIDENCE.json); [atomic parallel reservations](RUST-INCREMENT-150.md), [source admission design](SOURCE-SPACE-ADMISSION-DESIGN.md). | RC-13/14 residual physical-disk/quota/inode/external-writer, blocked statistics/root-change and combined destination-shortage/concurrent-load cells need exact profile evidence and explicit limits. R03/R08/R18. A low-space sample is not a capacity reservation. |
| **FR-03 Open** — NFS authority/durability | [Single-host contract](NFS-OWNERSHIP-FENCING-CONTRACT.md), [guard fix/evidence](RUST-INCREMENT-47.md), selected real NFS reply-loss/death/recovery matrices in [NFS qualification](NFS-QUALIFICATION.md), [parallel NFS runs](RUST-INCREMENT-153.md), [isolated startup](RUST-INCREMENT-157.md). [Filesystem allowlist](../rust/crates/mover-fs/src/lib.rs) still excludes NFS in production. | D01 actual mounts/exports; D04 unobserved sync/abrupt-server durability cells; SC-092 kernel-closed-guard condition; D10/D11 threat, errno, artifact/cache/target guarantees. Not closed by 18 passing cases when the required guard condition was never observed. R03/R04/R05/R07/R18. |
| **FR-04 Open** — conservative cleanup | [Move mode, schema 18, policy/current switch and tests](RUST-INCREMENT-162.md); [store](../rust/crates/mover-store/src/source_cleanups.rs), [delivery worker](../rust/crates/file-mover/src/delivery_worker.rs). [Manual destination cleanup](RUST-INCREMENT-160.md) is a separate implemented feature. | Increment 162 expressly lacks live unlink-to-result-persistence interruption; seeded state is not that fault. Need actual cleanup interruption/recovery/refusal and both required NFS layouts after storage safety; live retry/accounting evidence. Production enablement remains a separate authorization. R04/R05/R06/R07/R18. |
| **FR-05 Open** — scheduling/recovery/lifecycle | Durable transfer/store state, [shutdown controls](RUST-INCREMENT-51.md), [parallel workers](RUST-INCREMENT-151.md), [timer retries](RUST-INCREMENT-163.md), [read pool](RUST-INCREMENT-173.md), [admission investigation](PRODUCER-ADMISSION-INVESTIGATION.md), [busy-stop fix](TRANSIENT-SQLITE-BUSY.md), [startup speed](STARTUP-PREFLIGHT-COST.md), [retry discovery](RETRY-DISCOVERY.md). Notify/progress code and #139 history are on main. | RC-06 allocation ordering remains; blocked-worker/target-recovery coverage is incomplete. #143 is merged with retained combined 17/17 matrices; watchdog abort and SD-GAP-TLS-ADMIN-SUITES remain unqualified. Strong D10 progress/deadline requirements are not solved by bounded queues or a timeout around a blocked syscall. R01–R07/R11/R13/R15/R18. |
| **FR-06 Open** — supported deployment | [Prototype offline bundle and measured checks](RUST-INCREMENT-109.md), [install procedure](OFFLINE-INSTALL.md), [guarded migration](OFFLINE-STATE-MIGRATION.md), pinned ABI/ELF gates. #143 proposes verified modern stop-timeout staging without changing 228. | Declare final target profile; actually prove account/path permissions, MAC/writable-path restrictions, offline install/upgrade/uninstall and compatible rollback/cutover. Resolve core policy/watchdog and production capability policy before shipping. An installer that stages files without activating them is not completed service deployment qualification. R01/R03/R12–R15/R18. |
| **FR-07 Open** — verification/evidence | [199-row mapping](TRACE-L2.md), [decision record](TRACE-DECISIONS.md), [generated roll-up](TRACE-L1.md), both SLES CI modes and exact ELF checks; meaningful per-feature regressions and scenario records. | Missing parent derivations, incomplete parent coverage (including L1-SYS-006), retained D10–D12 obligations, independent corpus/fuzz/TSan tiers and remaining RC/RA/SH/MP cells. Need a reviewed exact-candidate evidence ledger, not mapping percentages or “CI green”. R03/R05/R07/R09–R13/R17/R18. |
| **FR-08 Open** — user docs/cutover | DOC-01 [producer](PRODUCER-QUICKSTART.md)/[166](RUST-INCREMENT-166.md); DOC-02 [consumer](CONSUMER-GUIDE.md)/[167](RUST-INCREMENT-167.md); DOC-03 [operator](RUST-OPERATOR-GUIDE.md); DOC-04 [restart](RUST-RESTART-RUNBOOK.md)/[168](RUST-INCREMENT-168.md); DOC-05 [deployment](SUPPORTED-DEPLOYMENT.md)/[169](RUST-INCREMENT-169.md). These guides **exist**. | They still contain dated profile/candidate limitations; need final coherent shipping instructions and witnessed RC-24 walkthrough, old/new custody exclusion, rollback and release-specific examples. UI trim approval is separate from working controls. DOC-06 repair remains deferred, not an invented release feature. R03/R14–R18. |

## RC-01–24: fixed acceptance families

“Remaining” preserves the original family obligations; it does not silently
expand the fault matrix to every possible NAS/client/cache combination. Every
remaining executable cell needs a manifest: artifact hashes/profile, setup,
expected result, fault attribution, timeout, cleanup and retained report. A code
fix is followed by the affected evidence rerun, not a blanket reset of all history.

| Row / status | Verified credit / evidence | Remaining cells / dependency |
| --- | --- | --- |
| **RC-01 Partial** | Frozen 2.0.0 [contract](api/API-CONTRACT-CLOSEOUT.md), [schema checker](api/check_contract_candidate.py), [producer/manifest codecs](RUST-INCREMENT-117.md), [runtime](RUST-INCREMENT-118.md), subsequent documented admin/search/SSE extensions in [OpenAPI](api/openapi.candidate.json). Candidate filenames are provenance, not evidence that the freeze never happened. | Reconcile proposed-only routes/annotations with actual supported audiences and implementation; perform the **first full OpenAPI conformance** pass, including the four post-freeze operations (search, destination deletion, settings and events), not just the structural checker. Then repeat on the final candidate. R16/R17/R18; freeze alone does not finish this family. |
| **RC-02 Partial** | [Protected ingress evidence](PROTECTED-INGRESS-EVIDENCE.json); [native HTTPS](NATIVE-HTTPS-EVIDENCE.json); [independent clients](RUST-INCREMENT-126.md). Peer/cert/body-generator binding and audience refusals exist in [native authorization policy](../rust/crates/file-mover/src/native.rs) and ingress. | Exact RA-01–08 cell crosswalk for chosen native shipping profile, every supported route/encoding/refusal, service-account/socket/credential confinement. Proxy mechanism superseded, its safety obligations retained. R03/R12/R14/R17. |
| **RC-03 Partial** | [Reload](RUST-INCREMENT-124.md), [TLS isolation](RUST-INCREMENT-125.md), [client rotations/lost reply](NATIVE-TLS-CLIENT-EVIDENCE.json); [admission results](PRODUCER-ADMISSION-INVESTIGATION.md) and strict resource tests. | RA-09–16 complete native-profile disposition; exact shipping credentials/revocation/death/framing/flood/availability and secret-safe operations. [Client limitations](NATIVE-HTTPS-CLIENTS.md) are not automatically supported variants. Full suites under manager still missing (C). R02/R03/R14/R17/R18. |
| **RC-04 Partial** | [Local instance/state tests](RUST-NFS-LOCAL-INSTANCE-EVIDENCE.json), [state layout](RUST-NFS-STATE-LAYOUT-EVIDENCE.json), [bindings](RUST-INCREMENT-25.md), [startup preflight corruption control](STARTUP-PREFLIGHT-COST.md). | Finish declared stale/copied state, owner/sidecar/foreign allocation/scope-alias cells after allocation and shipping-profile changes; evidence must prove before-effects refusal. R04/R07/R14/R15. |
| **RC-05 Blocked** | [Worker/guard fix](RUST-INCREMENT-47.md), [parallel worker authority](RUST-INCREMENT-153.md), [isolated startup](RUST-INCREMENT-157.md). Six worker modes and assignment phases have scoped tests, not one interchangeable success. | Required SC-092 terminating-D worker **after kernel guard closure** not observed on current WSL kernel. User resource deferral in increment 157 is not coverage closure. Need suitable kernel/host or a separately reviewed, explicitly authorized equivalent test with honest limits, plus six-mode final ledger. R03/R07/R13. |
| **RC-06 Missing** | [R04-1 schema](DURABLE-ALLOCATION-SCHEMA.md) and [R04-2 claim integration](DURABLE-CLAIM-ALLOCATION.md) are merged (#157/#158); the claim path commits intent/receipt before normal custody effects. [R04-3](DURABLE-DELIVERY-ALLOCATION.md) is merged as #159 (`e104499c`); [R04-4 reconciliation/inspection](DURABLE-ALLOCATION-RECOVERY.md) is merged through #160/#161 (`22fa254f`), with crash-cell results and the unresolved loaded-stop observation recorded separately. | The whole deliverable still needs R04-5 operator acknowledgement and R04-6 exact four-class crash/target ledger, including the user-required "stop failure attributed" exit criterion (2026-12-19). No name-based adoption, automatic unknown-content deletion or blanket qualification is inferred from the claim slice. |
| **RC-07 Blocked** | [Mount-profile checker](../scripts/check-nfs-mount-profile.py), [mount authority evidence](RUST-NFS-MOUNT-AUTH-EVIDENCE.json), source/destination binding checks. | D01 real source/destination mount/export/account inventory and complete MP positive/refusal vectors bound to that profile. NMP-41B is a candidate, not the user's NAS. R03/R07. |
| **RC-08 Partial** | [Claim LINK/death](RUST-NFS-CLAIM-LINK-DEATH-RECOVERY-EVIDENCE.json), [REMOVE/death](RUST-NFS-CLAIM-REMOVE-DEATH-RECOVERY-EVIDENCE.json), [partial handoff](RUST-NFS-PARTIAL-HANDOFF-EVIDENCE.json); increments 66/97/98/102–104 retain exact cells. | Reconcile exact both-layout one/partial-two-file pending/applied-withheld/death/replay coverage on final profile, including retained source-change refusal. No blanket fresh-NAS conclusion. R04/R05/R07. |
| **RC-09 Partial** | [Payload LINK/death](RUST-NFS-PAYLOAD-LINK-DEATH-RECOVERY-EVIDENCE.json), [manifest LINK/death](RUST-NFS-MANIFEST-LINK-DEATH-RECOVERY-EVIDENCE.json), [publication recovery](RUST-NFS-PUBLICATION-RECOVERY-EVIDENCE.json). | Exact payload/manifest LINK and staging REMOVE withheld-reply/death cells for both layouts and candidate artifact; independent inode/attempt/no-clobber/consumer proof. Reuse only matching cells. R04/R07. |
| **RC-10 Blocked** | [Sync capability report](RUST-NFS-SYNC-CAPABILITY-EVIDENCE.json), [publication sync discovery](RUST-INCREMENT-94.md) and [claim sync discovery](RUST-INCREMENT-99.md), [source sync evidence](RUST-NFS-SOURCE-SYNC-EVIDENCE.json) record actual syscall/RPC distinctions. | Six file/directory sync boundaries require positive operation attribution; local completion/no RPC cannot become a withheld-reply pass. D04 adequate finite fault mechanism or explicitly reviewed evidence/scope resolution is missing. R03/R07. |
| **RC-11 Partial** | [Distinct-filesystem recovery](RUST-NFS-DISTINCT-RECOVERY-EVIDENCE.json), [verification](RUST-NFS-VERIFY-RECOVERY-EVIDENCE.json), [independent endpoints](RUST-NFS-INDEPENDENT-ENDPOINT-DEATH-EVIDENCE.json), [mid-copy source](RUST-NFS-SOURCE-MID-COPY-DEATH-EVIDENCE.json). | Finish exact same/separate-share and independent-peer interruption cells on chosen profile/candidate, preserving full reread/3N and original state. R07/R18. |
| **RC-12 Blocked** | [Server/mover recovery](RUST-NFS-SERVER-MOVER-EVIDENCE.json), [buffered unstable live loss](RUST-NFS-BUFFERED-UNSTABLE-LIVE-LOSS-EVIDENCE.json); distinguish NFSD and quiesced-container faults. | Abrupt server/backing-storage durability and delayed UNSTABLE settlement are not established for target NAS. D04 cannot equate controlled process/container restart to power loss. R03/R05/R07. |
| **RC-13 Partial** | [Source fill/restoration](RUST-INCREMENT-38.md), [source-space tests](../rust/crates/file-mover/src/source_space.rs), native admission API regressions. | Complete off/on thresholds, new/partial/claimed replay, blocked statistics and changed-root matrix on declared profile; physical/quota/inode/external-writer limits remain explicit. R08. |
| **RC-14 Partial** | [Capacity retry evidence](RUST-NFS-CAPACITY-BACKOFF-EVIDENCE.json), [reservation race fix](RUST-INCREMENT-150.md), [load/retry results](RETRY-DISCOVERY.md). | Destination ENOSPC crossed with source admission; six-request burst, exhausted payload retries/resume; inode/quota/external writers classified actual versus injected. Sender fairness benchmarks are not this matrix. R08. |
| **RC-15 Partial** | [228 competing starts](RUST-INCREMENT-59.md), [NFS/systemd](RUST-INCREMENT-60.md), [repeated incomplete starts](RUST-INCREMENT-61.md). | Final account/unit profile manual/manual, manual/manager, manager/manager; #143 merge/review, contender/no-owner-stop and bounded restart policy in selected deployment. Partial manager records do not qualify watchdog kill. R01/R13/R14. |
| **RC-16 Partial** | [Two-second repeated-stop evidence](RUST-INCREMENT-51.md), [default-60 local manager](RUST-INCREMENT-57.md), [real NFS blocked phases](RUST-INCREMENT-50.md), [control source](../rust/crates/file-mover/src/control.rs). #143 adds the three two-timer origins on its branch. | Consolidate 1/60/3600/invalid settings and required short/default blocked-copy/bootstrap cells; prove first deadline and actual worker-exit exclusion on final profile. Short fixture waits do not replace default-60 storage cases. R01/R07/R13. |
| **RC-17 Partial** | [Surviving-worker restart lab](RUST-INCREMENT-61.md), [restart runbook](RUST-RESTART-RUNBOOK.md), [systemd design](SYSTEMD-INTEGRATION-DESIGN.md). | Actual supported account/persistent state, MainPID-zero/worker-alive and restart/wrong-config variants; non-WSL watchdog/custody cases and target deployment. R01/R13–R15. |
| **RC-18 Partial** | [Move-mode test matrix](RUST-INCREMENT-162.md), [source cleanup store](../rust/crates/mover-store/src/source_cleanups.rs), full-set-before-remove [worker](../rust/crates/file-mover/src/delivery_worker.rs). | Qualify final off/on job/current authorization cross, changed destination/custody, reuse/other jobs and retention with live worker failures. Seeded authorization/recovery is not interruption evidence. R06/R07. |
| **RC-19 Blocked** | [Increment 162 limits](RUST-INCREMENT-162.md#not-covered) explicitly identify absent live unlink-to-persistence coverage; intent/results/backoff and refusal tests exist. | Live before/applied-unrecorded/crash/restart cleanup on both NFS layouts after storage prerequisites, foreign/custody/destination refusal and no recopy. Target NFS authority plus live cleanup harness are missing. R03–R07. |
| **RC-20 Partial** | [Migration 11→12](STATE-MIGRATION-EVIDENCE.json), [actual predecessor pairs](RELEASE-CHECK-EVIDENCE.json), [current 11–17→18 procedure](OFFLINE-STATE-MIGRATION.md), schema-18 migration tests. | Declare actual predecessor/current binary pair and supported rollback; qualify interrupted chain, mixed identities, original DB/WAL/custody preservation and shipping workflow. Old binary refusal is not usable rollback; stale state restore is prohibited. R03/R15. |
| **RC-21 Partial** | [Offline build](OFFLINE-BUILD-EVIDENCE.json), [bundle evidence](OFFLINE-BUNDLE-EVIDENCE.json), [builder](../scripts/build-offline-bundle.py), [installer](OFFLINE-INSTALL.md). #143 staging/verifier is merged; shell helpers are mock-tested only, while the manager runs used the Python provisioner. | Current native executable/notices, disconnected install/uninstall preserving state, target account/MAC/writable-path denials, provisioning, CA lifecycle and unit behavior. Prototype bundle smoke is insufficient. R01/R12/R14/R15. |
| **RC-22 Done** | [Main push CI at 5acb8286](https://github.com/joey-huckabee/background-file-mover/actions/runs/48689667346), [gate implementation](../scripts/check-rust-sles.py), [workflow](../.github/workflows/rust-ci.yml) enforce production/qualification debug/release, GNU/glibc2.22, ELF/native audits and retained artifacts. | P12 rerun on the exact committed release tree; verify full source/pin hashes and retain the full evidence permanently **before the 14-day CI artifact expiry**. Specialized manager/NFS/fault matrices are not implied by ordinary CI. R18. |
| **RC-23 Partial** | [199 mappings and explicit gaps](TRACE-MATRIX.md), [user decisions](TRACE-DECISIONS.md), [DOC-01–05 inventory](RUST-INCREMENT-169.md), [L1 roll-up](TRACE-L1.md). | Remaining L1 derivations/wording/coverage, independent verification tiers and every RC/RA/SH/MP disposition; final DOC-01–05 consistency and reviewed parent closure. Retired L3 IDs and DOC-06 repair are not required new implementations. R03/R05/R09–R17. |
| **RC-24 Missing** | [Bounded compatibility checks](RUST-INCREMENT-119.md), current producer/consumer/restart guides are reusable components. | No whole final-candidate rehearsal proving remote lost-202/partial path reuse, consumer validation, capacity recovery, original-state restart, cleanup off/on and old/new cutover/working rollback together. R15/R16/R18; no individual load run substitutes. |

## Decisions and inputs: no accidental re-opening

The **release D01–D05** below are from the closure review, not the separately
numbered **trace D01–D12** in TRACE-DECISIONS. Native HTTPS, contract group 53,
fixed SHA-256/3N, copy/move as a service setting and serialized writer actions
are settled. Do not ask the user to select a proxy, library or queue policy again.

| Decision/input | What is settled; what the user must decide/provide next | Blocks |
| --- | --- | --- |
| **Release D01 — actual mounts** | Supply read-only source/destination NAS/server/export, NFS version/options, account/permissions and layout inventory. Compare with NMP-41B; do not alter mounts or infer NAS identity from a local inode pin. | R03/R07; FR-03/04 and production NFS. |
| **Release D02 — native deployment** | Native Rust HTTPS/no proxy and current qualified TLS provider/dependencies are settled. Supply intended clients, CA/issuance/revocation process, hostnames, service account and credential permissions; decide supported operational profile, not a new TLS implementation. | RC-02/03/21; R12/R14. |
| **Release D03 — platform/lifecycle** | Confirm supported manager/kernel/container/account/persistent-path profile from current matrix, including whether 228 is equivalent-container-only support. Container-only SLES validation is settled; **a real SLES installation is not a new prerequisite**. Modern package/image ID/NEVRAs matter; a Rawhide recipe is not an identical rebuild guarantee. | R12–R15/R18, support claims. |
| **Release D04 — unproven faults** | Supply adequate storage/fault facility or approve a focused *evidence/scope proposal* after its limitations are reviewed. No automatic waiver: missing RPC, quiesced server and physical abrupt loss are different facts. Resume only named unmet cells, not open-ended NAS experimentation. | RC-05/10/12/19, R07, critical path. |
| **Release D05 — predecessor/cutover** | Identify actual deployed predecessor, configuration/state format and retained compatible binary/fixtures; agree usable rollback and interrupted upgrade procedure. Fresh-install-only or dropping rollback would require explicit scope approval, not this audit. Never restore a stale DB over active custody. | RC-20/24; R15/R18. |
| **Watchdog activation/core privacy** | Assumed 120 s watchdog / 30 s heartbeat / 60 s freshness, 5 s restart and 3 starts/300 s are already recorded, as are control-group kill and omitted WatchdogSignal (SIGABRT). User must approve actual target core-privacy policy and activation **after** qualification. Lab-VM approval does not transfer. Kernel pipe-failed proof was declined and stays diagnostic-only. | R13/R14/R18; CTL-012. |
| **Non-WSL EC2 qualification** | User plans an EC2 instance; instance/access, cost/action authorization, supported kernel/manager setup, disposable synthetic data and collector-verification policy must be supplied. This audit provisions nothing and adds no AWS dependency. A new host may help SC-092 but is not proof it will reproduce it. | Watchdog abort/custody cases, potentially RC-05; R07/R13. |
| **Production NFS/source removal** | First-release NFS and default-off move mode remain in scope. Production NFS is compile-disabled; move mode exists but real-source enablement is unapproved. After safety evidence, explicitly authorize any candidate capability-build change and, separately, any real deployment/removal. Do not ship qualification executables as a shortcut. | Production-capable final artifact and actual operation; R14/R18. |
| **Dashboard trim/browser support** | Original direction and multiple UI reviews are approved ([147](RUST-INCREMENT-147.md), [158](RUST-INCREMENT-158.md)); do not redesign from scratch. User must accept final trim/workflows and declared browser support or identify specific defects. No formal final browser/profile acceptance record found. | R16, final operator/user docs; not custody permission. |
| **Target security** | Provide SELinux/AppArmor mode/policy, required destination labels, managed writable paths and actual endpoint-security product/exclusion inventory. Approve any host policy changes separately. Empty denial logs or read-only observation do not prove confinement. | SEC-013/014/016; FR-06/07, R12/R14. |
| **FIPS** | Current TLS/hashing evidence explicitly excludes FIPS/provider certification. Decide whether the release's target requires it. There is no identified approved FIPS implementation/qualification package to credit. If required, add separately reviewed provider/build/test work and revise this estimate; otherwise publish a non-FIPS claim explicitly. No new FIPS requirement is imposed here. | Profile/support declaration; potentially crypto/build/RC-21/22 critical path. |
| **Residual L1 scope/wording** | Reconcile missing derivations and literal parent obligations with settled behavior, especially L1-SYS-006 (configurable integrity versus fixed SHA-256). The trace D01–D09 rewording approvals do not automatically rewrite or satisfy every L1 parent. Any remaining safety/scope change needs an explicit user answer, not a coverage-label edit. | R03/R17; FR-07. |
| **Release identity/authorization** | Choose version, supported configurations, distribution/support boundary and final go/no-go from the completed evidence ledger. All gates, deployment and source-deletion authorizations remain explicit. | R18; release versus deployment distinction. |

### Settled implementation decisions retained in this plan

| Decision / date | Retained answer | Limit |
| --- | --- | --- |
| Clean pre-READY restart, approved 2026-12-03 | Common unit `RestartPreventExitStatus=0`; clean exit0 does not relaunch, including modern notify Result=protocol. | Does not suppress exit1/watchdog failure restart. [Design record](SYSTEMD-INTEGRATION-DESIGN.md). |
| A, approved 2026-12-04 (display poll kept 2026-12-08) | Startup-speed fix followed by restoring 10K256 strict history acceptance including authenticated admin HTTPS display reads. | #140/#142/#141 delivered; no need to reapprove their direction. |
| B, approved 2026-12-08 | Modern-only `99-file-mover-stop-timeout.conf`, effective `TimeoutStopFailureMode=terminate` on >=246; 228 unchanged. | #143 reviewed/merged (7a94bc30); no real-host deployment authorization. |
| Shutdown safety, assumed design record 2026-11-30 and retained candidate | `SendSIGKILL=no`; old workers retain custody through actual exit. | Timeout never proves settlement or permits replacement. |
| Core safety, assumed design record 2026-11-30 and retained candidate | `LimitCORE=0`, watchdog signal SIGABRT by omission. | Does **not** approve production crash collection/privacy; that separate decision remains open above. |

### Already-approved trace backlog that still needs work

Trace D10–D12 were **answered 2026-11-22: retain the obligations**, not waive
them. The following is the complete grouped 21-ID backlog from that decision
record. Existing source progress does not close these rows. R03 must settle
specific designs/threat models and first-release dispositions with the user;
this audit does not silently relabel them optional or reopen the old ballot.

| Retained obligation | IDs | Current limit and destination package |
| --- | --- | --- |
| Strong identity/substitution; exact path obligations | SEC-002, SEC-006 | Descriptor/NOFOLLOW/exact-name checks exist, not a privileged-writer fence or a resolution of all stronger canonicalization requirements. Focused design/implementation/adversarial evidence R03/R05. |
| Per-call timeout, independent progress, missing-both classification | SEC-009, SEC-010, SEC-011 | Bounded supervisor waits and read pooling improve progress, but cannot interrupt an already-blocked Store/kernel call. Missing-both uncertainty is not a qualified external-loss quarantine state. R03/R05/R07. |
| Phase-aware NFS errors/strategy/artifacts/durability | NFS-004, POSIX-012, NFS-001, NFS-005, NFS-008 | ESTALE scheduling, per-tree strategy, silly-rename tolerance, cross-client visibility and actual server/storage evidence remain explicit. R03/R05/R07; target inventory/fault access required. |
| Config-only preflight | CTL-019, CFG-007 | [#147/#150 config-only command/shared loader](CONFIG-ONLY-PREFLIGHT.md) are merged; no Store/socket/service construction, bounded secret-safe diagnostics and paired CLI controls. CTL-019 stays Inspection, CFG-007 Partly tested. R09a delivered; final parent verification remains R17. |
| Preserved leftovers reporting | CLN-004 | [#148 automatic-warning controls](PRIVATE-LEFTOVERS-EVIDENCE.md) are merged; local Rust 3/3 plus Node checks. CLN-004 stays Partly tested. Orphan allocation/destination staging scope awaits user decision; real-browser acceptance remains. Never adopt/delete foreign bytes. |
| Shared option definitions/generated docs | CFG-011 | R10 adds typed scalar definitions, a Serde-derived generated reference and portable drift checks; see [implementation scope](SHARED-CONFIG-DEFINITIONS.md). Reviewed/merged #151; local config/API/fmt/clippy and CI gates recorded in TRACE-MATRIX.md. CFG-011 remains Inspection; compound safety rules stay explicit. |
| Independent JSON/fuzz and race-detector tiers | JSON-005, ARC-008 | R11a adds an [authored adversarial corpus tier](JSON-CORPUS-TIER.md) with real producer/config refusal controls; coordinator exact-category/positive-control tests passed twice at 34aae9c7. JSON-005 remains Inspection; third-party conformance, fuzz and TSan tiers stay open and need an approved tooling/dependency proposal. R11. |
| Manager notifications/liveness | CTL-011, CTL-012 | #143 and #146 are merged; combined non-crash matrix and separate TLS/admin subset are PARTIAL. CTL-011/012 remain Open; full-suite adapter/scope decision and non-WSL abort/target evidence remain. R01 delivered; R02/R13 open. |
| MAC, shipping hardening, security-tool observation | SEC-013, SEC-014, SEC-016 | Candidate unit/permissions exist, not complete qualified labeling/path policy or exclusion freshness coverage. R12/R14. |

IDs in this table have the `L2-` prefix in the source record. Logging CLI-006
was a later approved addition: [increment 172](RUST-INCREMENT-172.md) records
implementation, local performance and limits; final candidate logging/secret
checks remain in R11/R16/R18. The reported missing `service_ready` log under
gate load is an unresolved observation, not an established new product defect;
if it recurs, retain/diagnose it before claiming the affected acceptance passed.
[Flake analysis](TEST-FLAKE-ANALYSIS.md) must not be used to excuse a failing
candidate without reproduction and disposition.

## Ordered packages to final release

**CP** marks the expected critical-path packages for the unchanged NFS-capable
first release; this is a dependency forecast, not a measured calendar schedule.
Size is relative review/test effort: S one focused slice; M **1–2 PRs** plus
their runs; L several bounded slices or expensive external evidence. Each
PR needs independent review and appropriate coordinator checks; substantive
Rust still needs both SLES modes. This planning document authorizes no new
implementation or environment action. C and the previously approved work keep
their existing authorizations; other packages need their scoped work order.

| Order | Goal / size / critical path | Dependencies | Who/input | Acceptance that finishes the package |
| --- | --- | --- | --- | --- |
| **R01** | **Done** — Merge reviewed #143 and reconcile current-profile docs — **S, CP** | Existing #143 review; main #141/#144 | Worker/reviewer/coordinator (repo/lab) | **Review findings resolved, or explicitly accepted by the user**, plus retained combined 17/17×4 record, modern effective terminate and 228 directive absence; no claim that PARTIAL qualifies aborts. #143 merged at 7a94bc30; recorded non-crash acceptance and final review corrections are delivered. CTL-011/012 and full manager qualification remain open. |
| **R02** | **Partial** — C: manager-owned TLS/admin suite adapter — **M, CP** | R01 | Worker + local pinned 228/modern lab (repo/lab) | Existing TLS/admin suites genuinely execute against manager-owned fixtures on required profiles; lifecycle/startup failures propagate; full report closes SD-GAP-TLS-ADMIN-SUITES after review, or explicit reviewed user acceptance of a changed scope. The latter is pending, not assumed. **Open:** #146 records `SD-TLS-ADMIN-SUBSET` as `subset-observed` on pinned 228/modern, debug/release (merged head cca9d62 with fresh gates; 2/2 artifact cases and 25/25 checks per case in each run; [run table](SYSTEMD-LIFECYCLE-LAB.md#current-subset-evidence-merged-head-cca9d62)). `SD-GAP-TLS-ADMIN-SUITES` remains open: Python/OpenSSL subset checks and HTTPS history polling are not the existing Rust suites. |
| **R03** | **Pending** — Freeze target inventory, D01–D05 inputs and retained-safety designs — **M, CP** | This audit review | User + worker + NAS/platform owner (external) | Versioned target/credential/mount/security/predecessor inventory; reviewed per-cell fault capability plan and D10–D12 implementation/disposition ledger. No silent scope reduction. |
| **R04** | **Design merged; implementation in progress** — Durable allocation ordering and four-object crash controls — **L, CP** | R03 safety design; original P04 | Worker + local fault lab (repo/lab) | Pre-effect intent/receipt/recovery at each boundary; four-class tests for before creation/after creation-before receipt/after receipt; conservative legacy/foreign refusal, no name-based adoption; both SLES modes and independent review. RC-06 remains Missing. #152 design is merged; option (a) and the six-step implementation sequence were approved 2026-12-14; [R04-1](DURABLE-ALLOCATION-SCHEMA.md) and [R04-2](DURABLE-CLAIM-ALLOCATION.md) are merged; [R04-3](DURABLE-DELIVERY-ALLOCATION.md) is merged as #159 (`e104499c`). [R04-4](DURABLE-ALLOCATION-RECOVERY.md) pre-READY reconciliation, per-job fences and guarded read-only paging is merged through #160/#161, on main at `22fa254f`. The interim R04-2→R04-4 whole-daemon/no-release implementation hold is lifted. R04-5a's [schema/permit foundation](QUARANTINE-SCHEMA-FOUNDATION.md) is merged as #164 (`d0709024`); its [typed read-only selection/identity follow-up](CUSTODY-SELECTION-REVIEW.md) is merged as #165 (`e4a42279`), with no acknowledgement/quarantine command enabled. [Complete custody digest coverage](CUSTODY-SELECTION-REVIEW.md#slice-3-prerequisite-complete-custody-digest-coverage) is merged as #166 (`48acb882`); Slice 3 begins with [open-path/WAL refusal controls](CUSTODY-SELECTION-REVIEW.md#slice-3-opening-refusal-prerequisite) before typed custody records and complete actor guards are activated. The [native-fact registry/admin-guard chunk](CUSTODY-ACTOR-GUARDS.md) is merged as #170 (`6d720e3a`) with partial guard coverage; persisted custody records remain refused. The unattributed qualification Retiring-stop failure remains in the flake ledger; recurrence is stop-blocking until attributed. R04-5 operator acknowledgement and R04-6 exact-artifact/target evidence remain. **R04-6 exit also requires "stop failure attributed": user decision 2026-12-19 blocks release until the existing failure is explained, regardless of recurrence.** No release/deployment authorization is inferred. |
| **R05** | **Pending** — Implement retained identity/progress/external-loss and NFS-classification obligations — **L, CP** | R03; R04 where effects change | Worker + user-reviewed safety model + target observations (external) | SEC-002/006/009/010/011 and NFS-004/POSIX-012 behavior/threat claims backed by finite adversarial tests; uncertainty remains fenced. If impossible on target, return a focused decision, not an optimistic pass. |
| **R06** | **Pending** — Finish move cleanup interruption/recovery — **L, CP** | R04/R05, usable R07 fault prerequisites | Worker + local and real-export fault lab (external) | RC-18/19 policy cross, live unlink-to-persistence faults, independent retry, changed-custody refusals, producer reuse and both layouts with independent retained-source/destination checks. Seeded state alone cannot close it. |
| **R07** | **Pending** — Close finite NFS/guard/durability cells — **L, CP** | R03/R04/R05; supplies prerequisites to R06 | Coordinator + suitable kernel/EC2 + target NAS/fault owner (external) | Reviewed RC-04/05/07–12 exact-cell ledger; SH/MP crosswalk, SC-092 required condition, attributed sync RPCs, adequate abrupt-loss/durability/visibility proof. One bounded discovery per capability; report blockage if unavailable. |
| **R08** | **Pending** — Complete capacity matrix — **M** | R03 profile, relevant R07 faults | Worker + coordinator physical/quota/inode/storage fixtures (external) | RC-13/14 full finite source/destination/concurrency/replay/recovery cells; actual vs injected errors and external-writer limits documented. No policy change to make tests pass. |
| **R09** | **Partial** — Config-only preflight and safe leftover reporting — **M** | R03 retained requirement details | Worker + local lab (repo/lab) | Separate no-store/no-service preflight with bounded secret-safe diagnostics; report unexpected preserved objects without traversal/adoption/deletion; CFG-007/CTL-019/CLN-004 tests. R09a #147/#150 and R09b #148 merged; CLN-004 scope and real-browser/parent acceptance remain unresolved. |
| **R10** | **Done (bounded package)** — Shared config definitions and generated reference — **M** | R09 and approved option semantics | Worker (repo/lab) | CFG-011 drift checks and generated options/defaults match runtime validation/examples, including sensitive settings; #150/#151 merged and reviewed with recorded local/CI checks; CFG-011 stays Inspection, full parent verification belongs to R17. |
| **R11** | **Partial** — Independent verification tiers — **L** | R03 scope; current candidate interfaces | Worker + coordinator toolchain/CI (repo/lab) | R11a #153 authored corpus merged; remaining pinned external JSON corpus, bounded fuzz campaign/findings and separate supported TSan tier; native instrumentation limits explicit. New tooling/dependencies need user approval; no fuzz/TSan waiver is inferred. Meaningful failure/branch coverage, no invented percentage target. |
| **R12** | **Pending** — Target MAC/hardening/security-tool evidence — **L, CP** | R03 profile, affected R05 paths | Worker + target security/platform owner (external) | Pre-publication labels, actual allowed/denied managed paths, service privilege/writable-path policy and supported read-only exclusion/freshness reporting. SEC-013/014/016, not just empty audit logs. |
| **R13** | **Pending** — Non-WSL manager/watchdog qualification — **L, CP** | R01/R02, user EC2/collector approval; suitable R07 kernel | Coordinator + user-provided EC2/target (external) | Same required manager cases, critical-loop injected hang and claim/copy/publication/receipt reconciliation; real abort/restart, clean/error stops, live-supervisor stalls, rate limit, load/history and incomplete stop. Verifiable collector outcome. No abort waiver/pipe-failure acceptance. |
| **R14** | **Pending** — Final shipping bundle and supported deployment — **L, CP** | R03/R08/R10/R12/R13; prerequisite storage results | Worker + coordinator offline/target lab + user capability approval (external) | RC-02/03/21 target provisioning, native libraries/licenses, clean offline install/uninstall preserving state, account/CA lifecycle and selected unit/drop-in verified. A production-NFS-capable candidate, if approved, must be built/tested as that exact artifact before final release; no qualification binary substitution. |
| **R15** | **Pending** — Upgrade/cutover/usable rollback — **L, CP** | R03 predecessor, R04/R14 | User supplies predecessor/artifacts; worker + coordinator disposable state (external) | RC-20 and cutover portion RC-24, interrupted migration chain/mixed identities, old/new mutual exclusion, usable declared binary rollback or separately approved support change. Never modify real state as a test. |
| **R16** | **Pending** — Final UI trim and DOC-01–05 walkthrough — **M, CP** | R10/R14/R15 behavior settled | Worker + coordinator browser/demo + user review (repo/lab) | Final supported-browser workflows accepted; docs reflect exact release, limitations and safe recovery. Producer lost-202, consumer manifest, capacity and move/copy examples rehearsed; deferred repair stays explicit. |
| **R17** | **Partial** — Complete trace and RC/RA/SH/MP release ledger — **M, CP** | R03–R16 closure evidence | Worker + independent reviewer (repo/lab) | Missing L1 derivations/wording resolved, full-parent evidence reviewed, every retained obligation and RC cell linked to exact artifacts/runs or explicit approved scope decision. 199 mappings alone insufficient. Maintain this alongside all prior PRs. |
| **R18** | **Pending** — P12 exact-candidate rehearsal and final release decision — **L, CP** | R01–R17; all non-P12 blockers resolved | Coordinator + user + applicable EC2/storage owners (external) | Both final SLES modes/debug+release and specialized suites on exact shipping inputs; RC-24 end-to-end rehearsal; verified offline archive/provenance, retained final reports, review of all eight FR closures and explicit user release go/no-go. Installation/production NFS/source deletion remain separately authorized actions. |

**Dependency spine:** R03 → R04/R05 → R06/R07 → R12/R13 → R14 → R15 → R16 → R17 → R18. **R08 is a direct prerequisite of R14**,
not merely background capacity work. R02 is also a prerequisite for manager closure. R08–R11 and
ongoing docs/trace work can proceed while external evidence is arranged.
R06 and R07 should be split into finite prerequisite/final runs so neither
waits circularly for the other's entire package. User-supplied target inventory
and adequate fault capability are the first external scheduling risks.

The six remaining primarily repo/lab packages are R02/R04/R09/R11/R16/R17;
R01/R10 are delivered. Of the 16 packages not closed, four are Partial, R04
implementation is in progress with the chosen fence resolution, and eleven remain Pending.

The ten with external/user prerequisites are R03/R05/R06/R07/R08/R12/R13/R14/
R15/R18. This separation is about what can start independently, not permission
to run production experiments. Each large package gets a short reviewed cell
manifest before its first implementation/run; do not start extra experiments
because an unrelated historical document lists them.

### Remaining PR estimate arithmetic (refresh)

| Residual package group | IDs | Assumed additional small PRs per package | Subtotal |
| --- | --- | ---: | ---: |
| Delivered bounded packages | R01, R10 | 0 | 0 |
| M (6, includes partially delivered work) | R02, R03, R08, R09, R16, R17 | 1–2 | 6–12 |
| L (10, includes R04 design/R11a already delivered) | R04, R05, R06, R07, R11, R12, R13, R14, R15, R18 | 2–4 | 20–40 |
| Residual total | 16 not closed | 6×(1–2) + 10×(2–4) | **26–52** |

The original 28–55 estimate counted R01's outstanding merge and R10's work;
those are now delivered. The large-package residual allowance is deliberately
not reduced just because a design or one corpus tier merged: implementation,
external fault evidence and final closure remain. R02's scope, R04's remaining implementation/evidence,
CLN-004 expansion and new fuzz/TSan tooling can change size/dependencies. This is
a provisional planning allowance, not a measured upper completion bound. Reruns
alone do not each need a PR. R17 maintenance remains a separate whole-ledger task
from this bounded progress refresh; exact-candidate failures are never waived by
subtracting completed packages.

## What to do next

Obtain the pending R02, fence-ending and CLN-004 scope answers before treating
those packages as settled. Prepare only specifically approved R11 tooling work;
do not add dependencies implicitly. Collect R03 read-only target/predecessor
inventory and the non-WSL lab/collector plan so the storage/security critical path
can be scheduled. R01/R10 are delivered and need no new implementation work order.
Maintain the trace/cell ledger alongside each approved chunk. Keep all eight gates
open until their whole-gate evidence exists; production activation is not a way
to discover whether a candidate passes.
