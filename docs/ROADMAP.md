# Roadmap

> **Current release status superseded (2026-12-12):** use
> [RELEASE-ROADMAP.md](RELEASE-ROADMAP.md) for the evidence audit, open gates and
> ordered final-release packages. Dated planning prose below is historical;
> checked items credit implementation/artifacts, not whole-gate closure.
> The new audit counts 0 Closed / 0 Ready-to-close / 8 Open gates.

This file contains future work and unresolved decisions for the Rust transfer
coordinator. Remove tasks when they are complete; keep implementation evidence
in the result documents, changelog and trace matrix.

## Dashboard delivery sequence (2026-11-10)

The user likes the [Control room mockups](dashboard/mockup.html) as the visual
direction and requests a later review to trim and refine the UI. This accepts
the design direction, not every sample field, metric or interaction as final.
Keep plain HTML, CSS and JavaScript, original SVG icons and local system fonts;
no frontend build tooling, third-party libraries or external assets.

The written v2 contract is frozen by group 53. Producer UUID/v2, migration and
native HTTPS/reload/client testing have scoped implementation evidence through
increment 126. Earlier planning checkpoints below do not reopen those decisions
or supersede the no-proxy choice. The dashboard/account/action implementation
has since landed (checked below); final UI trim and release qualification are
separate. The audit is now the current scheduler.

- [x] Map each proposed screen/field to the frozen contract and actual stored
  data. See the [dashboard backend map](dashboard/BACKEND-MAP.md) for exact
  read sources, page-local derivations, omissions and missing runtime boundaries.
  No telemetry or routes are added to reproduce fictional mockup content.
- [x] Implement the first working dashboard slice: host-local admin account
  setup/password changes, a separate protected admin HTTPS audience, login,
  session/CSRF/inactivity/global logout, embedded offline assets and bounded
  read-only history/detail/retention. Keep producer and trusted-local operator
  access separate. Qualify in small reviewed increments on both SLES modes.
  Step 2 starts with the [admin/session design](dashboard/ADMIN-SESSION-DESIGN.md)
  and exact candidate dependency metadata; library addition approval and actual
  SLES verifier proof precede runtime activation. No password library or admin
  listener is delivered by the design documents.
  [Increment 127](RUST-INCREMENT-127.md) implements the approved password primitive
  and dependency proof. [Increment128](RUST-INCREMENT-128.md) adds guarded offline
  account setup/password change/status; use its actual qualification record and
  [setup guide](ADMIN-ACCOUNT-SETUP.md). [Increment129](RUST-INCREMENT-129.md)
  adds the bounded in-memory session core with global revocation.
  [Increment130](RUST-INCREMENT-130.md) adds the separate admin HTTPS listener,
  login/session/logout routes and the embedded sign-in page
  ([setup](ADMIN-HTTPS-SETUP.md)). [Increment131](RUST-INCREMENT-131.md) adds
  read-only job history and detail; [increment132](RUST-INCREMENT-132.md) the
  retention view; [increment134](RUST-INCREMENT-134.md) applies the first live UI
  review (inline detail, progress steps, new columns, sort, Storage, Settings).
  Actions remain. [Increment 159](RUST-INCREMENT-159.md) adds live password
  activation over a host-local socket
  ([design](dashboard/PASSWORD-ACTIVATION-DESIGN.md)).
  The implementation milestone is complete through increments 127–136;
  final browser/UI trim and release-profile qualification remain below.
  Earlier design-only statements above describe their original checkpoints.
- [x] Add reviewed-state retry, then safe cancellation, confirmed history clear
  and separately confirmed owned-data deletion in bounded increments. Preserve
  exact replay, actual effect settlement and group-50 complete forgetting.
  Done: retry ([137](RUST-INCREMENT-137.md)/[138](RUST-INCREMENT-138.md)),
  failure causes ([139](RUST-INCREMENT-139.md)), cancel
  ([140](RUST-INCREMENT-140.md)/[141](RUST-INCREMENT-141.md)), history clear
  ([142](RUST-INCREMENT-142.md)), retained-data deletion
  ([143](RUST-INCREMENT-143.md)/[144](RUST-INCREMENT-144.md); off by default),
  unfinished destination data ([design](dashboard/DESTINATION-DELETION-DESIGN.md);
  [160](RUST-INCREMENT-160.md)). Remaining: UI revisit against the original
  mockup.
- [x] **Move mode (user request 2026-11-18):** a move removes the mover's held
  source copies after verified delivery; a copy keeps them. Service setting
  `delete_source_after_commit`, default off ([design](MOVE-MODE-DESIGN.md),
  [increment 162](RUST-INCREMENT-162.md)). Enabling it on a production host
  remains a separate authorization.
- [x] **Multiple admin browser connections (user request 2026-11-12, soon):**
  done in [increment135](RUST-INCREMENT-135.md): four admin connections, one
  global slot always reserved for the private operator.
  the admin listener admits one connection at a time. Allow several independent
  browser connections while keeping a guaranteed private-operator slot and the
  bounded global budget; measure under producer load. Prerequisite for live updates.
- [x] **Live status updates (user request 2026-11-12):** done in
  [increment136](RUST-INCREMENT-136.md) per the [design](dashboard/LIVE-UPDATES-DESIGN.md). push job/retention
  changes to the open dashboard when they happen, without polling and without a
  full-page refresh (update only the affected rows/panels). Proposed transport:
  Server-Sent Events from the admin listener (native browser `EventSource`, no
  libraries). Prerequisites: a separate bounded budget for long-lived streams
  (the admin listener currently admits one connection at a time), events emitted
  from committed state transitions only, stream closed on logout/expiry/password
  activation, no inactivity renewal from stream traffic, and reconnect that
  re-reads authoritative state. Its own reviewed increment.
- [ ] **UI review and refinement:** after real read data and action flows are
  available, the coordinator reviews and edits every screen with the user.
  Trim redundant cards, labels and explanatory copy; simplify navigation and
  bulk controls while preserving essential safety distinctions. Check real
  long paths, unknown sizes, large paginated histories, empty/error/stale states,
  keyboard/focus behavior, contrast and narrow layouts. Complete browser
  verification left unfinished in the design draft. Retain the accepted visual
  direction; do not treat this step as permission to remove approved behavior.
  Robustness items (long paths, unknown sizes, large histories, empty/error/
  stale states, keyboard/focus, contrast, narrow layouts) done in
  [increment 158](RUST-INCREMENT-158.md); the large-history loading test in
  [increment 164](RUST-INCREMENT-164.md); file-name search in
  [increment 165](RUST-INCREMENT-165.md). Screen-by-screen trimming with the
  user remains.
- [ ] After the dashboard/backend and remaining release prerequisites are
  qualified, validate the complete offline bundle, instructions and cutover.
  All eight FR gates remain open until their own closure evidence is complete.

## First-release finish line

Start each small reviewed increment from current `main` on its own feature/fix
branch; see [the workflow](AGENT-WORKFLOW.md). Use the
[first-release checklist](RUST-FIRST-RELEASE.md) and
[release-closure matrix](RUST-RELEASE-CLOSURE.md) as the work scheduler. All eight
FR gates require closure; each qualification package must name its finite RC
cells, expected outcomes and retained evidence before execution. Do not select
another NFS experiment merely because more combinations are possible.

Complete the [candidate contract bundle](api/README.md) and its F01-F06
freeze blockers. The producer/session subset, manifest schema proposal and
identity fixtures are present; full route/read/action schemas and retry
outcome/receipt design remain. The [retry header wire candidate](api/RETRY-HEADER.candidate.md)
now supplies exact encoding/bounds and checked fixtures. Group 49 approves header transport for existing
review-version/audit context, without changing the job_ids body. No OpenAPI freeze or runtime qualification yet.

## Next work

The user authorizes group-50 implementation now. [Increment 107](RUST-INCREMENT-107.md)
delivers offline committed-job clearing with exclusive instance/lifetime admission
and explicit confirmation. Both required SLES modes pass. The actual cancellation
lifecycle and authenticated dashboard integration remain planned work. Do not expose a
remote clear endpoint through the existing unauthenticated producer/operator API.
The remaining unrelated contract work is still pending.

Group 51 approves the retry/deletion defaults in the
[short action closeout table](api/ADMIN-REPLAY.candidate.md#short-closeout-table):
zero-accepted 202, failed duplicate retry, per-job receipt removal at clear,
one active/latest deletion pass and stale-selection reconfirmation. Finish
transactional/route/schema details without asking those choices again.
Cancellation transport application remains a separate proposal. Group 50 settles post-clear
behavior: leave files but forget every mover link, account and result.
The user requests less time in details. Complete routine schema/transaction
choices autonomously; do not grow another encoding-only validation package.
Preserve the requirement to settle the remaining contract before implementation.

Review the [consolidated contract proposal](REST-CONTRACT-PROPOSAL.md): release surface, identity/retained data, admin request replay and consumer manifest. Settle these four packages before the OpenAPI freeze.

Read [the shutdown handoff](REST-CONTRACT-HANDOFF.md) before resuming. On a new
computer follow [the portable handoff](WORKSTATION-HANDOFF.md) to provision the
verification environment and preserve any required local-only evidence before
discarding the old workstation. Retry response counts are approved in group 45;
browser session-cookie sign-in is approved in group 46 and global manual
sign-out in group 47. Transfers are service-owned and independent of dashboard
credentials/sessions. Group 48 approves login/session/logout response statuses.
Finalize exact routes, request fields and response body schemas for the simple
username/password login/session contract, API/bulk/concurrency and remaining schema details before OpenAPI. Preserve completed-or-safely-cancelled clear eligibility
and the approved forgetting of cleared UUIDs; later reuse is new work.
Encode the required UUID recording_id; finalize lexical canonicalization. Preserve approved order-independent file replay.

- [ ] Complete remaining request/schema and persisted-state decisions and execute
  [API-I01-06](REST-ERROR-SCENARIOS.md) within P01/P02/P03. Preserve the approved
  error mappings, envelope and retry timing (groups 1-50). Current missing-file
  behavior remains 503 until implementation; do not mistake approval for runtime
  support. Cover every API-E01-132 disposition and preserve original custody.
  Replace the unused Rust producer format directly; no old-wire adapter or
  deprecation work is required. Encode approved expected_sizes_bytes all-or-nothing
  and default-disabled checking, including ignored complete maps when off.
  Use current configuration for existing unfinished size checks, without per-job
  setting snapshots. Finalize config/replay ordering without discarding custody
  evidence or confirmed handoff. Qualify API-E61-70 and document SC-139/140.

- [ ] Define the requested admin dashboard clear-history workflow: authorization,
  confirmation/audit, separate explicit retained-data deletion, exact transaction/bulk
  behavior, file/custody separation, capacity accounting and release placement.
  Encode approved eligibility: completed or safely cancelled; error/unfinished
  must cancel first. Cancellation preserves files in place; blocked workers or
  uncertain publication keep it pending. Group 50 clear leaves files but forgets every source/destination link,
  ownership/accounting record, inventory, result and UUID replay entry. Qualify that safe forget
  transition and implement only the approved owned-source/unfinished-destination
  disposal scope with safe stop and explicit confirmation. Protect originals and
  committed output; use best-effort deletion with failures reported; settle authorization before effects. Clear forgets UUIDs; later reuse is a new recording, with
  normal no-clobber/authorization checks. Retain full
  detailed history until explicit clear; no automatic expiry/compaction. This
  specific requested workflow must be scoped rather than silently covered by the
  earlier general dashboard deferral. No dashboard implementation yet.

- [x] P01 engineering contract: versioned OpenAPI, manifest, route, retry/error,
  ID-retention, encoding/path and metadata contract frozen by group 53
  ([increment 121](RUST-INCREMENT-121.md)); current structural checker covers
  the later documented extensions. Runtime/consumer/security qualification
  is separate from the artifact freeze.
- [ ] P01/P10 release reconciliation: finish active-requirement and native
  RA-01–16 cell dispositions without silently dropping them; see the audit.
- [x] P02-03 implementation: protected producer ingress/caller binding and
  native HTTPS/mTLS, reload, bounded TLS execution and independent clients
  ([121](RUST-INCREMENT-121.md), [123](RUST-INCREMENT-123.md)–[126](RUST-INCREMENT-126.md)).
  The approved transport is native HTTPS, **no external proxy**.
- [ ] P02-03 shipping qualification: complete native-profile RA-01–16, credential/
  account/security and target acceptance. Registration remains deferred.
- [ ] P04: Persist allocation intent/receipts for claim-private, recording,
  payload-staging and manifest-staging objects. Qualify crash boundaries and
  conservative ambiguous/foreign refusal; offline repair stays deferred.
- [ ] P05: Close the finite NFS matrix using exact existing evidence first.
  Resolve actual mount inventory and blocked RPC/server-durability capability
  decisions. Preserve owned delayed-effect reconciliation/refusal; no timeout or
  local guard release proves settlement. Keep production NFS disabled.
- [ ] P06-07: Close remaining capacity and shipping-profile lifecycle cells;
  preserve existing-job retries, bounded queues/workers, default-off admission,
  configurable default-60 shutdown and exclusion through actual worker exit.
- [x] P08: Implement independently recoverable postcommit source cleanup after
  its safety prerequisites pass. Require job policy/current authorization and
  verified receipts; default off, production deletion still disabled. Done in
  [increment 162](RUST-INCREMENT-162.md) (move mode); production enablement and
  NFS-source qualification remain separate.
- [ ] P09: Deliver shipping package/unit/account/confinement, disconnected build,
  provisioning and state-preserving upgrade/rollback/cutover procedures.
- [ ] P10-11: Complete Rust L1/L2/L3/test traceability and DOC-01-05 user guides;
  maintain them alongside implementation, separate from historical historical evidence.
  DOC-01 [producer quickstart](PRODUCER-QUICKSTART.md) written in
  [increment 166](RUST-INCREMENT-166.md); DOC-02 [consumer guide](CONSUMER-GUIDE.md) in
  [increment 167](RUST-INCREMENT-167.md). DOC-04 [restart runbook](RUST-RESTART-RUNBOOK.md)
  refreshed in [increment 168](RUST-INCREMENT-168.md); DOC-05
  [deployment matrix](SUPPORTED-DEPLOYMENT.md) in [increment 169](RUST-INCREMENT-169.md).
  L2 mapping reached **199/199** ([plan](TRACE-MATRIX.md#plan)); full parent
  verification, missing L1 derivations and retained backlog remain open.
- [x] DOC-01–05 guide artifacts: producer, consumer, operator, restart and
  deployment references exist (increments 166–169). Final shipping-profile
  consistency and the RC-24 walkthrough remain unchecked in P11/P12.
- [ ] P12: Rehearse the exact candidate, rerun both required SLES gates and close
  every FR gate before proposing production authorization or release.

Resolve D01-05 from the closure review when their packages approach: mount
inventory, proxy package/account, supported manager/kernel/container profile,
unproven durability/server faults, and compatible rollback/cutover. Keep testing
container-only; do not add a real SLES installation requirement. Equivalent-228
results do not prove exact vendor-maintenance packages or physical NAS behavior.
Unreproducible required faults remain blocked pending an explicit disposition.

The sections below preserve broader future obligations and unresolved design
items. P01/P10 must reconcile their requirement scope with FR-01-08; a mention
here neither adds an automatic release prerequisite nor withdraws one. Optional
adapters/repair/UI and cross-host authority remain deferred. Experiments E1-E5
stay stopped; do not automatically start E6. Every Rust build/test must use the
[SLES gate](RUST-SLES-GATE.md), not host-only cargo tests. Retain the opt-in NFS
qualification capability permanently.

## Later implemented slices (current audit cross-reference)

- [x] Configurable logging: [increment 172](RUST-INCREMENT-172.md), with local
  measured performance; final candidate checks remain in the release audit.
- [x] Display read isolation and bounded producer admission/retry hints:
  [increment 173](RUST-INCREMENT-173.md),
  [admission investigation](PRODUCER-ADMISSION-INVESTIGATION.md).
- [x] Startup and settled-history retry-discovery speed fixes (#140/#142):
  [startup measurements](STARTUP-PREFLIGHT-COST.md),
  [retry-discovery results](RETRY-DISCOVERY.md).
- [x] Std notify lifecycle and progress-watchdog implementation (#137/#138):
  [design/implementation notes](SYSTEMD-INTEGRATION-DESIGN.md). This is not
  activation or watchdog-abort qualification.
- [x] #141 strict large-history manager acceptance on 228/modern, debug/release:
  [four PARTIAL 14/14 results](SYSTEMD-LIFECYCLE-LAB.md#141-final-four-profile-acceptance-record-2026-12-10).
- [ ] #143 review/merge remains pending; its combined PARTIAL 17/17 results are
  branch evidence, not merged implementation. Do not change it in this audit.
- [ ] Manager-owned TLS/admin suites and non-WSL watchdog-abort/core-privacy
  evidence remain open. See R01/R02/R13 in [the release plan](RELEASE-ROADMAP.md).

## Design decisions

- [ ] Finalize bounded POST handoff waits and exact retry/backoff timing; implement
  agreed temporary retry versus stop/log handling for correction/review errors
  for the agreed 202-after-all-claims recorder workflow; settle idempotency retention
  and control semantics, then produce OpenAPI.
- [ ] Derive L2/L3 and Rust tests for generator identity/source-directory/file-name
  submission, configured destination routing, pinned route replay and caller binding
  from the additive requirements in [L1-REQ.md](L1-REQ.md).
- [ ] Derive claim-size evidence and tests for omitted/expected/zero/mismatched
  sizes, explicit subfolder paths, symlink/mount escape and directory preservation.
- [ ] Implement optional generator grouping and pinned layout replay; validate
  generator path components and filesystem/S3-prefix collision behavior.
- [x] Implement configurable postcommit source cleanup, including recorded job
  policy/current startup authorization, retained-source accounting and independent
  cleanup retries ([increment 162](RUST-INCREMENT-162.md)). Live interruption
  and NFS qualification remain open; production enablement stays separate.
- [x] Add timer-driven missing-file retries, clock-anomaly diagnostics and bounded backoff.
  Done in [increment 163](RUST-INCREMENT-163.md) ([design](MISSING-FILE-RETRY-DESIGN.md)).
- [ ] Complete remaining [source-space acceptance evidence](SOURCE-SPACE-ADMISSION-DESIGN.md):
  physical-disk/quota/inode and external-write races, broader concurrent queue
  flooding and actual hard-NFS statistics interruptions/export
  changes. Preserve default-off configuration, accepted-key recovery and existing
  limits. Do not promote the protected-local slice to production NFS support.
- [ ] Validate the protocol's applied/not-applied/uncertain outcome model and
  ownership evidence against partial claims, publication and stale worker effects.
- [x] Finalize the versioned completion manifest schema and validation under the
  confirmed consumer wait-for-COMMITTED.json contract; settle filename encoding,
  metadata policy and downstream retention through source cleanup. Contract/
  codecs/runtime are in increments 116–118; final consumer/cutover acceptance
  remains in the release audit.
- [x] SQLite owner and bounded command/result foundation, with read-only display
  pool and bounded producer admission: [read pool](RUST-INCREMENT-173.md),
  [admission](PRODUCER-ADMISSION-DESIGN.md), [retry discovery](RETRY-DISCOVERY.md).
- [ ] Finish scheduler prioritization of claims/reconciliation and coalesced
  progress **without starvation of durable acknowledgements**; qualify the
  stronger retained D10 progress/blocked-call guarantees. Owner/channel
  foundations alone do not complete this obligation, and bounded queues do not
  make a stalled Store or kernel operation interruptible.
- [ ] Extend payload supervision with durable assignments for remaining effects,
  per-endpoint admission budgets, worker replacement limits and uncertain-assignment
  fencing. Define behavior when a hard-mounted NFS operation does not return.
- [ ] Define integrity-policy details around streamed hashing and destination
  verification, identifiers, schema, naming/collision
  behavior, manifests and root-ID/relative-path API boundaries.
- [ ] Reconcile requirement IDs and scope annotations for the redesigned service.
  Explicitly implement, revise or withdraw requirements rather than silently
  treating historical tests or deferred annotations as Rust evidence.

## Build and deployment constraints

Target x86_64 GNU/Linux with glibc 2.22 and conservative CPU settings. Use a
modern controlled build host, no musl, and existing target runtime libraries.
Qualify in pinned SLES 12 SP5-equivalent containers; an actual SLES host is not
required. Containers share the runner kernel and CPU, so document unexercised
platform behavior and use targeted unsupported-syscall tests.

- [ ] Qualify the user's build project, including target selection, native SQLite
  compiler forwarding and artifact provenance.
- [ ] Expand the workspace as effect crates are needed, with locked dependency/features policy,
  licensing/notices and reproducible offline builds. Package toolchain, targets
  and native prerequisites as well as vendored Cargo sources.
- [ ] Require production ELF/interpreter/library audits and execution of the same
  artifact in the pinned userspace after dependency, feature or compiler changes.
- [ ] Define compatible systemd-enabled and RHEL 9 container variants, MAC policy
  coverage, CPU-baseline coverage and controlled NFS failure tests. Reuse the
  [NFS fixture](NFS-TEST-FIXTURE.md) where appropriate and state durability limits.

## Implementation milestones

Use short tested increments above to develop portions of these release milestones.
Do not wait for every milestone's design before starting independent core work.
Each milestone must deliver
its required behavior and appropriate failure-boundary evidence before release.
The intended increments are core protocol/persistence; a recoverable transfer
with deletion disabled; gated cleanup/production operation; measured optimization.

| Milestone | Future deliverable | Completion gate |
|---|---|---|
| R0 | Requirements and protocol decisions | Accepted/Claimed semantics, streaming-hash evidence timing, recovery model and architecture agreed |
| R1 | Platform and isolation qualification | User's builder, container contract, filesystem capabilities and blocked-worker policy qualified |
| R2 | Workspace and offline build foundation | Four-crate boundaries, locked minimal features, reviewed licenses and reproducible disconnected build |
| R3 | Rust requirements evidence and CI | Separate Rust traceability, meaningful line/branch coverage, fault-injection and production-target gates |
| R4 | Core types, configuration and policies | Pure transitions, idempotency, naming, root/path rules and validation tests |
| R5 | API and serialization boundaries | Framework/strictness decisions, bounded input and hostile JSON/HTTP/IPC/manifest tests |
| R6 | Durable repository extensions | Filesystem-operation evidence, tested migrations, async integration and additional crash/write-failure coverage |
| R7 | Filesystem boundary and capabilities | Descriptor-relative safety, source claims, mount checks, exclusive staging and no-clobber strategies |
| R8 | Transfer protocol and recovery | Cross-filesystem copy/verification/publication and crash reconciliation, initially without source deletion |
| R9 | Scheduling and worker supervision | Bounded tasks/queues/processes, retry/control semantics, progress isolation and safe draining |
| R10 | REST commands and read API | Acceptance/claim visibility, idempotency, paginated queries and responsive hostile-client behavior |
| R11 | Daemon and systemd lifecycle | Ordered startup/stop, singleton ownership, readiness/watchdog and genuine lifecycle failure tests |
| R12 | Recording completion, cleanup and operator workflows | Manifest-gated consumption, authorized cleanup, offline UI and safe filename rendering |
| R13 | Packaging and operational qualification | Compatible container deployment, actual confinement checks, NFS failure evidence and operational diagnostics |
| R14 | Cutover, documentation and retirement | Migration/rollback rehearsal, source-namespace ownership, current docs and archived reference implementations |

SQLite/filesystem operations must stay outside Tokio's executor and manager
locks. Bound admission as well as thread count. Stop admission and drain started
work before runtime teardown; task abort and timeout do not cancel a running
blocking operation. Protect authoritative state from observer/logging failures.

## Dependency qualification when resumed

Choose packages for the agreed architecture and qualify only the required
features. Do not treat candidate names as compatibility approval.

- [ ] Decide whether to adopt thiserror; if requested, qualify representative
  phase-sensitive errors, chaining, host macros and the cumulative target artifact.
- [ ] Evaluate Axum/Tower/Tower HTTP for the API while retaining strict input,
  duplicate-field, framing and resource-limit tests.
- [ ] Evaluate integrity, diagnostics, CLI, identifier, systemd and INI candidates
  against the protocol and existing interfaces; review their full graphs/licenses.
- [ ] Requalify affected configurations when production runtime or worker
  supervision needs features beyond the selected minimal settings.

## Release and operational obligations

- [ ] Build a crash/fault matrix around durable intent, claiming, writes, sync,
  verification, publication, recording manifests and source deletion. Test entry
  swaps, collisions, missing paths, interrupted link/unlink and recovery ambiguity.
- [ ] Expand migration qualification using retained released databases, interrupted
  upgrades and an independently fenced backup/rollback procedure. Remove destructive
  delete-and-restart advice for databases protecting recordings.
- [ ] Measure meaningful branch coverage and justify real uncovered failure paths;
  distinguish compiler artifacts from untested behavior before setting gates.
- [ ] Test service accounts, path permissions, configuration/start failures,
  lifecycle reuse, active-work shutdown and systemd sandboxing. Prove dedicated
  SELinux/AppArmor confinement rather than inferring it from an empty denial log.
  Apply the integration design notes and verify harness failure propagation before
  relying on these checks as CI gates.
- [ ] Set managed write paths, document endpoint/security-tool exclusions and
  detect disappeared NFS mounts. Distinguish liveness, readiness, storage health
  and transfer progress; avoid restart loops and unbounded worker replacements.
- [ ] Bound status-query memory and UI requests at their actual allocation/admission
  boundaries. Keep offline assets and DOM text insertion safe for hostile filenames.
  Apply [DASHBOARD-DESIGN-NOTES.md](DASHBOARD-DESIGN-NOTES.md) during API/UI design.
- [ ] Add structured phase diagnostics and bounded-cardinality metrics for backlog,
  blocked workers, throughput, sync/commit latency and pending cleanup.
- [ ] Rewrite architecture, configuration, CLI, logging, deployment, user,
  feature-interaction, maintainer and 12-factor documentation as the Rust contracts
  settle. Keep deployment artifacts and documentation under relevant CI checks.
- [ ] Deferred (user, 2026-11-15; resources): restore coordinator-death coverage
  of the kernel-closed guard. NFS-QUALIFICATION requires observing, in both
  builds, a terminating worker still in `D` after the kernel closed its guard
  (the increment 46 counterexample; increment 47 fix). It was not observed on
  the lab host (kernel 6.18 WSL2) in runs `nfs-20261115T114721Z-492a3abf`
  (one worker) and `...121758Z-8e686fe0` (two): terminating NFS readers exited
  promptly and terminating NFS writers kept their guard; all 18 cases otherwise
  pass. The cause is not established. Options: a proposed qualification-only
  controlled test that makes a blocked worker drop its inherited guard (it
  would need its own review and a changed pass rule), further investigation of
  natural triggers, or a host whose kernel shows the behavior. Until then the
  matrix has not passed on this host. See [increment 157](RUST-INCREMENT-157.md).
- [ ] Rehearse cutover and rollback with durable state and transfer ownership.
  Prevent old and new daemons from manipulating the same source namespace.

## Optional backlog requiring a scope decision

Registration/token authentication is explicitly deferred. If separately scheduled,
implement the selected one-time generator setup key, issuance recovery,
rotation/operator roles and restricted tokenless profiles from the registration
draft before enabling those options. The first remote profile instead requires
implementation and qualification of the [authenticated proxy contract](REMOTE-API-ACCESS-CONTRACT.md).
Preserve approved source/path mapping and deployment trust boundaries; registration
does not gate independent core/storage/local or authenticated-proxy increments.

Prioritize these after a correct recoverable transfer baseline; none implicitly
changes the integrity or source-retention guarantees.

- Durable resumable chunks with validated retained prefixes and synchronized checkpoints.
- Measured copy/buffer/concurrency optimization, kernel-copy fallbacks and bandwidth limits.
- Per-job policy overrides constrained by system policy, size limits and free-space margins.
- Versioned destination collision policy that retains existing data without overwriting.
- Claim-directory cleanup and explicit handling of unexpected leftover files.
- Manual retry/reconciliation tools, offline database inspection and durable audit timelines.
- Advanced priorities and storage-endpoint scheduling budgets.
- Qualify S3 delivery behind the generator contract: dependencies/target compatibility,
  multipart ownership, checksum evidence, conditional publication and cleanup receipts.
  Multi-host takeover requires explicit distributed ownership/fencing.
- Directory/filename-filter submission, alternative spool transport and additional
  platform support only with explicit contracts and qualification.
