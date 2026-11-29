# Rust architecture

![Background File Mover runtime architecture](ARCHITECTURE.svg)

Snapshot updated 2026-11-28 for the [read-pool design](DATABASE-READ-POOL-DESIGN.md)
implementation. See [increment 173](RUST-INCREMENT-173.md) for the coordinator's
local measurements, reported SLES CI status and qualification limits.
Update the SVG when listeners, routes, storage or ownership change. Solid shapes
are implemented; dashed shapes are planned or alternative. This diagram describes
the design; it does not claim release readiness. All eight FR release gates remain open.

## Three network audiences, never mixed

| Audience | Transport | Authenticates with | Routes |
|---|---|---|---|
| Producer | `native_ingress.bind`: HTTPS mTLS, or explicit loopback HTTP | Client certificate fingerprint mapped to the configured generator | `POST /api/v2/jobs` only |
| Dashboard admin | `admin_ingress.bind`: separate HTTPS port, server certificate only | Account password, then session cookie + CSRF header | `GET /`, `POST /api/v2/admin/login`, `GET /api/v2/admin/session`, `POST /api/v2/admin/logout`, `GET /api/v2/admin/jobs`, `GET /api/v2/jobs/{id}`, `GET /api/v2/retention`, `GET /api/v2/jobs/{id}/retention`, `GET /api/v2/admin/settings`, `GET /api/v2/admin/events` (live updates), `POST /api/v2/admin/jobs/retry` (reviewed delivery retry), `GET /api/v2/admin/jobs?confirm_action=cancel|clear-history|delete-data&job_ids=…` (confirmation proof), `POST /api/v2/admin/jobs/cancel`, `POST /api/v2/admin/jobs/clear-history`, `POST /api/v2/admin/jobs/delete-data` and `POST /api/v2/admin/jobs/delete-destination-data` (`confirm_action=delete-destination-data`; both off unless `allow_data_deletion`) |
| Trusted local operator | Private Unix socket | Kernel peer UID equals the service UID | `GET /healthz`, job and retention reads, `resume`, `reset-missing` |

Each listener refuses the others' routes. Lifecycle (`control.sock`) and TLS
reload (`tls-reload.sock`) are separate local IPC sockets in the state directory.
With `protected_ingress`, producer and operator use Unix sockets behind a local
proxy UID instead, and there is no TCP listener.

## Request path

1. The accept loop takes a connection (operator first; admin and producer then
   alternate so neither can starve the other) and a permit from the global budget of 8 (producer 6, admin 4, one slot always
   kept for the private operator). TLS runs on a
   fixed executor pool with a 5-second handshake deadline.
2. Strict HTTP/1.1 framing and validation: generator binding, source scope, UUID
   `recording_id` replay and optional expected sizes.
3. The async coordinator records every transition in SQLite (schema 18). All
   filesystem I/O runs in supervised child workers: source-space observer, claim
   worker, delivery worker per recording, bootstrap and enrollment.
4. Recordings are claimed from the source root by rename and published to
   `{recording_id}/` in the destination with a `COMMITTED.json` v2 manifest.
   Originals are never deleted; production NFS is disabled.

## Command and display reads

The single writer Store remains the only owner of writes, decisions and reads
that authorize effects. Admission, producer replays, claims, delivery, cleanup,
retries and every operator/admin action keep that serialized path. Confirmation,
retry-scope and deletion-preview reads also stay there.

Authenticated status/detail, history pages, retention and file-name search submit
directly from async handlers to ReadStore, bypassing the command observer thread.
`database_readers` defaults to 2 (range 1–8); each reader owns a read-only SQLite
connection and a one-slot queue, with at most 2N queued/running queries. Each
request checks the instance guard and uses one read transaction, including cursor
identity. The public request deadline remains two seconds; active reads get a
one-second cancellation budget. Settings and SSE progress snapshots remain in
memory. Query results are for display only and never authorize an action.

The sustained-load test includes a serial status poller reporting p50/p95/p99/max
latency, service_busy and storage_unavailable counts. Ordinary loaded polling
must return successful status within two seconds with both refusal counts zero;
deliberate saturation may return service_busy. The coordinator's WSL comparison
recorded no storage_unavailable over about 3,280 after-change samples in four
runs; a fifth run failed in the separate producer lane. See
[increment 173](RUST-INCREMENT-173.md) for the full comparison and limits.

## Ownership

`InstanceGuard` and the worker epoch give each state database exactly one owner.
They are held until every worker, reader/monitor thread and the password verifier
have actually exited. Reader connections close before the writer; offline state
commands cannot overlap live readers.
Offline commands (bottom of the diagram) take the same guard, so they refuse
while the service runs. The host administrator only provisions the service
account, directories, unit, mounts and firewall; the service refuses root.

## Admin sessions

Sessions live only in memory: at most 64, a single Argon2id verifier thread, five
login attempts per rolling minute, a 30-minute monotonic idle timeout, and global
revocation on logout or password change. Restart clears them. Sessions never affect
transfers. See [admin HTTPS setup](ADMIN-HTTPS-SETUP.md) and the
[session design](dashboard/ADMIN-SESSION-DESIGN.md).

## Further sources

The application is implemented in Rust. Use these current sources:

- [Design direction and crate/process boundaries](RUST-DIRECTION.md).
- [Custody, integrity, publication and recovery protocol](TRANSFER-PROTOCOL.md).
- [Release closure](RUST-RELEASE-CLOSURE.md) and
  [first-release scope](RUST-FIRST-RELEASE.md).

Read each source's implementation and qualification status. A proposed contract,
passing unit test or installation candidate is not production qualification.
All eight release gates remain open. Production NFS/source deletion, migration
apply and UUID/manifest-v2 activation remain disabled. No operational-state
conversion, repair, takeover or deployment is authorized by this documentation.
