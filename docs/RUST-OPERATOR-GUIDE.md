# Rust operator status and recovery guide

For option names, omission defaults and numeric bounds, use the
[generated configuration reference](CONFIGURATION-REFERENCE.md). Configuration-only
validation checks syntax/options; filesystem, credentials and startup safety checks
still run when the selected command needs them.

For guarded offline admin-account initialization, password changes and nonsecret
status, use the [account setup guide](ADMIN-ACCOUNT-SETUP.md) and
[increment128](RUST-INCREMENT-128.md). These commands require the mover and its
surviving workers to have exited. They do not enable browser login or sessions.

For explicit producer HTTP/HTTPS operation and credential preparation, see
[HTTP/HTTPS setup](NATIVE-HTTPS-SETUP.md) and increment123's actual qualification
status. Loopback HTTP requires no TLS certificates. Native producer ports expose
no operator routes; use the separate private operator socket.
[Increment124](RUST-INCREMENT-124.md) records live credential reload/revocation
and its actual checks; the setup guide documents the local commands. Fixed-budget
CPU isolation is now implemented in [increment125](RUST-INCREMENT-125.md), with
full-mode qualification recorded. [Increment126](RUST-INCREMENT-126.md) records
selected independent OpenSSL clients; [client commands](NATIVE-HTTPS-CLIENTS.md)
include verification and troubleshooting. Wider client/shipping qualification
remains separate.

For producing, verifying and installing the current prototype without target
internet access, use the [offline installation guide](OFFLINE-INSTALL.md).

For normal restart, systemd timeout, surviving workers, transfer-phase recovery,
startup refusal, upgrades and reboot handling, use the
[restart and shutdown runbook](RUST-RESTART-RUNBOOK.md). Each case includes user
actions and its tested or pending scope.

For the controlled server-recovery test procedure, use the
[actual mover lab](NFS-SERVER-MOVER-LAB.md). Preserve the original local state,
enrollment, claimed source and uncertain staging when NFS is unavailable. A
responsive health endpoint does not mean delivery has completed. Do not remove
state or start a competing mover to force progress; wait for storage recovery
and confirmed old-worker exit before any replacement. The finite fixture keeps
its coordinator alive and tests continued copying separately from clean later
restart. It does not authorize production NFS or source cleanup, or establish
NAS reboot/power-loss behavior. The recorder has no post-202 monitoring duty;
consumers continue to require a validated completion manifest.

This guide describes the implemented Rust prototype and its qualification evidence. It
delivers DOC-03 from the [scenario catalog](RUST-SCENARIOS.md). Use it with an
already provisioned, initialized service on trusted loopback and protected local
filesystems. It is not an installation, takeover or filesystem repair procedure.
Production NFS and source deletion remain disabled. Controlled NFS observations
below apply only to the retained qualification build and fixture.

[Increment 46](RUST-INCREMENT-46.md) found that a terminating worker can outlive
its flock after coordinator death. [Increment 47](RUST-INCREMENT-47.md) adds a
persistent local process-group lifetime check: a free flock alone no longer
means NoActiveOwner. Keep the lifetime record with the original local state.

The [ownership contract](NFS-OWNERSHIP-FENCING-CONTRACT.md) now has an
implemented shared local guard, worker handoff and bounded local lifecycle
controller. `shutdown_wait_seconds` now defaults to 60 and accepts integer values
1–3600. It bounds the separate stop command; it does not promise that the daemon,
blocked workers or NFS operations exit by that deadline.

## Opt-in protected local HTTP ingress

Increment 121 adds a development-only protected transport; see
[its actual gate/checker results](RUST-INCREMENT-121.md) before using it. The
default remains the explicit trusted-loopback prototype. This is not a remote
TLS deployment, authenticated admin dashboard or shipping installation guide.

An optional configuration block selects protected mode:

```json
"protected_ingress": {
  "producer_socket": "/run/file-mover-producer/producer.sock",
  "operator_socket": "/run/file-mover-operator/operator.sock",
  "proxy_uid": 1001,
  "proxy_gid": 1001
}
```

The IDs are examples: use the actual dedicated non-root proxy UID/GID provisioned
by the host administrator. Proxy UID must differ from the mover UID; the mover
must itself be non-root. Its existing account must already be allowed to create
a socket in the proxy group. The service creates no accounts/groups and does not
elevate privileges or change foreign directory permissions.

Preprovision separate local parents before daemon startup. The producer parent
must be owned by the mover UID, mode 0750 and configured proxy GID. The operator
parent must be owned by the mover UID, mode 0700 and the mover's effective primary
GID. Both must be separate from the local state directory, source/destination
trees and each other. Do not place sockets at jobs.sqlite-journal, workers.next
or anywhere else inside state. Ancestors must be safe and symlink-free; only
qualified local filesystems are accepted, without bind-mount aliases or direct
endpoint/parent mounts. A root-owned sticky /tmp ancestor is allowed for local
fixtures. Full socket paths are canonical absolute UTF-8 and at most 107 bytes.

The daemon creates producer mode 0660 and operator mode 0600 sockets only when
the requested names do not exist. Protected mode starts **no TCP listener**;
the retained `bind` value is unused. Real Unix peer credentials must match the
proxy UID before its request context is accepted. Only POST /api/v2/jobs is
allowed on producer ingress, with exactly one X-File-Mover-Generator matching
the configured generator and JSON body. Backend Host is exactly localhost;
cookies and Authorization are refused. A claimed identity header on another
transport grants no permission. Producer ingress never serves health, status,
retention or operator controls.

Run private operator HTTP clients under the mover account, using the operator
socket and the existing routes/envelopes. Submissions to that socket return 404;
it is not a producer fallback. Existing audit actor text
`trusted-loopback-operator` is retained for command-replay compatibility; that
historical label does not mean a TCP listener exists in protected mode.
The independent --status/--stop control.sock commands are unchanged.

At most six producer connections use the shared eight-connection budget, leaving
two slots available to local HTTP operations. Excess producer connections get
429 rate_limited, Retry-After: 1 and a one-second JSON delay. Partial requests
retain the five-second read timeout; existing handoff timing/custody rules stay
unchanged. A non-202 or lost reply still grants no new path-release evidence.

Clean exit closes ingress and removes only the exact created socket inodes.
Existing/stale names, changed parents or substituted names refuse or stop the
service without deleting replacements. After a crash, an old socket may remain:
preserve it and the original state, stop ingress and follow the restart runbook
to confirm the old daemon/workers have exited. Do not blindly unlink endpoints,
instance.lock or workers.json, reset state, or start a competing mover. Automatic
stale-socket repair and shipping crash-restart behavior are not qualified by
this bounded increment; seek review rather than bypassing the refusal.

Native Rust HTTPS supersedes the earlier proxy selection; see the HTTP/HTTPS
setup guide for implemented ingress and actual qualification. Permission/
confinement deployment and production remote exposure remain separate. This local
Unix backend alone does not qualify remote access. Source deletion and production
NFS stay off.

## State compatibility before startup

[Increment 111](RUST-INCREMENT-111.md) creates schema 12 for fresh explicit
initialization and supports legacy jobs in that layout. Its guarded checks run
before source bootstrap for daemon startup, initialization and single-transfer
commands, and before offline history-clear preview/apply opens a Store.

The current state schema is 18. Normal startup returns MigrationRequired for
schemas 11-17 and leaves them untouched. Use the explicit [offline migration procedure](OFFLINE-STATE-MIGRATION.md)
after stopping the service and confirming old-worker exit. It creates its own
verified backup under continuous exclusion, then converts validated schema
11-17 state step by step to 18; each step and its checkpoints are listed in
that procedure.
See [increment 115](RUST-INCREMENT-115.md) for actual qualification and limits. Schemas 1-10, foreign/newer formats, unexpected schema objects and
corrupt state refuse. A still-tracked legacy job whose source handoff is
unfinished refuses startup with UnsupportedIdentity; see
[UUID producer runtime and supported upgrades](#uuid-producer-runtime-and-supported-upgrades).

On refusal, keep the original database, recovery files, configuration, enrollment
and payloads. Use software compatible with that state and the declared
[support scope](api/SCHEMA-11-UPGRADE.md). Do not edit version fields, initialize
replacement state, delete locks or restore a stale snapshot to force startup.
Normal startup and transfer require existing state. Use --initialize-source only
for an intentionally provisioned unused scope; it does not repair existing
custody or authorize re-enrollment. Status/stop still work independently of the
database while an owner is running. Inspection can write normal local lifetime/
shared-memory metadata; it does not change job data.

Old executables do not gain early checks retroactively. Launching an old binary
against upgraded state is not a supported rollback procedure. See the
[restart runbook](RUST-RESTART-RUNBOOK.md) for surviving workers and safe recovery.

## Offline clear of completed history

**Update, [increment142](RUST-INCREMENT-142.md):** jobs whose cancellation has
completed can now be cleared too, offline with this command or online from the
dashboard (Clear from history), using the same eligibility. A pending
cancellation is not eligible until the stop is confirmed.

[Increment 107](RUST-INCREMENT-107.md) implements a host-local maintenance
command for **committed jobs only**. Stop the service normally first; the command
refuses a live daemon or surviving worker, including workers whose flock has
closed. Do not remove guard/lifetime files to force it. No remote clear endpoint
or admin sign-in is introduced. Safely-cancelled-job support waits for the actual
cancellation lifecycle; stopping the daemon does not make unfinished work cancelled.

Preview selected existing job IDs and the consequences:

```sh
file-mover --clear-history /path/to/config.json 42 43
```

To apply that selection explicitly:

```sh
file-mover --clear-history /path/to/config.json 42 43 --confirm
```

Preview does not alter job data; both preview and apply record their process
lifetime in the normal local workers.json protocol before opening SQLite.

Success prints `{"cleared_count":N}`, the actual number cleared. Missing,
noncommitted and repeated-after-clear IDs silently skip. Lists require 1-256
canonical positive numeric job IDs. This bounded implementation uses the current
prototype job/submission identities; it does not implement the pending global
UUID producer format or dashboard wire. An error is not a successful clear.

Clear leaves source payloads, destination payloads and COMMITTED.json untouched.
It removes every selected job-linked database record, its replay recognition,
accounting and audit/results. The files then leave mover management. If the
mover should remove retained data, that separate deletion feature must be
implemented/qualified and used before clear; no payload deletion is provided
by this command. Old private source/destination files still consume real space.

The original database must exist in the supported current schema 19. This command never initializes
or migrates state and never acquires source/destination roots, so unavailable
payload mounts do not block its database-only work. Shared instance identity,
source enrollment and the monotonically increasing job sequence stay intact.
After restart, old files are not rediscovered/adopted. Under the current prototype
wire, resubmitting a forgotten submission is fresh work with a new internal ID;
future recording-UUID layout must still enforce normal destination collisions.

The eligible batch is one SQLite transaction: a database failure rolls it back;
no half-clear is reported. Preserve the original database/WAL after any uncertain
client/process result and re-query/repeat the selection after normal recovery.
No automatic history expiry, restore, orphan repair or production NFS enablement
is included. Validation evidence and remaining boundaries are in increment 107.

## Finding surviving workers and restarting

Run these checks on the Linux host, under the service account and in the same
PID namespace as the mover. First use the normal local controls:

```sh
file-mover --stop /path/to/config.json
file-mover --status /path/to/config.json
```

A responding controller reports observed child PIDs, bounded to 64; this is not
a complete inventory. If the coordinator has exited, status can instead report
`OwnerUnavailable` without a live controller to list its children.

The `workers.json` beside the configured `state_database` stores the original
process-group number in its `group` field. Read it without changing it:

```sh
cat /path/to/state-directory/workers.json
```

For example, if `group` is 12345, list matching processes and threads:

```sh
ps -eLo pid,tid,ppid,pgid,stat,wchan:24,args | awk 'NR == 1 || $4 == 12345'
```

Replace 12345 with the recorded group. This includes orphaned workers whose
parent PID has changed. `PID` identifies the process, `TID` its thread, `PGID`
the group, and `STAT` its observed state. `D` means uninterruptible kernel wait,
often blocked storage I/O; a kill request does not guarantee immediate exit.
Resolve the underlying storage problem and allow the old workers to finish
exiting. A stale record or reused group/PID is possible: this listing is for
inspection, not permission to kill processes. Do not delete lifetime files or
change state paths to bypass refusal; an empty listing alone is not clearance.
The mover's own admission checks remain authoritative for supported local starts.

**Restart does not reconnect to or adopt surviving workers.** A replacement
service refuses admission while the original worker group remains active, even
if the original coordinator and its flock are gone. After old workers have
exited, restart with the same configuration and original local database.
The new coordinator recovers/reconciles unfinished jobs from durable state,
subject to their existing retry/review rules; it does not attach to old processes.
An ownership-refused start or clear leaves the original job data intact.

## Local ownership and refused starts

All supported manual/service starts must use the same configuration and fixed
local database directory under the same account. That directory must already
exist, be owned by the account, have no group/other permission bits (use mode
0700), and use admitted local storage.
SQLite, its sidecars and state stay on persistent local disk using actual local
files. Before source/SQLite access, starts validate the database and its -wal,
-shm and -journal names: owned regular files, one link, owner read/write, no
special bits or group/other write permission. Existing 0644 files remain accepted
inside the private directory; new databases use 0600. Symlinks, unsafe files,
recovery files without their database, and individual mounted state files refuse.
The local mount inventory must be readable. Guard/control names also refuse
individual mounts. See [increment 44](RUST-INCREMENT-44.md).

A refusal preserves existing state; do not delete sidecars, blindly change
ownership/permissions, replace state or bypass the guard as a recovery shortcut. Keep the original database and
recovery files together and verify provisioning while the service is stopped.
Valid retained WAL after a process crash is recovered by SQLite on normal restart.
The local status/stop commands do not inspect SQLite and are not repair tools.

A refused start can leave the normal permanent empty instance guard. The service creates
an empty mode-0600 `instance.lock` beside the database and retains it permanently.
It never truncates or deletes it on shutdown. Existing unsafe files, symlinks,
multiple links or replaced identities refuse. NFS state is rejected in both
production and qualification builds. Current admitted filesystem types are
ext-family, tmpfs and overlay; container admission does not establish persistence
for deployment.

A competing effect-capable command reports **local instance or surviving worker
already owns state** and exits without opening SQLite or source bootstrap. A
normal start can also fail first if its listener port is already occupied.
The same exclusion applies to source initialization and single-file transfer.
Each child retains the same locked open description: killing only the coordinator
can leave a worker holding ownership. Wait for the existing mover and workers;
keep the original configuration, database and private working areas. Do not
delete/replace the guard, copy state elsewhere or retry with an alternate state
path to bypass refusal. There is no force-unlock command.

This is cooperative exclusion on one host. A hostile same-UID process, a
deliberately different state path or another host can bypass that profile.
Process exit or a released local lock does not establish settlement of old NFS
requests. Production NFS remains blocked pending recovery/lifecycle qualification;
uncertain effects retain their existing review behavior.

## SQLite contention and error shutdown

Audited pre-effect, idempotent delivery checks retry only SQLite BUSY/LOCKED:
cancellation settlement; retained/destination/automatic/source-cleanup discovery;
cleanup eligibility; delivery discovery and eligibility. Retries run on the
calling delivery thread, outside the SQLite owner. Backoff starts at 100 ms,
doubles to at most 500 ms, and retries stop after five seconds. Each BUSY/LOCKED
is submitted to diagnostics (enabled logging retains its usual coalescing/drop
rules). A stop request interrupts backoff. This bounds retries, not a Store call
already blocked on its owner or the kernel. Persistent contention or a different
error stops the service; never treat a failed storage write as authorization to
remove source. Post-effect result/problem persistence is **not retried** by this
policy: failure still requires safe stop and original-state reconciliation.

The daemon exits **0** for a clean requested stop and **1** for an error shutdown,
including fatal background delivery/storage failures. It retains the first
nonsecret failure stage in lifecycle memory and stderr. While the daemon still
owns state and local control remains usable, `--status` exposes it in `message`
as `service failure: <stage>`;
`--status`/`--stop` exit **2** for such an unsuccessful lifecycle result, or for
incomplete shutdown. Ordinary command errors exit **1**. Failure recording does
not reset the first shutdown deadline or release custody early. A later status
query after actual exit reports no active owner; it is not a durable failure
receipt. Use service stderr/journal and systemd's recorded exit status for that.

This makes a daemon error visible to a host unit configured with
`Restart=on-failure`; it does not install or alter a unit or authorize restart
before old workers exit. Preserve original state, held copies and uncertain
output. Do not open another writer on a live daemon's database. See the
[stop-site audit and regression scope](TRANSIENT-SQLITE-BUSY.md).

## Local service status and bounded stop

Use the same executable, account, configuration and fixed local state as startup:

```sh
file-mover --status /path/to/config.json
file-mover --stop /path/to/config.json
```

The local mode-0600 `control.sock` is created under the private state directory
before source bootstrap. Its path must fit the system Unix socket pathname limit.
It runs independently of the transfer executor. These commands do not query
SQLite or traverse source/destination mounts; they need a readable local config,
usable approved local state/proc filesystems and the same PID namespace as the
daemon. Keep configuration on local disk too; NFS-hosted configuration I/O is
outside this bounded-control profile.
There is no remote lifecycle route or token.

| Result | Meaning and action |
|---|---|
| `Starting` | Guard is held; bootstrap/enrollment/readiness is pending. Local status does not claim the transfer filesystems are available. |
| `Running` | Coordinator is serving; job completion/custody still use their own API/manifest evidence. |
| `Draining` | First stop has fixed a monotonic deadline. New admission is stopping; original work and ownership remain until confirmed completion. |
| `ShutdownIncomplete` | The stop client's bounded wait or the daemon deadline expired; stop exits 2 with shutdown incomplete; restart blocked. Daemon/workers may remain live. Restore the underlying problem and inspect again; do not force a replacement or remove state/locks. |
| `OwnerUnavailable` | Guard is held but no controller responds (for example, orphan workers, a one-shot initialization/transfer or an IPC problem). Status/stop exit 2, preserving exclusion. No worker is signaled by PID. |
| `Stopped` | This stop command observed its original coordinator exit and the guard become free. It does not prove old NFS RPCs/writeback settled or authorize conflicting storage work. |
| `NoActiveOwner` | No current local guard holder is observed. There may be no daemon or it may already have exited. The observation includes the persisted worker-group epoch, so a live recorded process/thread still counts as an owner after its physical flock closes (increment 47). This is not readiness, confirmed worker exit, storage settlement or permission to bypass original-state recovery. |

Successful status and clean/no-active-owner stop exit 0. Status on an expired
drain or a recorded service failure exits 2; a stop that observes that failure
also exits 2 even after actual exit. Unsafe configuration/state/IPC errors exit 1
and preserve evidence.
Snapshots include the original coordinator identity, live configured budget,
optional remaining milliseconds and up to 64 observed child PIDs. PIDs are local
observations, not ownership authority or a complete worker inventory.

For example, this startup option accepts an integer 1–3600; omission uses 60:

```json
{"shutdown_wait_seconds": 60}
```

There is no unlimited/disabled value or hot reload. Changing the file while the
service runs does not replace its budget, and another stop/SIGTERM/SIGINT cannot
reset the first deadline. Stop polls are pinned to the original controller
instance. A lost IPC reply is not cancellation or completion; another request can
observe the existing drain. The client uses bounded local I/O and the daemon's
remaining deadline, conservatively allowing for request time. A stop command can
therefore report ShutdownIncomplete just before a status query still briefly
reports Draining. The same original deadline remains in force; preserve ownership
and inspect again. Neither observation proves exit or authorizes replacement.
[Increment 51](RUST-INCREMENT-51.md) makes the integration test observe that
transition within its existing bound without changing runtime timing.

Native HTTPS adds two TLS executor OS threads inside the coordinator, not child
PIDs or adoptable workers. `ShutdownIncomplete` with `workers: []` can still mean
the coordinator is alive and instance exclusion is held by TLS work. Fixed queues
and a shared six-job budget cover queued plus running jobs; the six producer/eight
total connection slots are unchanged. TLS handshake/record cryptography and I/O use those two
threads while private operator/prototype/HTTP traffic stays on the main executor.
No new configuration is needed. These bounds are not an OS CPU quota or realtime
guarantee; see [HTTPS resource limits](NATIVE-HTTPS-SETUP.md#operation-and-troubleshooting).

A main watchdog shuts down an unfinished handshake's wire five seconds after
acceptance, including queue time, even while TLS CPU work is stalled. Its armed
Drop closes on stop/cancellation; session wire shutdown precedes removal from the
reload registry. Watchdog and job retain their shared descriptor, permit and
instance budget until actual exit. Pool shutdown uses the lifecycle boundary and
joins both actual threads; an async abort cannot preempt non-yielding work. The
first shutdown deadline remains unchanged. Closed TCP wires do not prove thread
exit, job rollback or cancellation; already admitted transfers remain independent.
After stop, use `--status`, preserve original state/configuration/certificates and
wait for actual exit. `--tls-status` requires `Running` and cannot monitor this
drain. Increment125 records fresh load/race checks and both full gates;
earlier TLS/reload passes alone do not qualify this changed source.

The separate stop command returns control at expiry while the foreground daemon
can still be waiting. Existing signal handling requests shutdown but cannot give
that foreground shell a finite exit guarantee. Source initialization and
single-file transfer still hold the shared guard; they are not managed daemon
instances. Systemd unit/account-control/timeout/restart guidance remains pending
actual-version qualification; do not invent unit settings from this local CLI.

Never delete `instance.lock` or an unexpected control file to bypass a refusal.
A normal stop removes its own matching socket; a later guarded start can replace
an owned stale socket only after all old guard holders are gone. Preserve original
state, sources, receipts and uncertain effects. No process-exit/timeout result
authorizes source deletion, takeover or NFS effect replay.

## Inspect a job

Run these shell examples on the mover machine. They assume the example listener
at `127.0.0.1:8080`, `curl`, and a known job ID from the submission response or
recorder log. Replace `1` with the actual canonical positive decimal job ID.
There is no job-list endpoint yet. The generator identity is a configured label;
operator requests use the trusted-loopback boundary, not a registered user token.

```sh
base=http://127.0.0.1:8080
job_id=1
curl -sS -i "$base/healthz"
curl -sS -i "$base/api/v2/jobs/$job_id"
curl -sS -i "$base/api/v2/jobs/$job_id/retention"
curl -sS -i "$base/api/v2/retention"
```

Keep HTTP status and JSON together. A successful health request does not establish
source/destination availability, current custody or completion. Job status reads
local durable state without accessing the transfer filesystems. It reports a
snapshot, not live worker progress. A slow or missing reply is not cancellation.
Avoid tight polling: operator commands share a bounded queue and local SQLite
owner. Retention scans grow with the ledger; the two-second API wait does not
cancel an admitted database query.

| Field | Meaning and operator action |
|---|---|
| `state: Accepted` | Submission is durable; all-file claiming is incomplete. Keep pending producer files and parents untouched. Already claimed files remain private; do not recreate them. |
| `state: Claimed`, `source_paths_released: true` | Durable claim receipts cover every file. Only the recorder's submission HTTP 202 acknowledges its handoff. The recorder can then reuse original paths and has no delivery polling/resume duty. |
| `state: Committed` | The coordinator recorded the validated completion manifest. Consumers still follow the manifest contract. Sources and earlier attempts remain retained. |
| `details.condition: AwaitingClaims` | Reconcile through the recorder's identical submission retry. Inspect `missing` for pending file/deadline details. |
| `details.condition: Ready` | Claimed work has no recorded retry row; this is not proof of an idle worker or healthy destination. |
| `details.condition: Retrying` | Delivery has a saved retry/deferral row. Read its code, count and deadline; do not send resume while it is below review. |
| `details.condition: ReviewRequired` | A missing-file deadline/block or delivery failure threshold needs review. Select the matching action below; the two commands are not interchangeable. |
| `details.condition: Committed` | Takes precedence over old retry rows. A retained failure code/deadline does not schedule another delivery of a committed job. |

Timestamps are absolute Unix seconds. A retry deadline is an eligibility time,
not a promised start/completion time; worker capacity and normal safety checks
still apply. A past timestamp never overrides `ReviewRequired`. Clock-jump
handling remains future work. Reading status never resets a deadline or review.

Files show stable string `file_id` values, measured `size_bytes` (null before
claim measurement), claim `phase`, latest `transfer_phase` and `attempt`. The
latest attempt is not an inventory of old partials. Manifest phases are null
before intent, then 0=intent, 1=allocation, 2=written, 3=publication authorized,
4=committed receipt. An intermediate phase is not proof that a filesystem
effect did or did not happen. Private custody paths are intentionally omitted.

## Destination shortage: wait or resume?

These are illustrative **partial status projections**, not complete HTTP
responses or instructions to alter state. For example, failure 2 of a confirmed
payload copy-write ENOSPC waits 60 seconds:

```json
{
  "state": "Claimed",
  "source_paths_released": true,
  "details": {
    "condition": "Retrying",
    "delivery_retry": {
      "failures": 2,
      "retry_after": 1792150060,
      "code": "destination_capacity_requires_review"
    }
  }
}
```

Restore capacity on the approved destination without removing mover-owned
partials or final objects. After failure 1 the delay is 30 seconds; after failure
2 it is 60 seconds. Original-state restart preserves the pending deadline/count.
Restoring capacity before review allows automatic recovery at eligibility without
resume; it does not bring the saved deadline forward. The next copy preserves
uncertain old partials and can require another full-file reservation.

If another persisted failure reaches the threshold, the projection becomes:

```json
{
  "state": "Claimed",
  "details": {
    "condition": "ReviewRequired",
    "review_epoch": 0,
    "delivery_retry": {
      "failures": 3,
      "retry_after": 1792150180,
      "code": "destination_capacity_requires_review"
    }
  }
}
```

The third capacity failure saves a 120-second deadline, but no automatic fourth
attempt follows it. Capacity restoration and restart do not clear review. After
reviewing the cause, use audited delivery resume below. This budget counts all
persisted delivery failures together: a generic failure followed by a capacity
failure is failure 2, not a fresh first capacity failure. A crash before saving
a failure result can lose that count; three persisted failures is not a bound
on all physical attempts across crashes.

| Retry code / situation | Current response |
|---|---|
| `destination_capacity_requires_review` | Only confirmed native payload copy-write ENOSPC gets 30/60-second waits, then review. The code name alone does not mean review has already begun. |
| `destination_unavailable` | Confirmed unavailable destination before allocation defers five seconds without charging another failure. Restore the approved storage; do not redirect the accepted job. |
| `destination_binding_requires_review` | Immediate delivery review. Inspect approved mount/root/marker/lock provisioning. Restore the original authorized storage and observations; there is no automatic rebind. |
| `delivery_requires_review` | Other failed/uncertain reconciliation uses the existing five-second schedule and three-failure review threshold. Resume cannot waive custody, integrity or no-clobber checks. |
| No result from a blocked filesystem worker | No new failure classification or permission to replace it. Restore connectivity and establish exit/reconciliation; elapsed time or a signal is not a fence. |

Unavailable-destination deferrals can retain the previous failure count/cause
and set a five-second deferral after the prior deadline has expired. Therefore
the retained code is not a universal selector for every current interval.
See the [retry policy](DELIVERY-RETRY-POLICY.md) for the precise persistence rules.

## Resume reviewed delivery

First save current job status. Confirm all files are claimed, the job is
uncommitted and delivery has reached review. Review storage/logs and correct
only a cause you can safely correct, such as restoring approved destination
capacity. Do not delete collisions, allocations or receipts to force progress.
A binding replacement, unknown allocation or lost custody may have no supported
recovery action yet.

For a job whose **current** `details.review_epoch` is 0, create this request file.
Choose a new command ID for this reviewed action and an accurate reason. For
another epoch, edit the expected epoch before the first send. Once sent, retain
the exact file for uncertain-response retries.

```sh
cat > resume-job-1.json <<'JSON'
{
  "command_id": "capacity-review-job-1-001",
  "expected_review_epoch": 0,
  "reason": "Restored approved destination capacity and reviewed retained attempts"
}
JSON
curl -sS -i -X POST "$base/api/v2/jobs/$job_id/resume" \
  -H 'Content-Type: application/json' --data-binary @resume-job-1.json
```

Successful HTTP 200 has these details:

```json
{
  "action": "DeliveryResumeScheduled",
  "command_id": "capacity-review-job-1-001",
  "review_epoch": 1,
  "replay": false
}
```

This records the audit and resets the delivery failure budget atomically. It
schedules normal reconciliation of the same job and pinned destination, not
completion, overwriting or repair. Fetch status again to observe the outcome.
An unsafe condition can require review again. Existing claims, transfers,
manifests and old partials remain intact; resume does not open a reused producer
leaf as the old source.

If the response is lost, times out or returns 503, resend the **exact same file**
to the same job/action. A transaction may already have committed. An exact replay
returns the original receipt with `replay:true`, even after later failure or
completion. It does not clear a later review. `latest_resume.review_epoch` is
the epoch consumed; current status and the receipt show the next epoch.

## Reset a reviewed missing-file deadline

Use this only when status identifies a still-pending file with an elapsed missing
deadline or persisted block. Confirm the recorder has not reused/modified pending
paths, review the exact missing entry and ensure the intended closed file can
be supplied safely. Already claimed files remain private and must not be recreated.
Delivery resume does not reset missing-file deadlines.

For current `details.missing_review_epoch: 0` and pending `file_id: "1"`, this
example requests a fresh 300-second window. Replace both from actual status:

```sh
cat > reset-missing-job-1.json <<'JSON'
{
  "command_id": "missing-review-job-1-001",
  "expected_missing_review_epoch": 0,
  "file_id": "1",
  "retry_window_seconds": 300,
  "reason": "Confirmed pending paths untouched and the intended file is now available"
}
JSON
curl -sS -i -X POST "$base/api/v2/jobs/$job_id/reset-missing" \
  -H 'Content-Type: application/json' --data-binary @reset-missing-job-1.json
```

HTTP 200 reports `details.action: MissingDeadlineReset`, next
`missing_review_epoch`, `new_deadline` and `replay`; `source_paths_released`
remains false. This changes only that file's deadline/block. It does not claim
the file by itself, repair a size/ownership problem or grant handoff. Once the
deadline is reset, the mover's own missing-file retries resume (below); the
recorder may also resend its original submission ID/body to obtain 202. Other
missing files can still block the job.

## Missing files: automatic retries

When a file listed in a submission is missing, the mover records its first
absence (the deadline starts) and re-checks on its own; it does not wait for
the recorder to resend ([design](MISSING-FILE-RETRY-DESIGN.md)).

- **Checks:** after 2 s, doubling up to every 30 s. They run on the same
  thread as submissions, so they never race a resend, and each pass is
  bounded (at most 16 small worker steps).
- **Stable before claiming:** a file that appears is taken over only once two
  checks at least `missing_file_settle_seconds` apart (default 5, 1–300) show
  the same object with the same size and modification time, and only if it is
  still exactly that object when claimed. A file still being written keeps
  changing and is not claimed. A writer that pauses longer than the settle
  time could still be caught mid-write: raise the setting, or have senders
  supply expected sizes with `check_expected_sizes` on.
- **The same rules as a resend:** cancellation, the deadline block, custody of
  files already taken over and the expected-size policy all apply. Nothing new
  is claimed after the deadline, for a cancelled job, or for a job the policy
  would refuse.
- **Once every file is taken over,** the recording is delivered even if the
  recorder never resends; a later resend still gets 202.
- **Deadline:** past the deadline the job is blocked for review at once, with
  no request needed. Reset the missing-file deadline (above) to resume.
- **Interrupted claims:** a claim interrupted after it was recorded (for
  example a lost receipt) is completed by the same retries, even after the
  deadline. A cancellation waits as pending until such a claim is reconciled,
  then settles.
- **Clock jumps:** a wall-clock jump of more than 2 s is logged, with the jobs
  whose missing-file windows it affected, and counted on the Settings page.
  Settling uses the monotonic clock, so a jump never causes an early claim.

The window must be 1–86400 seconds. Resend the exact command file after an uncertain
response. Replay preserves the original deadline even if it has since expired;
it never extends the window again. Further reviewed resets need a new command ID
and the current missing-review epoch, which is separate from delivery review.

## Operator command errors

Command IDs allow 128 UTF-8 bytes and reasons 512; both must be nonblank and
contain no control characters. JSON accepts only the defined fields, with no
duplicates. The optional `Idempotency-Key` header must equal `command_id`; these
examples omit it. IDs are scoped to job and operation. Audit actor
`trusted-loopback-operator` records the deployment boundary, not an authenticated
human. Preserve the real operator identity separately in operational records.

| Result | Action |
|---|---|
| `200`, `replay:false` | Durable scheduling/deadline change accepted. Inspect subsequent status; delivery/handoff is not promised by this response. |
| `200`, `replay:true` | Original command receipt returned. Fetch current status to distinguish it from any later review cycle. |
| `409 review_conflict` | Reinspect status: stale epoch, wrong phase or ineligible review. Do not blindly increment epochs or loop new command IDs. |
| `409 command_conflict` | Same command ID has different parameters. Recover the original request/receipt before deciding on any new action. |
| `409 operator_audit_capacity` | The job reached 64 successful commands of this operation. Exact replays remain available; there is no supported audit pruning/bypass. Delivery and missing-reset caps are separate. |
| `503 service_busy` / `storage_unavailable`, timeout or lost reply | Back off and retry the identical command. Do not assume it failed to commit. |
| `400`, `404`, `405`, `415` | Check strict body, known job ID, POST method and JSON media type. Preserve uncertain original requests; a new submission is not a recovery command. |

## Capacity and retained data

Inspect global and per-job retention with the GET commands above. Byte totals
are exact decimal strings; counts are JSON integers. Global headroom includes
`new_job_slots`, separate source/destination byte allowances and `over_limit`.
Per-job `global_headroom` is null. Limits describe current startup configuration;
they are not physical quotas or durable storage capacity measurements.

Source reservations include measured claim intents even before receipts.
Destination reservations charge a full source size for every recorded attempt,
including interrupted and published attempts. Committed jobs and retained sources
still count. An `Intent` attempt can already contain bytes. Unmeasured files,
directory/database/manifest overhead and allocations without receipts prevent
these totals from being an exact disk-usage inventory. Responses explicitly say
`filesystem_inspected:false`, `unreceipted_allocations_accounted:false` and
`automatic_reclamation_enabled:false`.

Check actual capacity through approved storage administration. Client/server
free-space and size views can differ; the bounded NFS fixture observed a real
server-side 1 MiB partial while client views alone were insufficient evidence.
Neither logical reservations nor a client size view authorizes reclamation.
New submissions can be refused with `retention_capacity`; exact submission
replays remain possible. Raising configured limits does not add physical space,
remove retained attempts or qualify sustained shortage admission. Preserve state
and data if safe capacity cannot be provided; offline repair/cleanup is deferred.

## Move mode: removing the source after delivery

`delete_source_after_commit` (top-level boolean, default `false`) chooses
between copy and move ([design](MOVE-MODE-DESIGN.md)):

```json
"delete_source_after_commit": true
```

- **Copy** (`false`): after delivery the mover keeps the copy of each file
  it took over on the source disk (`<source root>/.file-mover/…`). Remove them
  by hand with **Delete source files…** in the dashboard if wanted.
- **Move** (`true`): once a recording is delivered and committed, the mover
  checks the whole delivered set exactly. That means `COMMITTED.json` against
  the saved manifest, and every delivered file's identity, size, mtime and
  link count. Only then does it remove its held source copies, one at a time,
  each recorded before it happens. The sender's original paths are never
  touched; they were released at 202.
- Each job records the mode it was accepted under. A copy job never becomes
  a move. Turning move mode off pauses cleanup (jobs show *Removing source*
  paused) and keeps every held copy; turning it back on resumes.
- A failed check or removal leaves the delivered recording untouched and the
  held copy in place. It is retried automatically: after 30 s, then doubling up
  to one hour. The job appears under **Needs attention** with the last error.
- Enabling move mode on a production host deletes source data; it is a
  deliberate decision for that host and is off by default.

## Unexpected private-folder leftovers

After the mover removes its retained copy, an unexpected file beside it keeps
that private folder from being removed. The job appears under **Needs attention**
with “Unexpected files were left in the mover’s private folder for file N:
<path>”. The job detail lists the per-job file index and folder path, without
listing entry names. The retained copy was removed successfully; this warning
does not count as a failed deletion or trigger another removal attempt.

The warning is an observation at removal or recovery, not a fresh directory
scan. It persists across restart until the job's history is explicitly cleared,
even if the folder later changes. Clearing history forgets the warning and
all other linkage; it leaves the folder and its unknown contents in place.
Nothing is deleted automatically in response to this warning.

The API exposes optional `details.private_leftovers` entries (`file_id` and
`folder_path`) and a nonzero `private_leftovers_count` on job-list items. Older
jobs and jobs without observations omit these fields.

## Database display readers

`database_readers` sets the number of read-only SQLite connections used for
job status/detail, history, retention and file-name search. The pool is always
on: omission selects **2** readers; allowed values are **1–8**. Add this setting
to the existing service JSON configuration and restart after changing it:

```json
{
  "database_readers": 2
}
```

Display requests go directly to these readers, isolated from the single writer's
claim and delivery queue. Each request uses one consistent read transaction;
its results are for display only. Operator/admin actions and every read that
authorizes an effect still go through the writer. Settings and SSE progress
snapshots remain in memory. This setting does not increase delivery concurrency
or change producer admission fairness.

Reader connections open after guarded state validation. If any reader cannot
open or validate, startup fails with an error such as
`database reader 0 open or validation failed`; there is no fallback to the writer.
State must still be on a supported private local filesystem, never NFS.

For a display read, `503 service_busy` means the bounded read pool cannot accept
more work. `503 storage_unavailable` means the read could not complete, for
example because its two-second request deadline expired or a database read
failed. Active transactions have a one-second cancellation budget. These replies
do not themselves prove database corruption. Back off and retry the display
read; recurring failures need investigation. They do not authorize retrying an
operator action as though it were a read. See the
[read-pool design](DATABASE-READ-POOL-DESIGN.md) and
[measured results and limits](RUST-INCREMENT-173.md).

## Delivery speed settings: parallel delivery and copy buffer

Three optional settings in the service configuration file (the same JSON file
as `shutdown_wait_seconds`) control how much delivery work runs at once and the
size of the copy buffer. All are fixed at startup; restart the service after a
change. Values outside the ranges below refuse startup. Settings shows the
active values under Transfers.

```json
{
  "delivery_concurrency": 1,
  "delivery_file_concurrency": 1,
  "copy_buffer_bytes": 1048576
}
```

| Setting | Meaning | Allowed | Default |
| --- | --- | --- | --- |
| `delivery_concurrency` | Jobs delivered at the same time | 1-8 | 1 |
| `delivery_file_concurrency` | Files of one job copied at the same time | 1-8 | 1 |
| `copy_buffer_bytes` | Bytes read and written per step when copying and when re-reading to verify | 65536-67108864, a multiple of 4096 | 1048576 (1 MiB) |

With either concurrency above 1 the service holds the destination's lock
itself (shared destination custody) and hands it to every delivery worker.
If that cannot be taken (for example the destination is unavailable), the
affected job is delivered as with the defaults, one worker at a time.

### Copy buffer sizes

Copy `copy_buffer_bytes` exactly as shown (the value must be a whole number of
bytes, not "1M").

| Add to the configuration | Size | When to use |
| --- | --- | --- |
| `"copy_buffer_bytes": 65536` | 64 KiB (minimum) | Very low memory, or many parallel workers |
| `"copy_buffer_bytes": 262144` | 256 KiB | Low memory; measured within noise of the default locally |
| `"copy_buffer_bytes": 1048576` | 1 MiB (default) | Recommended for local disks and NFS; matches the common NFS `rsize`/`wsize` maximum |
| `"copy_buffer_bytes": 4194304` | 4 MiB | Only if a site measurement shows a gain (none on the local test disk) |
| `"copy_buffer_bytes": 16777216` | 16 MiB | Not recommended: slower on the local test disk |
| `"copy_buffer_bytes": 67108864` | 64 MiB (maximum) | Not recommended |

Memory: each active copy or verification holds one buffer, so the configured
copy and verification buffers use up to `delivery_concurrency` x
`delivery_file_concurrency` x `copy_buffer_bytes` at once (for example
4 x 4 x 1 MiB = 16 MiB). This excludes fixed 1 MiB buffers used for recovery
checks (for example digest rechecks during publication recovery) and all other
process memory.

Measure a change before keeping it: on the WSL demo, `fm-demo bench` reports
MiB/s (see [scripts/demo/README.md](../scripts/demo/README.md)); results for
each setting are in increments 155 (buffer) and 156 (parallel settings).

## Configure source-space admission

[Increment 36](RUST-INCREMENT-36.md) adds the optional local source-space guard.
Omit `source_space_admission` or set `{"source_space_admission":{"enabled":false}}`
to turn it off. Existing reservation limits and custody checks still apply.
To enable it, add this **fragment** to the otherwise complete startup configuration:

```json
{
  "source_space_admission": {
    "enabled": true,
    "min_available_bytes": 10737418240,
    "min_available_percent": 5,
    "max_sample_age_seconds": 5,
    "probe_timeout_seconds": 2
  }
}
```

10 GiB and 5% are examples, not deployment sizing advice. Both margins must pass;
zero disables one component, but enabled zero/zero is invalid. See the
[policy](SOURCE-SPACE-ADMISSION-DESIGN.md) for strict ranges/defaults. Apply changes
by a normal same-state restart after old process/worker exit; there is no hot
reload. Startup logs the effective policy. No sample survives restart.

A new submission triggers a background probe when needed. At most two HTTP
requests may await it asynchronously and recheck once within the existing total
ten-second handoff budget; other paths stay available. A fresh sufficient result
permits ordinary claiming, including on a cold request. Missing/error/late samples
or unavailable waiter slots return retryable 503 `source_space_unavailable`.
The recorder keeps its ID/body/files untouched and retries. A low observation
returns 503 `source_space_low`. Neither refusal creates a job or releases paths.
Existing accepted/partial submissions bypass this guard but still obey normal
claim, missing-review, custody and ledger checks. No new recorder duty follows 202.

Inspect the existing global GET `/api/v2/retention` command for
`details.source_space_admission`: `policy`, `state` (`Disabled`, `Unknown`,
`Sufficient`, `Low`), `observed_available_bytes`, `required_available_bytes`,
`sample_age_ms` and `reason`. Observed/required bytes are decimal strings or null;
`policy` uses the same field types as startup configuration. Scope is
`SourceRoot`, observation source `supervised_child`. GET never refreshes a sample;
`not_sampled`, `probe_pending`, `probe_timeout`, `sample_expired`,
`probe_unavailable` or `custody_refused` explain Unknown. Only a new-key submission
requests refresh. A Low/failed result can remain cached until its age limit.
Per-job status and reservation `global_headroom` are unchanged.

Restore approved source capacity or review thresholds if they were configured
incorrectly. Turning the guard off does not add capacity or clear existing review.
A good sample reserves no space against external writers or quotas. Source data
is still retained after commitment; this feature cannot reclaim it. Local tests
exercise these commands/status through the SLES gate; hard NFS statistics stalls,
physical-disk source-fill, inode/quota and power-loss cases remain unqualified.

[Increment 38](RUST-INCREMENT-38.md) qualifies a bounded source-capacity example:
a 32 MiB server tmpfs is filled, then left with 1 MiB available against an unchanged
4 MiB admission floor. The service returns `source_space_low` without creating a
new job or releasing paths. Existing claimed replay still returns 202, and an
accepted partial job can finish claiming after its missing file arrives. Removing
only the fixture filler and waiting for a fresh sample lets the identical refused
ID/body reach 202 with the same live coordinator and configuration. No resume is
needed for a request that was never accepted. This is a controlled fixture result,
not permission to delete service-owned files or a guarantee about quotas/disks.
Inspect actual storage use and preserve claimed data and original state.

## Diagnostics and situations that must stay blocked

Known native errors provide fixed operation/errno labels in service logs, for
example `payload_copy_write errno=28` or `manifest_write errno=28`. Payload
labels distinguish source read, copy write/sync, verification read and publication
sync. Staging/manifest allocation and I/O plus `relocate.*` identify selected
namespace boundaries. On Linux, errno 28 is ENOSPC, 5 EIO, 13 EACCES and 17 EEXIST.
Inspect storage for I/O errors and approved permissions for access failures;
preserve evidence for collisions. Only typed copy-write ENOSPC changes scheduling;
similar text or ENOSPC from another operation does not get capacity backoff.

Logs omit arbitrary underlying paths/error text. Logical custody/digest refusals
and some root/traversal failures can still report a generic `blocked_or_uncertain`
or bounded refusal. A missing errno is not proof of a transient error. Keep the
job ID, original request/configuration, before/after status, exact command files
and replies, relevant build/startup/worker logs and storage incident timeline for
review. Preserve the original database/state directory and filesystem objects;
do not edit SQLite or copy/restore live database files as a recovery step.

| Situation | Safe response / current limit |
|---|---|
| Error after allocation creation, before its receipt | Preserve the object and original state. Exclusive creation can later return EEXIST. Resume is not guaranteed to fix it; allocation adoption/repair is deferred. |
| Publication sync fails after final file or `COMMITTED.json` appears | Preserve final names and source. Valid visible bytes alone do not prove coordinator commitment or synchronization. Normal reconciliation must validate exact owned identity/content. Consumers continue to validate the manifest; no log grants deletion. |
| Missing/changed mount, root, marker or lock | Restore the original authorized storage only. Never generate a marker, replace an active lock or edit saved pins to bypass refusal. Changed observations may remain blocked without a supported rebind procedure. |
| Startup says enrollment pending | No API readiness is promised. Explicit `--initialize-source CONFIG` retry is allowed only for the existing prepared setup when no receipt was created; an already active matching pair validates normally. A created but unactivated receipt stays preserved for review, even when its text matches. Use the [enrollment contract](FENCED-ENROLLMENT-DESIGN.md), not repeated blind setup. |
| Enrollment runs out of space | Restoring capacity can permit explicit same-state retry when no receipt was created. Created/partial receipts remain ambiguous and cannot be removed/adopted. Logs and lack of activation matter; do not infer absence from a generic error or inaccessible mount. |
| Coordinator died but a filesystem worker survives | Its inherited custody can still exclude startup and its effect can finish later. Establish confirmed exit and reconcile original state. A kill request or elapsed timeout is insufficient; hard-mounted shutdown can await storage restoration. |
| Fresh, cloned, older or populated legacy database | Preserve the original database and private data. Empty state cannot replace enrollment. IDs do not detect clones/stale snapshots; backup restoration, populated re-enrollment and takeover need a separate independently fenced procedure that is not implemented. Older binaries refuse schema 11. |

Do not use `--transfer-one` as an operator repair bypass. No current action
authorizes source deletion, orphan adoption, receipt replacement, rerouting old
jobs or independently fenced takeover.

## Evidence and documentation boundaries

DOC-03 covers SC-008–010, SC-023–027 and the operator response portions of
SC-058–074, with supporting interruption/capacity explanations from SC-018–020,
SC-028–033 and SC-049–057. Future situations remain explicitly blocked here.
Later sections explain selected SC-087–095 lifecycle fixture outcomes and their
limits; the separate lab guide documents reproduction. These additions do not
turn pending production deployment/recovery procedures into supported actions.
This guide does not promote fixture observations into production support.

Implemented API/request semantics are covered by [07](RUST-INCREMENT-07.md),
[08](RUST-INCREMENT-08.md), [09](RUST-INCREMENT-09.md),
[10](RUST-INCREMENT-10.md) and current source. Diagnostics, shortages and pending
restart recovery have evidence in [28](RUST-INCREMENT-28.md),
[29](RUST-INCREMENT-29.md), [30](RUST-INCREMENT-30.md),
[31](RUST-INCREMENT-31.md), [32](RUST-INCREMENT-32.md) and
[33](RUST-INCREMENT-33.md). The latter passed both GNU/glibc-2.22 zigbuild/ELF/
pinned SLES userspace gates and selected NFS capacity/long-outage checks.
Those containers share a modern runner kernel/CPU; hard NFSv4.1 fixture evidence
does not qualify old kernels, NFSv3, physical disk exhaustion, power loss,
independent-host fencing or production NFS.

These examples were checked against source and existing evidence for
[documentation increment 34](RUST-INCREMENT-34.md); they are not a newly executed
deployment walkthrough. Producer quickstart (DOC-01), consumer manifest validator
(DOC-02), full restart/shutdown troubleshooting (DOC-04), deployment/support matrix
(DOC-05) and future repair/adapter guides (DOC-06) remain separate deliverables.

## Controlled hard-NFS shutdown observations

[Increment 45](RUST-INCREMENT-45.md) tests the existing controller after actual
claim, copy and verification workers enter kernel D state with the NFS server
unavailable. In the selected fixture, a blocked copy can remain alive beyond the
short two-second or default 60-second stop budget. Stop returns exit 2 and
ShutdownIncomplete; the guard and worker remain, and competing starts refuse.
Repeated stop/signals or editing a next-start wait setting do not extend that
instance's first deadline. Preserve original state and working files, restore
approved storage, and observe confirmed process exit before attempting recovery.

Other selected workers can exit promptly when the kernel handles termination.
A local Stopped/NoActiveOwner result describes process/guard ownership; it is not
proof that every NAS operation or client writeback has settled. The fixture always
restores NFS before original-state restart. A brief OwnerUnavailable during final
teardown remains an unsuccessful observation, not permission to bypass the guard.
Original-state recovery checks same-ID replay, retained source/partials and final
manifest integrity without changing retry/review behavior or deleting sources.

These are opt-in qualification-build observations on the stated modern kernel,
not deployment support for arbitrary NFS calls, NAS versions or systemd units.
Production NFS and source deletion remain disabled.


## Historical coordinator-death counterexample and its fix

The increment 46 fixture found a release-blocking exception: during termination,
a verification worker remained kernel-blocked after its local guard closed.
After coordinator death, that version returned NoActiveOwner/exit 0 while the
worker was still D. Increment 47 addresses this with independent group lifetime
evidence; the old failed report remains historical. No conflicting replacement
was started in the failing fixture. Production NFS remains disabled pending the
broader release gates; local ownership never certifies remote settlement.

[Increment 46](RUST-INCREMENT-46.md) exercises selected real kernel-blocked
claim/copy/verification workers after coordinator death, including a terminating
copy worker after an incomplete local stop. A surviving worker can retain the
shared local guard even though the REST listener and local controller are gone.
Local --status then returns OwnerUnavailable/exit 2; competing service,
initialization and single-transfer starts refuse. Repeating --stop cannot make
an absent coordinator supervise an orphan or authorize a replacement.

Preserve the original state, claimed source, partials and working folders. Restore
approved storage and establish old-process completion through the qualified
operating procedure before restarting with the original configuration/state.
The fixture confirms process exit before recovery; it does not supply production
orphan inspection/killing tools or a force/delete-lock remedy. Local guard release
still does not certify that remote RPCs/writeback settled. Unexpected custody or
identity evidence must preserve refusal/review under the existing protocol.

A worker that exits promptly during stop, before the planned coordinator kill,
is recorded separately from a surviving terminating orphan. These controlled
observations do not qualify actual systemd process-group/timeout/restart policy
or every NFS death boundary. Production NFS and source deletion remain disabled.


## Local lifetime record and worker termination

Increment 47 adds `workers.json` beside instance.lock and SQLite, with a private
`workers.next` temporary during atomic replacement. These names are reserved and
cannot be SQLite database names. Keep them on protected
persistent local disk under the same account/configuration and PID namespace.
Do not delete, edit, move or restore them independently to make a start succeed.
Published malformed/scope-mismatched evidence refuses; valid-looking cloned or
hostile modified state is outside this cooperative profile. Stop all previous
binary versions and their workers before an upgrade; mixed workers are unsupported.

Before spawning, the coordinator records its own process group, boot/namespace,
start ticks and guard identity. Children remain in that group. Local stop/status
checks and effect starts consult that evidence when the raw lock is free.
A live recorded process/thread keeps the instance owned: unavailable control
reports OwnerUnavailable/exit 2, and starts refuse before SQLite/source bootstrap.
Unreadable or over-budget process observations do not certify exit. PID-namespace
changes refuse; reused group IDs may conservatively block. The normal same-state
start replaces an inactive epoch after confirmed old exit. No force/adopt command
or automatic orphan killer has been added.

Existing supervision still requests termination and waits for actual child exit;
workers detect bad assignments and lost channels. A worker stuck in the kernel
cannot execute its own deadline code, and SIGKILL may remain pending. Restore the
underlying storage problem, preserve original state and confirm old completion
before recovery. Timeout, lock release and local epoch clearance still do not
prove NAS RPC/writeback settlement. Production NFS/deletion remain disabled.


## Bootstrap and source-read coordinator loss

[Increment 48](RUST-INCREMENT-48.md) exercises selected fresh bootstrap and
accepted source-read workers on the disposable hard-NFS fixture. Read its report
for actual outcomes. During bootstrap, Starting status is local; a bound listener
and sent health request do not imply readiness or database access. If its
coordinator dies while the child remains blocked, preserve the same state and
lifetime files and observe OwnerUnavailable; do not start another mover or
initialize the source until the old worker has exited and storage is restored.
The fresh fixture performs explicit first enrollment afterward; this is not a
repair or re-enrollment procedure for existing jobs.

After accepted source-read interruption, preserve private claimed source, all
staging attempts and the producer-reused original path. Normal same-state recovery
can retain an interrupted partial and allocate the next copy attempt. Do not
clear attempts or resubmit under another ID to bypass custody. A prompt worker
exit following stop is a distinct measured outcome; it does not promise every
hard-NFS call can be cancelled. Existing shutdown, retry/review and termination
policies are unchanged. Production NFS and source deletion remain disabled.


## Restarting an enrolled or populated scope after bootstrap loss

[Increment 49](RUST-INCREMENT-49.md) records selected enrolled/populated bootstrap
death tests. Use its actual evidence and scope. Existing enrollment differs from
first setup: keep the original database, WAL/shared-memory/journal sidecars,
receipt and private working files together. Do not initialize again, replace state
or discard a WAL to make startup proceed. Local Starting status does not imply
HTTP readiness or access to jobs while source bootstrap is blocked.

If the coordinator disappears while its bootstrap child remains alive, preserve
all state and wait for confirmed old exit and restored approved storage before
normal same-configuration startup. A populated scope can contain accepted jobs,
producer-reused paths and partial copies; replay existing IDs and preserve all
attempts. Unreceipted staging allocations or unresolved EEXIST refusals follow existing
retry/review rules; they do not authorize deleting allocations or resetting review. The increment's failed seed setup demonstrates that refusal,
and its corrected test setup is not an operator repair procedure.

No shutdown, retry/review or termination policy changes accompany these tests.
Production NFS and source deletion remain disabled. Both-NFS crash layouts,
actual systemd and delayed NAS effects remain outside increment 49. See the
next section for selected publication/manifest evidence.


## Coordinator loss around file publication and commitment

[Increment 50](RUST-INCREMENT-50.md) exercises selected destination-NFS file and
manifest publication deaths. The manifest can be visible while the last API
snapshot still says Claimed/manifest phase 3: its name alone does not prove that
SQLite recorded Committed, or that all synchronization and worker exit finished.
Consumers continue to validate the immutable manifest under the consumer
contract. Neither a visible final name nor its checksum authorizes source cleanup.

If local status reports OwnerUnavailable/exit 2, keep the original configuration,
local database/recovery files, instance.lock, workers.json and private working
folders. Do not delete an alias, create fresh state, clear review or bypass the
guard to restart. A blocked worker may finish a previously authorized publication
after NFS returns even though its coordinator has died. Wait for confirmed old
exit; normal startup with the original state must reconcile owned effects and
manifest commitment. No orphan-kill/adoption command is supplied by unserved
local control. A bounded stop result is separate from exit and NAS settlement.

The fixture checks original payload inode/attempt and manifest inode/hash across
recovery; it is not a production deployment walkthrough. Both-NFS crashes,
remaining synchronization/delayed RPC boundaries, real systemd/account policy and
NAS reboot/power durability remain outside this increment. Production NFS and
source deletion remain disabled; preserve the earlier failed evidence.

## Both endpoints on NFS: qualification scope

[Increment 52](RUST-INCREMENT-52.md) tests selected coordinator-death/recovery
boundaries with both private roots on one controlled NFSv4.1 export. Local state
and lifetime records stay on local disk. Keep the same configuration/database;
surviving workers must exit before restart, followed by owned reconciliation.
The fixture checks original source/database/receipt identity, producer-reused
paths and final payload/manifest integrity. It does not authorize alternate state,
re-enrollment, manual staging removal or treating a free lock as NAS settlement.

Separate exports/NAS servers, independent endpoint failures, remaining both-NFS
bootstrap/read boundaries and actual systemd/account policy remain unqualified.
Production NFS and source deletion remain disabled. This is fixture evidence,
not a production NFS restart procedure.

## Separate-export qualification scope

[Increment 53](RUST-INCREMENT-53.md) repeats selected coordinator-death/recovery
checks with source and destination on distinct NFS exports/mounts backed by two
server filesystems. SQLite and local lifetime records remain local. Original
state, private source, producer reuse, payload/manifest identity and hash must
survive recovery after confirmed old exit; a cross-export hard link is refused.

Both mounts share one controlled server and the outage affects both. This does
not qualify independent NAS failures, production mount/security settings, delayed
remote settlement or persistent-disk/power durability. Preserve the same fixed
configuration and local state; no alternate-state, staging-removal, re-enrollment
or takeover remedy is introduced. Production NFS and source deletion stay off.

## One endpoint unavailable: qualification scope

[Increment 54](RUST-INCREMENT-54.md) tests selected source-only claim/read and
destination-only copy/verification/publication interruptions while the other
controlled endpoint remains usable. Healthy-peer I/O does not authorize a second
mover: preserve the fixed configuration, original database, guard and lifetime
record, wait for confirmed old-worker exit, then use owned reconciliation.
No alternate-state, manual staging removal, re-enrollment or takeover remedy is
introduced. Producer paths stay untouched until 202; identical-ID/body retry
recovers uncertain handoff. A recorder that received 202 gains no polling duty.

The two server containers share a modern kernel/host, with tmpfs backends and
NFSD thread interruption. This does not qualify actual NAS failures/security,
partition/reclaim, disk/power durability, delayed RPC settlement, every opposite
failure direction, bootstrap or systemd policy. Production NFS and deletion stay
disabled; this is fixture evidence, not a production outage-recovery runbook.

## Source disappears during copying: qualification scope

[Increment 55](RUST-INCREMENT-55.md) qualifies selected source-only outages after
a 1 MiB prefix has reached an independently usable destination. A healthy
destination does not mean copying finished or authorize replacement. Keep the
original configuration, local state and private source/staging allocations;
restore access and confirm old-worker exit before normal owned recovery. The
selected recovery retains the old allocation and commits a new attempt. Keep
producer-reused paths untouched. No manual partial deletion, takeover or
re-enrollment remedy is added. Prompt and incomplete stop outcomes are distinct;
read the report for actual observations. Shared-kernel/tmpfs fixtures do not
prove delayed NAS settlement or disk durability. Production NFS/deletion stay off.

## Enrolled startup with both endpoints on NFS: qualification scope

[Increment 56](RUST-INCREMENT-56.md) tests existing enrolled-empty or accepted-job/
partial state with unavailable NFS source and usable NFS destination. Starting
is not readiness; a healthy destination does not authorize replacement. Preserve
the fixed configuration, original local database/WAL/sidecars and lifetime files,
private source, destination binding and staging. Restore access and confirm old
worker exit before normal same-state recovery. No re-enrollment, alternate state,
manual partial removal or takeover remedy is introduced. Populated recovery
retains the old partial and commits a new attempt. Paths released by 202 remain
reusable, with no new recorder polling duty. Read actual prompt/surviving-worker
outcomes. Fresh/destination-side/later startup, actual mount/security/systemd and
delayed NAS effects remain unqualified; production NFS/deletion stay disabled.

## Notify/watchdog candidate (acceptance pending)

The candidate unit now configures Type=notify/NotifyAccess=main, WatchdogSec=120,
Restart=on-failure/RestartSec=5, three starts per 300 s using the common v228
[Service] names, TimeoutStartSec=0 and LimitCORE=0. It keeps unit-scoped
control-group signals, SendSIGKILL=no and existing restrictions. **Do not
install/start/enable this candidate until both pinned manager matrices and the
10,000-job/256-file history gate pass and are reviewed, and target core privacy
and host activation are separately authorized.** Actual run results remain
pending in the [lifecycle lab](SYSTEMD-LIFECYCLE-LAB.md#14-notifywatchdogrestart-candidate-acceptance-pr-3-results-pending).
The assumed watchdog-on policy applies only to the qualified candidate.

READY follows actual startup; STOPPING ends feeding. A clean operator/signal stop
exits 0 and does not trigger on-failure restart. Error stop exits 1; a watchdog
abort uses SIGABRT and the manager restart policy. After three starts in 300 s,
inspect the unit's Result, journal and local --status, preserve original
state/certificates, correct the cause and follow the qualified operator reset
procedure. RestartSec never authorizes bypassing a surviving owner or worker;
ShutdownIncomplete still requires actual exit. No lock/epoch/socket deletion or
worker adoption is a recovery instruction.

Progress is supervisor liveness, not throughput. A slow storage child with its
supervisor polling remains degraded. In parallel-file delivery, a hang in a
scoped file thread's own non-child work can also remain degraded while its
parent polls; the separate writer and other required probes still apply. No
watchdog/TCP result proves rollback. A piped core collector needs its own privacy
approval; LimitCORE=0 alone is insufficient. The 2026-12-01 systemd-coredump
approval covers only the disposable Podman lab VM, with explicit pattern checks
and verified metadata-only aborts; it does not approve any production target.
No real host unit or core setting
is changed by the lab. Unpinned WSL manager runs are development-only, and
ordinary SLES application CI does not qualify manager behavior.

## Controlled manual/systemd coordination evidence

The [step-by-step lifecycle lab guide](SYSTEMD-LIFECYCLE-LAB.md) explains the
controlled infrastructure and test sequence. Read [testing limitations](TESTING-LIMITATIONS.md)
for what ABI, process-crash, NFS and manager evidence can establish. These guides
do not replace production provisioning or authorize unsupported recovery.

[Increment 57](RUST-INCREMENT-57.md) exercises a disposable system service under
a real systemd 252 manager, with the mover/controllers inside pinned SLES 12 SP5
userspace and local state/payload. It is not an installation recipe or native
SLES-manager support declaration. Manual and managed operation share the same
configuration and state; both must preserve the guard and worker records.

In that historical `Type=simple` lab, active status was not application readiness. Confirm `/healthz` and
use the local `--status` controller for ownership/shutdown state. A second start
may report an occupied REST port before reaching the guard; this does not grant
permission to change state directories or remove guard files. The fixture also
uses a different listening port with identical state/storage paths to verify
explicit ownership refusal.

The fixture service runs as UID/GID 1000 without capabilities. That account can
use its local `--stop` controller, but `User=` does not grant systemctl authority;
unit control requires administrator-provisioned policy. Do not assume sudo or
publish those fixture-root commands as ordinary operator instructions.

Preserve `ShutdownIncomplete` and `OwnerUnavailable` outcomes. A stop request
returning success or a unit entering failed state is not confirmed worker exit.
The controlled test observed systemctl stop exit 0 while ExecStop returned 2
and the original mover remained alive; systemd MainPID was already 0. Read the
application status and confirm actual process exit. Keep
start/restart attempts bounded and retain the same state until old processes
actually exit. Manager group cleanup of a controlled local worker does not prove
cancellation of an uninterruptible NFS operation or settlement on the NAS.
Native SLES systemd/cgroups, actual account policy, reboot/persistent storage and
combined hard-NFS/systemd remain unqualified. Production NFS/deletion stay off.

## Historical private-only old-manager preflight

[Increment 58](RUST-INCREMENT-58.md) did not run the old-manager lifecycle matrix.
The private container exposes cgroup v2, and the available systemd-228 equivalent
cannot initialize its manager context there. Even unit verification stops before
parsing. Do not use the candidate v228 fixture unit as a production deployment
recipe: its directive names are present in the compiled inventory, but behavior
is unqualified. The exact SLES-maintenance RPM revision is also untested.

This does not change the working local service, its ownership guard or the
previous v252 fixture evidence. Production NFS/deletion remain disabled. Tests
stay container-only; an actual SLES installation is not needed to resolve the
engine/package prerequisites. No host cgroup configuration workaround is part
of that private-only preflight.

## Separately approved 228-equivalent lifecycle lab

The user explicitly approved broader bootstrap in the Podman VM for
[increment 59](RUST-INCREMENT-59.md). It retains a separate image/helpers and
driver switch, with a fresh controller-free hierarchy, nonce-owned subtree,
private manager/helper view and bounded verified cleanup. Read the actual case
results there; the historical failures above are not rewritten as passes.
The [lab guide](SYSTEMD-LIFECYCLE-LAB.md) explains each infrastructure/test step.

The manager is an official Leap 42.3 systemd 228 equivalent; the mover/workers/
controllers retain pinned SLES/glibc-2.22 userspace. It is not exact SLES RPM,
old-kernel, full host authorization, persistent deployment or hard-NFS/systemd
qualification. The minimal manager's unprivileged bus refusal does not prove an
administrator's eventual control policy. Follow [testing limitations](TESTING-LIMITATIONS.md)
for these and the scale, race-observation, NAS and power-loss boundaries.
Production NFS and source deletion remain disabled.

The increment-59 candidate-unit test found that systemd 228 can invoke global
`ExecStop=... --stop` after a contender fails the guard, stopping the legitimate
owner. The corrected 228 fixture omits that command and uses manager SIGTERM
for its own process group; the same-user controller is tested independently.
Do not copy the historical fixture unit into production. Keep unit authority,
application ownership and operator controller intent distinct.
The corrected ten-case 228-equivalent matrix passes in both profiles/build modes,
with eight armed races, 32 explicit competitor refusals and complete fixture
cleanup. In both incomplete-stop cases, systemctl returned 0 with MainPID 0
and Result=timeout while the original owner remained live; the independent
controller returned exit 2/ShutdownIncomplete. Preserve state and confirm
actual ownership/process status rather than using the manager's return alone.

## Selected systemd and actual hard-NFS evidence

[Increment 60](RUST-INCREMENT-60.md) passes four managed stop/death records in
debug/release with source/destination on separate controlled NFS exports and
local state. Read actual prompt-exit versus retained-worker outcomes; unit
status and local ownership are separate observations. The fixture inspects
every thread of the known old coordinator/worker before authorizing recovery.
Keep original configuration/database/epoch, receipts, source and partials.
Restore approved storage and confirm old exit; no delete-guard, force-unmount,
alternate-state or takeover remedy is provided. The [lab guide](SYSTEMD-LIFECYCLE-LAB.md)
section 12 documents setup, each test step and conservative teardown. Selected
passes do not close all hard-NFS/systemd, NAS settlement, account/deployment or
durability obligations in [testing limits](TESTING-LIMITATIONS.md). Production
NFS and source deletion remain disabled.

In both increment-60 coordinator-death records, the unit became failed/timeout
with MainPID 0 while its old worker remained D and local status reported
OwnerUnavailable/exit 2. No automatic replacement was observed in that bounded
window. The fixture restores storage, confirms old-thread exit, then explicitly
resets/starts the original unit. Do not assume Restart=on-failure guarantees
automatic recovery from an incomplete group stop; the shipping policy still
needs qualification. In the stop records, systemctl returned 0 despite the
retained live owner; the independent controller correctly returned exit 2.

## Restart after an incomplete managed stop

[Increment 61](RUST-INCREMENT-61.md) and
[lab section 13](SYSTEMD-LIFECYCLE-LAB.md) define the selected controlled test.
Read its actual result before assuming that an accepted systemd start request
launched a mover or that Restart=on-failure will recover automatically. A failed
unit, MainPID 0 or systemctl exit 0 does not prove old workers have exited.

1. Use the bounded `file-mover --status CONFIG.json` command under the mover's
   user account with its original configuration and local state. ShutdownIncomplete
   and OwnerUnavailable are unsuccessful states that preserve exclusion. A new
   unit start may be refused by the manager before the application guard runs;
   its acknowledgement and later job/journal result must be read separately.
2. Preserve the original database, ownership epoch, source custody, receipts and
   partials. Repeated starts, reset-failed, deleting a guard or using a different
   state directory cannot make a live old worker safe to replace. Do not adopt
   or kill an unknown orphan, force-unmount storage or change enrollment to bypass
   the refusal. The fixture's direct competing commands are tests, not a recovery
   workaround for operators.
3. Restore the approved storage path and confirm actual old-process/thread exit.
   Then inspect local ownership and manager state again. NoActiveOwner is local
   lifetime evidence, not proof that a delayed remote operation cannot still
   complete. Original scope/receipt checks and conservative uncertain-effect
   reconciliation remain required; an unsupported situation stays stopped/review.
4. If no replacement has started, use the administrator-approved systemd control
   procedure to clear failed state and start the original unit. The controlled
   lab uses explicit reset-failed/start after confirmation. User= in a service
   file does not grant the mover account systemctl authorization. A production
   unit/account policy still needs its own qualification.
5. Require readiness and original-job recovery, rather than a new PID alone.
   The recorder still retries only its identical ID/body until 202; it has no
   later delivery-monitoring duty. The lab checks original-state attempt-2
   commitment, retained source and the verified completion manifest.

See [testing limits](TESTING-LIMITATIONS.md) for finite outage/quiet-window,
manager-equivalent and shared-kernel boundaries. Production NFS and source
deletion remain disabled; this test procedure does not enable production use.

The actual increment-61 debug/release results require explicit recovery in the
observed windows. Each of the three systemd start requests per profile returns
0 and launches a contender, but it fails at the still-occupied listener with
AddrInUse before reaching the ownership guard. A transient Started message is
insufficient. Each sequence repeats the unit's stop timeout against surviving
group processes and settles failed/timeout in about 18.4–19.1 seconds under
the shortened fixture settings. Separate alternate-port and effect-command
probes confirm guard refusal. No further launch occurs in the measured quiet
windows; after restoration/confirmed old exit, status remains NoActiveOwner for
about 12 seconds before explicit reset-failed/start recovers the original job.
Do not assume the same times, rate-limit behavior or automatic recovery for a
different manager, unit, listener configuration, operation or outage duration.

## Starting while only the destination NFS mount is unavailable

The selected qualification in [increment 62](RUST-INCREMENT-62.md) distinguishes
source startup from early destination recovery. See
[the destination-startup lab](NFS-DESTINATION-STARTUP-LAB.md) for exact test steps
and its result report for actual outcomes. Production NFS remains disabled.

With a healthy approved source and original local state, source bootstrap and
enrollment can finish while the destination is unreachable. Health 200/Running
describes the ready control plane. It does not certify destination availability
or recording commitment. An empty mover can claim submitted source files and
return 202 while its supervised delivery worker waits on the destination.
The recorder can then reuse its original paths and has no later polling duty.
An identical claimed-job retry returns the original job; it cannot select a new
destination or create replacement state to bypass the pinned route.

An operator should distinguish a responsive control plane with a Claimed job
from actual completion. Consumers still require the validated completion manifest.
Use job/local status to diagnose pending delivery and stop/ownership state.
During shutdown, ShutdownIncomplete or OwnerUnavailable retains exclusion while
old workers survive. Restore approved storage and confirm old-thread exit before
original-state restart/reconciliation. A free local owner is not remote-settlement
proof; preserve database, custody, receipts and partials on uncertain outcomes.

The lab records local-file snapshots without opening SQLite for inspection.
Unlike source bootstrap blocked before store open, this path legitimately opens
SQLite and may accept or schedule a job, so unchanged WAL bytes are not its
safety criterion. Preserve database identity, actual job/custody evidence and the
existing recording instead. Read [testing limits](TESTING-LIMITATIONS.md) before
generalizing the small controlled fixture to a production NAS or another phase.

All eight selected increment-62 records pass. The four blocked coordinator-death
cases retain exclusion until restoration and confirmed old-thread exit. All four
short-stop cases exit promptly; no retained terminating-worker deadline branch
is observed. Empty cases recover attempt 1, populated cases attempt 2 with the
old partial unchanged. These outcomes preserve the existing acceptance/retry/
review policy and do not enable production NFS or source deletion.

## Interrupted publication and synchronization

A visible final payload or COMMITTED.json can precede SQLite Committed. During
an outage, preserve the original local database/epoch, claimed source, staging
aliases and producer-reused paths. Do not manually unlink staging or clear an
ownership refusal. Restore the configured storage and confirm old-worker exit
before restarting with the original configuration/state. Normal recovery checks
owned inode/content, reconciles aliases and completes synchronization/commitment;
foreign or changed evidence retains existing conservative review rules.

[Increment 63](RUST-INCREMENT-63.md) and [its lab](NFS-PUBLICATION-SYNC-LAB.md)
exercise twelve selected file/manifest cases, including blocked client unlinkat
and process crashes before sync. They do not establish RPC settlement or hardware
power-loss durability. Production NFS and source deletion remain disabled.

## Server completion with a lost reply

A failed or missing filesystem acknowledgment does not prove the server did
nothing. The server may already have removed an owned staging alias while the
mover still reports Claimed. Preserve original local state/epoch, claimed source,
final objects and producer-reused paths. Do not recreate staging or clear review.
Confirm actual old-worker exit and storage availability, then restart with the
original configuration/database; normal recovery verifies the owned inode/content
and completes synchronization/commitment under existing retry/review rules.
The recorder's responsibility still ends at confirmed custody/202.

[Increment 64](RUST-INCREMENT-64.md) tests selected NFSv4.1 REMOVE success replies
withheld/discarded plus explicit connection interruption. Read [the lab](NFS-LOST-REPLY-LAB.md)
for server/client proof, actual death outcomes and the initial discard-only timeout.
A timeout or a free local guard is not general remote-settlement evidence.
Production NFS and source deletion remain disabled.

[Increment 65](RUST-INCREMENT-65.md) qualifies four selected debug/release file/manifest LINK success-reply-loss cases after independent and repeated server-completion/withheld-success/pending-client controls. Recovery preserves original inode/content and attempt one. The loss model explicitly includes connection interruption; it does not qualify source-claim LINK, COMMIT/fsync reply loss, persistent-media/power/server recovery or old kernels. Production NFS and source deletion remain disabled.

[Increment 66](RUST-INCREMENT-66.md) qualifies four selected debug/release source-claim LINK/REMOVE success-reply-loss cases after independent and repeated source-server completion/withheld-success/pending-client controls. Initial/same-ID submissions remain retryable 503 with paths unreleased until original-state custody recovery confirms 202; only then does the producer reuse paths. Original claim inode/content, job ID, database/enrollment and attempt one survive delivery. Loss explicitly includes connection interruption; COMMIT/fsync, remaining claim/mount/security boundaries, server/media/power durability and old kernels remain unqualified. Production NFS and source deletion remain disabled.

[Increment 67](RUST-INCREMENT-67.md) correlates four actual debug/release claim/delivery synchronization traces with raw NFS traffic. Selected noac sync intervals have no observed outgoing RPC; separate buffered OS controls prove stable WRITE reply withholding/recovery, not COMMIT or mover sync-loss support. See [the reproducible sync lab](NFS-SYNC-LAB.md). No Rust/service/dependency policy changes; production NFS and source deletion remain disabled, and FR-03/05 remain open.

## NFS mount-profile planning

The [candidate contract](NFS-MOUNT-PROFILE.md) and [lab procedure](NFS-MOUNT-PROFILE-LAB.md)
explain SC-103-105 and the distinction between buffered NMP-41B and noac NMP-41N.
Do not change existing host mounts to fit the candidate. Increment 68's model
inputs differ from the service binding fields added in increment 69 below.
Production NFS/source deletion remain disabled. Preserve original state on scope
uncertainty; matching mount IDs/settings do not prove availability or continuity.

## Explicit profiles in NFS qualification bindings

Increment 69 replaces the earlier model-only limitation for supervised checks:
[nfs_mount](NFS-MOUNT-PROFILE.md#explicit-declaration-and-observations) is now a
strict per-endpoint binding field, required for NFS and forbidden for local.
This remains a controlled qualification capability; the production binary still
refuses NFS. Use the [extended lab procedure](NFS-MOUNT-PROFILE-LAB.md#supervised-rust-authorization-extension),
not a new host mount command. No production source cleanup is enabled.

Source scope mismatch withholds unproven 202 using recording_blocked; preserve
source paths/state and restore the approved scope before retry. A previously
confirmed 202 still permits producer path reuse. Destination scope refusal uses
existing review/resume behavior: restore the original scope, inspect job status
and use the current review epoch for an audited resume. Neither matching mount
pins nor a free local lock prove continuity or remote settlement. There is no
force-rebind or automatic upgrade for older NFS bindings/receipts.

## Guarded state inspection and backup (increment 112)

Stop the mover service before `--check-state` or `--backup-state`. Both refuse
active daemons and surviving workers and never reconnect to/adopt old processes.
Follow [the offline procedure](OFFLINE-STATE-BACKUP.md) for supported schemas,
new private local backup paths, incomplete-output handling and compatible restart.
These commands do not convert state; normal schema-11 startup still refuses.

## UUID producer runtime and supported upgrades

See [increment 118](RUST-INCREMENT-118.md) for actual qualification status. The
trusted loopback producer endpoint now uses this direct request (the source
must lie under the configured enrolled source root):

```json
{"generator_id":"recorder","recording_id":"11111111-2222-3333-4444-555555555555","source_directory":"/srv/recordings/current","files":["data.bin"]}
```

POST it as application/json to /api/v2/jobs. A supplied Idempotency-Key must
parse to that UUID; hex case is immaterial. Keep the UUID and immutable body
when a reply is lost. File-list permutation does not reassign the saved file
IDs. Do not change maps/names/source directory to retry the same UUID. The old
submission_id/source_path/object-files producer wire is no longer accepted.

A valid 202 has exactly job_id, recording_id, accepted:true and
source_paths_released:true. It permits source-path reuse for that submitted set;
it does not say delivery has completed. Errors have exactly recording_id (or
null), error, retryable, retry_after_seconds (or null), and
source_paths_released:false. A later error does not revoke a prior valid 202.
Confirmed missing files now return 409 source_file_missing during the retained
retry window; unknown/live-worker outcomes remain 503 handoff_pending. Existing
missing review/deadline reset and delivery retry procedures still apply.

Config check_expected_sizes defaults false. Off retains a supplied complete
expected_sizes_bytes map as immutable assertions but ignores size comparisons.
On requires that complete map with decimal-string u64 values, for example
{"data.bin":"3"}; numbers, nulls, partial maps and noncanonical strings refuse.
The current startup value applies after restart to unfinished UUID handoff,
using private claims for already claimed files. No per-job policy is saved.
Changing a map conflicts even while checking is off. Whole-set confirmed replay
keeps its 202 meaning after a setting change. Actual sizes/hashes remain verified
in both modes, and v2 manifests contain measured sizes, never expected sizes.

UUID destination directories use the canonical UUID; private source claim names
and job IDs remain numeric. UUID job status exposes details.recording_id; legacy
status retains details.submission_id. Existing operator sizes remain numeric.
New jobs publish manifest v2 with string sizes and request-identity binding.
Still-tracked legacy jobs keep their original numeric destination, receipts,
file indices, numeric v1 sizes and exact v1 bytes.

Before upgrading, finish every legacy job's source handoff with its compatible
qualified predecessor. Delivery need not already be complete. A new runtime
with any partially claimed/unhanded-off legacy job refuses before payload
bootstrap, leaving original state and source custody intact. For a previously
converted schema-12 legacy database, use the compatible predecessor schema-12
binary to finish handoff; do not downgrade schema or restore a stale snapshot.
Normal startup still refuses schema 11; the explicit verified offline migration
procedure remains separate. [The compatibility matrix](RUST-INCREMENT-118.md)
states exact supported boundaries; operational conversion/deployment are not
authorized by implementation or a main merge.

Once UUID rows exist, codec-only predecessor binaries refuse the whole state.
Do not mix binaries/worker protocols, delete locks/epochs or replace state to get
past a refusal. Guarded inspection/backup and committed-job offline clear support
validated mixed state. Clear removes all per-job linkage and leaves files. A
reused cleared UUID is fresh work with a greater job ID; retained UUID output
can cause a normal no-clobber delivery refusal. The mover never adopts, renames
to a suffix or overwrites that previous output.

TLS status reports `connections_in_flight` (0-6): producer capacity still owned
by queued/executing TLS jobs or their wire watchdogs. Closed wires can still
consume capacity until actual task destruction. This is a point-in-time capacity
observation, not proof that the service or its threads have stopped; use the
lifecycle status and instance exclusion for restart decisions.

Use the same executable version for the daemon and TLS control commands.
Increment 125 uses private TLS-control wire version 2 for this required field;
mixed-version TLS status/reload commands refuse before reload activation. The
lifecycle-control protocol and public REST contract are unchanged.

## Logging

Configurable daemon logging is implemented for qualification; local fmt/Clippy,
both SLES modes, the actual journal test and the 2% info-mode performance
comparison are still pending. See [LOGGING-DESIGN.md](LOGGING-DESIGN.md).

Omit `logging` (or set `enabled: false` / `level: "off"`) for exact legacy
stdout/stderr behavior: readiness remains on stdout, existing stderr messages
are unchanged, and no logging threads, queues, files or locks are created.

To enable, provision a dedicated local directory owned by the non-root service
UID and primary GID with mode 0700. It must be disjoint from state, source,
destination, credential/account and socket directories, including retained
payload roots. Do not use symlinks, bind aliases or NFS. Then set in config:

```json
"logging": {
  "enabled": true,
  "level": "info",
  "file": "/var/log/file-mover/service.log",
  "max_file_bytes": 67108864,
  "max_files": 16
}
```

Restart applies changes. Levels are off/error/warn/info/debug. Enabling needs a
file; no journal-only mode exists. Enabled events go to stderr with systemd
`<N>` priority prefixes and to the file. Readiness also retains its original
stdout line. Foreground commands/JSON and worker IPC are unchanged. Runtime
logging uses fixed event codes, numeric job/file context and the available
validated operation diagnostic (at most 240 printable ASCII characters), with
an optional numeric errno, for example `operation="payload_copy_write errno=28"`
and `errno=28`. Journal and file carry the same detail. Persistence errors use
safe typed categories; arbitrary error/config/credential text is excluded.
At warn/info/debug levels, periodic summaries report queue drops, limiter
contention, coalescing and limiter evictions independently for each sink. A `delivery_requires_reconciliation` code is a
diagnostic, not proof that a retry or deletion is safe; use job status.

File and lock modes are 0600. `max_files` includes the active file plus numbered
archives, defaulting to 16 × 64 MiB = 1 GiB. Rotation removes only validated
oldest managed archives; unknown files are preserved. No external logrotate is
needed or supported on this namespace. Open readers can retain unlinked file
storage; the named-file cap is not a physical quota or reserved space.

Shared disk is allowed. Logger errors/full queues never become delivery errors;
records can be dropped. A failed file sink is disabled until restart, with one
safe stderr warning attempt. Never repair permissions/names or delete unknown
files while the service is active. A bad sink can hide diagnostics; a shared
full filesystem can still fail real payload/state I/O. Logging is not an audit
receipt. The shutdown logging drain has one 250 ms total budget; it cannot
weaken custody-owning worker shutdown or release surviving workers early.

The candidate unit explicitly routes stderr to the journal and enables priority
prefix parsing. Confirm actual target journal PRIORITY values before deployment.
No production deployment, host provisioning or release is authorized here.

## Producer admission and retry hints

Producer submissions use one bounded admission scheduler: five waiting requests
plus one active request, with at most eight seconds waiting inside the existing
ten-second producer deadline. There is no mode switch or alternative
instant-refusal claim lane. A full queue refuses before admitting more work;
unstarted expired requests are retired. Both outcomes return producer
`503 service_busy`, `retryable: true`, JSON `retry_after_seconds: 1` and exactly
one matching `Retry-After: 1` header. These hints shipped with #132; the follow-up
adds runtime HTTP agreement coverage for the actual full/expired queue paths.

Once execution starts, an uncertain result is `503 handoff_pending`, not an
unstarted queue expiry; it has no promised completion time or one-second hint.
A 503 never releases source paths. Producers retain the original UUID/body and
follow the [quickstart retry timing](PRODUCER-QUICKSTART.md#4-retry-timing).
Back-pressure does not promise a successful place across retries. Operator
actions remain serialized on the writer; display reads use ReadStore and never
authorize effects. Native HTTPS retains separate producer/admin TLS budgets and
the private operator connection reservation.

### Candidate stop-timeout add-on (modern systemd)

The reviewed >=246 add-on selects `TimeoutStopFailureMode=terminate` in
`file-mover.service.d/99-file-mover-stop-timeout.conf`. The 228 common unit stays
unchanged. Use the bundle's target-manager staging and post-provision verifier
(OFFLINE-INSTALL.md); a later vendor/site assignment must cause refusal, not a
silent policy change. Installing that directive manually on 228 only produces
an unknown-setting warning and cannot provide the modern policy.

With KillMode=control-group and SendSIGKILL=no, a stop surviving the first
TimeoutStopSec enters FINAL_SIGTERM and another TimeoutStopSec interval. This
sends a second SIGTERM after a manager stop, or the first manager SIGTERM after
a notify-only stop. The app's original shutdown deadline never resets. If the
process survives both intervals, Result=timeout/failed does not schedule an
automatic restart; inspect the original process/worker epoch even if MainPID=0.
A manual start on modern is refused while leftovers remain; 228 may execute a
contender, which must be refused by InstanceGuard before effects. Never delete
state, kill workers or adopt the surviving epoch to force recovery.

This changes stop-timeout escalation only. Genuine watchdog expiry still uses
SIGABRT; LimitCORE=0 does not settle piped-collector privacy. Target core-policy
approval and non-WSL watchdog-crash qualification remain required. Manager
acceptance of the add-on is pending the pinned lab runs; no real-host activation
is authorized by these instructions.

## Validate configuration without starting the service

Run as the intended service account:

```sh
file-mover --check-config /absolute/path/config.json
```

Exit 0 means JSON and option validation passed; exit 1 reports a bounded
`file:line: message` error. It reads only the named configuration: it does not
open SQLite, acquire service ownership, load credentials, bind sockets, create
logs or start transfers. Paths may be absent and a configured port may already
be occupied. It does not certify paths, mounts, enrollment, credentials or state;
normal guarded startup still performs those checks. Use `--check-state` for the
separate existing-state inspection. See [scope and evidence](CONFIG-ONLY-PREFLIGHT.md).


### Pending claim allocations (R04-2)

`AllocationRecoveryRequired` preserves unresolved allocation evidence and refuses
startup before READY. Keep the original database, guards and every source/private
object; never delete a row, lock or apparently empty area to bypass it. Attached
claims use normal recovery. Protected pending reconciliation and the separately
approved operator acknowledgement command are later R04-4/R04-5 work, not shipped
repair commands in this slice. See [claim allocation limits](DURABLE-CLAIM-ALLOCATION.md).


### Pending allocation review (R04-4)

A structurally valid uncertain allocation now fences its job rather than the
whole daemon. Other jobs, status and established 202 replay continue. The review
diagnostic identifies the allocation/job/class/phase with a fixed safe reason;
clearing a diagnostic or retrying does not remove the underlying fence. Preserve
all state, original/held files, destination objects and unknown content. Do not
manually edit the journal or adopt/delete an object by its expected name.

With the service and its old workers stopped, the non-root service user can run
`file-mover --inspect-allocations CONFIG.json --after 0 --limit 32`. Follow
`next_after` until null. This guarded read-only metadata view performs no payload
filesystem inspection or recovery and excludes a running daemon. Full typed
validation still runs before any page is returned; corrupt/unsupported state
continues to refuse startup. See [R04-4](DURABLE-ALLOCATION-RECOVERY.md) for the
recovery table, exact limits and pending qualification. Operator-acknowledged
retirement is R04-5, not an implemented command here.


P1 pending chain batches are displayed as one Chain entry with complete members
and a last-allocation cursor. A limit counts groups, not child rows; never invent
a cursor within a batch. Prepared chain names, even our own partially created
children, remain unowned evidence and fence that job as a unit. This view does
not adopt them or grant retry permission. A refused fully synced attach can retain
positive Receipted rows without normal copy/manifest authority. Retiring metadata
proofs do not require the original producer leaf to remain present, but still
require the original directory/root/namespace authority and reliable local
absence of the receipted area. Preserve present or renamed areas for R04-5.
