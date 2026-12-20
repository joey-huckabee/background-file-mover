# R04-5 quarantine and final-target NFS proof

**Design only.** This companion to
[operator-acknowledged retirement](ALLOCATION-RETIREMENT-DESIGN.md) records the
**2026-12-19 user decisions**: cancellation-first/offline are accepted; the final
target is an NFS NAS; provide quarantine now and qualify a real NFS absence proof.
No command, profile, schema or operational change is implemented here. No NAS has
supplied evidence for this proof. Production NFS remains disabled.

## Build order and distinct outcomes

- **R04-5a: local proof plus quarantine**, implementable after this design review.
  Local evidenced retirement removes only the reviewed journal facts. Quarantine
  needs no absence proof and may cover an uncertain NFS allocation, but leaves
  all custody/fence facts present. Neither action deletes/adopts/resumes anything.
- **R04-5b: NFS proof**, implemented only after the lab-NAS method below is
  qualified and reviewed. Qualification uses a disposable probe/fault fixture
  before adding an accepted provider to the service. Until then a service NFS
  negative lookup always refuses retirement; quarantine remains available.
- **R04-6** retains exact-artifact, four-class/cut and final-target evidence.
  Neither completing 5a nor matching mount options closes 5b, R04-6 or an FR gate.
  Release additionally requires **stop failure attributed**, per the user's
  2026-12-19 decision; the existing 1/25 failure remains unexplained.

## Quarantine is a preserved fence with separate quota accounting

Use a separate explicit offline command, proposed syntax:

```text
file-mover --quarantine-allocations CONFIG --job-id ID --request-id UUID
file-mover --quarantine-allocations CONFIG --job-id ID --request-id UUID \
  --confirm-review SHA256
```

Default preview, non-root service account, cancellation already requested,
validated original state, actual old-worker exit and continuous InstanceGuard
exclusion are the same as retirement. Require at least one valid unresolved
allocation journal unit that fences the job; this is not a generic quota bypass
for ordinary completed/cancelled history. Unfinished normal custody/publication/
cleanup effects must be reconciled under their existing rules first. Quarantine
cannot hide corrupt descriptors or bypass a surviving worker. It does not need
NAS access or a failed proof attempt first: lack of trustworthy absence is the
reason for choosing it. It never opens payload roots to create a quarantine
folder or moves an object into one. This is a **metadata quarantine**.

The unit is the **whole job**, including every complete pending O1/P1 group and
all normal custody/inventory facts. A partial selection may not release a job
slot while leaving unaccounted siblings eligible for effects. Preview streams
that job's units in existing bounded pages and hashes the complete canonical
snapshot and fence scope; do not truncate or split P1 groups. The owner rechecks
that complete snapshot in the transaction. An oversized reply is paged; no
unbounded JSON/FD list is held and no whole-history scan is needed.

| Quarantine releases at COMMIT | Quarantine always preserves |
| --- | --- |
| One counted retained-history/admission **job slot**. | The jobs/files row set, UUID/replay facts, original allocation IDs/descriptors/phases/receipts and worker epoch, and every normal claim/transfer/manifest/reservation fact. No job is forgotten. |
| That job's contributions to **source and destination admission-byte limits**, both normal retained facts and pending allocation charges. | The corresponding custody/inventory evidence and a separately reported estimate of quarantined bytes. Neither a physical disk-space measurement nor a claim that files were freed. |
| Quota capacity for unrelated, non-overlapping new jobs. | The complete job/scope fence: no timer retry, allocation replay, create, copy, publication, cleanup, deletion, adoption, resume or automatic quarantine expiry. |

Use a durable `allocation_quarantines` marker, linked to an action-specific
resolution audit, while **keeping the live allocation rows**. `Fenced` and
`Resolved` quarantines both remain off quota until eligible history clear; there
is no command to restore a quarantined job to Running or counting. This prevents
quota from suddenly returning when its pending journal is later retired. The
**same scope fence persists in Resolved until successful eligible history clear**;
Resolved is not an effect permit or a narrower fence.
Established 202 replay stays an established replay; pre-handoff cancelled retries
still refuse. Neither can start new effects. Never delete reservations as a
shortcut: retry discovery's reservation/claim invariant remains intact.

Current admission uses `count(*) FROM jobs`; current retention derives bytes from
claims/transfers plus pending claim kind 0 phases 0/1/3 and payload kind 2 phases
0/1. Introduce one shared **counted-job predicate**: a job counts only if it has
no quarantine marker. Apply it consistently to admission, limit reload/recheck,
claim/transfer capacity checks and quota reports. Skip all contributions of a
quarantined job; don't merely skip its pending allocations and leave its known
retained copies blocking admission forever. Raw tracked-job/inventory counts
remain separately available and accurately labelled. State-empty/enrollment and
corruption checks still consider **all tracked jobs**, including quarantine;
never reuse the quota predicate to authorize re-enrollment over retained custody.

All live quota counts and byte totals are **derived from authoritative rows**, never
stored as mutable counters or restored from audit snapshots. Apply the quarantine
predicate inside **each retention query**, including the pending kind-0 allocation
scan and the kind-2 allocation-to-claims join in `retention.rs`, as well as normal
claim/transfer contributions. Filtering only `count(*) FROM jobs` is insufficient:
quarantined pending rows must not keep consuming byte admission capacity.
Both pending queries correlate the exclusion to the allocation row's job ID
(`NOT EXISTS (SELECT 1 FROM allocation_quarantines q WHERE q.job_id=a.job_id)`,
with `a` the allocation alias); excluding only the outer job count does not do so.
Before/after values recorded in an audit are immutable evidence of that commit,
not a current count, balance, decrement instruction or source of effect authority.

Reports expose `counted_jobs`, `quarantined_jobs`, counted source/destination
bytes and quarantined known/reserved-byte estimates. Keep existing raw inventory
fields truthful; add explicit quota breakdown fields rather than silently
renaming raw retained counts to counted values. Any admin-wire exposure needs
its contract/tests updated in the implementation PR; no new remote action is
part of quarantine. Unknown allocation effects
stay explicitly **unmeasured/uncertain**, not zero physical usage. A matching
normal fact and pending charge retain the existing formula until the counting
predicate excludes the job; do not invent a second deduplication policy. Actual
free-space sampling, local-state disk-full protection, custody guards and valid
non-quarantined charges remain real checks. Quarantine releases retention quotas;
it cannot promise admission onto a full or unavailable filesystem or bypass an
unrelated safety refusal. Quarantine metadata can grow on local disk and requires
operator resolution; it is never evicted to reclaim quota.

### Scope fence and crash-safe transaction

Fence the job's UUID, private allocation/recording names, normal retained effect
names and recorded source paths/identities under their original bindings. Reject
new overlapping/reused source scopes, destination scopes and aliases before any
payload effect. Do not fence every unrelated recording on the same NAS simply
because one job is quarantined. Reuse existing canonical path/alias/marker
checks; ambiguous overlap refuses rather than inventing a narrower safe scope.
Never reinterpret a copied database or changed root as a new empty namespace.

All actor predicates must check quarantine **before** continuation: startup
R04-4, claim/timer discovery, allocation prepare/receipt/attach, delivery, admin
retry, cleanup/deletion and direct CLI effects. In particular, startup may not
recreate a quarantined Prepared+absent object. Skip the entire R04-4 continuation
for quarantined jobs, **including metadata-only Retiring+absent retirement**:
the journal is unchanged until an explicit reviewed resolution command. This
also applies after restart. Metadata-only cancellation settlement/inspection
remain permitted when their normal safety checks pass;
this is not permission to alter normal receipts or force settlement.

In one immediate owner transaction: recheck cancellation, no active/uncertain
normal effect and complete job snapshot; insert the immutable quarantine audit
and member snapshots; insert the quarantine marker; record before/after counted
jobs/source/destination bytes. **Do not remove or rewrite allocation rows.**
The marker's visibility, effect exclusion and quota release are atomic. No
actor may cache permission across that commit. Actual process/worker exclusion
prevents an already-dispatched effect from racing the offline command.

Use the primary design's proposed schema-20 resolution tables, with action in
the request digest and typed outcome `quarantined_preserved_unproven`. Quarantine
has no absence proof. An allocation can appear in its quarantine audit and later
retirement audit; only a retirement deletes the active row. Validate full group
membership, audit/marker links and sequence high-water marks. Add a job-keyed
index for quota/fence predicates; an empty quarantine set must not reintroduce
#140/#142 history or per-file scans. Migration preserves all prior facts and
starts with an empty quarantine set; old binaries refuse schema 20.

A different request UUID targeting an already quarantined job returns
`already_quarantined` without a second release or duplicate quarantine snapshot.
Exact replay retains its original outcome; a later resolution is a different
action with its own review and audit, not a second quarantine. Audit replay
validates its own stored snapshot in bounded pages without loading current live
allocation units or running filesystem observations.

Lost-COMMIT-ack replay uses the **first UUID audit lookup** and stored request/
review digests before live-unit eligibility or any child. Exact replay performs
no further release; conflicts refuse. If eligible history clear later removes
the audit, return **no longer tracked; outcome unknown**, not assumed success.

### Later operator resolution and audit lifetime

The operator restores storage and handles the preserved objects outside mover
operations. A matching filesystem inode is never adopted, even if it was likely
created by the old worker. Present/renamed/uncertain names keep their fence.

After external handling, the normal reviewed retirement command can retire a
complete selected dependency set using local proof in 5a or **qualified** NFS
proof in 5b. Each resolution audit links the originating quarantine. In the
same owner transaction as the last valid retirement, mark quarantine `Resolved`
only if no pending allocation or uncertain normal effect remains. Its job stays
terminal/cancelled and off quota. Normal safe cancellation settlement is still
required before history clear; no resume or return to quota is implied. The
original scope fence continues after Resolved and after restart, until history
clear atomically removes it with the job and audits.

Unresolved quarantine **blocks history clear**, but holds no counted history
slot. This is distinct from group-50 forgetting. On successful eligible clear,
delete the quarantine marker and all linked resolution audits/member snapshots
with the job, as the user accepted on 2026-12-19. Preserve only identity-free
sequence high-water marks. Never keep a hidden UUID/path tombstone after clear.

| Crash/refusal cell | Required result |
| --- | --- |
| Preview, corrupt state, changed selection/cancellation, normal uncertainty, old worker still alive | No marker, quota change, effect permission or object change. NAS absence is not required for a valid quarantine preview/apply. |
| Death after audit/member insert or marker insert, before COMMIT | All roll back; original quota and fence remain. |
| COMMIT succeeds, reply lost, coordinator dies | Reopen sees marker plus audit, journal unchanged and job off quota; all effects remain fenced. Exact replay releases nothing twice. |
| Startup R04-4 with quarantined Prepared+absent or Retiring+absent, also mixed O1/P1 dependencies | Skip the whole startup continuation, including the otherwise metadata-only Retiring+absent retirement. Journal, marker and audits remain unchanged: no recreation, receipt, retirement or adoption. Non-overlapping jobs still admit/progress at quota boundary. |
| History clear while quarantine is Fenced | Refuse and change nothing: job/UUID, journal, custody facts, marker, audit, sequences and derived quota totals are unchanged. |
| Same-UUID established 202 replay, admin resume, missing-reset, admin retry and retry-scope discovery; Fenced/Resolved, each before/after restart | Established 202 returns only the existing historical replay, with no new effect. Every other action refuses or is a no-op; discovery excludes the job. No deadline/review-state mutation, retry scheduling, worker dispatch, new receipt or filesystem effect. |
| Re-enrollment or binding change when all remaining jobs are quarantined | Refuse as non-empty tracked state; preserve original enrollment/bindings, job/journal/audit facts and all objects. Zero counted quota is not empty state. |
| Same-FS external relocation; uncertain server outcome; NAS offline | Quarantine can preserve uncertainty and release quota without claiming physical space or absence; a live old worker still prevents the command. |
| New job overlaps quarantined source/name/alias | Refuse before effect, even with free quota. Disjoint jobs on the same NAS are not blocked by the quarantine's quota. |
| Partial proved resolution, resolution COMMIT/reply loss | Retire only proved complete units, retain other journal facts, keep job off quota and fenced. Replay doesn't release twice. |
| Last valid resolution / history clear rollback / clear COMMIT | Mark Resolved only with complete proof; cancelled job remains off quota and the scope fence persists, including after restart, until eligible clear. Clear rollback restores marker/audits/facts; committed clear forgets all linkage and removes the fence. |

Tests pin all counted and quarantined totals before/after, including normal
retained bytes, pending source/destination bytes, directories/manifest zero-byte
charges, unresolved physical bytes and same-FS relocation. At the exact job/byte
limit, one explicit quarantine must permit a disjoint new job while retaining
all old bytes/facts and refusing the same UUID/path effect. Test reload,
rollback, reply loss, reopen, parallel callers and audit clear. No timing or
capacity bound is relaxed and no automatic deletion follows.

## R04-5b candidate NFS absence profile: NMP-41R

**UNQUALIFIED; no proof valid until lab-NAS evidence exists.** NMP-41R is a
proposed verification-capable target profile, not a claim about the user's actual
NAS or a silent amendment to the buffered
[NMP-41B](NFS-MOUNT-PROFILE.md). Inventory may require a different explicit version
profile; it must receive its own evidence rather than negotiate a fallback.

| Property | Required candidate and refusal |
| --- | --- |
| Protocol/transport | Effective NFS **4.1**, TCP, one qualified server/export path; record NAS model/firmware, server scope, client kernel/nfs-utils, negotiated options and share layout. v3/4.0/4.2, referrals, pNFS or multipath require separate qualified profiles. |
| Retry | `hard`; reject soft/softerr/softreval. A controller timeout is not a negative result or remote-operation cancellation. |
| Name cache | Effective `lookupcache=none` on the exact managed mount, not merely a command-line request or a second mount's declaration. |
| Attribute cache | Effective `actimeo=0`, i.e. all acregmin/acregmax/acdirmin/acdirmax are zero. Keep ordinary buffered writes explicit; `noac` is not a substitute for the complete profile. |
| Sharing/identity | Original mounted filesystem, binding, marker, root/parent/namespace FDs and pins. Inventory every same-export/shared-cache alias. Reject a cached first mount whose options override a later verification mount. No nosharecache workaround, fresh namespace or alternate mount to evade old-operation exclusion. |
| Authorization/durability | Same qualified service UID/GID, private paths and network/export security model; actual export and namespace durability must be evidenced. Pin options/security; do not weaken the existing binding to make a probe pass. |

These cache distinctions and first-mount sharing behavior come from Linux
[nfs(5)](https://man7.org/linux/man-pages/man5/nfs.5.html). The service never mounts,
remounts, changes sysctls or flushes host caches. Required configuration is an
operator-provisioned **future qualified profile**, not authority to alter a
current host. Existing NMP-41B pins do not become NMP-41R pins automatically:
any transition needs reviewed original-state/binding compatibility evidence.
Until then those old uncertain jobs can remain quarantined; don't re-enroll them
blindly or discard the previous scope proof.

### Cache-bypassing method and its limits

1. Prove actual old-worker exit and acquire original custody. Establish the
   **target-qualified settlement witness** for prior requests/writeback before
   the verification window. Neither process exit, a free flock, a fixed sleep,
   a successful new LOOKUP nor session EOS by itself proves that every earlier
   remote mutation is finished. The lab must identify and validate a usable
   kernel/session/server observation for the target. Do not assume a NAS barrier
   API exists. If settlement cannot be established, keep quarantine; no proof.
2. Under the exact uncached profile, walk descriptor components through pinned,
   no-follow FDs. Issue kernel `fstatat`/lookup of the selected name (or first
   missing selected ancestor). The qualified path must cause a **fresh NFS
   LOOKUP returning server NFS4ERR_NOENT for that exact parent filehandle/name**.
   Re-read root/parent identity, ownership/mode and mount pins with uncached
   attributes; recheck after the lookup. Never turn EACCES, ESTALE, I/O error,
   timeout, an unqualified cache hit or missing authority into absence.
3. For renamed receipted claims, require a complete bounded fresh namespace
   enumeration plus per-entry identity checks. Cached getdents output is not a
   complete search proof: lab traffic/server trace must show the required fresh
   READDIR sequence/cookie verifier. If the kernel path cannot ensure this, that
   class remains unqualified even if simple payload-name LOOKUP qualifies.
4. Require target namespace durability/settlement evidence for the operator's
   completed handling, then repeat the fresh lookup/pin checks. A directory
   fsync returning locally with no attributable RPC is not a NAS barrier or
   power-loss proof. A change of server epoch, failover, mount, parent or scope
   invalidates this window; restart the proof or retain quarantine.
5. Bind the result to request/review/unit digests, current maintenance epoch,
   qualified profile/evidence ID, mount/kernel/NAS tuple, scope identity and
   witness/window. The writer rechecks rows and proof while guards remain held,
   then commits the audit/retirement. An exact replay reports that historical
   result only, never fresh absence. All nonqualified tuples refuse retirement.

This bypass method uses uncached kernel name lookups, not a new NFS RPC stack.
`statx(AT_STATX_FORCE_SYNC)` refreshes attributes; it alone is not this namespace
or settlement proof and can induce writeback. It is not required, avoiding an
unqualified newer syscall/libc requirement in the SLES artifact.
[statx(2)](https://man7.org/linux/man-pages/man2/statx.2.html) documents that limit.
NFSv4.1 session sequencing is useful evidence to correlate requests, not an
application-wide drain guarantee: [RFC 8881 §2.10.6](https://www.rfc-editor.org/rfc/rfc8881.html#section-2.10.6).

### Lab-NAS evidence gate and failure matrix

The **lab NAS**, not the shared WSL/container fixture alone, must produce a
reviewed report bound to exact client artifact/build modes, kernel, NAS firmware,
exports, security/account, original mounts/options, bindings and same/separate
source/destination layouts. Keep packets or server-side equivalents with monotonic
syscall intervals and filehandle/name attribution. Encrypted traffic requires a
qualified server/kernel trace or other equivalent attribution; an opaque capture
is not a pass. Freeze hashes and reports in the R04-6 ledger; don't rely on expiring
CI artifacts. Runtime provider acceptance is limited to that evidenced tuple.

| Required evidence/fault | Pass condition or retained refusal |
| --- | --- |
| Seed a negative cache, create externally; seed positive cache, remove externally; change directory attributes | Fresh verification observes the server's present/absent outcome, and LOOKUP/GETATTR attribution proves cache bypass. Repeat after client/server reconnect. Buffered NMP-41B and wrong cache options are negative controls. |
| Alternate aliases/shared first mounts, remount/profile mismatch, scope/marker/UID change, symlink and selected absent ancestor | Refuse or obtain the exact qualified scope proof; never credit a local path miss, copied marker or alternate client's cache. |
| Late MKDIR/CREATE with withheld reply, retransmit, death, delayed delivery after apparent absence | Settlement witness closes the earlier operation window, or retirement refuses and quarantine persists. A late create after accepted proof is a failed cell, not a replay success. |
| Lost proof reply, request timeout, D-state/surviving worker, stale handle, permission error | No absence receipt; original lifetime exclusion and quarantine remain. Hard calls may outlive controller bounds. |
| Rename to unknown sibling, truncated/cached READDIR, cookie-verifier change | No claim-area absence proof without a complete fresh bounded check. No scan outside the managed scope and no deletion. |
| NAS restart/failover and adequate abrupt-loss namespace durability fault during/after handling | Re-established target witness and durable absence or retained refusal. Clean server/container shutdown and local fsync-only completion cannot fill a stronger fault cell. |
| All four classes, O1/P1/dependency groups, before/after proof and retirement COMMIT, reply loss/replay | Original/foreign bytes preserved, correct cancellation, audit-first idempotence, quota accounting exact, no late effect/adoption; independent reads from the NAS confirm observations. |

**No valid NFS proof exists today.** Configuration matches, successful local
checks, two clients agreeing or a missing outgoing RPC do not substitute for this
evidence. Missing target witness, unobservable durability or unsupported class
leaves 5b blocked and the relevant job quarantined; it does not block 5a design/
implementation or falsely close its target proof. Implement the accepted 5b
provider only after this finite fixture qualification and review.

| Release input | What it supplies to R04-5b / R04-6 |
| --- | --- |
| [D01: actual mounts](RELEASE-ROADMAP.md#decisions-and-inputs-no-accidental-re-opening) | Real NAS/export/version/cache/alias/permission inventory, recorded against NMP-41R; no assumed NetApp/Isilon equivalence. |
| D02: native deployment | Intended service identity, credential/security/network profile and protected operator access; no new proxy/TLS scope. |
| D03: platform/lifecycle | Exact client kernel, persistent local state, manager and surviving-worker/exclusion profile; a container's userspace version is not its kernel. |
| D04: unproven faults | Adequate delayed-RPC, namespace-sync, restart/failover/abrupt-loss observation facility and the qualified settlement witness. Missing capability stays a named failed/not-run cell. |
| D05: predecessor/cutover | Schema-20 and audit/quarantine compatibility, retained old artifact refusal and any approved transition of existing buffered bindings without discarding custody. |

R04-5b must version its new proof encoding and test that the retained R04-5a
binary refuses unsupported proof/profile state before effects, rather than
ignoring it because both use schema 20. Migration/profile compatibility is part
of D05, not an implicit authority to rewrite a stored binding.

These are **release D01–D05**, not similarly numbered trace decisions. Preserve
R04-6 and R03/R05/R07 dependencies and the standing production/release gates.
