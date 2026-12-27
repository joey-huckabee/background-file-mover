//! First local-filesystem claim worker. Blocking calls must run off the executor.
//! Requires one fenced worker, immutable handed-off files and protected parents.
//! Production rejects NFS. The retained opt-in NFS build is for qualification only.

use mover_core::{ClaimIntent, FileSpec, ObjectIdentity};
use mover_store::{Accepted, Store};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, FileType, Mode, OFlags, RenameFlags, Stat},
    io::Errno,
};

#[derive(Debug)]
pub enum ClaimError {
    Io(Errno),
    Operation(&'static str, Errno),
    Store(mover_store::StoreError),
    Blocked(&'static str),
    /// Operator-facing refusal with path context (startup/command preflight).
    /// Persisted diagnostics use a fixed code instead of this text.
    Refused(String),
    MissingSource,
    ExpectedSizeMismatch,
    OutcomeUncertain,
    /// A safe pre-allocation observation became stale; no claim effect occurred.
    ObservationChanged,
}
/// A native ENOSPC from payload copy-write only; not an effect receipt.
/// Caller must also validate its failed copy assignment and retained Intent phase.
pub fn is_payload_capacity_failure(error: &(dyn std::error::Error + 'static)) -> bool {
    payload_io::capacity_failure(error)
}
pub fn failure_diagnostic(error: &(dyn std::error::Error + 'static)) -> String {
    let message = if let Some(e) = error.downcast_ref::<ClaimError>() {
        match e {
            ClaimError::Io(errno) => format!("errno={}", errno.raw_os_error()),
            ClaimError::Operation(operation, errno) => {
                if operation.starts_with("relocate.") || operation.starts_with("staging_") {
                    payload_io::diagnostic(operation, *errno)
                } else {
                    format!("{operation} errno={}", errno.raw_os_error())
                }
            }
            ClaimError::Blocked(reason) => format!("blocked: {reason}"),
            ClaimError::Refused(_) => "blocked: path refused".into(),
            ClaimError::MissingSource => "missing_source".into(),
            ClaimError::ExpectedSizeMismatch => "expected_size_mismatch".into(),
            ClaimError::ObservationChanged => "claim_observation_changed".into(),
            ClaimError::OutcomeUncertain => "worker_outcome_uncertain".into(),
            ClaimError::Store(_) => "store_error".into(),
        }
    } else if let Some(error) = error.downcast_ref::<payload_io::Failure>() {
        error.to_string()
    } else if let Some(errno) = error.downcast_ref::<rustix::io::Errno>() {
        format!("errno={}", errno.raw_os_error())
    } else {
        // Do not echo arbitrary error strings containing paths or payloads.
        "blocked_or_uncertain".into()
    };
    message
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(240)
        .collect()
}
impl std::fmt::Display for ClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(errno) => write!(f, "I/O error: {errno}"),
            Self::Operation(operation, errno) => write!(f, "{operation} failed: {errno}"),
            Self::Store(error) => write!(f, "state database: {error}"),
            Self::Blocked(reason) => write!(f, "refused: {reason}"),
            Self::Refused(message) => f.write_str(message),
            Self::MissingSource => f.write_str("a source file is missing"),
            Self::ExpectedSizeMismatch => {
                f.write_str("a source file's size differs from the expected size")
            }
            Self::ObservationChanged => {
                f.write_str("source observation changed before allocation; retry once stable")
            }
            Self::OutcomeUncertain => {
                f.write_str("worker outcome uncertain; inspect state before retrying")
            }
        }
    }
}
impl std::error::Error for ClaimError {}
impl From<Errno> for ClaimError {
    fn from(e: Errno) -> Self {
        Self::Io(e)
    }
}
impl From<mover_store::StoreError> for ClaimError {
    fn from(e: mover_store::StoreError) -> Self {
        Self::Store(e)
    }
}
type Result<T> = std::result::Result<T, ClaimError>;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK);

/// Compile-time capability, not a runtime authorization or durability guarantee.
pub const fn nfs_qualification_enabled() -> bool {
    cfg!(feature = "nfs-qualification")
}

pub mod account_file;
mod binding;
pub mod credentials;
pub mod ingress;
pub mod log_file;
pub mod terminal;
/// SHA-256 in the existing qualified software provider, formatted as canonical hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
mod mount_profile;
/// Pure, inactive new-producer/v2 codecs; never performs filesystem admission.
pub mod recording_codec;
pub use mount_profile::{MountProfile, NfsMountProfile};
mod backup;
mod bootstrap;
mod custody;
mod instance;
pub use backup::{BackupOutput, validate_inspected_pairing, validate_inspected_state};
pub use manifest::validate_inspected_manifest;
mod worker_epoch;
pub use instance::{INSTANCE_LOCK, InstanceGuard, InstanceOwnership, instance_ownership};
mod enrollment;
mod enrollment_io;
pub use binding::{
    DESTINATION_MARKER, DestinationAuthorization, DestinationBinding, DestinationRole,
    SOURCE_MARKER, SourceAuthorization, SourceBinding, SourceFilesystem, SourceRole,
};
pub use custody::COORDINATOR_LOCK;
pub use enrollment::{
    EnrollmentAuthorization, EnrollmentReceipt, SOURCE_RECEIPT, create_source_enrollment,
};
mod committed_set;
mod destination_discard;
pub use committed_set::{verify_committed_manifest, verify_published_exact};
pub use destination_discard::{
    DestinationTarget, discard_unfinished_destination, published_identity,
};
mod manifest;
mod payload_io;
mod qualification;
mod relocate;
pub use qualification::pause as qualification_pause;
pub use qualification::reactor_pause as qualification_reactor_pause;
pub use qualification::tls_cpu_hold as qualification_tls_cpu_hold;
mod progress;
mod transfer;
pub use bootstrap::{
    BootstrapReceiver, send_bootstrap_lock, send_bound_bootstrap_lock,
    send_destination_bootstrap_lock,
};
pub use manifest::commit_manifest;
pub use manifest::commit_manifest_with_checkpoints;
pub use progress::{
    PROGRESS_INTERVAL, ProgressPhase, ProgressSender, ProgressUpdate, drain_progress,
    progress_pair, receive_progress_channel, send_progress_channel,
};
pub fn destination_unavailable(path: &str) -> bool {
    matches!(
        root(path).and_then(|r| namespace(&r).map(|_| ())),
        Err(ClaimError::Io(Errno::NOENT))
    )
}
pub mod allocation;
pub mod delivery_timing;
pub use manifest::manifest_step_effect_journaled;
pub use manifest::publish_manifest_effect;
pub use manifest::{expected_manifest, manifest_step_effect};
pub use transfer::transfer_one_with_guard;
pub use transfer::{
    DEFAULT_COPY_BUFFER, copy_effect_observed, valid_copy_buffer, verify_effect_observed,
};
pub use transfer::{
    authorize_publication, copy_stage, prepare_transfer, publish_stage, restart_transfer,
    transfer_one, verify_stage,
};
pub use transfer::{copy_effect, deliver_recording_with_payload, verify_effect};
pub use transfer::{deliver_recording, deliver_recording_with_guard, prepare_transfer_file};
pub use transfer::{deliver_recording_with_workers, publish_effect};
pub use transfer::{
    prepare_transfer_effect, prepare_transfer_effect_journaled, published_custody_effect,
    restart_transfer_effect, restart_transfer_effect_journaled,
};

fn observation(s: &Stat) -> ObjectIdentity {
    ObjectIdentity {
        birth_time: None,
        device: s.st_dev,
        inode: s.st_ino,
        uid: s.st_uid,
        size: s.st_size as u64,
        modified_seconds: s.st_mtime,
        modified_nanos: s.st_mtime_nsec,
        links: s.st_nlink,
    }
}
fn owned_directory(fd: &OwnedFd, private: bool) -> Result<ObjectIdentity> {
    Ok(owned_directory_mode(fd, private)?.0)
}
fn owned_directory_mode(fd: &OwnedFd, private: bool) -> Result<(ObjectIdentity, u32)> {
    let s = fs::fstat(fd)?;
    if s.st_uid != rustix::process::geteuid().as_raw()
        || s.st_mode & if private { 0o077 } else { 0o022 } != 0
    {
        return Err(ClaimError::Blocked("directory custody/permissions"));
    }
    Ok((observation(&s), s.st_mode & 0o7777))
}
fn root(path: &str) -> Result<OwnedFd> {
    if !path.starts_with('/') || path == "/" {
        return Err(ClaimError::Blocked("absolute configured root required"));
    }
    let mut dir = fs::open("/", DIRECTORY, Mode::empty())?;
    for part in path[1..].split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(ClaimError::Blocked("noncanonical root"));
        }
        dir = fs::openat(&dir, part, DIRECTORY, Mode::empty())?;
    }
    owned_directory(&dir, false)?;
    // This first slice only qualifies local ext, tmpfs and container overlay.
    // A reachable NFS mount is not a qualified durable/cached recovery endpoint.
    let filesystem = fs::fstatfs(&dir)?.f_type;
    if ![0xef53, 0x01021994, 0x794c7630].contains(&filesystem)
        && !(nfs_qualification_enabled() && filesystem == 0x6969)
    {
        return Err(ClaimError::Blocked(
            "filesystem not qualified for local claim slice",
        ));
    }
    Ok(dir)
}
fn parent(root: &OwnedFd, name: &str) -> Result<(OwnedFd, String)> {
    FileSpec::new(name, None).map_err(|_| ClaimError::Blocked("invalid source name"))?;
    let mut dir = rustix::io::dup(root)?;
    let mut parts = name.split('/').peekable();
    let device = fs::fstat(root)?.st_dev;
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return Ok((dir, part.to_owned()));
        }
        dir = fs::openat(&dir, part, DIRECTORY, Mode::empty())?;
        if owned_directory(&dir, false)?.device != device {
            return Err(ClaimError::Blocked("cross-device traversal"));
        }
    }
    Err(ClaimError::Blocked("empty source name"))
}
fn source(fd: &impl rustix::fd::AsFd) -> Result<ObjectIdentity> {
    source_with_links(fd, 1)
}
// Only the owned relocation reconciler admits the exact two-link intermediate.
fn source_with_links(fd: &impl rustix::fd::AsFd, links: u64) -> Result<ObjectIdentity> {
    let s = fs::fstat(fd)?;
    if FileType::from_raw_mode(s.st_mode) != FileType::RegularFile
        || s.st_size < 0
        || s.st_uid != rustix::process::geteuid().as_raw()
        || s.st_mode & 0o022 != 0
        || s.st_nlink != links
    {
        return Err(ClaimError::Blocked(
            "source must be owned regular file with expected link count",
        ));
    }
    Ok(observation(&s))
}
fn claim_source_observation(fd: &impl rustix::fd::AsFd) -> Result<ObjectIdentity> {
    let mut observed = source(fd)?;
    observed.birth_time = claim_birth_time(fd);
    Ok(observed)
}
// Only these Linux filesystems expose birth time without a client-settable
// creation-time interface. A reported timestamp alone is not custody proof.
fn immutable_birth_filesystem(kind: u64) -> bool {
    matches!(kind, 0xEF53 | 0x58465342 | 0x9123683E | 0x01021994)
}
fn trusted_birth_time(kind: u64, reported: Option<(i64, u32)>) -> Option<(i64, u32)> {
    if immutable_birth_filesystem(kind) {
        reported
    } else {
        None
    }
}
fn claim_birth_time(fd: &impl rustix::fd::AsFd) -> Option<(i64, u32)> {
    let kind = fs::fstatfs(fd).ok()?.f_type as u64;
    if !immutable_birth_filesystem(kind) {
        return None;
    }
    if let Ok(stat) = fs::statx(fd, "", AtFlags::EMPTY_PATH, fs::StatxFlags::BTIME)
        && stat.stx_mask & fs::StatxFlags::BTIME.bits() != 0
        && stat.stx_btime.tv_nsec < 1_000_000_000
    {
        return trusted_birth_time(kind, Some((stat.stx_btime.tv_sec, stat.stx_btime.tv_nsec)));
    }
    None
}
fn same_directory(actual: &ObjectIdentity, expected: &ObjectIdentity) -> Result<()> {
    if actual.device != expected.device
        || actual.inode != expected.inode
        || actual.uid != expected.uid
    {
        return Err(ClaimError::Blocked("directory identity changed"));
    }
    Ok(())
}
fn namespace(root: &OwnedFd) -> Result<OwnedFd> {
    let dir = fs::openat(root, ".file-mover", DIRECTORY, Mode::empty())?;
    if owned_directory(&dir, true)?.device != fs::fstat(root)?.st_dev {
        return Err(ClaimError::Blocked("claim namespace on another device"));
    }
    Ok(dir)
}

/// Cooperative singleton custody. The regular lock is not a storage fence.
/// Production still rejects NFS; qualification uses the same inherited description.
pub struct LocalClaimLock {
    instance: Option<std::sync::Arc<InstanceGuard>>,
    path: String,
    root: ObjectIdentity,
    namespace: ObjectIdentity,
    lock: ObjectIdentity,
    authorization: Option<SourceAuthorization>,
    destination_authorization: Option<DestinationAuthorization>,
    _held: OwnedFd,
}
/// Check inherited regular-file lock descriptions before child effects.
/// Source child only. Caller validates inherited custody before and after.
pub fn source_space_statistics(
    path: &str,
    authorization: &SourceAuthorization,
) -> Result<mover_core::SpaceStatistics> {
    authorization.validate(path)?;
    let directory = root(path)?;
    let identity = owned_directory(&directory, false)?;
    let stats = fs::fstatvfs(&directory)?;
    authorization.validate(path)?;
    same_directory(&owned_directory(&root(path)?, false)?, &identity)?;
    Ok(mover_core::SpaceStatistics {
        available_blocks: stats.f_bavail,
        total_blocks: stats.f_blocks,
        fragment_size: stats.f_frsize,
    })
}

/// Effective uid of the process on the other end of a connected Unix socket
/// (SO_PEERCRED), for local control endpoints that admit only the owner.
pub fn socket_peer_uid(socket: &impl rustix::fd::AsFd) -> std::io::Result<u32> {
    Ok(rustix::net::sockopt::socket_peercred(socket)?.uid.as_raw())
}
/// This process's effective uid.
pub fn effective_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}
pub fn validate_payload_locks(source_path: &str, destination_path: &str) -> Result<()> {
    validate_source_lock(source_path)?;
    validate_destination_lock(destination_path)
}
/// The worker's inherited stdin must be `path`'s coordinator lock description.
pub fn validate_source_lock(path: &str) -> Result<()> {
    inherited_lock(path, rustix::io::dup(std::io::stdin())?)
}
/// The worker's inherited stdout must be `path`'s coordinator lock description
/// (the destination's in shared delivery custody).
pub fn validate_destination_lock(path: &str) -> Result<()> {
    inherited_lock(path, rustix::io::dup(std::io::stdout())?)
}
fn inherited_lock(path: &str, held: OwnedFd) -> Result<()> {
    let expected = namespace(&root(path)?)?;
    custody::validate(&expected, &held)?;
    custody::exclusive(&held)?;
    custody::validate(&expected, &held)?;
    Ok(())
}
/// Bound workers check profile/custody before any payload traversal. Unbound
/// legacy local workers must never become an NFS authorization bypass.
pub fn validate_worker_source(
    path: &str,
    authorization: Option<&SourceAuthorization>,
) -> Result<()> {
    match authorization {
        Some(a) => a.validate(path),
        None => refuse_unbound_nfs(path),
    }
}
pub fn refuse_unbound_nfs(path: &str) -> Result<()> {
    if fs::fstatfs(&root(path)?)?.f_type == 0x6969 {
        return Err(ClaimError::Blocked(
            "bound NFS worker authorization required",
        ));
    }
    Ok(())
}
impl LocalClaimLock {
    pub fn attach_instance(&mut self, instance: std::sync::Arc<InstanceGuard>) -> Result<()> {
        instance.validate()?;
        if self.instance.is_some() {
            return Err(ClaimError::Blocked("instance already attached"));
        }
        self.instance = Some(instance);
        Ok(())
    }
    pub fn instance(&self) -> Result<&std::sync::Arc<InstanceGuard>> {
        self.instance
            .as_ref()
            .ok_or(ClaimError::Blocked("local instance ownership required"))
    }

    pub fn source_path(&self) -> &str {
        &self.path
    }
    pub fn matches_path(&self, path: &str) -> bool {
        self.path == path
    }
    /// Duplicate the same locked open description for a child process. The lock
    /// survives coordinator death until the last parent/child copy is closed.
    pub fn inherit(&self) -> std::io::Result<std::fs::File> {
        use std::os::fd::AsFd;
        Ok(std::fs::File::from(
            self._held.as_fd().try_clone_to_owned()?,
        ))
    }
    pub fn acquire(path: &str) -> Result<Self> {
        let root = root(path)?;
        let namespace = namespace(&root)?;
        let held = custody::open(&namespace)?;
        custody::exclusive(&held)?;
        let lock = custody::validate(&namespace, &held)?;
        Ok(Self {
            instance: None,
            path: path.into(),
            root: owned_directory(&root, false)?,
            namespace: owned_directory(&namespace, true)?,
            lock,
            authorization: None,
            destination_authorization: None,
            _held: held,
        })
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(authorization) = &self.authorization {
            authorization.validate(&self.path)?;
        }
        if let Some(authorization) = &self.destination_authorization {
            authorization.validate(&self.path)?;
        }
        let root = root(&self.path)?;
        same_directory(&owned_directory(&root, false)?, &self.root)?;
        let namespace = namespace(&root)?;
        same_directory(&owned_directory(&namespace, true)?, &self.namespace)?;
        if custody::validate(&namespace, &self._held)? != self.lock {
            return Err(ClaimError::Blocked("coordinator lock observation changed"));
        }
        custody::exclusive(&self._held)?;
        Ok(())
    }
    pub fn validate_path(&self, path: &str) -> Result<()> {
        if self.path != path {
            return Err(ClaimError::Blocked("source scope changed"));
        }
        self.validate()
    }
}

/// Allocate an exclusive private directory, without moving any source data.
/// Administrator must first provision root/.file-mover as a service-owned 0700
/// directory. Allocation failure or a crash before begin_claim leaves an orphan
/// that blocks reuse; this API never adopts or deletes an existing directory.
/// Low-level library primitive: the executable's claim parent journals before
/// allocation. Calling this helper alone is not that durable coordinator.
pub fn prepare(job: &Accepted, index: usize) -> Result<ClaimIntent> {
    prepare_checked(None, job, index)
}
fn prepare_checked(store: Option<&Store>, job: &Accepted, index: usize) -> Result<ClaimIntent> {
    let file = job
        .recording
        .submission()
        .files()
        .get(index)
        .ok_or(ClaimError::Blocked("unknown file"))?;
    let source_name = if job.context.source_relative_directory.is_empty() {
        file.relative_path().to_owned()
    } else {
        format!(
            "{}/{}",
            job.context.source_relative_directory,
            file.relative_path()
        )
    };
    let observation = observe_claim(
        job.job_id,
        index,
        &job.context.source_root_path,
        &source_name,
        file.expected_size(),
    )?;
    if let Some(store) = store {
        store.claim_capacity(observation.intent.source.size)?;
    }
    allocate_claim(&observation)
}
/// Ephemeral pre-effect observations; modes are not added to persisted identity
/// encodings or ClaimIntent. No serialized legacy custody changes.
#[derive(Clone, Debug)]
pub struct ClaimObservation {
    pub intent: ClaimIntent,
    pub directory_modes: [u32; 3],
}
/// Observation only: area describes the namespace until allocation.
pub fn observe_claim(
    job_id: i64,
    index: usize,
    root_path: &str,
    source_name: &str,
    expected_size: Option<u64>,
) -> Result<ClaimObservation> {
    if job_id <= 0 || index >= 256 {
        return Err(ClaimError::Blocked("invalid claim assignment"));
    }
    let root = root(root_path)?;
    let namespace = namespace(&root)?;
    let (parent, name) = parent(&root, source_name).map_err(|error| match error {
        ClaimError::Io(Errno::NOENT) => ClaimError::MissingSource,
        other => other,
    })?;
    let file_fd = fs::openat(&parent, name.as_str(), FILE, Mode::empty()).map_err(|error| {
        if error == Errno::NOENT {
            ClaimError::MissingSource
        } else {
            error.into()
        }
    })?;
    let source = claim_source_observation(&file_fd)?;
    if source.device != fs::fstat(&root)?.st_dev {
        return Err(ClaimError::Blocked("cross-device source"));
    }
    if expected_size.is_some_and(|n| n != source.size) {
        return Err(ClaimError::ExpectedSizeMismatch);
    }
    let (root_identity, root_mode) = owned_directory_mode(&root, false)?;
    let (parent_identity, parent_mode) = owned_directory_mode(&parent, false)?;
    let (namespace_identity, namespace_mode) = owned_directory_mode(&namespace, true)?;
    Ok(ClaimObservation {
        directory_modes: [root_mode, parent_mode, namespace_mode],
        intent: ClaimIntent {
            job_id,
            file_index: index,
            root_path: root_path.into(),
            source_name: source_name.into(),
            private_name: format!("{job_id}-{index}"),
            root: root_identity,
            parent: parent_identity,
            area: namespace_identity,
            source,
        },
    })
}
fn same_allocation_directory(
    actual: &ObjectIdentity,
    expected: &ObjectIdentity,
    actual_mode: u32,
    expected_mode: u32,
) -> Result<()> {
    same_directory(actual, expected)?;
    if actual_mode != expected_mode {
        return Err(ClaimError::Blocked(
            "claim directory mode changed before allocation",
        ));
    }
    Ok(())
}
pub fn allocate_claim(observation: &ClaimObservation) -> Result<ClaimIntent> {
    allocate_claim_report(observation).map(|(intent, _)| intent)
}
/// Actual mode and identity are captured from the created, synced directory.
pub fn allocate_claim_report(observation: &ClaimObservation) -> Result<(ClaimIntent, u32)> {
    allocate_claim_reported(observation, &mut false)
}
/// The flag is cleared BEFORE invoking mkdir, including errors/unknown results.
pub fn allocate_claim_reported(
    observation: &ClaimObservation,
    no_create: &mut bool,
) -> Result<(ClaimIntent, u32)> {
    *no_create = true;
    qualification_pause("claim_allocate")?;
    let observed = &observation.intent;
    let fresh = observe_claim(
        observed.job_id,
        observed.file_index,
        &observed.root_path,
        &observed.source_name,
        None,
    )?;
    if fresh.intent.private_name != observed.private_name {
        return Err(ClaimError::Blocked("invalid allocation observation"));
    }
    for ((actual, expected), (actual_mode, expected_mode)) in
        [&fresh.intent.root, &fresh.intent.parent, &fresh.intent.area]
            .into_iter()
            .zip([&observed.root, &observed.parent, &observed.area])
            .zip(
                fresh
                    .directory_modes
                    .into_iter()
                    .zip(observation.directory_modes),
            )
    {
        same_allocation_directory(actual, expected, actual_mode, expected_mode)?;
    }
    // Exact file identity/size/mtime/link checks remain mandatory. A safely
    // observed changed file is retryable, but is never allocated or claimed.
    if !fresh
        .intent
        .source
        .same_object_observation(&observed.source)
    {
        return Err(ClaimError::ObservationChanged);
    }
    let root = root(&observed.root_path)?;
    let namespace = namespace(&root)?;
    let private_name = &observed.private_name;
    *no_create = false;
    fs::mkdirat(&namespace, private_name.as_str(), Mode::RWXU)?;
    qualification_pause("claim_allocation_created")?;
    #[cfg(feature = "nfs-qualification")]
    if std::env::var("FILE_MOVER_QUALIFICATION_CLAIM_SYNC_FAILURE")
        .ok()
        .as_deref()
        == Some("1")
    {
        return Err(ClaimError::Operation("allocation.sync_area", Errno::IO));
    }
    let area = fs::openat(&namespace, private_name.as_str(), DIRECTORY, Mode::empty())?;
    fs::fsync(&area)?;
    fs::fsync(&namespace)?;
    fs::fsync(&root)?;
    let mut allocated = observed.clone();
    let (identity, mode) = owned_directory_mode(&area, true)?;
    if mode != 0o700 {
        return Err(ClaimError::Blocked("claim allocation mode refused"));
    }
    allocated.area = identity;
    qualification_pause("claim_allocation_synced")?;
    Ok((allocated, mode))
}

/// Release an allocation whose claim intent was never recorded (a timer
/// retry refused at `begin_claim`: deadline or cancellation arrived after
/// Allocate). Removes the private area only if it is still exactly the
/// allocated directory and empty (plain `rmdir`), then syncs the namespace.
/// Only an identity-checked removal followed by namespace sync is proof of
/// removal. An absent name is uncertain (rename or remote negative lookup);
/// the journal owner must retain Retiring. Ok(false) means not empty, kept.
pub fn release_claim_allocation_observed(
    allocated: &ClaimIntent,
    expected_namespace: &ObjectIdentity,
    modes: [u32; 3],
) -> Result<bool> {
    let root = root(&allocated.root_path)?;
    let (parent, _) = parent(&root, &allocated.source_name)?;
    let namespace = namespace(&root)?;
    for ((actual, expected), mode) in [&root, &parent, &namespace]
        .into_iter()
        .zip([&allocated.root, &allocated.parent, expected_namespace])
        .zip(modes)
    {
        let (identity, actual_mode) = owned_directory_mode(actual, false)?;
        same_allocation_directory(&identity, expected, actual_mode, mode)?;
    }
    release_claim_allocation_inner(allocated, false)
}

/// Legacy unjournaled release accepts absence; never use it to retire a journal row.
pub fn release_claim_allocation(allocated: &ClaimIntent) -> Result<bool> {
    release_claim_allocation_inner(allocated, true)
}
fn release_claim_allocation_inner(allocated: &ClaimIntent, absent_ok: bool) -> Result<bool> {
    let root = root(&allocated.root_path)?;
    same_directory(&owned_directory(&root, false)?, &allocated.root)?;
    let namespace = namespace(&root)?;
    let name = allocated.private_name.as_str();
    let area = match fs::openat(&namespace, name, DIRECTORY, Mode::empty()) {
        Err(Errno::NOENT) if absent_ok => {
            fs::fsync(&namespace)
                .map_err(|e| ClaimError::Operation("release.sync_namespace", e))?;
            return Ok(true);
        }
        other => other.map_err(|e| ClaimError::Operation("release.open_area", e))?,
    };
    let (identity, mode) = owned_directory_mode(&area, true)?;
    if mode != 0o700 {
        return Err(ClaimError::Blocked("release allocation mode changed"));
    }
    same_directory(&identity, &allocated.area)?;
    match fs::unlinkat(&namespace, name, AtFlags::REMOVEDIR) {
        Ok(()) => {
            qualification_pause("claim_allocation_removed")?;
            fs::fsync(&namespace)
                .map_err(|e| ClaimError::Operation("release.sync_namespace", e))?;
            Ok(true)
        }
        Err(Errno::NOTEMPTY | Errno::EXIST) => Ok(false),
        Err(e) => Err(ClaimError::Operation("release.remove_area", e)),
    }
}

/// Apply or reconcile a COMMITTED intent. Caller must fence all other workers.
/// Errors after an effect are uncertain: retain intent and reconcile; never undo.
/// Unsupported NOREPLACE uses exclusive link/unlink with owned alias recovery.
pub fn apply(store: &Store, intent: &ClaimIntent) -> Result<()> {
    if store.claim_intent(intent.job_id, intent.file_index)? != Some((intent.clone(), false)) {
        return Err(ClaimError::Blocked(
            "matching committed unfinished intent required",
        ));
    }
    apply_claim_effect(intent)
}
/// Caller must persist the exact unfinished intent before assigning this effect.
pub fn apply_claim_effect(intent: &ClaimIntent) -> Result<()> {
    #[cfg(feature = "nfs-qualification")]
    let _scope = qualification::ClaimScope::enter(intent.file_index);
    qualification_pause("claim_apply")?;
    if intent.private_name != format!("{}-{}", intent.job_id, intent.file_index) {
        return Err(ClaimError::Blocked("invalid operation name"));
    }
    let root = root(&intent.root_path)?;
    same_directory(&owned_directory(&root, false)?, &intent.root)?;
    let (parent, name) = parent(&root, &intent.source_name)?;
    same_directory(&owned_directory(&parent, false)?, &intent.parent)?;
    let namespace = namespace(&root)?;
    let area = fs::openat(
        &namespace,
        intent.private_name.as_str(),
        DIRECTORY,
        Mode::empty(),
    )?;
    same_directory(&owned_directory(&area, true)?, &intent.area)?;
    let claimed = relocate::owned(
        &parent,
        &name,
        &area,
        "data",
        &intent.source,
        &mut |_| {},
        "claim_link",
    )?
    .fd;
    if !claim_source_observation(&claimed)?.same_object_observation(&intent.source) {
        return Err(ClaimError::Blocked("foreign/changed private claim"));
    }
    match fs::statat(&parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => (),
        _ => {
            return Err(ClaimError::Blocked(
                "original name remains or absence uncertain",
            ));
        }
    }
    fs::fsync(&claimed)?;
    fs::fsync(&area)?;
    fs::fsync(&parent)?;
    fs::fsync(&namespace)?;
    Ok(())
}
pub fn validate_claim_scope(intent: &ClaimIntent) -> Result<()> {
    let root = root(&intent.root_path)?;
    same_directory(&owned_directory(&root, false)?, &intent.root)
}

/// Legacy synchronous helper for tests only: bypasses the executable's
/// pre-effect allocation/object-fence protocol. Never use as a runtime actor.
/// No transaction spans filesystem operations.
pub fn claim(store: &Store, job_id: i64, index: usize) -> Result<Accepted> {
    let job = store
        .get(job_id)?
        .ok_or(ClaimError::Blocked("unknown job"))?;
    let intent = match store.claim_intent(job_id, index)? {
        Some((_, true)) => return Ok(job), // Never inspect a producer's reused path.
        Some((intent, false)) => intent,
        None => {
            let intent = prepare_checked(Some(store), &job, index)?;
            store.begin_claim(&intent)?;
            intent
        }
    };
    apply(store, &intent)?;
    Ok(store.finish_claim(&intent)?)
}

#[cfg(feature = "nfs-qualification")]
pub fn source_space_unavailable_fault() -> ClaimError {
    ClaimError::Io(Errno::IO)
}

/// Result of discarding a retained source copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discarded {
    /// The exact retained copy was unlinked by this call.
    Removed,
    /// No retained copy exists any more (nothing was removed by this call).
    AlreadyAbsent,
}

/// Delete the mover's private retained copy of one claimed source file
/// (admin "delete retained data"). Only that exact object can be removed: the
/// source root and private area must match their recorded identities, the file
/// must match the claimed object identity, and after the unlink the still-open
/// handle must have zero links, proving the removed name was that object. The
/// producer's original path, other jobs' areas and destination output are never
/// opened. The emptied private area directory is removed; anything unexpected
/// left in it stays.
pub fn discard_retained_source(intent: &ClaimIntent) -> Result<Discarded> {
    Ok(discard_retained_source_report(intent)?.0)
}
/// As discard_retained_source, reporting a kept nonempty private directory.
/// No entry enumeration or extra deletion; the flag is not a removal authority.
pub fn discard_retained_source_report(intent: &ClaimIntent) -> Result<(Discarded, bool)> {
    let root = root(&intent.root_path)?;
    same_directory(&owned_directory(&root, false)?, &intent.root)?;
    let namespace = namespace(&root)?;
    let area = match fs::openat(
        &namespace,
        intent.private_name.as_str(),
        DIRECTORY,
        Mode::empty(),
    ) {
        Err(Errno::NOENT) => {
            // Make the area's absence durable before acknowledging it.
            fs::fsync(&namespace)
                .map_err(|e| ClaimError::Operation("discard.sync_namespace", e))?;
            return Ok((Discarded::AlreadyAbsent, false));
        }
        other => other.map_err(|e| ClaimError::Operation("discard.open_area", e))?,
    };
    same_directory(&owned_directory(&area, true)?, &intent.area)?;
    let fd = match fs::openat(&area, "data", FILE, Mode::empty()) {
        Err(Errno::NOENT) => {
            // The copy's absence must be durable even if the area stays.
            fs::fsync(&area).map_err(|e| ClaimError::Operation("discard.sync_area", e))?;
            let kept = remove_empty_area(&namespace, intent)?;
            return Ok((Discarded::AlreadyAbsent, kept));
        }
        other => other.map_err(|e| ClaimError::Operation("discard.open_copy", e))?,
    };
    if !claim_source_observation(&fd)?.same_object_observation(&intent.source) {
        return Err(ClaimError::Blocked("retained copy changed; not deleted"));
    }
    fs::unlinkat(&area, "data", AtFlags::empty())
        .map_err(|e| ClaimError::Operation("discard.unlink", e))?;
    let links = fs::fstat(&fd)
        .map_err(|e| ClaimError::Operation("discard.verify", e))?
        .st_nlink;
    if links != 0 {
        return Err(ClaimError::Blocked(
            "removed name was not the retained copy",
        ));
    }
    fs::fsync(&area).map_err(|e| ClaimError::Operation("discard.sync_area", e))?;
    let kept = remove_empty_area(&namespace, intent)?;
    Ok((Discarded::Removed, kept))
}
fn remove_empty_area(namespace: &OwnedFd, intent: &ClaimIntent) -> Result<bool> {
    match fs::unlinkat(namespace, intent.private_name.as_str(), AtFlags::REMOVEDIR) {
        Ok(()) => {
            fs::fsync(namespace).map_err(|e| ClaimError::Operation("discard.sync_namespace", e))?;
            Ok(false)
        }
        // Something unexpected is still inside: keep it.
        Err(Errno::NOTEMPTY | Errno::EXIST) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(e) => Err(ClaimError::Operation("discard.remove_area", e)),
    }
}

/// Private custody only: never opens a producer's possibly reused original path.
pub fn validate_claimed_object(intent: &ClaimIntent) -> Result<()> {
    transfer::claimed_intent(intent)
        .map(|_| ())
        .map_err(|_| ClaimError::Blocked("claimed object changed"))
}

#[cfg(test)]
mod display_tests {
    use super::ClaimError;
    #[test]
    fn user_facing_errors_are_text_not_debug() {
        assert_eq!(ClaimError::Blocked("x").to_string(), "refused: x");
        assert_eq!(ClaimError::Refused("why".into()).to_string(), "why");
        for e in [
            ClaimError::MissingSource,
            ClaimError::OutcomeUncertain,
            ClaimError::Blocked("y"),
        ] {
            let text = e.to_string();
            assert!(!text.contains('(') && !text.contains('"'), "{text}");
        }
    }
}

#[cfg(test)]
mod allocation_identity_tests {
    use super::*;
    #[test]
    fn client_settable_and_unknown_filesystems_never_supply_birth_evidence() {
        for kind in [0x6969, 0xFF534D42, 0xFE534D42, 0x5346544e, 0, u64::MAX] {
            assert_eq!(trusted_birth_time(kind, Some((123, 456))), None, "{kind:x}");
        }
        for kind in [0xEF53, 0x58465342, 0x9123683E, 0x01021994] {
            assert_eq!(trusted_birth_time(kind, Some((123, 456))), Some((123, 456)));
            assert_eq!(trusted_birth_time(kind, None), None);
        }
    }
    #[test]
    fn claim_birth_time_is_captured_from_the_open_descriptor_or_absent() {
        use std::os::unix::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("claim-birth-{}", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let observed = claim_source_observation(&file).unwrap();
        let expected = fs::statx(&file, "", AtFlags::EMPTY_PATH, fs::StatxFlags::BTIME)
            .ok()
            .filter(|s| s.stx_mask & fs::StatxFlags::BTIME.bits() != 0)
            .map(|s| (s.stx_btime.tv_sec, s.stx_btime.tv_nsec));
        let expected = trusted_birth_time(fs::fstatfs(&file).unwrap().f_type as u64, expected);
        assert_eq!(observed.birth_time, expected);
        assert_eq!(ObjectIdentity::decode(&observed.encode()), Some(observed));
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn allocation_directory_identity_ignores_contents_but_requires_owner_mode_and_inode() {
        let expected = ObjectIdentity {
            birth_time: None,
            device: 1,
            inode: 2,
            uid: 1000,
            size: 4096,
            modified_seconds: 1,
            modified_nanos: 2,
            links: 3,
        };
        let mut changed = expected.clone();
        changed.size += 1;
        changed.modified_seconds += 1;
        changed.modified_nanos += 1;
        changed.links += 1;
        assert!(same_allocation_directory(&changed, &expected, 0o700, 0o700).is_ok());
        assert!(same_allocation_directory(&changed, &expected, 0o750, 0o700).is_err());
        changed.device += 1;
        assert!(same_allocation_directory(&changed, &expected, 0o700, 0o700).is_err());
        changed.device = expected.device;
        changed.inode += 1;
        assert!(same_allocation_directory(&changed, &expected, 0o700, 0o700).is_err());
        changed.inode = expected.inode;
        changed.uid += 1;
        assert!(same_allocation_directory(&changed, &expected, 0o700, 0o700).is_err());
    }
}
