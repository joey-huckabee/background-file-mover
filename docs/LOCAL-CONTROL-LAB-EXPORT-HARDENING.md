# Local control peer and lab export scope

This bounded follow-up addresses the remaining full-review nits. Record
activation stays OFF; no deployment, NAS/VM operation, kernel-setting change,
release qualification or historical stop-failure attribution is introduced.

## Private lifecycle socket

The lifecycle server checks `SO_PEERCRED` with the already-exported
`mover_fs::socket_peer_uid` before reading/parsing a request. Only the service's
effective UID is admitted, in addition to the existing private state directory,
0600 socket and instance checks. A failed peer lookup or foreign UID closes that
connection without requesting a stop or failing the daemon. Root is not an
application-control exception: operators run host-local commands as the service
user, as for account commands. Producer/admin audiences are unchanged.

The focused control uses a real Unix socket pair to check the kernel-reported
same UID and then pins the foreign-UID refusal branch. It does not claim a
cross-UID live-server test or broader authentication qualification.

## Disposable NFS fixture exports

The original E2 server entrypoint, owned restart server, independent endpoint
servers and bounded tmpfs auxiliary exports formerly used a wildcard client.
They now use the **single canonical RFC1918 IPv4 /16 through /30 subnet of the
matching, inspected internal Podman lab network**. Ambiguous, external, multiple,
IPv6 or changed layouts refuse; there is no host-route or wildcard fallback.
The lab remains private, with no published ports. Existing root-squash choices
are unchanged, including no_root_squash only inside this narrowed disposable
fixture scope; these are not production export recommendations.

Creation passes `FILE_MOVER_LAB_EXPORT_CLIENT` from that inventory, and auxiliary
exports revalidate the server value before exportfs. Both entrypoints refuse a
missing/wildcard/malformed selector before creating directories, mounting NFSD
or writing exports. The image marker `file_mover.lab_export_scope=subnet-v1`
is required before creating a server. **Rebuild the existing lab NFSD image**
from `experiments/e2-rustix/Nfs.Containerfile`; stale unmarked images fail clearly.
The marker is a version contract for a trusted fixture build, not an authenticity
or contents proof. Reports retain the image ID and determining helper hash.

Portable tests exercise invalid inventory/selectors, stale-image refusal,
environment construction, auxiliary validation and exact entrypoint printf
output. The two shell-fragment controls explicitly skip when POSIX sh is absent
(they passed on the worker). Only the guard/printf fragments run; no /etc write, exportfs, mount,
container, VM or host network command runs in those controls. Target lab evidence
remains coordinator work; old reports are neither rewritten nor requalified.

## Listener panic wording

STORE-LISTENER-ORDERING.md now distinguishes a normally returning callback from
a panic. A panic drops the deferred response and the owner; the caller receives
WorkerStopped, not a successful write result. No new panic recovery is added.

Worker supplemental validation: portable Python suite **242/242**, including six
new export-scope/guard/printf controls; lifecycle controls **6/6 in each build**;
production/qualification workspace all-test-target compile and Clippy, Rustfmt,
shell syntax, diff and both trace checks passed. No VM/NFSD server was started,
no image rebuilt and no export or sysctl was written. Native/SLES and actual lab
verification remain coordinator evidence.

Real-daemon qualification local controls also passed **2/2**: same-user local
status/clean stop without SQLite/transfer access, and invalid-request/unsafe-name
refusal. This is supplemental; a foreign-UID live-server control is not claimed.
