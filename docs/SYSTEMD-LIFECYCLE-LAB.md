# Systemd lifecycle lab: infrastructure and test procedure

This is the repeatable controlled-container procedure, not a production install
guide. Read [testing limitations](TESTING-LIMITATIONS.md) before interpreting a
pass. Results, exact run IDs and failures belong in
[increment 59](RUST-INCREMENT-59.md); the earlier private-only 228 preflight in
[58](RUST-INCREMENT-58.md) remains blocked historical evidence.

## 1. Understand the environment

The reference environment is Windows invoking a rootful Podman connection into
its WSL2 Linux VM. Rust builds execute in the pinned Linux builder, not directly
on Windows or under `/mnt/c`. Exact tests execute in pinned SLES 12 SP5 userspace.
The systemd lab uses a separate container with local disposable payload/state.
It mounts no NFS share, publishes no port and has no external network access.

The 228 manager comes from the official, digest-pinned Leap 42.3 image. Its RPM
is a **228 equivalent**, not a SLES-maintained RPM revision. The mover, its workers
and local controllers execute under `RootDirectory=/sles` or equivalent chroot
in the unchanged pinned SLES 12 SP5 root, with glibc 2.22. A real SLES installation
is not required. The `container=docker` environment value is only a compatibility
hint recognized by v228; the actual engine is Podman.

```mermaid
flowchart TB
    K[Podman VM / shared WSL2 kernel] --> B[Approved temporary host-cgroup bootstrap]
    B --> H[Fresh controller-free name=systemd hierarchy]
    H --> O[UUID-owned fixture child]
    O --> C[Private cgroup namespace and subtree view]
    C --> M[Leap systemd 228 manager / PID 1]
    C --> A[Manual launch and controller helpers]
    M --> S[SLES service root / UID and GID 1000 / glibc 2.22]
    A --> S
    S --> W[Supervised worker processes]
    S --- D[Same local configuration / SQLite / ownership state]
```

This bootstrap temporarily reaches shared VM cgroup state. The user explicitly
approved that broader boundary on 2026-10-18. Do not infer authorization for other
machines, existing hierarchies or unrelated processes. The ordinary 252 fixture
and private-only 228 preflight do not need this broader path.

## 2. Check prerequisites and the checkout

Use Python 3.11 or newer, Git, a working rootful Podman VM/connection, enough free
space for the pinned images and Rust caches, and the feature-branch checkout.
From the repository root in PowerShell:

```powershell
git branch --show-current
git status --short
python --version
podman machine list
podman system connection list
$env:CONTAINER_CONNECTION = 'podman-machine-default-root'
podman info --format '{{.Host.CgroupVersion}}'
podman ps -a
```

The branch is `feature/rust-transfer-coordinator`. Preserve unrelated local work.
If the existing `podman-machine-default` is stopped, start it with
`podman machine start podman-machine-default`, then repeat `podman info` and
the inventory. Use the already configured rootful connection; do not change
VM boot/controller configuration or replace the VM during a run.
The reference VM uses cgroup v2. Do not switch its boot/controller configuration
to make this test pass. Do not stop unrelated containers. Only one approved 228
fixture can own the legacy `name=systemd` hierarchy at a time.

## 3. Build and test the exact Rust inputs

Run both mandatory gates, checking each exit status. The gates print their new
output directories; retain those paths. They may run concurrently as separate
processes, but let their owned containers clean up before running the legacy lab.

```powershell
python scripts/check-rust-sles.py
if ($LASTEXITCODE -ne 0) { throw 'Production SLES gate failed' }
python scripts/check-rust-sles.py --qualification
if ($LASTEXITCODE -ne 0) { throw 'Qualification SLES gate failed' }
```

Each gate formats/lints, checks the locked package/feature graph, builds GNU/glibc
2.22 debug/release artifacts with cargo-zigbuild, audits every ELF and executes
the exact tests in pinned SLES userspace. Loader/library/symbol negative controls
must also pass. A host-only Cargo test is insufficient.

Set variables to the directories printed by your runs, not someone else's IDs:

```powershell
$ProductionGate = 'rust/validation/<production-run-id>'
$QualificationGate = 'rust/validation/<qualification-run-id>-nfs-qualification'
```

The lifecycle driver refuses a failed gate or changed Rust inventory and checks
all four copied service hashes. Reusing an older gate is allowed only for exact
unchanged Rust bytes, followed by fresh-gate artifact comparison in the increment
audit. Do not rebuild a service outside the mandatory gate.

## 4. Build the two fixture image layers

Use the same Podman connection as the runner. Initial image acquisition needs
network access; runtime containers do not. The base recipe uses pinned SLES and
Leap digests and does not register a SUSE subscription or install production deps.

```powershell
podman build -t localhost/background-file-mover-systemd228 -f scripts/systemd/Containerfile.228 scripts/systemd
if ($LASTEXITCODE -ne 0) { throw '228 base build failed' }
podman build -t localhost/background-file-mover-systemd228-approved -f scripts/systemd/Containerfile.228-approved scripts/systemd
if ($LASTEXITCODE -ne 0) { throw 'Approved bootstrap image build failed' }
podman image inspect localhost/background-file-mover-systemd228-approved --format '{{.Id}}'
```

The approved layer adds the bootstrap/entry/empty-cgroup cleanup helpers and
explicitly provisions the mover primary group as GID 1000. Leap's default
`useradd` chooses `users` (GID 100); a missing `mover` group caused the retained
GROUP/216 setup failure. The driver checks UID/GID before testing the unit.
It deliberately has a different tag from the private-only preflight image. Do
not directly start that image: the driver supplies its owner nonce and cleanup.
Keep image IDs, package inventories and driver hashes with the evidence.

## 5. Run the approved matrix

```powershell
python scripts/check-systemd-boundaries.py $ProductionGate --qualification-gate $QualificationGate --manager 228 --allow-host-cgroup-bootstrap
if ($LASTEXITCODE -ne 0) { throw '228 lifecycle qualification did not pass; inspect its report' }
```

`--manager 228` without the explicit bootstrap switch refuses before starting a
container. The switch acknowledges the broader operation; it is not a substitute
for actual operator authorization. The default manager profile remains 252.

The driver creates one disposable privileged container with private mount/PID/
network namespaces, no host volumes, no network and initial host cgroup-namespace
access. It passes a new hexadecimal owner nonce to the bootstrap.

## 6. Verify the bootstrap before accepting test results

The scripts and driver perform these checks, in order:

1. Read host-namespace cgroup membership and refuse any existing `name=systemd`
   hierarchy before creating a fixture. The bootstrap rechecks after making
   mounts private. Never attach to an unknown hierarchy or change an existing
   controller assignment.
2. Mount a new controller-free named hierarchy in the container's private mount
   namespace; create `file-mover-owned-<nonce>` and move only the bootstrap PID.
   Emit the nonce-bound creation attestation to the captured boot log; cleanup
   requires it before attaching to this run's hierarchy.
3. Unshare the cgroup namespace. Mount tmpfs at the container's cgroup root and
   the namespace-rooted v1 view at its `systemd` child. Unmount the inherited
   global-root view before starting systemd.
4. Require different outer/inner namespace IDs, matching manager/helper inner
   IDs, v1 filesystem magic `27e0eb` and absence of the outer owned-child path in
   the private root view. Helpers refuse incomplete/wrong mounts and namespaces.
5. For each later exec, move only that helper's own PID into the fixture root,
   join the manager's cgroup namespace, then drop identity/chroot as appropriate.
6. Require a responding manager bus, actual manager/version/package/glibc records,
   the pinned SLES OS/libc, correct artifact hashes and shared PID namespace.

PID 1 existing is insufficient. The blocked private-only v2 preflight demonstrated
that a process named systemd can remain alive without a functioning manager bus.

## 7. Follow the baseline sequence

Repeat this sequence for production/qualification artifacts in debug/release:

1. Initialize private local roots, configuration, SQLite and source enrollment.
   The nested input is 2 MiB plus 17 bytes; retain expected SHA-256 and identities.
2. Install the candidate v228 unit and require its actual verifier to accept it
   without unknown directives. Use Service.StartLimitInterval/StartLimitBurst.
3. Start the unit and confirm application `/healthz` separately from Type=simple
   active state. Check UID/GID 1000, zero capabilities, NoNewPrivs and mapped libc
   2.22; record foreign-UID CLI and unprivileged unit-control refusal.
4. Submit the job, require 202/path release, reuse the original producer path and
   verify committed destination/manifest hashes with retained private source.
5. Require competing manual effect commands and a second unit to refuse. A
   same-port start may fail at bind; an alternate-port config changes only bind
   and must still refuse on the same state/storage guard.
6. Stop via the mover's same-user local controller. Start manually, attempt unit
   starts and require bounded restart refusal while the original epoch stays held.
7. Arm both launchers before releasing each of two start races. Different ports
   avoid masking guard behavior. Require exactly one live owner and guard refusal
   by the loser, then confirmed exit before the next round. This does not test
   fairness or every scheduling interleaving.
8. Confirm the loaded default budget is 60, perform clean stop, require
   NoActiveOwner and a successful same-state manual restart/stop.

The minimal 228 image has a responding root/private manager bus but no full
system D-Bus/polkit installation. An unprivileged `systemctl` refusal there may
be a missing/inaccessible bus, not a tested administrator authorization rule.
Record its actual diagnostic. `User=mover` changes the service identity; it
does not grant that account permission to manage system services. Actual
administrator-provisioned start/stop policy remains unqualified.

## 8. Follow the qualification-only fault cases

Repeat each in debug/release; no production qualification controls are enabled:

| Case | Controlled trigger | Required result |
|---|---|---|
| Incomplete stop | Pause local drain, loaded application wait 2, fixture manager timeout 8 | Application ShutdownIncomplete/exit 2 and same live epoch; competing starts refuse. Record actual manager reply separately. Release pause, confirm exit, then deliver normally. |
| Manual orphan | Pause copy after 1 MiB, SIGSTOP its worker, kill manual coordinator | OwnerUnavailable and retained exclusion; bounded managed start refusals. Release/CONT worker, confirm actual exit, recover attempt 2 from original state. |
| Managed crash | Pause/SIGSTOP managed copy worker and kill only the unit's main PID | Observe old main/worker exited when first observing replacement; confirm application readiness and original-state attempt-2 recovery. Polling cannot prove absence of arbitrarily short overlap. |

Fault recovery must preserve original database/source inodes, enrollment receipt,
retained old partial allocation/content and producer-reused paths. Every record
must validate manifest/hash, stable roots, retained source and cleanup false.
These local pauses are not hard-NFS blocking or proof of NAS RPC cancellation.

The legacy unit deliberately omits the global `ExecStop=... --stop` controller.
The retained failure shows that 228 can run it after a contender fails the
ownership guard, stopping the legitimate owner in another unit or a manual
start. Use normal manager SIGTERM/control-group behavior to target only the
unit's own processes. The default 252 fixture is historical comparison evidence;
neither candidate is a production installation recipe.

During the legacy incomplete-stop case, start the manager stop job, then invoke
the same-user `--stop` controller independently. Require exit 2 within five
seconds, retain stdout/stderr/timing, and match its exact owner-epoch snapshot
against the later independent live status. The manager's separate reply/deadline
still has its own checks. A generic manager timeout cannot substitute for the
application result. The modern path retains its exact structured journal check.

Each legacy fixture unit also sets a unique `SyslogIdentifier` equal to its unit
name. The legacy journal query combines `_SYSTEMD_UNIT`, manager `UNIT` and
that explicit identifier. This keeps short-lived refusal diagnostics attributable
without reducing the required one-to-two guard-refusal count or losing the
manager's start-limit messages. The identifier is a fixture logging aid, not an
authentication mechanism or a change to the mover's ownership protocol.

## 9. Inspect evidence and failures

Each run prints `rust/validation/systemd-<timestamp>-<nonce>`. Keep `report.json`,
generated units/configs, per-process logs and journals. Check:

- Overall status, exactly ten case records and each actual `passed` value.
- Exact manager profile, scope, image/packages/kernel, cgroup namespace/mount
  evidence and four artifact hashes. Keep the SLES-maintenance-RPM limitation.
- Identity, original-state/hash/manifest evidence and final local ownership.
- Manager stop replies separately from application shutdown results. MainPID 0,
  a successful stop job, free raw lock or expired timer cannot prove old-worker
  exit or settled remote I/O.
- Cleanup errors and post-cleanup cgroup observation. An overall failure or a
  NOT_RUN record is never a qualified scenario, even if some cases passed.

Preserve failed reports separately when fixing a fixture or service defect.
Never rewrite historical failure/preflight JSON to say PASSED. A compiled
directive inventory only proves section/key availability; it is not a parser or
lifecycle pass. Publish actual run IDs/results in the increment report/catalog.

## 10. Verify cleanup

The runner releases local pauses and stops only fixture processes/units. It
captures journals and the bootstrap creation attestation, removes its owned
container, then uses the matching attested nonce to
remove only empty owned cgroup descendants with bounded `rmdir` attempts. It
does not signal/migrate unrelated processes or delete a populated cgroup. Empty
directories and kernel hierarchy lifetime need separate checks: removing the
container alone may leave cgroup references behind.
Without that creation attestation or the matching owned directory, do not
attempt empty-root teardown. A pre-existing hierarchy refusal is not permission
to clean up someone else's hierarchy.

The runner also retries empty-root mount/unmount within a bounded window and
requires the legacy hierarchy to disappear from a subsequent host-namespace
probe. In this VM, removing the child directories and waiting for all Rust-gate
containers to exit still left the empty hierarchy visible; another verified
empty-root mount/unmount released it. The upstream kernel's
[cgroup teardown path](https://github.com/torvalds/linux/blob/v6.18/kernel/cgroup/cgroup.c)
checks its child list at final unmount. Asynchronous child removal is the likely
explanation, not a proven trace of the reference lifetime in this VM.

```powershell
podman ps -a
podman volume ls
podman network ls
```

Compare against your initial inventory; do not remove other workloads. Retained
Rust cache volumes and fixture images are intentional. The report's cleanup must
also account for the temporary hierarchy. If ownership or cleanup is uncertain,
stop the lab and investigate the recorded nonce/paths; do not delete arbitrary
state, attach to an unknown hierarchy or reset VM controllers to hide the issue.

## 11. Understand what passing means

Use [the limitations matrix](TESTING-LIMITATIONS.md). This lab targets local
single-host lifecycle interactions with a selected manager equivalent. It does
not enable production NFS/deletion, qualify exact SLES RPM patches or the old
SLES kernel, or replace combined hard-NFS/systemd, packaging, account policy,
durability and release-candidate qualification.

## 12. Run selected combined hard-NFS/systemd cases

[Increment 60](RUST-INCREMENT-60.md) defines four additional qualification-only
records, separate from the ten local baseline records above. Use the same two
passing gates and approved manager image. Keep production NFS/deletion disabled.

1. Check the retained NFS server image and VM modules before starting the lab:

   ```powershell
   podman image inspect localhost/background-file-mover-e2-nfs --format '{{.Id}}'
   wsl -d podman-machine-default -u root -- ls -d /sys/module/nfs /sys/module/nfsd
   ```

   The reference cached image is recorded in [the NFS fixture guide](NFS-TEST-FIXTURE.md).
   If the image is absent, build only that retained fixture recipe with
   `podman build -t localhost/background-file-mover-e2-nfs -f experiments/e2-rustix/Nfs.Containerfile experiments/e2-rustix`.
   Package resolution may change on rebuild; the driver records actual image
   identity/packages. Do not automatically rerun E2 or start E6. Missing kernel
   modules need approved VM-only setup; never change a production/NAS machine.

2. Let the gate containers finish cleanup, then run:

   ```powershell
   python scripts/check-systemd-boundaries.py $ProductionGate --qualification-gate $QualificationGate --manager 228 --allow-host-cgroup-bootstrap --nfs
   if ($LASTEXITCODE -ne 0) { throw 'Combined NFS/systemd qualification failed; inspect the report and retained resources' }
   ```

3. The driver creates an owned internal network, disposable server volume and
   controlled kernel-NFS server without published ports. The manager joins that
   network; the application still binds loopback. The server provides two bounded
   128 MiB/4096-inode tmpfs exports, mounted separately inside the SLES root with
   `vers=4.1,proto=tcp,port=2049,hard,timeo=10,retrans=1,noac`. Verify distinct
   server/client devices and mount IDs, actual NFS magic, and cross-export hard-link
   refusal. State/SQLite stays local. These fixture export permissions are not
   production provisioning instructions.

4. For each profile, initialize private roots/markers, start the managed service,
   submit the nested 2 MiB plus 17 byte input, require 202, reuse the producer path
   and pause after the first 1 MiB copied. Capture original source/database/
   enrollment/partial evidence. Stop only the owned server's NFSD threads and
   release the pause. Require an actual D-state worker and capture its wait
   channel and unit cgroup. A local pause or SIGSTOP cannot substitute for D.

5. In the managed-stop case, submit the unit stop and independently invoke the
   same-user controller. Keep application wait 2 and fixture manager timeout 8.
   Record actual controller/manager replies and local status. Prompt exit and
   retained ShutdownIncomplete are distinct results. A surviving worker must
   retain the original ownership epoch and refuse competitors; a free local
   owner requires confirmed old main/worker exit.

6. In the coordinator-death case, kill only the managed main PID. Observe bounded
   manager restart behavior and local ownership during the outage. A changed
   authorized epoch requires old main/worker exit; a rejected start process is
   distinct from an authorized replacement. Preserve unready/Starting outcomes
   as actual observations, not successful delivery. Sampling is not proof of
   absence of arbitrarily brief overlap or remote RPC settlement.

7. Restore the server before recovery or cleanup. Require original-state attempt-2
   recovery with preserved database/source inodes, enrollment, old partial
   allocation/content and producer-reused paths. Validate destination bytes,
   manifest/hash, stable roots, retained source, cleanup false and NoActiveOwner.

   The recorded increment-60 death cases retain D workers with failed/timeout
   units and MainPID 0 throughout five observations; no automatic replacement
   is observed. Recovery explicitly starts the original unit after old exit.
   This is not evidence of automatic recovery after an incomplete group stop or
   indefinite no-restart-storm behavior. The stop cases return manager exit 0
   while the independent application controller reports ShutdownIncomplete/2.

8. Restore NFSD, release controlled pauses and confirm managed users exit. Unmount
   both client shares normally before removing the client, server, volume and
   network; then perform nonce-owned legacy-hierarchy cleanup and an independent
   absence probe. On unconfirmed unmount/teardown, fail and retain resources
   identified in the report. Do not force-unmount, reset controllers or remove an
   unavailable server to conceal a failure. Compare final inventory as in step 10.

Read the actual results in increment 60 and [testing limitations](TESTING-LIMITATIONS.md).
Two exports on one modern kernel/server do not qualify independent NAS failures,
every operation, exact in-flight RPCs, power loss, native old kernels or full
production shutdown/restart policy.

## 13. Qualify restart after incomplete managed stop

[Increment 61](RUST-INCREMENT-61.md) declares two qualification-only records,
debug/release. This is separate from the four stop/death records in section 12;
the default command retains that older matrix. Use the same approved bootstrap,
cached manager/NFS images, existing VM NFS modules and pinned SLES root. Let both
fresh mandatory gates finish cleanup before creating this fixture.

1. Complete infrastructure preflight and the two SLES gates above. Run:

   ```powershell
   python scripts/check-systemd-boundaries.py $ProductionGate --qualification-gate $QualificationGate --manager 228 --allow-host-cgroup-bootstrap --nfs --nfs-suite restart
   if ($LASTEXITCODE -ne 0) { throw 'Incomplete-stop restart qualification failed; inspect evidence and retained resources' }
   ```

2. The driver creates only the owned internal network/server/volume, two distinct
   hard-mounted tmpfs exports and local state described in section 12. It starts
   a qualification service using the existing fixture unit with on-failure restart,
   one-second restart delay, two starts per ten-second rate window, loaded
   application wait 2 and manager stop timeout 8. These are disposable test values,
   not a production installation recommendation or a change to the default 60.

3. Submit and release the recording, preserve source/database/enrollment/partial
   evidence and reuse the producer path. Stop owned NFSD threads, release the
   mid-copy pause and require actual D-state blocking. Stop the managed unit and
   independently run the application controller; require a genuinely retained
   ShutdownIncomplete owner, not a prompt-exit substitute.

4. Make exactly three spaced explicit unit start requests without reset-failed
   while old threads survive. For each, retain request output, local status,
   old-thread states, original epoch, manager properties/jobs and unit journal.
   Distinguish manager-level refusal from an application guard refusal after a
   contender is launched. Probe direct service/initialize/transfer competitors.
   No replacement may acquire ownership before confirmed old-thread exit.

5. Keep storage unavailable for at least 90 seconds after incomplete stop and
   observe a quiet window of at least 20 seconds after the last settled request.
   Each request has a 30-second settling bound. Fail on ongoing activation/refusal
   growth in the quiet window or more than six application guard refusals from
   the three requested sequences, more than seven unit starts including the
   initial owner, or more than six scheduled restarts. Record actual counts and
   durations; this finite test does not promise indefinite suppression of restart loops.

6. Restore only the owned server, confirm every known old thread exited, then
   observe manager/local state for at least ten seconds before an explicit
   recovery request. Record automatic replacement if it actually occurs; otherwise
   explicitly reset the failed original unit and start it. Require attempt-2
   original-state recovery, preserved source/database/enrollment/partial and reused
   producer path, validated manifest/hashes, retained source, cleanup false and
   final NoActiveOwner. No state deletion, alternate-state bypass, orphan adoption
   or takeover is part of recovery.

7. Follow section 12's restoration-first, normal-unmount-first teardown, then
   nonce-owned cgroup cleanup and independent inventory/hierarchy absence checks.
   Retain resources and fail on uncertain teardown. Preserve raw passing/failing
   evidence and exact driver/artifact hashes. Read increment 61's actual results
   and [testing limits](TESTING-LIMITATIONS.md) before generalizing the outcome.

The recorded increment-61 run passes both records. All three start requests per
profile return 0 and launch a short-lived contender; each fails with AddrInUse
at the old coordinator's occupied listener, before reaching the ownership guard.
Each sequence settles to failed/timeout in approximately 18.4–19.1 seconds with
the fixture timeout 8. The unit journal has four starts including the original
owner, three bind failures and no scheduled automatic restart per profile.
The separate alternate-port and effect-command probes reach the guard; do not
describe the managed bind failures as guard or manager pre-launch refusals.

Outages after incomplete stop last 91.953/92.062 seconds, with final quiet windows
25.547/25.328 seconds. After restoration and confirmed old-thread exit, every
snapshot is NoActiveOwner during 12.344/12.672 seconds of observation. Explicit
reset-failed/start then recovers the original recording. This finite result does
not promise automatic recovery, qualify a saturated rate limiter, or test managed
startup after a changed/free listener; keep remaining shipping policy open.

## 14. Notify/watchdog/restart candidate acceptance (PR 3; results pending)

This is a new suite, not a rewrite of the historical sections above. The common
candidate in `scripts/bundle/file-mover.service.in` now configures Type=notify,
NotifyAccess=main, watchdog 120 s, restart-on-failure/5 s, three starts per 300 s
using the old **[Service]** spellings, unlimited startup time, LimitCORE=0 and
the existing no-final-SIGKILL/control-group policy. **It is not qualified for
installation or activation until this acceptance is executed and reviewed.**
No installer enables it. All FR gates, vendor-host/deployment and production-NFS
limits remain open. Ordinary SLES application CI does not test manager behavior.

Run only on the already-authorized local WSL/Podman VM. The 228 profile uses the
unchanged 2026-10-18 nonce-owned cgroup bootstrap from sections 1–6; there is no
new permission to migrate VM processes, change a host unit, install/enable a real
service, or change a host sysctl. The modern profile uses a private cgroup
namespace, never the 228 host bootstrap. `/proc/sys` is bound read-only in both
new-suite containers to prevent manager boot helpers changing global VM values.
The real manager notify socket is bind-mounted only into its disposable SLES
RootDirectory; nothing borrows a real host manager's socket.

Prerequisites: use the existing cached approved 228 images/helpers and two
**PASSED**, exact-source production and nfs-qualification gate directories. The
runner validates all source bytes, pins and each debug/release executable hash;
it does not compile Rust or download/rebuild application artifacts. Run gates
sequentially before this lab. Do not run another legacy-hierarchy lab alongside
it. Without an explicit collector approval flag, a piped `core_pattern` still
fails preflight: LimitCORE=0 alone cannot enforce collector privacy. **User
approval 2026-12-01 applies only to the disposable rootful Podman lab VM**
`podman-machine-default`, not any real host or production target. The flag
`--approved-lab-core-collector SD-LAB-CORE-20261201:d986da7b6851d553d00b7235a5b0215b1859be7af5cb62bb0b567ebd084be8f9` is bound to decision `SD-LAB-CORE-20261201` and the SHA-256 of the **entire exact
pattern**, not an executable-prefix allowance. Any changed byte (including
argument order or whitespace), other collector or missing/changed token refuses. No core_pattern or other sysctl is modified.

Run the controller from **Windows Python 3.9+ / PowerShell**, in the Windows
repository checkout that owns the `podman-machine-default-root` connection.
Ubuntu WSL's separate Podman client may have no such connection; do not run the
controller there or copy connection/SSH configuration to make it work. Set the
paths to fresh PASSED gate directories accessible to Windows Python (a local
drive or accessible WSL share); quote paths containing spaces:

```powershell
$ProductionGate = 'D:\GIT\GIT-GitHub\joey-huckabee\background-file-mover\rust\validation\REPLACE_WITH_PASSED_PRODUCTION_GATE'
$QualificationGate = 'D:\GIT\GIT-GitHub\joey-huckabee\background-file-mover\rust\validation\REPLACE_WITH_PASSED_QUALIFICATION_GATE'
$CoreApproval = 'SD-LAB-CORE-20261201:d986da7b6851d553d00b7235a5b0215b1859be7af5cb62bb0b567ebd084be8f9'
```

One command for the pinned **228** manager:

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --approved-lab-core-collector "$CoreApproval"
```

One command for the **modern** manager (first construction of its test fixture):

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --build-modern-fixture --vm-read wsl --approved-lab-core-collector "$CoreApproval"
```

`--vm-read auto` is the default: `wsl` on Windows (`os.name == "nt"`), `ssh`
elsewhere. The explicit `wsl` above runs only fixed read-only queries using
`wsl.exe -d podman-machine-default -u root --exec env ... <query>`. It does
not consult or change the user's SSH configuration/ACLs. Explicit `--vm-read ssh`
retains the previous `podman machine ssh ... sudo -n env ...` transport on hosts
where that works. Neither choice changes the allowed VM, Podman connection,
collector approval or commands. The report records the transport, VM boot/kernel
identity and complete read-only coredump-query argv. No automatic fallback hides
a failed query. The allowlist rejects shells, writes and coredump extraction.

The controller launches native `podman`/`wsl.exe` with argument lists, without a
Windows shell. Host paths (including drive letters and spaces) are local `Path`
objects passed as single arguments to Windows Podman; all `/sles`, `/tmp`, shell
and Unix socket paths are remote paths inside the disposable Linux containers.
Generated unit snapshots are UTF-8/LF bytes. Binary stdin (including synthetic
password JSON and HTTP) is passed unchanged with `podman exec --interactive`;
PowerShell redirection/pipelines are not used for those bytes. The source check
remains byte-exact: `.gitattributes` requires LF in Rust text; if a checkout has
changed CRLF bytes the gate is refused, never normalized into a false match.
`python` is the Windows command; `python3` is needed only on controllers where
that is their installed interpreter name. The modern image's `/bin/sh` build
steps execute in Linux, not PowerShell.

Before its first ordinary Podman call, **both the run and cleanup/retirement
modes** perform one read-only connection warm-up:
`podman --connection <connection> info --format {{.Host.Arch}}`, with a separate
**180-second** budget. The report/new cleanup ledger records
`connection_warmup` command, status, return code, architecture and duration,
including failure/timeout duration. Failure stops before container operations.
The coordinator measured the initial cold Windows call at 59.9 s, then 0.5 s for
both DEVNULL and inherited-stdin calls; this is a cold-connection allowance,
not an stdin latency claim. **Normal raw()/cleanup_raw() defaults remain 45 s**
and all pre-existing explicit call budgets stay unchanged. Non-interactive
raw/cleanup_raw/popen commands use stdin=DEVNULL; the separate binary
stdin_exec path still forwards fixture JSON/HTTP bytes unchanged. No service,
API or watchdog deadline changes, and no new command-line option is needed.

Portable checks can run on Windows without a VM:

```powershell
python -m unittest discover -s scripts -p test_systemd_acceptance.py
```

Omit `--build-modern-fixture` on subsequent runs to reuse the frozen image. This
flag builds **only a manager test image**, may download official RPMs/image
layers, and never compiles Rust. Allow roughly 60–120 minutes per complete matrix
and substantial temporary disk space for four 10K256 databases and retained
pre-clear/final copies. It is finite but is not a 60-second CI test. Nothing is
run in the cloud worker. Keep every failed/interrupted report; do not relabel it.

### First-run harness corrections (2026-12-01; Python/docs only)

The first local runs at `4c4f32b` failed and remain failed evidence:
228 `systemd-20261201T041541Z-8c617cd3` and modern
`systemd-20261201T041825Z-b23a0c4f`. Neither is qualification. The core policy
was recorded correctly. These corrections leave Rust unchanged; the PASSED
production `20261201T025510Z-0e73e6d3` and qualification
`20261201T032601Z-3d21ebd9-nfs-qualification` packs remain reusable.

The common **candidate remains WatchdogSec=120**. Critical/boundary crash cases
explicitly install **8 seconds**, recorded as a fixture override. On 228,
WatchdogUSec reflects the configured value; the observed 8s, raw start-limit
300000000 microseconds, zero unlimited startup timeout and capability mask `0`
are covered by a portable regression. Modern systemd's exported WatchdogUSec
uses its saved runtime watchdog: initially infinity, then the value saved on
start (or an explicitly overridden runtime value). Thus infinity before first
start is expected, not proof that WatchdogSec was ignored. Source references:
[v262 getter](https://github.com/systemd/systemd/blob/v262/src/core/service.h),
[initialization/start snapshot](https://github.com/systemd/systemd/blob/v262/src/core/service.c),
[configuration setter](https://github.com/systemd/systemd/blob/v262/src/core/load-fragment-gperf.gperf.in).

Install now verifies the actual unit bytes and exact WatchdogSec setting, keeps
the raw inactive/failed properties, and defers only the modern **runtime**
watchdog comparison. Every observed active/running snapshot must match the
exact case value (120, 8, or disabled 0), plus the remaining policy. Infinity or
a wrong finite value at Running fails. Empty modern CapabilityBoundingSet and
228's `0` both mean no capabilities and are checked per profile; actual process
CapInh/CapPrm/CapEff must independently be zero. Canonical comparison units are
never started and do not count as runtime watchdog evidence.

228 may unload a stopped failed unit; reset-failed is now best effort and its
return/output is recorded. Accepted notify receipts still require exactly the
same counts, PID, order and STATUS. The harness allows up to five seconds for
journal visibility, then fails with the action cursor, PID, target-unit journal
and manager PID-1 journal. This handles capture lag; it does **not** declare the
first run's missing error STOPPING explained or passed. The accepted 228 debug
wording matches the parser ([v228 service.c](https://github.com/systemd/systemd/blob/v228/src/core/service.c)).
The original stop-restart and watchdog-recovery tracebacks/journals are still
needed to attribute those particular failures.

The original 228 journal has since confirmed one correct failure STOPPING from
PID510 before exit1. This proves notification delivery for that invocation;
the original action-query absence is a capture/assertion problem, not missing
service notification. Exact action checks remain unchanged.

The full watchdog traceback identifies a **missed transient state**, not an
effective-property failure: while waiting for Result=watchdog, the harness saw
replacement PID981 active/running with Result=success and exit status0. The
replacement sent regular heartbeats. The claim/copy fault had already led to
restart before the polling check caught the old invocation's five-second
auto-restart state. Waiting longer for that reset property cannot recover it.

Both watchdog paths now require durable, action/PID-scoped manager journal
records: the exact configured watchdog timeout, main exit with signal6, failed
result watchdog, then the auto-restart transition. Main-process fork records
delimit invocations, so a later PID's failure cannot satisfy the old PID's
check. Raw lines and monotonic timestamps are retained. Core metadata must
independently verify SIGABRT and Storage:none; old main/worker exit and new
ownership epoch/reconciliation remain mandatory. RestartSec is measured from
the recorded old invocation's auto-restart transition to the replacement's
actual ExecMainStartTimestampMonotonic (same five-second threshold and 10ms
bookkeeping tolerance). Current systemctl snapshots are recorded separately;
a healthy replacement's Result=success is never mislabeled as its predecessor's
failure result. A portable regression includes a completed old abort followed
by a healthy replacement, plus wrong-PID/unit, wrong signal/limit and missing or
duplicate evidence refusals. No service or Rust change; existing gates remain valid.

### WSL collector namespace and armed-outcome diagnosis (2026-12-01)

The WSL entry view reported PID1 `init(podman-machine)`, an unreachable systemd
bus and no coredump records. That view **cannot currently verify Storage:none**.
It does not establish whether the collector ran, nor whether another VM manager
namespace has its journal. The kernel executes a piped core helper in its
initial namespaces, not those of the crashing lab service
([Linux core(5)](https://man7.org/linux/man-pages/man5/core.5.html)). Entering a
lab manager's namespace would therefore be misleading; neither 228 nor modern
is accepted as the VM collector backend simply because its journald works.
Even finding a non-container manager/journal does not prove the helper used it:
only matching boot/PID/time metadata can complete the abort audit.

First run these **read-only** probes from Windows PowerShell:

```powershell
python scripts/probe-systemd-vm.py --report 'rust/validation/systemd-20261201T041541Z-8c617cd3/report.json'
python scripts/probe-systemd-vm.py
```

The first reads only the existing report and extracts global manager SIGCHLD
records for container PIDs748/804 mapped to VM561261/561489. It prints each
actual terminal code/status or **unknown**, plus any recorded manager ABRT
signal. It does not dump the original report or credentials. The report's
pending flag, those PIDs being gone, and replacement PID981 being healthy are
**not themselves evidence of SIGABRT**. The old report marked pending before
arming the reactor, so that flag was overclaiming the stage, not proving an
abort. No old evidence is rewritten.

The second probe scans procfs for systemd/journald, prints PID/mount namespace
IDs and NSpid/UID, notes container markers and checks the entry-view collector
executable/socket. It enters only root, non-container systemd PID1 candidates
with **mount/PID/root/cwd** selection to read their PID1, journald/coredump-socket
status, socket presence and journal readability. It never starts a service,
generates a core, sends a notification or changes mounts, sysctls, ACLs or
configuration. The ASCII script goes through binary stdin, avoiding PowerShell
newline/quoting conversion. Output is bounded; no process argv/environment or
actual journal messages are collected by the namespace probe.

If the probe identifies the VM's non-container manager, add
`--vm-systemd-pid <reported-host-pid>` to the existing runner/cleanup commands.
Each query rechecks systemd, root UID, NSpid1 and absence of libpod/container
markers, then uses `nsenter --mount --pid --root --wd` for the same fixed
read-only commands. The selected PID and transport are recorded. There is no
automatic choice of a candidate or fallback to a lab container. Selecting the
correct collector namespace requires reviewing the probe result first.

Before creating any watchdog-enabled fixture, and again before arming a fault,
the runner now requires a reachable journald socket and active VM journald and
coredump socket. A failed check records **collector unobservable/inactive** and
refuses the lab before generating another deliberate abort. If no usable
collector/journal backend exists in this VM, Storage:none cannot be verified.
**User choice remains required:** accept an explicitly unobservable-collector
lab deviation, or approve a separately reviewed verification method. Neither is
implemented or accepted here; the existing fail-closed policy remains.

New reports distinguish `armed_core_audit` (fault prepared; no signal proven)
from `pending_core_audit` (actual core termination/metadata confirmed). Arming
still retains resources until the outcome is classified, so an exception cannot
silently discard possible evidence. After actual process exit, the runner reads
global manager records in the armed boot/time window. A terminal normal exit or
non-core terminating signal, with no preceding manager ABRT record, needs no
coredump record. ABRT/dumped exits still need matching metadata with Storage:none.
Unknown, duplicate, missing or contradictory records remain blocked. In
particular, ABRT sent before a later SIGKILL is not treated as proof of no core.
The main process's durable watchdog proof can establish its SIGABRT; it is never
used to infer a worker's signal merely from KillMode. This also supplies the safe
cleanup path for a fault that was armed but **provably did not abort**.

### Confirmed WSL namespace/PID resolution (2026-12-01)

The returned read-only probes resolve the earlier ambiguity: both container
PIDs748/804 have manager terminal records `code=killed,status=6/ABRT` (VM/Podman
observer IDs561261/561489). These are real SIGABRT terminations; neither can use
the non-core cleanup exemption. WSL-entry PID17 is root systemd PID1 in its own
namespace (`NSpid: 17 1`), with journald and systemd-coredump.socket active and
journal readable. The retained lab manager is separately marked as a container
and is excluded. The entry view was the wrong journal view; a missing record
there never established Storage:none.

Use **`--vm-read wsl --vm-systemd-pid 17`** for audit/cleanup and subsequent runs
in this VM boot. The explicit PID is guarded on every query; re-probe after a VM
restart rather than assuming PID17 is permanent. No automatic selection risks
choosing a lab manager. Reachable sockets are only a prerequisite: actual
storage evidence remains pending until cleanup/audit queries succeed.

PID numbers must not be guessed across namespaces. Future runs freeze each live
process's public Name/NSpid and owned cgroup in the selected observer view before
arming a fault. A mismatched Podman HPID/container PID refuses before arming.
For dead processes in the original report, the audit reads **field-filtered**
coredump journal metadata inside the selected VM manager namespace and requires
exactly one record linked by all of:

- the same boot and a bounded five-minute synthetic fault window starting at
  the armed VM timestamp (not a service/protocol deadline);
- SIGABRT, UID/GID1000, the frozen or recorded terminal comm;
- the full owned container ID or exact owned cgroup nonce;
- retained `COREDUMP_PROC_STATUS` NSpid ending in the container PID and containing
  the originally recorded Podman observer HPID; a frozen live chain, when
  available, must also match.

The matching record's **COREDUMP_PID** is then used for coredumpctl, along with
that exact COREDUMP_TIMESTAMP, boot and time bounds. This accommodates a collector
PID from a different namespace without applying an offset. Timestamp/comm/signal
alone never matches two simultaneously aborted workers. Missing namespace/cgroup
identity or duplicate matches refuses; it does not fall back to a guess. The
collector namespace PID, original observer PID and container PID are recorded
separately. `Storage:none` remains mandatory for each matched abort.

Only public identity fields are requested from journalctl; COREDUMP binary,
MESSAGE/backtrace, argv, environment, maps and open files are excluded. Raw proc
status and metadata JSON are parsed privately and discarded, not reported or
included in parser errors. Public identity, namespace chain and sanitized
storage result are retained. This follows the documented
[coredump namespace fields](https://www.freedesktop.org/software/systemd/man/latest/systemd-coredump.html)
and [journal output field filtering](https://www.freedesktop.org/software/systemd/man/latest/journalctl.html).

With the same `$CoreApproval`, rerun cleanup from Windows PowerShell:

```powershell
python scripts/check-systemd-boundaries.py --cleanup 'rust/validation/systemd-20261201T041541Z-8c617cd3/report.json' --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --approved-lab-core-collector "$CoreApproval"
```

It remains read-only until both abort storage outcomes are verified. Only after
CLEANED and the empty-hierarchy probe succeeds, rerun 228 using the same passed
gates; add `--vm-systemd-pid 17` to both manager commands above. No Rust changed:
production `20261201T025510Z-0e73e6d3` and qualification
`20261201T032601Z-3d21ebd9-nfs-qualification` remain valid. Missing/ambiguous
collector records still retain everything and require investigation or a user
choice; no unobservable-collector deviation is approved.

### Kernel pipe-exec failure proof (2026-12-01; see six-condition amendment)

Read-only follow-up found real kernel messages for both SIGABRTs:
`coredump: 804(qualification-d): |/usr/lib/systemd/systemd-coredump pipe failed`
and the corresponding PID748 message. The configured helper could not be
executed for these container dumps; the real VM journal/socket being reachable
does not make that kernel invocation succeed. No collector metadata exists for
these failures. This is a new **lab evidence method requested by the user**, accepted subject to the six-condition amendment below; it is not a waiver for an unknown outcome and
not a production-target core policy.

The PID is the crashing task's namespace-local thread-group ID:
[Linux v6.12 coredump logging macro](https://github.com/torvalds/linux/blob/v6.12/include/linux/coredump.h)
uses `task_tgid_vnr(current)`. Thus it is container PID748/804, **not** Podman's
observer HPID561261/561489. The
[pipe-failure branch](https://github.com/torvalds/linux/blob/v6.12/fs/coredump.c)
is reached when `call_usermodehelper_exec(..., UMH_WAIT_EXEC)` fails, before a
collector can receive/write the core; it does not fall back to a core file.
The line prints only the helper executable because the formatted argument
buffer has already been split at NULs. It does **not print the full pattern**.
The runner therefore binds that exact executable line to the report's approved
whole-pattern SHA-256 at arming and repeats exact pattern/boot checks before and
after the audit. It never invents missing arguments in the kernel log.

The alternative proof is accepted only when **all** checks pass:

- An independently confirmed SIGABRT for the owned pending process, with exact
  namespace-local PID and frozen/terminal comm.
- Exactly one matching `pipe failed` dmesg line, read through the **VM entry
  namespace** without nsenter. The log is never cleared, and only this exact
  executable/message form is emitted by the fixed read-only filter.
- Independent armed-window time corroboration from the real VM kernel journal:
  the exact MESSAGE, boot ID, source printk timestamp and journal realtime in
  the armed window must agree. The journal query is field/grep-filtered to
  these public kernel error messages.
- No coredump journal record in that bounded armed window (rechecked after the
  other evidence), and `/var/lib/systemd/coredump` verified empty or absent in
  **both** entry and real-systemd views. Directory symlinks, unexpected entries,
  access/query errors and ambiguous absence refuse; nothing is deleted.
- The exact approved core_pattern and VM boot remain unchanged.

Raw dmesg time must **not** be compared directly with the manager's monotonic
clock. The supplied values 568593.176688 and 542426.750963 differ by about 26,166 s.
Kernel printk timestamps are retained by journald as source boottime (and,
for compatibility, source monotonic) fields; see
[journald-kmsg.c](https://github.com/systemd/systemd/blob/v258/src/journal/journald-kmsg.c).
The audit compares the exact source timestamp to the raw dmesg line and uses
`__REALTIME_TIMESTAMP` for the armed-window check. It neither estimates a clock
offset from matching PIDs nor associates a later reused local PID by name alone.
If the matching kernel journal record/source timestamp is absent or outside the
armed window, retrospective cleanup **still refuses**. Multiple eligible lines
or records also refuse. The kernel line carries no container ID; the controlled
lab's independent owned-process SIGABRT and unique time-linked evidence are
mandatory, and concurrent indistinguishable events cannot be qualified.

Evidence is labelled exactly **collector not invoked (kernel pipe failure); no
core stored**, with `evidence_kind=kernel_pipe_failure`, `metadata_only=false`
and `storage=not applicable: no collector record`. It is **never serialized as
collector Storage:none**. The exact dmesg line, local/observer PID distinction,
source/realtime timestamps, selected transport/views, directory checks, pattern
hash and read-only query arguments are recorded. Cleanup also records its current
driver hashes without rewriting the original failed report. No core, metadata,
file, sysctl or journal entry is removed by evidence collection.

This route is used only when the collector inventory is completely empty in
the armed window. Existing/malformed/ambiguous collector records, stored cores,
missing kernel/time evidence or changed policy remain fail-closed; the normal
verified collector Storage:none path remains distinct. The existing lab approval
token is still required. All target-policy and release limits remain open.

Pull this Python/docs follow-up and rerun the same cleanup command with
`--vm-read wsl --vm-systemd-pid 17`. If it refuses time corroboration, send the
new cleanup JSON; do not remove the container ad hoc or substitute an offset.
The reviewer must review the six-condition implementation and real evidence before complete qualification is claimed.

### SD-LAB-CORE-20261201 amendment: six required conditions

**Decision amendment, user/reviewer 2026-12-01:** the second accepted proof is
kernel pipe-helper failure, **only** under all six conditions below. This
supersedes the earlier draft's incomplete main/worker-only coverage and label.
The first accepted proof remains a real collector record with Storage:none
when the collector runs. Neither proof observes or approves a target's
core-privacy policy; that gate stays open.

1. **Identity:** match the dying task's namespace/container PID and the exact
   comm captured from `/proc/<pid>/comm` immediately before arming. Do not use
   the Podman HPID in the kernel line. The truncated comm is shared by main
   and children, so name alone is never identity. Boot ID, arm-time kernel-log
   baseline and independent armed-window time corroboration remain mandatory.
2. **Every process:** snapshot the unit's cgroup.procs **and every descendant
   cgroup.procs**, read each member's proc comm, and repeat membership/file/comm
   capture before arming. The two captures must agree; every member is mapped
   and audited. Manager records showing another aborted PID outside the roster
   fail. Proven non-core exits are accounted explicitly; unknown or missing
   outcomes do not disappear from the audit.
3. **Exact text:** exactly one new anchored
   `coredump: <container-pid>(<captured-comm>): |/usr/lib/systemd/systemd-coredump pipe failed`
   line per affected member. The read filter now retains **all** coredump
   messages, so a different message/comm for that PID is a contradiction,
   not silently filtered away. A missing/ratelimited line, duplicate proof,
   old PID-less format or contradictory journal message fails. Messages
   proven to predate arming via the recorded baseline are not new evidence.
4. **Pattern bytes:** save a fresh byte-for-byte core_pattern read immediately
   before arming, then read it again after abort and during final audit.
   Before and after must equal the exact approved bytes. A hash alone or a
   reconstructed before value is insufficient for the kernel route. The
   kernel's executable-only log line never substitutes for this check.
5. **systemd/storage consistency:** the failed main invocation must have
   ExecMainCode **2 (CLD_KILLED)** and ExecMainStatus6. Code3 (CLD_DUMPED), or
   a dumped worker terminal record, contradicts pipe failure. Because restart
   can reset the live properties before polling, the durable main-PID
   SIGCHLD/main-exit record supplies the exact CLD value, explicitly labelled
   as derived evidence; it is never a fabricated current systemctl snapshot.
   There must also be an explicitly successful empty coredumpctl list in the
   armed window and no coredump journal records. Both core directories remain
   empty/absent; access errors, files or unrecognized list output fail.
6. **Exact label:** **collector not invoked (kernel pipe failure); no core or
   metadata collected**. Record metadata_only=false and a non-applicable
   collector-storage field. Do not call this metadata-only collector behavior
   or serialize an invented Storage:none response.

The armed context records the full cgroup roster, each explicit comm source,
main PID, cgroup source files, observer mapping, before-pattern bytes and kernel
baseline hashes. Post-abort evidence records the pattern bytes again and the
main CLD consistency. Cleanup uses the same validation; it does not reconstruct
missing historical snapshots from the known main/worker pair. **The original
8c617cd3 report did not capture the complete cgroup roster or each proc comm at
arming. Its two known aborts and kernel lines alone therefore do not meet these
six conditions. Strict cleanup refuses unless the original evidence contains
the required snapshots; no historical exception or forced deletion was added.**

`core_pattern` is a **shared WSL2-kernel setting**, not a per-distribution
setting. The user reports that crashes in other WSL distributions currently
produce no cores too. This is an observed property of this lab kernel/helper
failure, not a guarantee for arbitrary crashes or production. The harness
must not change, reset or "repair" any sysctl, collector, ACL or configuration.
The existing token remains limited to the disposable VM and synthetic notify
suite. Method acceptance is conditional on these checks; implementation and
real-manager evidence still require review.

The same PowerShell commands apply. Run strict cleanup first:

```powershell
python scripts/check-systemd-boundaries.py --cleanup 'rust/validation/systemd-20261201T041541Z-8c617cd3/report.json' --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --approved-lab-core-collector "$CoreApproval"
```

A refusal for missing cgroup/proc-comm snapshots is expected for that historical
report; leave the container/hierarchy untouched and forward the cleanup JSON.
Starting another 228 fixture still requires successful, separately justified
cleanup of the retained one. New runs use the same passed gate paths and the
same manager commands with `--vm-systemd-pid 17`; no Rust inputs changed.

### Report-bound retained-228 cleanup

Never remove `59fa4f216e78` by prefix or delete the `name=systemd` hierarchy ad
hoc. The cleanup mode takes the original report's **full container ID**, frozen
image ID and 32-hex owner nonce. It validates the original executed bootstrap
helper hashes, current image/container/nonce and exact boot attestation, the VM
boot and approved core pattern. It classifies every armed/pending PID from manager terminal records in the
armed time window before any removal. A proven non-core terminal exit, without
an earlier manager ABRT record, is recorded as **audit not required**, never as
Storage:none. Every actual/possible core termination still requires verified collector
`Storage: none` or the separately labelled, fully checked kernel pipe-failure
proof above. Stored, ambiguous or unverified outcomes leave all resources intact.

With `$CoreApproval` set as above, from Windows PowerShell:

```powershell
python scripts/check-systemd-boundaries.py --cleanup 'rust/validation/systemd-20261201T041541Z-8c617cd3/report.json' --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --approved-lab-core-collector "$CoreApproval"
```

On verified metadata-only or proven non-core outcomes, it saves current boot/unit journal evidence,
force-removes **only the report-owned disposable container**, then invokes the
unchanged nonce-scoped cleanup-228.sh from the frozen existing image with the
already-approved temporary cgroup boundary. The helper removes only empty
owned descendants and refuses any populated or foreign subtree; it signals or
moves no VM process. A final read-only probe must show no name=systemd hierarchy.
No images are pulled, sysctls changed, coredump records/files deleted, or
original reports rewritten. A new `cleanup-<timestamp>-<nonce>.json` records
success or the refusal. A helper refusal after container removal remains an
incomplete cleanup, never a successful recovery. Do not run another 228 fixture
until cleanup records CLEANED or explicit pre-snapshot RETIRED and the hierarchy probe succeeds.

### Approved lab collector audit and gate reuse (2026-12-01)

**Decision SD-LAB-CORE-20261201 (user, 2026-12-01).** Scope is only connection
`podman-machine-default-root` to the disposable `podman-machine-default` VM,
only `--suite notify` and its synthetic fixtures, and only this exact pattern:
`|/usr/lib/systemd/systemd-coredump %P %u %g %s %t %c %h %d %F`.
Its SHA-256 (UTF-8 bytes, no trailing newline) is
`d986da7b6851d553d00b7235a5b0215b1859be7af5cb62bb0b567ebd084be8f9`. Metadata may remain in the VM journal.
There is no approval to change any host sysctl or collector, nor any approval of
production/real-target policy. The explicit CLI token is `decision-id:hash`.
Both managers use the **VM's** systemd-coredump, not the collector of the manager
under test. The kernel ignores RLIMIT_CORE for pipe helpers (apart from its
special recursion value); `%c=0` lets the collector decide not to store the core,
not prevent the helper from receiving the stream. Metadata can still include
environment, command line, maps, cwd, open-file paths, mounts and cgroups. This
exposure is synthetic here and is part of the lab-only approval; it is not a
claim that those fields are redacted in the VM journal.
Reports record the decision ID, exact pattern hash, observed VM kernel and boot
ID in core_policy, labelled **lab collector observed; not target core-privacy policy**,
plus `core_policy.changed=false` and
`core_policy.approval={scope: "disposable Podman lab VM only", approved_by: "user", date: "2026-12-01", collector: <observed pattern>}`.
The runner is scoped to connection `podman-machine-default-root`; it uses
`podman machine ssh podman-machine-default sudo -n` for existing administrative
**read-only** access. It never mounts the VM journal/core store into the fixture
or adds container privileges for the audit. Missing SSH/read access is an
unverified audit, never evidence of no stored core.

Before each watchdog crash, `podman top` maps the two exact owned container
PIDs (main and paused worker) to **VM PIDs** because `%P` is the outer PID. The
runner rechecks the unchanged VM pattern and captures the VM boot ID/time bound.
After SIGABRT it queries the VM's `coredumpctl info` for each mapped PID and boot,
waiting at most 30 seconds for metadata. Reports retain only PID, signal,
storage classification and the read-only query, never a backtrace, environment,
command line or core bytes. **Storage: none** is required: metadata only, no
stored core. Journal-stored, present, truncated, missing or inaccessible core
storage fails; missing does not mean a core was never stored. Unknown/missing
metadata or an interrupted query also fails closed. The matrix stops and retains
the owned container, journal and all core evidence; **nothing is deleted** by
cleanup in that case. Normal fixture cleanup resumes only after every crash
audit is positively metadata-only. It never invokes coredumpctl dump/debug/remove
or changes collector/sysctl policy.

For independent read-only inspection, substitute the `vm_pid` and `boot_id`
recorded under `cases[].vm_coredump_checks[]` (not the container PID):

```sh
podman machine ssh podman-machine-default sudo -n env LC_ALL=C SYSTEMD_COLORS=0 SYSTEMD_PAGER=cat coredumpctl --no-pager info COREDUMP_PID=VM_PID _BOOT_ID=VM_BOOT_ID
```

The report also retains the exact command's arguments and time bound. Handle
manual info output privately; do not paste backtraces into the public report.
See the primary [coredumpctl storage definitions](https://www.freedesktop.org/software/systemd/man/latest/coredumpctl.html)
and [collector behavior](https://www.freedesktop.org/software/systemd/man/latest/systemd-coredump.html).
Lab approval and a metadata-only result **do not qualify a production target**;
each target still needs its own core-privacy approval before enabling watchdog.

**Fresh gates required for the current review follow-up.** The collector-only
commit e4f2d58 did not change Rust and could reuse the passed `cd18a95` gates
`20261130T235026Z-fffe8022` / `20261201T002202Z-5b0221e0-nfs-qualification`.
Those remain authentic historical reports, but this review fix adds a
qualification-only post-publication/pre-receipt pause and opt-in startup phase
timing, changing Rust source. The runner **will reject those old gates** for the
current checkout. Run fresh production and nfs-qualification gates first and set
ProductionGate/QualificationGate to their actual PASSED output paths. The source
comparison covers Rust bytes, platform configuration and executable hashes;
scripts/docs are hashed separately into each lab report. No report or hash check
is rewritten or bypassed to accept an old binary.

### Exact new modern fixture

The new file is `scripts/systemd/Containerfile.modern`. Its official Fedora
Rawhide amd64 base is
`quay.io/fedora/fedora@sha256:b2c3801cd30486a10b95a6cc8e1de0d4b5f41d0bca5527569ddc76638551f838`,
resolved 2026-11-30 from the official Fedora index
`sha256:7b567d5ce86445b47e894ca43a66c7791bd8188722d8f38f0adccfe5cbe7716f`.
[Official registry manifest](https://quay.io/v2/fedora/fedora/manifests/rawhide)
and [Fedora package spec](https://src.fedoraproject.org/rpms/systemd/raw/rawhide/f/systemd.spec)
are the primary lookup sources. The queried spec says 263 prerelease; that is
**not** a claim that this fixture has built or booted. The image construction and
runtime both refuse a manager version below 262. The actual full version and
systemd RPM NEVRA remain pending the local build/run.

The SLES application root keeps the existing approved digest. RPM resolution
occurs only at fixture construction, so the fixture **cannot be rebuilt identically from this Containerfile alone**.
The frozen image ID and exact NEVRAs, not rebuildability, are the evidence. Freeze/reuse the resulting local image, and retain its content-addressed
image ID, layer IDs, complete RPM inventory, official base label and observed
manager version. The runner executes the **immutable derived image ID**, not its
mutable local tag. Qualification labels apply only to that retained exact
profile; rebuilding with newer RPMs is a different profile requiring acceptance.
The new image omits weak-dependency installation and masks kernel/sysctl, device,
clock, random-seed, remount and core-collector boot helpers inside that disposable
image. The lab does not apply those masks to the VM or any real host. The
historical Debian 252 image is neither the modern target nor modern evidence.

### Matrix and required evidence

The same fifteen case kinds run in debug and release qualification artifacts on
**each** manager. Production debug/release also run stop/restart, rate-limit, long-window,
load, fixed-work comparison and history cases; the nine injected-fault kinds are recorded separately
as NOT_RUN for production, never credited as successful production no-ops.
A fully executed matrix therefore has **42 executed case records**, plus
eighteen declared production fault omissions, per manager.

| Case | Required observation / fixture control | 228 | Modern |
|---|---|---|---|
| Pre-READY failure and stop | Bad startup exits 1 with exactly one failure STOPPING. Existing enrollment_read pause must stay activating with no READY; both manager signal and private operator --stop then exit 0 with one clean STOPPING and no restart beyond RestartSec. | PENDING | PENDING |
| STOPPING/restart policy | Move only the owned fixture's original instance.lock name, causing a real guard-invalid error stop/1; restore the same object before restart. Capture STOPPING, replacement PID and preserved data. Both Running operator --stop and manager signal stop exit 0 and stay stopped. Failure STOPPING/STATUS and per-PID READY-before-STOPPING ordering are required. The paired incomplete-stop case verifies unchanged first deadline. Never do this on real state. | PENDING | PENDING |
| Watchdog abort/reconciliation | Pause an in-flight copy in qualification mode, independently arm the qualification reactor pause while the child remains paused, require stale STATUS from the live notifier, no later heartbeats, Result=watchdog and SIGABRT/6, then require old main/child exit before replacement and original-state attempt-2 recovery. **WatchdogSec=8 is an explicit disposable fixture override**, not the default profile or an API timeout. Separate critical-claim and critical-writer cases use the real armed parent-loop hooks with the notifier still running: stale STATUS must be received, feeding must stop, then the manager aborts/restarts. Both record restart-eligible auto-restart transition and replacement start timestamps and require the 5-s delay (10-ms bookkeeping tolerance). Claim-apply, pre-publication and post-publication/pre-receipt boundaries are separate recovery cases. The last requires the final file to exist with its expected hash while SQL remains PublishIntent, then reconciles attempt 1 after abort. | PENDING | PENDING |
| Frozen child, live supervisor | Existing copy pause plus SIGSTOP only the child for 150 s under the **120/30/60** profile; continued WATCHDOG receipts, degraded STATUS, same live main, then stop while the child is still frozen, issue a start contender, record its actual manager result, and require old-process exit before any changed ownership epoch. Release only after that observation. Not a hard-NFS outage. | PENDING | PENDING |
| Rate limit | Three real failed starts, then start-limit refusal, no fourth daemon; retain effective 300-s/3 limits. Remove cause and explicit reset-failed recovers original state. No shortened rate-limit override. A separate long-window case keeps a healthy service for 301 seconds, then permits three new starts without reload/reset-failed, proving the old successful start aged out. | PENDING | PENDING |
| Load | Six simultaneous paced senders make up to four new transfers each, then replay; status/health polls continue for 150 s under the default profile; count back-pressure, no unexpected errors or PID replacement, at least three WATCHDOG receipts. All accepted new jobs must commit with unique IDs; the separate fixed-work off/on comparison transfers three MiB per mode and is descriptive, not a statistical performance bound. The full TLS/admin suites remain an explicit unapproved gap, distinct from history HTTPS checks. | PENDING | PENDING |
| Incomplete stop | Qualification shutdown_drain with app wait 2/fixture manager timeout 8: ShutdownIncomplete/2, old PID/epoch survives, restart cannot change it; release and confirm actual exit. Original application deadline is never reset. | PENDING | PENDING |
| SD-WD-HISTORY-10K256 | 10,000 settled-Cancelled UUID jobs × 256 files and completed claims. Corrupted-last-row control refuses without READY; valid full startup succeeds; authenticated online clear accounts for all 10,000, with display polling and writer gap bound <60 s. Final jobs/files/claims all zero. | PENDING | PENDING |

For every executed case keep parser stdout/stderr, rendered unit, effective
systemctl settings, manager debug notification receipts, final Result,
ExecMainCode/ExecMainStatus, journals, identity/no-capability/libc checks and
cleanup results. Fail on unknown/ignored directives. Deprecation warnings remain
in evidence, rather than being deleted. The modern manager must show that the
old [Service] StartLimit names really yield 300 s/3; the modern-only canonical
[Unit] form is verified and inspected **but never started**, and is not shipped.
Readiness must be a manager READY receipt plus service health, not Type=simple
active state or a console line. Failed setup, missing receipts, incomplete
cleanup or any failed case prevents PASSED.

### Review fixes, and unapproved coverage blockers

Receipt checks now use a cursor captured before each start/stop/error action and
filter the resulting messages by that action's MainPID. Full per-PID lifetimes
require exactly one READY before exactly one STOPPING, with the correct clean or
failure STATUS; aborted processes require READY and no graceful STOPPING. A prior
PID cannot satisfy a later action. Every captured field is checked against
READY=1, STOPPING=1, WATCHDOG=1 and the executable's fixed secret-safe STATUS
values. Unknown fields, trigger/extension fields, duplicate fields, reordered
lifecycle messages and heartbeats after STOPPING fail.

For **228 only**, bare duration integers are interpreted as microseconds and a
start-timeout value of `0` means unlimited; modern parsing retains strict suffixed
durations/infinity. Reports keep the raw values and the applied normalization.
The [228 service DBus table](https://github.com/systemd/systemd/blob/v228/src/core/dbus-service.c)
has no NRestarts property: history therefore additionally
requires unchanged exact ExecMainStartTimestampMonotonic, PID and Result. Where
NRestarts exists it must remain unchanged too. Absence is recorded, not silently
interpreted as a zero counter.

The remaining full-suite adapter is **not implemented, waived or an approved deviation**. The
runner reports them under `unapproved_coverage_gaps` and cannot return PASSED
while they remain. Local runs may collect partial evidence, but not qualification.
The coordinator must take this remaining gap to the user before claiming complete acceptance:

| Gap ID | Concrete missing facility | Required next work |
|---|---|---|
| SD-GAP-TLS-ADMIN-SUITES | Current Rust TLS/admin suites create/start their own services and do not target an externally managed daemon. Running their test process as the unit main would not establish NotifyAccess=main for the child mover. | Reviewed fixture lifecycle adapter to use the manager for each real test service, followed by full suites against both managers. History HTTPS sign-in/clear and real-transfer load are only partial coverage. |

### Remaining full TLS/admin-suite scope (no waiver)

The 2026-12-01 Windows-controller follow-up changes Python/docs only and can
reuse PASSED gates for Rust head `c6817b9` (including the coordinator's fmt).
It does **not** implement a Python executable shim for the Rust fixture:
`tests/tls_listener/mod.rs` stores `Option<Child>`; `start_paused` checks that
child while waiting for readiness, `stop` waits on its exit, `refuse` checks its
failed exit, and `Drop` kills/waits it before deleting private roots. The
resource tests inspect `/proc/<Child::id()>/task`, `net/tcp` and `fd`, and the
shutdown tests directly take/wait the child. A shim's PID/exit would be the wrong
process. Putting the test binary in a unit would likewise make the actual mover
a non-main child, invalid for this NotifyAccess=main acceptance.

A correct adapter is feasible but requires a separate Rust test-fixture change:
replace the child handle with explicit Direct/Managed lifecycle handles; get and
validate the manager's MainPID, readiness and exit status; preserve unit-owned
cleanup on panic; implement paused starts, expected startup refusals and repeated
stop/restart; update all PID/resource/shutdown assertions to use the **actual**
mover PID. Add a bounded manager-control bridge for the unprivileged test process,
copy the gate's audited TLS test executables and fresh private certificate fixture
into the managed SLES root, then run the whole suites in both build modes/profiles
against both managers. This changes Rust test source, requires fresh gates and
its own local regression checks; it is not safely replaced with a shell wrapper
in this Python-only unblock.

Specifically still untested under **both real managers** are the full native TLS
and admin suite matrices: TLS rejection/version/identity and protocol boundaries;
reload/revocation/queued-work and resource-limit interactions; admin login/session,
expiry/logout, history/detail/retention/search/SSE and action-boundary behavior;
and their fixture-driven restart, unsafe-start refusal, concurrency and cleanup
assertions with manager-owned processes. Ordinary SLES suite passes remain valid
application evidence, but not these manager interactions. This is the deviation
request for the user to decide, or the scope of follow-up adapter work; until
then the coverage gap continues to fail complete qualification explicitly.

The boundary cases use a second, explicitly selected **qualification-only**
`FILE_MOVER_QUALIFICATION_REACTOR_RENDEZVOUS`, independent of the payload child's
existing pause directory. It is precreated private/local and armed only after
READY and the child rendezvous. The real reactor then blocks in that existing
validated pause mechanism, while the std notifier stays live, emits stale STATUS
and withholds pings. Both go markers are released on ordinary failure cleanup;
core-evidence retention still prevents cleanup on stored/unknown dumps. No
coordinator SIGSTOP substitutes for component progress in the revised matrix.
Production contains no reactor-pause selector or filesystem wait.

The other two review gaps now have concrete checks. A new qualification-only
`publish_receipt` pause is after the successful payload publication and binding
checks, before the receipt is written; production contains no such pause. The
harness checks SQL PublishIntent against the already-published file, aborts and
requires same-attempt reconciliation. Opt-in `FILE_MOVER_LAB_STARTUP_TIMINGS=1`
under an active notifier emits exactly two fixed startup diagnostics with public
microsecond durations: writer_full_validation (Store::open full validation) and
reader_pool_open (the whole guarded reader-pool startup, including context,
threads and smoke checks). Each is parsed from the current main PID's journal;
there is no invented internal breakdown. These timing lines exist in both build
modes, only in the explicitly selected lab, and are stripped from helpers, as is the parent reactor-rendezvous selector. They
change no checks, permissions, custody or deadlines and emit no credentials.
A pure Rust formatter regression and strict Python parser regression are added.

These additions change Rust and require fresh gates. The full TLS/admin fixture
adapter remains an unapproved blocker. There is no flag to suppress it or relabel
a partial run as qualified; the coordinator must take this gap to the user or
commission the missing fixture work before complete acceptance can pass.

### Explicit pre-snapshot retirement (user-authorized 2026-12-01)

The user separately authorizes **resource retirement, not acceptance**, for
retained reports produced before the arm-time snapshot feature. Use
`--cleanup <report> --retire-pre-snapshot`; the flag is invalid without cleanup
and never enables an acceptance run or changes the six-condition proof. It
supports a bounded allowlist of recorded driver SHA-256 values from published
pre-snapshot revisions 4c4f32b4 through 0938a66b. A missing roster alone is not
sufficient: a post-feature/unknown driver hash, any roster field anywhere in the
report (even null), a non-failed report or absent retained audit refuses.

The normal report/container/image/owner-nonce/helper-hash/boot checks remain.
The separate verifier reads the **original report's global manager journal**,
requires unambiguous killed/status6 terminal records, and includes every such
reported PID, not just the original main/worker map. Dumped, unknown or unresolved
abort outcomes refuse. It reads the current kernel log without clearing it and
requires exactly one anchored approved-executable pipe-failure line for each
reported PID+terminal comm. Missing/duplicate/colliding local-PID lines or any
conflicting text for a reported PID refuse. This uses historical terminal comm,
**not an invented arm-time proc capture**.

It then requires no coredumpctl **or coredump journal** record for the same boot
**since the original `since` timestamp, without a future cutoff**, and empty or
verified-absent `/var/lib/systemd/coredump` in both entry and real-systemd views.
Query/access errors or files refuse. Exact approved core_pattern bytes and boot
ID are reread before and after verification. Kernel timestamps and all read-only
commands are recorded, but they are not converted into missing arm-time timing,
roster or proc-comm evidence. This verifies the remaining observable evidence
only; it does not prove full historical cgroup coverage or qualify the old run.

The new cleanup JSON says exactly **pre-snapshot fixture retired; NOT acceptance
evidence; arm-time roster unavailable**, with acceptance_evidence=false. It
records original report SHA-256, recognized old driver revision, current cleanup
source hashes, actual container/image/nonce, each reported abort and exact kernel
line, collector absence checks, both directories, pattern/boot before/after and
the teardown results. The old report is read-only and stays FAILED. An atomic,
flushed checkpoint of the new JSON is saved **before container removal**; a
second records container removal before the unchanged nonce-owned empty-cgroup
helper runs. A partial teardown remains FAILED/incomplete, never RETIRED.

From Windows PowerShell with the existing CoreApproval:

```powershell
python scripts/check-systemd-boundaries.py --cleanup 'rust/validation/systemd-20261201T041541Z-8c617cd3/report.json' --retire-pre-snapshot --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --approved-lab-core-collector "$CoreApproval"
```

On complete owned-container teardown **and** successful hierarchy-release probe,
the result is **RETIRED**, exit 0, with the explicit non-acceptance label. That
resource result permits a new 228 attempt; it does not alter any old case verdict
or turn the original run into evidence. On any verification mismatch, no owned
resource is removed; retain everything and forward the new cleanup JSON. Only
the already-approved nonce-owned 228 teardown is used. No VM core/journal record,
core file, sysctl, collector, ACL or configuration is changed or deleted.

The shared WSL2-kernel setting and target-policy limits are unchanged. This
explicit historical housekeeping authorization does **not** add a third accepted
core-privacy proof or waive snapshots for new reports. Reviewer checking and
new real-manager qualification remain separate.

### History fixture, authentication and freshness proof

The host Python stdlib seeds **only the closed, freshly initialized Case database
copied into the new run's validation directory**, preserving its schema,
instance/source enrollment and original state. It uses the existing Rust 10K256
regression's synthetic claim identity/size shape and the seven-vector-tested UUID
request framing; these identities never authorize payload effects. All jobs are
settled Cancelled. No physical 2,560,000-file tree is created. A pristine copy is
kept; a damaged final-job control is tested first, then the pristine data is
restored only while there is no active owner.

Private local CA/server credentials and an application account are disposable.
The account password travels through explicit --stdin, never argv/environment.
The manager's existing OpenSSL client uses `-quiet`, verified fixture CA, TLS1.2
and ALPN http/1.1 to the fixture's separate admin HTTPS listener. No private key,
password, verifier, cookie, CSRF or confirmation token enters reports. This is
not independent TLS-client or production authentication qualification. The
32-job clear batches use the real sign-in, selection confirmation and online
admin action/writer path under existing limits, with no offline clear/VACUUM or
second writable connection while the daemon is running.

The runtime exposes aggregate stale status rather than raw writer timestamps.
The harness records conservative **writer-checkpoint intervals**, not invented
exact internal times. Each successful confirmation performs fresh writer-side
instance/high-water reads (`admin::instance_scope`, `retry_scope_response`);
each successful clear also goes through the writer. The SQLite owner pulses its
probe at dispatch entry before executing those calls. Therefore at least one
actual writer pulse lies within each measured successful request interval
`[s_i,e_i]`. For consecutive serial intervals, the true pulse gap is bounded by
`e_(i+1) - s_i`. If every such bound is below 60 s, intervening unobserved writer
pulses can only reduce the actual maximum gap. The first confirmation precedes
the first clear, and a final fresh confirmation follows completion, bracketing
the whole online-clear window. The report retains every interval and the maximum
upper bound. Additional stale STATUS, watchdog expiry, skipped clear or failed
display read still fails. Startup has a combined external duration plus the separately measured
writer-full-validation and reader-pool-open diagnostics described above; timing
includes the named operations, not an invented finer breakdown. No before-READY 60-second startup deadline is introduced.

### Evidence and current limits

| Evidence item | Current result |
|---|---|
| PR 2's four fake-manager watchdog API tests | Coordinator confirms all four ran in debug/release nfs-qualification artifacts; manager behavior is not established by those tests. |
| Common candidate 228 parser/effective settings and complete matrix | PENDING LOCAL RUN; no qualification claim |
| Modern derived image ID, manager version and systemd RPM | PENDING LOCAL BUILD/RUN |
| Modern legacy-alias/canonical comparison and complete matrix | PENDING LOCAL RUN; no qualification claim |
| Both managers, all mandatory records, final cleanup and independent review | PENDING; candidate not enabled/qualified |

Unpinned WSL manager runs are development evidence only. A passed pinned manager
profile would qualify only that manager/package/image plus pinned SLES application
userspace on the recorded modern VM kernel. It would not qualify the vendor's
SLES systemd RPM, native SLES kernel/cgroup setup, NAS RPC settlement/power-loss,
production NFS, arbitrary hardware, shipping or host core-collector policy.

In **parallel-file delivery**, the parent polls scoped thread exits. A hang in a
file thread's own non-child work can therefore remain **degraded rather than
stale** while the parent supervisor lives; separate writer/other component probes
still apply. This shares the intentional arbitrary-storage-stall limitation.
Neither no-abort nor a TCP close proves rollback or cancellation. Preserve
original state/certificates and wait for actual exit; no adoption or stale-lock
repair follows from a timeout. CTL-011 and CTL-012 stay Open pending evidence
review. The runner restores/releases owned faults and uses existing nonce-only
cgroup cleanup; it never silently resets controllers or broadens the bootstrap.
