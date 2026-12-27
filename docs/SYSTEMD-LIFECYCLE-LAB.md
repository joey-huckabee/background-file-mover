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

Current user-approved **partial WSL** command for the pinned **228** manager:

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort
```

Current user-approved **partial WSL** command for the **modern** manager (first construction of its test fixture):

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --build-modern-fixture --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort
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

### Kernel evidence: diagnostic only (user decision 2026-12-01)

The user **did not accept** kernel pipe-helper failure as a second proof under
SD-LAB-CORE-20261201. The previous draft six-condition amendment is withdrawn.
Collected lines carry **diagnostic only; not an accepted no-core proof (user
declined 2026-12-01)**. They never pass an acceptance case or strict cleanup.
Missing collector Storage:none remains unverifiable and fail-closed, even with
an exact kernel line. No fixed review-acceptance string is added to records.

The kernel messages use the dying task's container-local PID, not the observer
HPID. Diagnostic parsing still checks identities/times without manufacturing a
collector record. The suggestion that other WSL distributions also produce no
cores is the reviewer's **unverified inference**. The setting is shared by the
**shared WSL2 kernel**; the harness changes no sysctls or collector configuration.
VM collector reads use `wsl.exe` and the discovered root systemd namespace via
`nsenter`, while kernel diagnostics use the WSL entry namespace read-only.

### Partial matrix on WSL (user decision 2026-12-01)

Use `--exclude-watchdog-abort`. This explicitly excludes watchdog-recovery,
crash-claim, crash-publish, crash-publish-receipt, critical-claim, critical-writer
and incomplete-stop (stop-timeout abort-capable) for both debug/release and production/qualification artifacts. Each is `not_run`
with reason **user decision 2026-12-01: crash collector unverifiable on shared WSL2
kernel; deferred to non-WSL target**. No excluded case is credited as passed.
No core-approval token is needed in this mode; the report records no deliberate
abort armed. With history restored after #140, 28 executable cases across
both profiles (14 per profile) keep their normal strict assertions.
An attempt to arm an abort in this mode fails before arming.
Successful completion reports **PARTIAL: watchdog abort and
SD-GAP-TLS-ADMIN-SUITES unqualified** (plus any other coverage-gap IDs or
unselected profile), never PASSED; any ordinary case/cleanup failure remains FAILED. The existing full
TLS/admin-under-manager coverage gap also remains explicit and unqualified.
The command exits nonzero for PARTIAL so it cannot be mistaken for a passed gate.

The watchdog remains **NOT qualified** until abort cases pass on a non-WSL
target with approved observable core privacy. The user intends a forthcoming
**non-WSL AWS EC2 instance** for official testing. No AWS-specific setup or real
host installation is authorized by this harness. Retain these partial WSL results
as partial evidence, not target qualification.

Windows PowerShell (the existing frozen manager images and passed gates):

```powershell
$ProductionGate = 'rust/validation/20261201T025510Z-0e73e6d3'
$QualificationGate = 'rust/validation/20261201T032601Z-3d21ebd9-nfs-qualification'
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort
```

These commands preserve the 180-second connection warm-up and ordinary 45-second
call defaults. No Rust inputs changed, so the same passed gates remain reusable.

### Report-bound retained-228 cleanup

Never remove `59fa4f216e78` by prefix or delete the `name=systemd` hierarchy ad
hoc. The cleanup mode takes the original report's **full container ID**, frozen
image ID and 32-hex owner nonce. It validates the original executed bootstrap
helper hashes, current image/container/nonce and exact boot attestation, the VM
boot and approved core pattern. It classifies every armed/pending PID from manager terminal records in the
armed time window before any removal. A proven non-core terminal exit, without
an earlier manager ABRT record, is recorded as **audit not required**, never as
Storage:none. Every actual/possible core termination still requires verified collector
`Storage: none`. Kernel pipe-failure lines are diagnostic only and cannot authorize strict cleanup. Stored, ambiguous or unverified outcomes leave all resources intact.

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
The runner is scoped to connection `podman-machine-default-root`; on Windows it
uses `wsl.exe -d podman-machine-default -u root` and `nsenter --target 17`
for **read-only** access to the real systemd namespace on this shared WSL2 kernel. It never mounts the VM journal/core store into the fixture
or adds container privileges for the audit. Missing SSH/read access is an
unverified audit, never evidence of no stored core.

Before each deliberate watchdog crash (excluded in the current partial matrix),
the runner captures all unit/descendant cgroup members and their proc comm, and
`podman top` maps them to observer PIDs. Collector identity is resolved in the
real VM systemd namespace; observer and collector PIDs need not be equal. The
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

For independent read-only inspection, substitute the verified `collector_pid`
and `boot_id` recorded under `cases[].vm_coredump_checks[]` (not the container
or observer PID), using the discovered namespace target (17 in this VM):

```sh
wsl.exe -d podman-machine-default -u root -- nsenter --target 17 --mount --pid --root --wd -- env LC_ALL=C SYSTEMD_COLORS=0 SYSTEMD_PAGER=cat coredumpctl --no-pager info COREDUMP_PID=COLLECTOR_PID _BOOT_ID=VM_BOOT_ID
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
| SD-WD-HISTORY-10K256 | 10,000 settled-Cancelled UUID jobs × 256 files and completed claims. Corrupted-last-row control refuses without READY; valid full startup succeeds; authenticated online clear accounts for all 10,000, with display polling and writer gap bound <60 s. Final jobs/files/claims all zero. **Re-enabled after #140: authenticated admin HTTPS display polling is mandatory alongside online clear; startup bound 1,200 s and /proc samples unchanged.** | PENDING rerun | PENDING rerun |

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
kept; valid startup and online clear run first, then the damaged-final-job
control runs last. Database replacement occurs only with confirmed closed
ownership and no SQLite sidecars; failed-startup residue is never deleted.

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
display read still fails. The restored poll is authenticated admin HTTPS
`GET /api/v2/admin/jobs?limit=1`, a Page read through ReadStore, never native
producer ingress or private `--status`. A completed successful sample must fall
inside the online-clear window and samples must overlap a POST clear request.
All reads must return 200 (including an empty page after clear); no retries turn
storage_unavailable, service_busy or authentication failures into passes.
Reports retain sample intervals, p50/p95/p99/max and clear-window bounds, with
end-to-end TLS/Podman overhead explicitly included. Session/CSRF values and page
bodies never enter reports. The poll thread keeps its operation diagnostics
local until joined; it never checkpoints the shared report concurrently with
action requests. Main-thread account/action evidence remains checkpointed. Startup has a combined external duration plus the separately measured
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

### Historical retirement completed (coordinator, 2026-12-01)

At ae47998 the coordinator recorded RETIRED in
`cleanup-20261201T115137Z-c8f473e9.json`; container59fa4f216e78 is gone.
Its label is **pre-snapshot fixture retired; NOT acceptance evidence**. This
resource-only retirement does not validate the withdrawn kernel proof and is
not a precedent for strict cleanup or any new abort case.

### Partial-matrix follow-up (coordinator runs, 2026-12-01)

At 7a4ee82, both partial runs failed; neither is qualification evidence:
228 `systemd-20261201T115626Z-fa6715d5` and modern
`systemd-20261201T131823Z-61f1753a`. The 228 run passed pre-ready, live-child,
rate-limit, long-window, transfer-compare and incomplete-stop in both profiles.
Modern debug passed stop-restart, live-child, rate-limit, long-window and
transfer-compare before retention stopped the matrix. Remaining profiles/cases
are not inferred passed.

The concurrent load fixture shared remote `request-N` names despite distinct
local names. Clients now own separate remote request directories; a portable
concurrent regression checks that the requests cannot cross. The 202 validator
reports recording identity mismatches explicitly. The error-stop lifecycle test
now proves no STOPPING exists for the live action MainPID immediately before
invalidating its guard, then requires exactly one failure STOPPING in that
same PID's full invocation. Other PIDs and duplicate/old STOPPING cannot satisfy
it; this avoids reliance on 228's cursor visibility without relaxing ordering.
Journal/case properties are now saved before cleanup assertions can fail.

The large-history corrupt-startup control runs **last**, after the successful
large-history startup, online clear and closed final-database copy. A failed
validation open can leave SQLite sidecars. No copy/replace follows that negative
control, and no sidecar is removed to satisfy a precondition. Every actual
copy/replace still requires confirmed closed ownership and no WAL/SHM.

Modern pre-ready operator stop observed exit0 but manager `Result=protocol`,
followed by auto-restart. This contradicts the requested no-restart acceptance;
it is kept failing with an explicit message. It is not relabelled success or
silently cancelled with a manager stop. The required policy for an operator stop
before READY on this manager remains a coordinator/user decision; no runtime or
unit change is made in this follow-up.

Modern incomplete-stop failed because its expected surviving coordinator was
absent/zombie; the exact process state is now included in the failure. Retention
was triggered by the existing partial-mode scan finding `status=6/ABRT` in the
unit journal. No deliberately armed abort does **not** prove no unexpected abort.
The original report's `unexpected_abort_journal` and `final_journal` must establish
whether this was real or a capture error before resource removal is authorized
by the strict cleanup checks. The kernel diagnostic is still not accepted proof.
New retention records name the owned container, case and saved journal file.
Do not remove the currently retained modern container ad hoc or use the
228-only cleanup command against it.

The supplied 228 stop-restart journal confirms PID772's exact READY then failure
STOPPING (one each), exit1 and restart scheduling after five seconds. The next
PID901 refused `worker evidence without instance guard`: the fixture had not
yet restored its renamed guard while inspecting receipts. Restoration now
occurs immediately after the original exit is observed, before journal queries,
and preserves the same guard inode. RestartSec and all notification assertions
remain unchanged. The modern unexpected-abort journal has not yet been supplied;
its retained fixture is still unverified.

### Modern stop-timeout abort confirmed (2026-12-01)

The supplied `fm-notify-7.service` journal confirms a **real** SIGABRT in modern
report `systemd-20261201T131823Z-61f1753a`: PID2934 sent clean STOPPING at
573325.749021; the manager's stop-sigterm timeout expired at 573333.994944;
it explicitly sent SIGABRT and recorded killed/status6 with Result=timeout.
This was the eight-second stop-timeout test, not heartbeat expiry or a spurious
regex/cursor match. Retention was correct.

The previous abort-exclusion list was incomplete. Partial mode now also skips
**incomplete-stop** on both managers, because this deliberate timeout can abort
under inherited modern policy. All seven abort-capable kinds receive the exact
user-decision not_run reason in every profile/artifact mode (28 records); the
remaining executable matrix has 28 cases. Previously observed 228 passes are
retained as historical results, not used to run this potentially aborting case
in partial mode. No timeout/failure-mode override is silently installed.

The v262 [stop-sigterm timer handler](https://github.com/systemd/systemd/blob/v262/src/core/service.c)
selects this abort path when TimeoutStopFailureMode is abort; SendSIGKILL=no
does not prevent that earlier abort. The supplied log establishes the selected
path, but not which distro configuration/drop-in supplied it. New reports capture
TimeoutStartFailureMode, TimeoutStopFailureMode, TimeoutAbortUSec, WatchdogSignal
and FinalKillSignal, plus `systemctl cat` including effective drop-ins. These
fields are observations, not assertions that 228 supports modern directives.

Container1e902042b9b3 therefore remains retained with an unverified core outcome.
No abort was deliberately armed, but an actual abort occurred. With no accepted
Storage:none proof, strict cleanup cannot remove it. The old pre-snapshot
retirement authorization is 228/report-specific and does not apply to this modern
report. Any resource-only retirement exception requires a separate explicit user
decision; it must not become acceptance evidence or relax future strict cleanup.

### Interrupted 228 run and split profiles (2026-12-03)

The coordinator's 228 rerun `systemd-20261201T134735Z-3a2156ab` was killed by
an external two-hour job limit before final report creation. Its case progress
is incomplete evidence, not a passing run. At 635548a, pre-ready, live-child,
rate-limit, long-window, load and transfer-compare passed in the observed
profiles/artifact sets; stop-restart and history did not. No final qualification
or cleanup is inferred.

**228 receipt fix:** old manager debug messages can lack structured UNIT fields.
The query now includes `_PID=1` explicitly, then filters the exact fixture unit
name in text. It preserves PID-bound receipt counts/order and never accepts a
similarly named unit (fm-notify-1 versus fm-notify-10). Empty results still fail.
The original observer query could exclude the manager's receipts despite their
presence in the global journal.

**History fix and diagnostics:** provision the fixture account on the initially
empty enrolled state, before populating the 10,000-job/2,560,000-file dataset.
Account setup invokes StateInspection, so doing it afterwards added an expensive
full-state operation unrelated to measured daemon startup/clear. The full dataset
and startup/clear assertions are unchanged. Record dataset-build and each copy
duration. Large offline DB copies have an explicit 300 s fixture budget; ordinary
raw calls retain 45 s. Account input has 60 s and each private HTTPS call 20 s of
controller budget, instead of an unexplained 1,200 s wait. Failures record a
public phase name, exit code, byte counts and duration, never input/output bytes,
passwords, cookies or CSRF tokens. A timeout is a failure, never accepted success.
These are controller budgets; runtime API deadlines do not change. If the next
run fails, send `private_input_operations` and `active_case` from its checkpoint;
they distinguish setup, login, confirmation and clear without exposing secrets.

**Profile selection:** `--profiles debug`, `--profiles release`, or the default
`--profiles both`. Each selects that artifact profile from **both** passed gates,
so debug still exercises qualification-debug and production-debug separately.
Unselected profiles are recorded and never credited. Successful partial mode
still reports PARTIAL/nonzero, never PASSED. Run on a fresh fixture after the
previous 228 hierarchy has been safely cleaned:

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort --profiles release
```

**Runtime estimate, not a measured upper bound:** each selected profile includes
150 s live-child, two 301 s long-window runs, two 150 s load runs and up to two
90 s heartbeat observations: about 20 minutes of deliberate observation before
setup, transfer, fixture-generation, SQL and transport costs. Each history case
also makes roughly 630 authenticated round trips (two cases per selected
profile). At 0.5 s per transport round trip this alone adds about 10.5 minutes;
TLS/SQL and additional control requests cost more. Plan **60–90 minutes per
profile**, or about **2–3 hours for both**, with more margin on a slow/contended
host. These are planning estimates, not pass criteria or guaranteed completion
bounds. The old unexplained 20-minute private-call waits could dominate that
estimate and now fail with phase diagnostics. New per-case elapsed timings will
replace estimates with measured numbers. An external limit should allow time
for final cleanup as well as the matrix; never treat timeout as a pass.

**Durable checkpoints:** new runs atomically/fsync `run-progress.json` before
starting the container, after bootstrap identity/helper verification, before each
case and after completed cases/private operations. It includes the full immutable
container/image identity, owner nonce, source/helper hashes and partial-mode
selection once available. `report.json` is still final-only. Missing prerequisite
fields in an early checkpoint fail cleanup safely. For a future interrupted
partial 228 run with a complete checkpoint, the existing `--cleanup` can take
that JSON instead of report.json, using the original core-approval token for
pattern verification. It additionally queries the live manager/kernel journal
and refuses any core-producing signal/termination after the checkpoint. This is
resource cleanup, not acceptance evidence.

**Current interrupted run:** the old cases-progress array is not such a
checkpoint: it lacks the run-wide immutable image/nonce/bootstrap attestations.
It must not be renamed to report.json or filled with guessed values. Existing
strict cleanup therefore cannot accept it. Containerc4870a52377d remains owned
and retained pending read-only recovery of that identity and terminal evidence;
partial mode alone proves neither absence of a crash nor current ownership.
Do not use the separate pre-snapshot retirement flag or modern-container
retirement policy for this run. No ad hoc container/hierarchy removal is advised.

### Approved modern resource retirement (2026-12-02)

Decision **SD-LAB-RETIRE-MODERN-20261202** authorizes removal of exactly the modern
container1e902042b9b3 bound to failed report61f1753a. It is independent of the
228 pre-snapshot exception and authorizes no other image/container/volume/resource
cleanup. Kernel evidence is still diagnostic only; collector privacy stays
unverified. Modern container retirement is **not** a successful crash audit.

From Windows PowerShell, after pulling this follow-up:

```powershell
python scripts/check-systemd-boundaries.py --cleanup 'rust/validation/systemd-20261201T131823Z-61f1753a/report.json' --manager modern --suite notify --vm-read wsl --vm-systemd-pid 17 --retire-modern SD-LAB-RETIRE-MODERN-20261202
```

No core-approval or host-cgroup-bootstrap flag is needed: this is the new exact
resource-retirement decision, not an accepted no-core proof. The ordinary
180 s connection warm-up remains. The command verifies the original report/full
container ID/frozen image, unchanged VM boot/pattern and live identity, then
captures the complete manager journal, unit definitions including drop-ins,
effective properties, manager configuration/version and read-only collector
outputs to a **new fsynced cleanup JSON**. It refuses if a unit still reports a
live MainPID/ControlPID or a required identity/unit/journal capture fails.
Unavailable collector output is recorded as unavailable, never Storage:none.
No core bytes, backtraces or credential input are collected.

All captures are checkpointed before the only resource mutation:
`podman rm --force <the full report-owned container ID>` with no --volumes.
No image, volume, sysctl, journal/core-store entry, 228 hierarchy or other resource
is deleted. The original failed report is rehashed on every checkpoint and
never modified. Final status is **RETIRED**, label **resource retirement, NOT
acceptance evidence**, with acceptance_evidence=false and
core_outcome_verified=false. If a post-removal check fails the ledger records
that removal happened; do not reclassify it as acceptance.

Before retirement removes the fixture, `timeout_policy_origin` records the
ordered TimeoutStopFailureMode assignments from `systemctl cat` and compares the
last assignment against `systemctl show`. Please return that field plus
`captures["fm-notify-7.service-cat"]` and
`captures["fm-notify-7.service-show"]` from the new cleanup JSON. This will settle
whether a vendor/type-wide drop-in, unit-specific override or unresolved manager
policy supplied abort. No path is guessed in the design. The
[proposed stop-timeout correction](SYSTEMD-INTEGRATION-DESIGN.md#modern-stop-timeout-correction--design-only-2026-12-02)
is design only, with three SVG diagrams; no candidate/drop-in/installer change
is implemented or authorized for a real host in this follow-up.

### Exact interrupted228 cleanup after supplied identity (2026-12-03)

The user supplied the live full container ID, immutable image ID, StartedAt and
bootstrap owner nonce for interrupted run3a2156ab and explicitly requested its
cleanup. A dedicated recovery path is now bound to **only** those values:

- run directory `systemd-20261201T134735Z-3a2156ab`, with cases-progress.json and
  no report.json;
- container `c4870a52377da19f66b804c83252d39d9f1f85bad45151ab097454324896e466`;
- image `963fb250282f2f6c2d4d645c340373478d498db0f4620d65798fc783b2f89d5b`;
- nonce `3e2759fa5c094346b4f14e7e1a99f46a` and start2026-12-01T13:47:42.464357155Z
  (the supplied CST offset is the same instant).

PowerShell, using the latest branch head containing this recovery path:

```powershell
python scripts/check-systemd-boundaries.py --cleanup-interrupted 'rust/validation/systemd-20261201T134735Z-3a2156ab' --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --approved-lab-core-collector 'SD-LAB-CORE-20261201:d986da7b6851d553d00b7235a5b0215b1859be7af5cb62bb0b567ebd084be8f9'
```

This is not a generic missing-report bypass or a modern retirement command.
It verifies live immutable identity, the single owner environment value,
bootstrap log marker, owned-group file, frozen image and all four executed
bootstrap-helper hashes. It compares saved unit definitions with live files,
records effective unit properties, verifies the current approved core pattern,
and preserves/rechecks the manager journal. Abort-capable/unknown/duplicate
progress entries, a changed/restarted container, a final report, missing evidence,
changed helper/unit/nonce/image, or an observed core-producing signal/termination
refuse before removal. Kernel pipe-failure lines never authorize cleanup.
Recovery observations are explicitly **not original startup evidence**.

Only after a new cleanup JSON is fsynced does it force-remove the full owned
container, invoke the unchanged cleanup-228.sh with **only its nonce**, and
verify the legacy hierarchy has been released. Those temporary helper/probe
containers reuse the previously approved host-cgroup boundary. No VM core store,
image, volume, unrelated container or nonempty/foreign subtree is removed. No
service stop is issued that could trigger another stop-timeout abort. If the
helper/probe fails after container removal, the new ledger records that partial
teardown and refuses broader repair.

The original progress bytes are rehashed at every checkpoint and never modified;
report.json is never invented. Success is **CLEANED**, label **interrupted fixture
cleanup, NOT acceptance evidence**, with acceptance_evidence=false and
startup_manifest_available=false. It does not claim collector Storage:none or
qualify any missing manager case. New profile runs should use the latest branch
head (including e257a308's profile fixes and durable checkpoints), not an older
checkout without this cleanup path. Run debug and release sequentially; each
must finish owned cleanup before the next228 fixture starts. The separate modern
retirement/design remain implemented at5d608185; its source attribution is still
awaiting the retirement ledger's cat/show result.

### Coordinator outcomes and fixture closure correction (2026-12-03)

The coordinator reports both owned resource operations completed:

| Operation | Final result / ledger |
|---|---|
| Modern exact retirement | RETIRED, exit0; `systemd-20261201T131823Z-61f1753a/cleanup-20261203T032732Z-3b523eca.json` |
| Interrupted228 cleanup | CLEANED, exit0; `systemd-20261201T134735Z-3a2156ab/cleanup-20261203T032919Z-4ade6752.json` |

No lab containers remain after those operations. These are resource-cleanup
results, not acceptance/qualification. Modern retirement's resolved origin is
Fedora `/usr/lib/systemd/system/service.d/10-timeout-abort.conf`, assigning abort.
The [design](SYSTEMD-INTEGRATION-DESIGN.md#drop-in-precedence-verified-against-systemd-262)
now specifies a proposed per-unit **90-stop-timeout.conf**, explains same-name
selection versus lexical application order, and warns that other distributions
or later site drop-ins can have different policy. No drop-in is implemented.

Modern debug partial run `systemd-20261203T025002Z-f4f2f625` on e257a30 was FAILED
(coordinator-reported12 passes/3 failures). Stop-restart, live-child, rate-limit,
long-window, load and transfer-compare passed where run. Pre-ready clean stop
still restarts as Result=protocol; the new
[decision note](SYSTEMD-INTEGRATION-DESIGN.md#pre-ready-clean-stop-on-modern-systemd--decision-pending-2026-12-03)
proposes options without changing the runtime/unit/test expectation. Both
large-history cases failed the unchanged remote WAL/SHM absence check.
No release-profile or complete-manager qualification is inferred.

**Reproduced fixture cause:** account setup uses read-only StateInspection.
A host stdlib SQLite reproduction showed that after the last read-only close,
a zero-byte WAL and32768-byte SHM can remain. This is actual file residue,
not proof of an active owner; neither file may simply be ignored or unlinked.
Control `--status` itself does not open SQLite.

Fixture preparation now starts and cleanly stops the **real daemon on empty
state after account setup**, letting its writer handle SQLite recovery/checkpoint
and normal closure. It then requires NoActiveOwner and absent sidecars before
any copy. The empty-state PID/close is labelled preparation, distinct from the
later10K256 startup measurement. No jobs are submitted in this preparation run,
so no payload is claimed or delivered. The source enrollment/state identity and
all real10K256 startup/clear assertions remain unchanged.

Host-local generated DBs now explicitly commit/close their write transaction,
run WAL checkpoint(TRUNCATE), close, and require absent sidecars before copying.
A busy checkpoint fails; nothing unlinks a sidecar to force a pass. These helpers
only touch this run's generated fixture files, not any operational database.
Portable regressions reproduce read-only residue followed by writer-close cleanup
and refusal while a real read snapshot prevents truncation. The actual new
manager fixture flow still needs coordinator execution, including the next228
run; do not count the portable reproduction as SLES/manager qualification.

### Approved exit0 restart prevention (2026-12-03)

User approved optionB: the common228/modern candidate now has
`RestartPreventExitStatus=0`. No SuccessExitStatus remapping or early READY is
added. The stop-timeout modern drop-in is still **design only**, with no approval
for implementation. Its partial-mode exclusions remain unchanged.

The pre-ready harness now proves two distinct bad-config invocations each
exit 1 with no READY, one failure STOPPING, and at least RestartSec=5 from each
exit to the next fork, before cancelling further error retries. It resets the
start-limit fixture afterwards, then tests manager/private early stop: no READY,
one clean STOPPING, normal exit0 and no subsequent main-start/restart-counter
change across6s. Modern private stop must retain Result=protocol in the report;
that classification is not interpreted as permission to relaunch exit0. Running
operator/manager clean stops still require exit0/success and no restart. Exact
unit text and parser checks verify the exit0 exception, and its raw effective
property is requested where systemctl can display it; behavior remains the
authoritative acceptance. No Rust behavior or API deadline changes.

Coordinator228 debug run `systemd-20261203T033025Z-c0b56adc` at bb9ccef passed all
listed partial cases except the two large-history sidecar checks; cleanup
succeeded with no lab containers left at completion. The0400ed9 fixture closure
fix and this new exit0 policy still require coordinator debug/release runs on
both managers. No pass is inferred from the new portable regressions.

### 2026-12-03: collected 228 properties and history preparation

Coordinator run `systemd-20261203T044001Z-5b700e08` on c7e149cd
failed 13 cases, with live-child passing; cleanup completed without errors.
The new exit0 checks incorrectly required post-stop ExecMain fields retained
on 228. Its inactive/dead unit returned zero timestamps/code after collection.
The harness now saves PID-scoped manager journal exit0 evidence, and compares
the full unit's Forked records across the post-RestartSec observation window,
so even a short-lived restart cannot hide behind reset properties. Modern
retained-property assertions and notification count/order remain strict.

History fixture preparation also enabled native producer ingress before its
empty-state writer-close run. That audience forbids producer `/healthz`; it now
uses the private `--status` probe and requires phase Running. Prototype cases
retain HTTP health checks. This is a harness correction, with no product or unit
change. Portable regressions cover both causes; manager reruns remain pending.

### Large-history fixture and startup visibility follow-up (2026-12-03)

Coordinator 228 debug run `systemd-20261203T051432Z-d03acd34` at 6383838
passed all 12 ordinary cases; both large-history cases exceeded the startup wait.
No startup duration or active Rust phase is inferred. Cleanup completed cleanly.

The generated jobs now include one `destination_bindings` row each, with the
configured binding JSON and NULL observation, matching `Database::accept`.
The history poller uses private `--status` and requires Running. Its recorded
latencies mean **lifecycle/control responsiveness**, not ReadStore display-query
latency; this observation does not qualify loaded query-side latency.

Large-history starts (empty preparation, valid large state and corrupt-final-job
control) record `startup_proc_observations`, checkpointed with active-case progress.
Sampling is at most once every 30 seconds, 40 samples per start, 16 threads and
16 KiB output per sample; each capture has a three-second command timeout.
Reads are limited to `/proc/<main-pid>/{stat,wchan,stack,io}` and each sampled
thread's stat/wchan/stack. No ptrace, signals, environment, command arguments,
new tools or dependencies are used. Permission errors and capture timeouts are
recorded as diagnostic gaps, never passes. Compare start-time/CPU tick fields in
stat to detect identity changes or activity; I/O counters and kernel wait channels
help distinguish busy work from waits. These are kernel stacks, **not Rust user
stacks**, so they cannot identify an exact preflight sweep or prove a hang.

The product, unit and 1,200-second startup bound are unchanged. The candidate
[preflight cost follow-up](STARTUP-PREFLIGHT-COST.md) identifies the five sweeps
and alternatives; optimization requires a separate user decision after measurement.
Existing run commands and gated application artifacts remain applicable.

### Collected-unit journal proof applies to both managers (2026-12-03)

The coordinator's still-running modern debug run
`systemd-20261203T064822Z-180a9b62` on 6383838 reports the same collected-unit
ExecMain reset as 228. No final run verdict is inferred. The harness now requires
PID-scoped exit0 and manager-result journal evidence on **both** managers. It
saves exact result lines under `clean_exit_evidence`; pre-READY private stop on
modern must retain the journal's `protocol` result even when a later collected
property snapshot says success. A later transition to dead never erases that
failure classification. Missing/foreign-PID result lines or nonzero/killed exits
fail. Running clean stops require a journal-proven success.

`pre_ready_stops[].process_result` contains the journal result and the raw
property snapshot separately. Retained exit properties must agree with the
journal; zeroed collected properties are never exit proof. The no-restart window
still requires the stopped PID to be the last Forked invocation and no additional
Forked records across RestartSec plus slack. Reset counters/timestamps are not
used to infer the absence of a restart. Product and unit policy are unchanged.

### Recorded writer measurement; proposed history deferral (2026-12-03)

The coordinator's explicit 10K256 READ_STARTUP test passed on WSL debug with gate
SQLite flags while a modern lab ran concurrently: writer open 588.684335341 s;
reader groups 1/2/8 opened and completed smoke queries in 50.348922/93.750893/
353.903293 ms. This is one writer timing, not three trials, and not full daemon
startup or SLES qualification. See [the product finding and candidate options](STARTUP-PREFLIGHT-COST.md).

That note recommends an explicit, user-approved `not_run` accounting for the
10K256 case to unblock a **partial** #139 merge, while keeping large-history and
watchdog activation unqualified. This is a proposal only: no exclusion flag,
smaller substitute, change to the 1,200-second bound or reinterpretation of old
failures is implemented. The original activation/qualification obligation stays
open until the user decides and the full case later passes.

### SD-HISTORY-DEFER-20261204 — approved "Defer + fix next"

User decision 2026-12-04: omit 10K256 large-history on both managers and all
selected profiles/artifact types, recording `not_run` with this exact reason:

> known product startup limit; writer_full_validation ~589 s measured + 5 preflight sweeps; evidence in docs/STARTUP-PREFLIGHT-COST.md

The existing commands require no new flag. Debug/release together now execute
24 ordinary cases per manager with abort exclusions, and record 32 explicit
not_run rows (28 abort-related plus four history rows). A single-profile command
executes 12 ordinary cases and records 16 not_run rows, while also marking the
unselected profile unqualified. No row is passed by omission; ordinary failures
still fail. Historical failed reports remain unchanged. Successful ordinary
partial runs are labelled `PARTIAL: watchdog abort and large-history unqualified`
(with an additional unselected-profile qualifier when appropriate), never PASSED.

The 1,200-second startup bound is unchanged, and no smaller history substitutes
for qualification. After #139 merges, the next PR is a separate branch from main:
single-pass preflight/no repeated full validation, before/after READ_STARTUP
numbers, then rerun original large-history. See
[the measured product finding](STARTUP-PREFLIGHT-COST.md). Watchdog activation and
complete qualification remain open; no product change is part of this commit.

### P3 journal timing and retirement wording (2026-12-04)

Clean exits and pre-READY protocol results already use PID-scoped journals on
both managers. The startup-error RestartSec assertion is now strengthened from
failure-notification spacing to **each PID's exit1 Main-process-exited timestamp
to the next PID's Forked timestamp**, requiring at least five seconds. Exact
lines and intervals are retained in the proof. No service, unit, timing or
fixture behavior changes. The completed modern retirement predates the later
required ps-roster guard; that historical ledger is not claimed to contain it.

The coordinator now reports all four partial runs on f7b2df57 successful
(228 and modern, debug and release); see the final evidence table below. The
fcbfc5a1 offline recheck completed with exit 0. The read-only command below is
retained for reproducing that supplemental check (replace paths with the four
completed reports):

```powershell
python scripts/check-systemd-restart-evidence.py 'rust/validation/<228-debug>/report.json' 'rust/validation/<228-release>/report.json' 'rust/validation/<modern-debug>/report.json' 'rust/validation/<modern-release>/report.json'
```

This read-only recheck saves nothing, prints report/journal hashes and exit-to-fork
intervals, and requires successful partial reports and the same recorded PIDs.
If all four pass, **no manager rerun is needed for this assertion-only change**;
keep the original reports/head labels and attach the recheck output as supplemental
evidence. A missing journal/timestamp/PID or interval below five seconds fails;
do not credit that run under the stronger assertion. This is not new qualification
or a rewrite of old results. Product Rust artifacts and gates are unchanged.

### Final partial-run record (relayed 2026-12-08)

The coordinator reports the following completed runs at **f7b2df57**. IDs below
are the supplied unique run suffixes; full local reports/journals remain in the
coordinator's validation directories and are not copied into Git.

| Manager | Profile | Run ID suffix | Original result | Ordinary cases | cleanup_errors |
|---|---|---|---|---|---|
| 228 | debug | c7ba0f56 | PARTIAL | 12/12 | [] |
| 228 | release | 47a054c5 | PARTIAL | 12/12 | [] |
| modern | debug | 0a18515a | PARTIAL | 12/12 | [] |
| modern | release | 55255515 | PARTIAL | 12/12 | [] |

The **fcbfc5a1 offline recheck exited 0** against the saved evidence; the reported
exit1-to-next-fork interval was **5.106 s** (required >=5 s). Full per-PID
intervals/hashes remain in the coordinator's recheck output; no additional
interval values are inferred here. This is **supplemental assertion evidence,
not qualification or a new manager run**. Original reports retain f7b2df57 and
their original status strings; none is rewritten. Watchdog abort, large-history
and full TLS/admin-under-manager evidence remain unqualified.

The final status-only P2 fix appends **every** `unapproved_coverage_gaps[].id`
to the generated PARTIAL headline, including SD-GAP-TLS-ADMIN-SUITES, even when
abort cases are not excluded. It changes neither cases nor service behavior and
requires no manager rerun. An ordinary failure still fails the matrix. The
2026-12-08 user decision retains the deferred display-read obligation above.

### Approved post-merge queue (user decisions 2026-12-08)

Only after #139 merges, each item starts from current main on its own short-lived
branch and small PR, in this order:

1. **A — Startup speed** (approved 2026-12-04): single-pass preflight/no repeated
   full validation, writer/preflight before-after READ_STARTUP measurements, then
   re-enable original 10K256 **including restored authenticated admin display
   polling**. Coordinator runs 228 and modern; bound stays 1,200 s.
2. **B — Stop-timeout drop-in** (implementation approved 2026-12-08): reviewed
   `99-file-mover-stop-timeout.conf`, TimeoutStopFailureMode=terminate, selected
   only for systemd >=246; installer verifies effective terminate and refuses
   otherwise. Re-enable incomplete-stop in partial mode on both managers only
   where no abort path is possible. **Podman lab only; no real-host action**.
3. **C — TLS/admin suites under the manager** (approved 2026-12-08): implement
   and run the fixture adapter; close SD-GAP-TLS-ADMIN-SUITES only after its
   evidence is reviewed. Approval to implement does not qualify the gap.

This record starts none of these tasks before merge and grants no deployment,
watchdog activation or real-host authorization.

## Stop-timeout add-on B (2026-12-10; manager results pending)

The user approved implementation on 2026-12-08 and instructed this Podman-only
follow-up on 2026-12-10. The common candidate unit is unchanged. The bundle adds
`systemd/file-mover.service.d/99-file-mover-stop-timeout.conf` containing only
`[Service]` / `TimeoutStopFailureMode=terminate`, selected from the **running**
manager's Version at >=246. Neither bundle installation nor template staging
provisions a host unit. See OFFLINE-INSTALL.md for that boundary.

The owned-manager harness installs the selected per-unit file only on modern,
checks the effective property after reload, and refuses/removes only its own
hash-matching new file if another assignment wins. Vendor files are untouched.
228 must have no selected file or directive. Manager cat/show/parser output and
selected bytes/hash/version are recorded. An inactive modern fixture also tests
unit/type-wide and /etc-/run same-basename selection, lexical precedence across
/etc and /usr/lib, type-wide vendor-style 10-abort versus per-unit 99-terminate,
and refusal under a later synthetic site override. Synthetic files are removed
by exact content hash; no real vendor file is masked or rewritten.

Three separate qualification-only cases now run in partial mode:
`incomplete-stop` (private operator), `incomplete-stop-manager` (systemctl stop),
and `incomplete-stop-error` (the existing reversible instance-lock-name fault).
Each requires the safe effective policy **before stopping**, observes both 8 s
manager intervals with the original application budget 2 s, requires the final
cgroup SIGTERM and Result=timeout, repeats status/stop without extending the
first deadline, and checks no restart for RestartSec=5 plus slack after final
failure. The process stays alive with its original epoch. A manual contender
must be refused by modern before another fork; on 228 it may exec but must not
reach READY or acquire custody. Only the fixture pause is released, then an
explicit start must acquire a new PID/epoch. No worker is manually killed.

Before the stop, the harness captures the full unit cgroup/comm roster and
empty/absent core stores in both VM views. Afterward it requires no coredump
journal/list record in the window, empty/absent stores, unchanged boot, and no
manager ABRT/KILL. Unknown/read failures fail closed. These are **no-crash
observations**, not proof that an invoked crash collector respects LimitCORE=0;
target core privacy and watchdog-abort qualification remain open. An unexpected
SIGABRT still retains the owned fixture for audit. No kernel-pipe proof is used.

B starts from main efc1ab2 while #141 is tested independently. Its base still
contains #139's history accounting; it does not change #141 or waive the restored
history test. Before the main merge, B accounting was 30 ordinary cases for
both profiles (15 per profile), including the three incomplete-stop variants
on each qualification profile. The combined branch now requires 34 ordinary
cases (17 per profile), including two restored history cases per profile;
the real watchdog-abort cases remain excluded. All results remain PARTIAL
while watchdog/gap/profile requirements remain unqualified.

Run these on B **after other lab fixtures finish**, one fixture at a time.
Use passing production and qualification gate directories with exactly matching
Rust inputs. The initial B head changed no Rust, but the signal-receipt
correction below changes qualification Rust inputs: rebuild both gates before
rerunning that head; #141/#142 gates no longer match it.
No core-collector approval flag is required because no abort is intended.
These commands retain the approved temporary 228 cgroup boundary only.

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --exclude-watchdog-abort --profiles release
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --vm-read wsl --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --vm-read wsl --exclude-watchdog-abort --profiles release
```

WSL namespace selection is automatic unless `--vm-systemd-pid` is explicitly
provided. Keep report.json, journals, `stop_timeout_precedence`, per-case
`stop_timeout_policy`, `timeout_evidence`, `deadline_snapshots`, cgroup/epoch,
contender/recovery and before/after no-core observations. B adds roughly a few
minutes per profile for the new stop-origin cases; allow the full existing
matrix runtime and cleanup margin. Ordinary SLES CI does not qualify manager
behavior. No install or enable on a real host is authorized.

| Pinned manager / profile | Run ID suffix (coordinator supplied) | Stop policy / incomplete-stop acceptance |
| --- | --- | --- |
| 228 debug | `b98b3fee` | PARTIAL, 15/15 pass |
| 228 release | `94aaca06` | PARTIAL, 15/15 pass |
| Modern debug | `bb89a806` | PARTIAL, 15/15 pass |
| Modern release | `851ab671` | PARTIAL, 15/15 pass |

Coordinator-reported on 2026-12-10 at head `68a2708`, using production gate
`20261210T161723Z-f1687ecd` and qualification gate
`20261210T164633Z-486fdd8a-nfs-qualification`. Only the supplied run ID suffixes
are reproduced here; timestamps/full report-directory names are not inferred.
All four profiles passed all three incomplete-stop origins. The modern journal
showed stop-sigterm timeout, transition to final-sigterm, then failure with
Result=timeout and **no SIGABRT**, as required. The passing cases also enforce
signal receipts, original-deadline preservation, no restart while the old
process remains, contender exclusion/recovery and no-crash observations.

These results replace the pending B profile rows; the earlier failed 228 run
below remains historical evidence. All four runs remain **PARTIAL by design**:
deliberate watchdog-abort qualification and target core privacy remain open,
as does `SD-GAP-TLS-ADMIN-SUITES`. This B branch still inherits the deferred
history case; #141's restored strict history acceptance is being run separately
and must be integrated normally before combined acceptance. No full
qualification, real-host installation or deployment approval is claimed.
CTL-011/012 remain Open.


### 228 incomplete-stop signal evidence correction (2026-12-10)

Run `systemd-20261210T110447Z-2af3cd56` at `7a0a5e0` had 12/15
passing cases, all three incomplete-stop variants failing, with clean cleanup.
The 228 journal proves both stop-timeout transitions, but omits per-process
SIGTERM-send lines. The original assertions incorrectly required those lines.
This is a harness evidence defect, not evidence of a missing manager signal.

Both managers now require application-side, PID-scoped SIGTERM receipts with
consecutive sequence numbers. Exactly two are required for `systemctl stop`
(initial and FINAL_SIGTERM), and exactly one for operator/error STOPPING
(FINAL_SIGTERM only). The final receipt must coincide with the final-sigterm
transition; manager signal-send lines, when present, remain corroborating
checks. Missing, duplicate, wrong-PID or out-of-order receipts fail closed.

In qualification builds only, and only for the `shutdown_drain` fixture, a
joined `lab-signal` thread runs its own Tokio signal receiver. This is needed
because the paused main runtime cannot reliably poll its usual async receiver.
The receiver registers before startup, acknowledges registration before proceeding,
prints only fixed text, PID and sequence, and invokes the same idempotent
`request_shutdown` path for every SIGTERM. It never changes the original
shutdown deadline. Its stop flag and 25 ms receive timeout permit a bounded
join on normal exit; there is no detached thread. Production and other fixtures
retain the existing signal task. No new crate or API deadline is introduced.

Portable tests cover journals with and without modern signal-send lines for
all three stop origins, including missing/wrong-PID/reordered receipts. The fresh-gate
manager reruns at `68a2708` are recorded in the four-profile table above.
The portable tests alone are not manager qualification evidence.


## A2 — restored 10K256 acceptance after #140

Product #140 is merged at **a7589ed**, with coordinator SLES gates green and
independent review approved. This Python/docs follow-up supersedes the
SD-HISTORY-DEFER-20261204 exclusion for **new runs only**. Every selected profile
and both production/qualification artifacts must execute and pass large-history
on 228 and modern. Missing/failed history or an obsolete not_run entry fails
matrix accounting. Old partial/failed reports and the original deferral decision
are preserved as history. The final four-profile #141 results are recorded
in the acceptance record below.

History now uses the authenticated admin display poll described above, alongside
the original 32-job action batches, writer freshness witnesses, startup/reader
timings, corrupt-final-job refusal, no-restart checks and final zero-row audits.
The 1,200-second startup waits and bounded /proc StartupProbe are unchanged.
The common unit, Rust, manager images and approved VM bootstrap boundary are
unchanged. Stop-timeout B and manager-owned TLS/admin suites C remain separate.

For #141 before integration with B, `--exclude-watchdog-abort` executed
**28 cases per manager** across both profiles, including four history cases,
plus 28 abort-related not_run rows; a single profile executed **14 cases**
plus 14 abort-related not_run rows. The combined #143 matrix now executes
**34 cases per manager** (17 per profile), with 24 abort-related not_run rows
(12 per profile). The three incomplete-stop origins are executable safe-policy
checks rather than abort exclusions. Production fault-not-applicable annotations
remain separate from these counts. After history passes, it is no longer named
in PARTIAL: outstanding watchdog abort and every coverage-gap ID (including
SD-GAP-TLS-ADMIN-SUITES) remain, plus an unselected-profile qualifier when applicable.
An ordinary failure remains FAILED; partial success remains nonzero and is not
watchdog activation/deployment approval. Full-history results await review.

### Run commands — PowerShell, sequential fixtures

Set `$ProductionGate` and `$QualificationGate` to passing production and
nfs-qualification directories matching main **efc1ab2** (both startup #140 and
retry-discovery #142 fixes). The final runs below used production
`20261210T095231Z-702b2308` and qualification
`20261210T090343Z-9069bd12-nfs-qualification`. #139 binaries lack the startup
fix; pre-#142 artifacts lack the retry-discovery fix. This follow-up changes no
Rust, so the matching gated artifacts are reusable; the runner still compares every Rust archive input and
refuses stale sources. Use the existing pinned manager images. No core-approval
flag is needed while abort cases are excluded. Run one fixture at a time,
especially the 228 legacy hierarchy; use separate profile invocations to keep
long runs manageable. Large metadata construction and 313 clear batches take
time/disk; no additional job-limit or timeout change is implied.

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite notify --allow-host-cgroup-bootstrap --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort --profiles release
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite notify --vm-read wsl --vm-systemd-pid 17 --exclude-watchdog-abort --profiles release
```

Expected successful single-profile status is
`PARTIAL: watchdog abort and SD-GAP-TLS-ADMIN-SUITES and unselected artifact profile unqualified`.
Keep report.json, unit journals, all three startup timings, display samples/
distribution, writer checkpoint bound, and cleanup_errors for coordinator review.
No install/enable or changes to any real host are authorized by these commands.

### PR #141: first restored large-history run (2026-12-08)

The 228 debug run `systemd-20261208T152946Z-e8d19949` passed 12/14 cases;
both large-history cases reached READY but failed an online confirmation with
503. This is failed acceptance, not a new exclusion. The harness sends 32 IDs,
not all 10,000; confirmation scope remains on the writer, separate from the
ReadStore display poll. See [the 503 investigation](SYSTEMD-HISTORY-503-ANALYSIS.md)
for measured startup results, code-path evidence, the unmeasured retry-discovery
hypothesis and the bounded next-run diagnostics. Python/docs-only diagnostic
changes preserve the two passing Rust gate inputs; manager reruns remain needed.

The diagnostic rerun `systemd-20261208T162249Z-df66c260` also passed 12/14.
Both first confirmations returned `storage_unavailable` (32 IDs, 142-byte target,
2.875 s including transport), with the writer runnable. This is a product
availability finding. The [investigation](SYSTEMD-HISTORY-503-ANALYSIS.md) now
lists post-READY writer work and proposes a separately approved bounded-discovery
fix. A measurement-only GET confirmation backoff follows the strict refusal,
recording first observed availability or a censored 300 s observation window.
It always re-raises the original failure, never performs a clear POST after it,
and cannot turn the case into a pass. Allow up to about **10 additional minutes
per profile** if both history points exhaust that window, plus existing in-flight
call/cleanup bounds. Startup's 1,200 s limit remains unchanged. The existing
228 debug command and passing Rust gates remain reusable for the next capture.


### #141 modern history chroot mount correction (2026-12-10)

At `fd80c8d`, using production gate `20261210T095231Z-702b2308` and
qualification gate `20261210T090343Z-9069bd12-nfs-qualification`:

| Manager/profile | Run | Result |
| --- | --- | --- |
| 228 debug | `systemd-20261210T114156Z-1ea3bfe9` | PARTIAL, 14/14 pass; large-history passed, 628 admin requests, startup preflight about 84 s / writer validation about 61 s |
| 228 release | `systemd-20261210T130553Z-b623b3da` | PARTIAL, 14/14 pass |
| Modern debug | `systemd-20261210T142144Z-38fce7ff` | 12/14; both history points refused at empty-state-writer-close because the operator path was beneath a subdirectory bind root |

These are coordinator-reported pinned-profile results, not full qualification or
deployment approval. Modern release at that head was still running when these
results were supplied; its outcome is not inferred here.

The product correctly refused the modern service's `/` mount, whose filesystem
root was a subdirectory. Moving a socket to a nested tmpfs would not resolve
this: ingress validation checks **every** ancestor mount, including `/`.
Account and credential paths have the same exclusion. The lab must instead
provide a non-aliased chroot view, as 228 already does.

Only the modern **large-history** lab unit (and its never-started canonical
comparison fixture) now explicitly sets `MountAPIVFS=no` and
`BindLogSockets=no`. The driver already mounts proc/dev and the manager notify
socket into `/sles` before running any unit. Modern systemd otherwise defaults
MountAPIVFS to yes for RootDirectory, implying log-socket binds and a mount
namespace; this synthesized subdirectory root is the fixture incompatibility.
See v262 [effective API/log mount defaults](https://github.com/systemd/systemd/blob/v262/src/core/execute.c#L1721-L1755)
and [mount-namespace selection](https://github.com/systemd/systemd/blob/v262/src/core/execute.c#L262-L340).
The stderr journal stream is opened by the manager before chroot and remains
captured; no log-socket bind is required for those inherited descriptors.
No mount-safety check, common candidate unit, hardening setting, real-host
configuration, sysctl, container image or Rust input changes.

The installed modern history unit's two effective settings must both read back
`no`. On **both managers**, each successful empty/large-history service start
also captures `/proc/<MainPID>/mountinfo` and records
`history_endpoint_mounts`: all ancestors of the operator socket, account and
credential directory must be directly mounted local filesystems, without
subdirectory roots or device/root aliases. The service's own checks remain the
primary startup guard. Portable tests reject the observed modern layout and
prove a nested safe mount cannot hide an unsafe ancestor root.

Modern debug/release reruns were pending at this correction; see the final
passing acceptance record below. Use the same
commands and the same matching #141 gates; this correction is Python/docs only.
The 1,200 s bound, startup /proc samples, strict clear and authenticated admin
display polling, and measurement-only availability probe are unchanged.


### #141 chroot-visible mount evidence correction (2026-12-10)

Modern debug run `systemd-20261210T153637Z-2b42e097` at `948d355`
passed 12/14 cases. Both history cases reached the new fixture-only mount
assertion at empty-state-writer-close. **The empty-state product startup had
succeeded**: `start()` had already confirmed READY, health and service identity.
The large dataset had not yet been populated/started in these cases. This does
not prove large-history acceptance on modern.

The added requirement for an explicit `/` mountinfo record was wrong. Linux
[mountinfo](https://man7.org/linux/man-pages/man5/proc_pid_mountinfo.5.html)
reports mount points relative to the process root and omits mounts outside a
chroot. A chroot into a directory which is not a mount point need not expose
its enclosing filesystem's mount point. The prior failed run did not preserve
the raw inventory; the traceback establishes absence of a visible `/` entry,
not the rest of its contents. New captures will make that layout inspectable.

The corrected fixture mirrors `ingress_local`/`ingress_unaliased` in
`mover-fs/src/instance.rs`: parse the nonempty visible inventory, check **every
visible ancestor** of each configured endpoint, reject subdirectory-bind roots,
aliases, nonlocal filesystem kinds and a path that is itself a mount point.
It requires no invented root record. A path with no visible ancestor is recorded
explicitly in `paths_without_visible_ancestor`; this is the same mount-inventory
case the product accepts. Product startup remains mandatory, including its
named directory owner/group/mode and final local-filesystem checks in
`mover-fs/src/ingress.rs::directory`, plus account/credential safety checks.
No product mount rule or startup refusal changes.

Each start now reads at most 4 MiB + one sentinel byte from the actual PID's
mountinfo and refuses an inventory larger than the product's 4 MiB limit.
Before validation it saves `history_mount_observations`: PID, source path,
observed size, capture limits and truncation status, and at most 16 KiB of raw
text (whole if small, otherwise prefix/suffix). This remains in a failed case
result, including parse/ancestry failures. Passing entries also record whether
a visible `/` entry exists and which endpoint paths lack a visible ancestor.
Tests cover chroots with no visible root, unsafe visible ancestors in that
layout, and bounded diagnostics preserved on failure.

This Python/docs-only correction leaves the supplied #141 gates reusable.
Modern debug/release acceptance reruns subsequently passed as recorded below;
the 1,200 s startup bound,
strict admin/display checks, prepared-mount settings and 228 unit rendering
remain unchanged.


### #141 final four-profile acceptance record (2026-12-10)

The coordinator reports **large-history passing on both points in all four
manager/profile runs**. All ordinary cases passed; all matrices remain PARTIAL.

| Pinned manager/profile | Harness head actually run | Run directory | Result |
| --- | --- | --- | --- |
| 228 debug | `fd80c8d` | `systemd-20261210T114156Z-1ea3bfe9` | PARTIAL, 14/14 pass |
| 228 release | `fd80c8d` | `systemd-20261210T130553Z-b623b3da` | PARTIAL, 14/14 pass |
| Modern debug | `8446757` | `systemd-20261210T202822Z-1704c05e` | PARTIAL, 14/14 pass |
| Modern release | `8446757` | `systemd-20261210T215649Z-d7f5e8b4` | PARTIAL, 14/14 pass |

Both matching gates PASSED on main `efc1ab2`: production
`20261210T095231Z-702b2308`, qualification
`20261210T090343Z-9069bd12-nfs-qualification`. #141 changed only harness/docs
after that Rust baseline. The 228 runs were at `fd80c8d`; `948d355`/
`8446757` corrected modern history layout and mount evidence without changing
228 unit rendering. These records do not claim the later shared mount-evidence
check itself was rerun on 228.

Reported debug history results: preflight about **84 s**, writer validation
about **61 s**, **628 admin requests, no failures**. Strict confirmation/clear,
authenticated admin HTTPS display polling, writer witnesses and the rest of
SD-WD-HISTORY-10K256 passed; a later measurement-only success could not satisfy
them. The 1,200 s startup bound and bounded /proc samples remain unchanged.
The earlier request-body, modern mount-layout and extra root-entry-check failures
above are superseded, not erased or counted as passing evidence.

Remaining exclusions are deliberate watchdog abort and
`SD-GAP-TLS-ADMIN-SUITES` (plus the declared unselected-profile accounting within
each single-profile report). Large-history is no longer an outstanding exclusion
in these passing runs. All four results are PARTIAL, not full watchdog/core
privacy qualification, activation or deployment approval. CTL-011/012 stay Open.

#143's separate stop-timeout harness touches some of these same files. After
#141 merges, merge current main **into** #143 normally, without rebase/force-push;
the coordinator will select the needed combined reruns. This docs-only evidence
commit changes neither harness behavior nor the tested Rust inputs.


### #143 integration with merged #141 and #144 (2026-12-11)

Normal main merge: `origin/main` was `5acb8286` when fetched, containing
#141 (`c129af5`) and the subsequently merged #144. Both A2 history and B
stop-timeout sections/results are retained. Neither the prior #141 14/14 runs
nor B's 15/15 runs are relabelled as combined acceptance.

Harness behavior changes in this merge: large-history is mandatory again on
both artifacts/managers/profiles, with authenticated admin HTTPS display
polling and strict confirmation/clear checks; the measurement-only availability
probe cannot satisfy acceptance. Modern history units use the prepared chroot
mount settings and capture bounded service mountinfo. B's version-selected
99-stop-timeout policy, rollback/precedence checks and all three incomplete-stop
origins remain in place. Test conflicts were resolved to require **17 ordinary
cases per profile / 34 per manager** and **12 abort exclusions per profile / 24
per manager**; obsolete history deferrals must fail. The common unit, product
API deadlines, custody and real watchdog signal are unchanged by this merge.

The integration required **all four manager/profile lab reruns**, not just
debug, because both debug and release exercise the combined history/stop-timeout
harness. Fresh production and nfs-qualification gates were required:
#144 changes Rust comments/tests and formatting, so the runner's complete Rust
source-inventory check rejects the older `68a2708` gate inputs even though
product behavior is unchanged. No pinned image rebuild is needed.

| Combined manager/profile | Run directory | Result |
| --- | --- | --- |
| 228 debug | `systemd-20261211T024214Z-0c6d7b23` | PARTIAL, 17/17 pass |
| 228 release | `systemd-20261211T041215Z-020bca42` | PARTIAL, 17/17 pass |
| Modern debug | `systemd-20261211T053408Z-ade0989b` | PARTIAL, 17/17 pass; no SIGABRT or core in journals |
| Modern release | `systemd-20261211T071642Z-58505d33` | PARTIAL, 17/17 pass; no SIGABRT or core in journals |

Coordinator-reported combined results on 2026-12-11 at **`b2d071f`**, with
fresh passing production gate `20261211T012603Z-b911b4a6` and qualification
gate `20261211T015521Z-0000219a-nfs-qualification`. All four runs passed
large-history and all three incomplete-stop origins. This is combined evidence,
not an inference from the separate earlier A2 and B matrices. The strict admin
HTTPS display/confirmation/clear checks and no-crash timeout assertions stayed
in force; measurement-only retries were not acceptance retries.

These four runs complete the combined reruns requested above. Every result
remains PARTIAL: deliberate watchdog abort and `SD-GAP-TLS-ADMIN-SUITES` are
still unqualified (single-profile reports also declare the unselected artifact
profile). No core in these non-crash runs is not evidence that an invoked crash
collector respects target core-privacy policy. No full watchdog qualification,
activation, deployment or real-host approval follows. This evidence update is
docs only and changes neither harness behavior nor matching Rust gate inputs.

The four passing B profiles at `68a2708` and four passing A2 profiles remain
separate historical evidence. Full qualification, watchdog-abort/core privacy,
SD-GAP-TLS-ADMIN-SUITES and CTL-011/012 remain open. No real-host provision,
install, enable, mount/sysctl or collector changes are authorized.

### #143 final verifier review corrections (2026-12-13)

The read-only bundle verifier now requires `LoadState=loaded` and
`NeedDaemonReload=no` before crediting effective stop policy. Missing, unloaded,
unknown or stale-manager state refuses with explicit stderr guidance. Version,
definition and effective-policy query/parse failures also identify the failed
check. Staging distinguishes a missing parent directory from a symlink parent.
Mock shell tests exercise both manager eras, both new refusals, invalid versions
and the missing-parent diagnostic. The shipped `stage-unit.sh`/`verify-unit.sh`
are mock-tested only; the four manager runs installed/verified the drop-in via
the Python lab provisioner, not those shell helpers. No unit settings, fault
case or manager acceptance criterion changes; the coordinator's four passing combined runs above
remain the manager evidence, with no manager rerun required for these corrections.

The qualification-only signal receiver still joins its thread during teardown,
but ignores a join error rather than panicking in Drop. This tiny Rust source
change is not a shell-only change: coordinator Cargo/CI and future source-hash
checks must use the updated inputs. No new crash/collector or real-host action
is introduced. Trace dispositions remain unchanged; CTL-011/012 stay Open.

## C — manager-owned native HTTPS/admin-auth acceptance (design, 2026-12-13)

User approved C on 2026-12-08; coordinator requested implementation 2026-12-13.
A separate `--suite tls-admin --exclude-watchdog-abort` selection runs only the
manager-owned native HTTPS/admin-auth integration suite on 228/modern and
production/qualification artifacts, debug/release. The manager launches the
actual gated executable with Type=notify/NotifyAccess=main; no wrapper owns the
service. READY, stable MainPID/epoch and clean STOPPING are checked by the same
PID-scoped machinery. Both profiles use the already-prepared SLES chroot mounts
as for history, avoiding modern's subdirectory-bind root. No real host changes.

Generate a disposable CA, server key/cert and two trusted client leaves in the
owned fixture. Only one client fingerprint is allowed for the fixture generator.
Create a random fixture admin password via the private stdin account command;
keys/passwords/cookies/CSRF never enter report/argv or committed files. Manager
OpenSSL is the independent client, TLS 1.2 + http/1.1 ALPN (the common 228 client
capability). This suite does **not** claim manager TLS 1.3 client coverage or
replace the ordinary Rust TLS suite's versions, resource/fault, reload and race
tests; those remain separate SLES-gate obligations. Record the client version.

Required integration assertions: missing-client certificate receives a fatal
alert 40/42/116; a certificate-bearing handshake with the same settings succeeds.
Alert 40 is a generic handshake failure, not certificate-specific proof.
Timeout/EOF alone fails; an unlisted trusted client gets
403; listed client can submit and replay one UUID with 202; producer cannot read
admin/status; admin HTTPS requires no producer certificate, rejects anonymous
reads, wrong password and wrong Origin, issues Secure/HttpOnly/SameSite cookie,
serves authenticated session/history/detail, enforces CSRF/Origin on logout,
revokes all sessions on logout and drops sessions on manager restart. Accepted
custody/replay survives restart, and private operator status stays available.

All required operation IDs must be recorded once as passing, including post-
restart checks. An ordinary error/timeout fails the case. Two cases per selected
profile (production + qualification); four when both profiles are selected.
Reports are PARTIAL lab-subset records, not full systemd qualification. Passing cases record **SD-TLS-ADMIN-SUBSET** with neutral status
`subset-observed` for the exact selected manager/artifact/profile and enumerated
checks. **SD-GAP-TLS-ADMIN-SUITES and R02 remain open**: their acceptance is an
adapter running the existing Rust TLS/admin suites under the manager. These
25 Python/OpenSSL checks are not that adapter. Whether to accept the subset for
C is a question for the user; no such scope decision is inferred from a pass. CTL-011/012 remain Open.
R17 evidence ledger: coordinator subset runs are recorded below. Full managed
Rust-suite coverage and CTL-011/012 closure remain pending.

C implementation/run contract: `scripts/systemd_tls_admin.py` enumerates 25
mandatory operation IDs; matrix accounting rejects missing/duplicate/failed
operations, skipped cases and missing production/qualification artifacts.
`acceptance_suite=tls-admin` is explicit while `suite=notify` retains the existing
owned-fixture cleanup boundary. The ordinary notify suite is unchanged and still
lists its gap: these reports do not silently re-label historical evidence.
Per-case and top-level coverage observations use the separate subset ID only.
Four passing subset runs cannot close or qualify SD-GAP-TLS-ADMIN-SUITES;
review them as supplemental evidence while R02 remains open.
The command intentionally returns nonzero PARTIAL status even when the subset
passes, since full manager/watchdog qualification is not claimed.

No Rust, unit template, image or dependency changes. Matching existing gates
remain reusable (full Rust inventory equality is still checked). Source hashes
include the new client harness. The TLS-client version, protocol/ALPN, per-check
status/elapsed time, MainPID lifecycle and safe coverage IDs are retained;
private HTTP bodies/headers, keys/password/cookies/CSRF are withheld. Certificate
refusal uses a nonzero OpenSSL exit, no application bytes and an explicit received
fatal alert 40/42/116, paired with a successful certificate-bearing handshake using
the same settings. A client timeout always fails and cannot count as rejection.

PowerShell, one fixture at a time, using matching passing gates:

```powershell
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite tls-admin --allow-host-cgroup-bootstrap --vm-read wsl --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager 228 --suite tls-admin --allow-host-cgroup-bootstrap --vm-read wsl --exclude-watchdog-abort --profiles release
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite tls-admin --vm-read wsl --exclude-watchdog-abort --profiles debug
python scripts/check-systemd-boundaries.py "$ProductionGate" --qualification-gate "$QualificationGate" --manager modern --suite tls-admin --vm-read wsl --exclude-watchdog-abort --profiles release
```

Expected each: two passing cases, each with 25 passing integration operations,
PARTIAL lab-subset status.

### Current subset evidence: merged head cca9d62

Coordinator-reported results at **cca9d62** (b3ddad9a plus merged main, including
#151), using fresh passing production gate `20261213T191007Z-dc698ec8` and
qualification gate `20261213T193941Z-515b3e91-nfs-qualification`:

| Manager/profile | Run under `rust/validation/` | Result | Cases | Checks per case | cleanup_errors |
| --- | --- | --- | --- | --- | --- |
| 228 debug | `systemd-20261213T202643Z-42c05129` | PARTIAL; `subset-observed` | 2/2 | 25/25 | `[]` |
| 228 release | `systemd-20261213T203032Z-a05977be` | PARTIAL; `subset-observed` | 2/2 | 25/25 | `[]` |
| Modern debug | `systemd-20261213T203410Z-255d6a48` | PARTIAL; `subset-observed` | 2/2 | 25/25 | `[]` |
| Modern release | `systemd-20261213T203910Z-b4b8334f` | PARTIAL; `subset-observed` | 2/2 | 25/25 | `[]` |

Each run covers production and qualification artifacts: 50 operation rows, 25 per
case. These runs use the post-#143 shared install path. Modern includes the
`99-file-mover-stop-timeout.conf` drop-in and effective-terminate verification;
228 retains the directive-absent path. All owned fixture cleanup completed without
reported errors. This is the current pinned-manager/profile **subset** evidence;
it does not qualify the full Rust-suite adapter, watchdog aborts, target policy or
deployment. `SD-GAP-TLS-ADMIN-SUITES` and R02 remain open.

### Superseded subset evidence: pre-#143-harness integration

The following **0dadbd4f** batch is retained as superseded pre-#143-harness
integration evidence. It does not test the merged shared installer and is not
counted as execution of cca9d62:


| Manager/profile | Run under `rust/validation/` | Result | Cases | Checks per case |
| --- | --- | --- | --- | --- |
| 228 debug | `systemd-20261213T175245Z-e96d12b4` | PARTIAL; `subset-observed` | 2/2 | 25/25 |
| 228 release | `systemd-20261213T175625Z-60534134` | PARTIAL; `subset-observed` | 2/2 | 25/25 |
| Modern debug | `systemd-20261213T175954Z-02d3148b` | PARTIAL; `subset-observed` | 2/2 | 25/25 |
| Modern release | `systemd-20261213T180340Z-a48ec5d8` | PARTIAL; `subset-observed` | 2/2 | 25/25 |

Each run covers production and qualification artifacts, with 50 operation rows
(25 per artifact). The passing SLES gates were production
`20261213T161801Z-d1b81e00` and qualification
`20261213T164927Z-0c6cc246-nfs-qualification`, built at **27baa5e**. Rust build
inputs were unchanged through **0dadbd4f**, so those artifacts were reused.
These are observations for the pinned lab profiles only; no full-suite, target,
watchdog-abort or deployment qualification follows from the subset results.

The first batch at **eb603e3f** is retained separately:

| Manager/profile | Run under `rust/validation/` | Outcome |
| --- | --- | --- |
| 228 debug | `systemd-20261213T174107Z-ec64018e` | FAILED at `tls-admin-certificate-refusal` in both artifact cases |
| 228 release | `systemd-20261213T174314Z-0afe8647` | FAILED at `tls-admin-certificate-refusal` in both artifact cases |
| Modern debug | `systemd-20261213T174513Z-84902472` | PARTIAL; subset checks passed |
| Modern release | `systemd-20261213T174904Z-0765ac32` | PARTIAL; subset checks passed |

The inferred cause of the 228 failures is the legacy OpenSSL 1.0.2j numeric
received-alert form, which the original name-only matcher rejected. This is an
inference from the client version and classifier, **not a captured diagnosis**:
client output was withheld in that first batch. **0dadbd4f** added numeric-alert
recognition and bounded alert-only diagnostics; the replacement batch above
passed. Failed runs do not count as acceptance evidence.

R02 remains **Open**: `SD-TLS-ADMIN-SUBSET` is `subset-observed` on both managers
and profiles, while `SD-GAP-TLS-ADMIN-SUITES` still requires the adapter executing
the existing Rust TLS/admin suites against manager-owned fixtures. No user waiver
or reduction of that requirement is inferred.

Ordinary SLES Rust TLS/admin suites remain required in both modes. This harness
has no manual deletion, real credential/state, sysctl or deployment boundary;
only the already-approved temporary 228 cgroup bootstrap is reused. Unexpected
core signals still retain the owned fixture and fail closed. Production core
privacy and deliberate watchdog-abort qualification are unaffected.


### #146 review correction: subset is not the C/R02 adapter (2026-12-13)

Both per-case and matrix observations now name `SD-TLS-ADMIN-SUBSET` with status
`subset-observed`. Matrix headlines explicitly retain SD-GAP-TLS-ADMIN-SUITES;
that gap remains in `unapproved_coverage_gaps` even for a successful subset.
No status says qualified-in-lab. R02 still requires the existing Rust suites to
run under manager ownership. Changing that acceptance requires the user's answer,
which the coordinator is seeking. The current subset's tests, four commands,
secret boundaries and operation assertions are unchanged. Coordinator execution
is pending; no R17/trace disposition or release gate is promoted.


### TLS/admin subset: OpenSSL 1.0.2 received-alert diagnostics

The 228 debug subset run `systemd-20261213T174107Z-ec64018e` failed at the first
certificate-refusal check for both artifacts; it is not passing subset evidence.
The SLES client was `OpenSSL 1.0.2j-fips 26 Sep 2016`. Its unknown alert-name form
can report `reason(1116)` plus `SSL alert number 116` instead of the modern name.

The classifier now requires a read-side OpenSSL error for received alert 116, 40
or 42, or the corresponding certificate-required, handshake-failure or
bad-certificate name. It still requires a nonzero client exit and zero application
output; timeout, EOF, connection refusal and sent alerts cannot count as rejection.
`tls_admin_certificate_refusal` records bounded, control-character-stripped
alert-only lines and nonsecret exit/output-presence metadata even when refusal
proof fails. It never includes full client output, requests, cookies or passwords.
Portable tests cover 1.0.2 numeric/legacy named forms, modern named errors and
negative/diagnostic controls. The replacement subset runs at 0dadbd4f passed and
are retained as superseded pre-#143-harness evidence; the current merged-head
batch is cca9d62 above. The first-batch cause remains inferred because its alert
text was not captured. The observation stays `SD-TLS-ADMIN-SUBSET`;
`SD-GAP-TLS-ADMIN-SUITES` remains open.

### #146 main integration and subsequent subset reruns

Normal merge of main `b13ed630` brings the reviewed #143 stop-timeout provisioner
and the intervening release/configuration changes into this older subset branch.
Main's RELEASE-ROADMAP.md is retained with only the R02 observation added; both
sets of lifecycle notes/evidence are preserved. Driver hashes include the TLS
subset module and the stop-timeout module, shell helpers and 99- drop-in.

TLS/admin cases intentionally use the common installer: 228 verifies the new
directive is absent; modern installs `99-file-mover-stop-timeout.conf`, checks
`TimeoutStopFailureMode=terminate`, and refuses/removes its own output if effective
policy remains abort. The existing type-wide precedence checks also run. Mock
regressions execute this actual nested installer for TLS/admin cases with 228,
modern terminate and conflicting modern abort, and check the combined hash list.
This is fixture integration, not real-host installation or new scope approval.

The no-client-certificate assertion is a received fatal alert 40/42/116 paired
with a successful certificate-bearing handshake using the same settings. Alert
40 alone is generic handshake failure, not certificate-specific evidence. Other
refusal guards and all 25 required subset operations remain mandatory.

The four passing subset runs at 0dadbd4f above are superseded historical evidence
for that head, not execution of the merged installer. Main's Rust input changes
required matching rebuilt gates; the fresh gates and all four merged-head subset
reruns at cca9d62 are now recorded as current evidence above. No status promotion
follows: `SD-TLS-ADMIN-SUBSET` remains a subset observation and
`SD-GAP-TLS-ADMIN-SUITES`/R02 remain open.

### R02 full Rust-suite adapter design (2026-12-14)

The [fixture lifecycle adapter design](SYSTEMD-RUST-SUITE-ADAPTER-DESIGN.md)
retains C's original full-suite scope. It proposes env-selected test-only lifecycle
handles and an owned controller so existing native/admin Rust assertions operate
on manager-owned MainPIDs. Normal cargo fixture behavior stays Direct. The exact
suite manifest, lifecycle/error/worker exclusion, secret-safe evidence and the
negative-startup lifecycle still need review before implementation. The user
approved the lab-only per-test `Restart=no` drop-in on 2026-12-14: negative
startups exit nonzero, so Restart=on-failure would launch unrequested competitors.
The shipped unit is unchanged; this is not a production restart-policy decision.
The revised design specifies full
invocation journal-backed service.log/refusal.log capture on 228 and modern,
positive log witnesses and fail-closed handling of capture loss. Four portable
design-contract model tests include a planted-secret failure; they are not live
controller/exporter or manager evidence. Restarts are stop-then-start, and the
existing Child::kill calls are cleanup, not crash-fault coverage.
No adapter code or new tool/dependency is introduced by this design; the full-suite
gap stays open and #146's subset observations are not relabelled.

## Shared-kernel safeguards for every suite (2026-12-27)

All manager suite containers, including non-notify and NFS matrices, bind
/proc/sys read-only. The private 228 preflight applies the same mount to every
created container, including its boot probe. The NFS network replacement now
updates the network argument by value; it cannot overwrite the read-only mount.
The 252 and both 228 image definitions mask systemd-sysctl.service and
systemd-modules-load.service, matching the existing modern image masks. Both
entry points verify the masks in the selected image before a manager boot;
stale unmasked images refuse and must be rebuilt. These are fixture-only masks,
not host unit changes. No VM suite was executed by the worker for this change.

The report records kernel_settings.before/after and verified_unchanged. Fixed
read-only VM transport queries capture the same boot ID and raw bytes for 18
settings: core_pattern, core_pipe_limit, core_uses_pid, printk, sysrq, panic,
panic_on_oops, randomize_va_space, suid_dumpable, protected_hardlinks,
protected_symlinks, overcommit_memory, swappiness, max_map_count, dirty_ratio,
dirty_background_ratio, ip_forward and somaxconn. See
[scripts/systemd_kernel_settings.py](../scripts/systemd_kernel_settings.py).
Capture precedes any manager boot; the final comparison follows teardown, even
when a case fails. Missing/unreadable/malformed values, changed boot ID or any
changed setting fail closed. The harness never writes/restores a sysctl, including
after a mismatch. Concurrent external changes can fail this invariant; a mismatch
does not by itself attribute the writer. Raw bytes are retained as hexadecimal.

The preflight now exposes --vm-read auto|wsl|ssh and --vm-systemd-pid (default 1),
using the same fixed read-only transport as the matrix. No arbitrary shell or
sysctl-write query is added to that transport. Driver hashes include the shared
snapshot policy. Rust gate inputs are unchanged; new image IDs/manager runs need
coordinator evidence. The portable systemd Python tests passed 106/106, including
five new mocked/source controls; this is not a VM/SLES/manager qualification run.

This is defense against ordinary fixture boot helpers, not a sandbox claim:
privileged manager containers and a shared WSL2 kernel remain the lab model.
Snapshots cover the named settings, not every possible kernel knob. Host/NAS
operation and activation remain unauthorized/OFF; release and coverage gaps stay
open. No sysctl change is an accepted test prerequisite or cleanup action.
