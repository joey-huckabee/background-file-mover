//! One-object destination creates. The journal lives in the coordinator, not here.
pub mod recovery;
use super::*;
use mover_store::allocations::{
    AllocationBoundary, AllocationKind, AllocationObservation, AllocationPhase, AllocationReceipt,
    AllocationRecord, allocation_checkpoint, allocation_digest,
};
pub type AllocationResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub trait AllocationSink {
    /// Optional bounded chain plan. Default retains per-object durability.
    fn begin_chain(
        &mut self,
        _: &mover_core::Transfer,
        _: &AllocationObservation,
    ) -> AllocationResult<()> {
        Ok(())
    }
    fn receipts_deferred(&self) -> bool {
        false
    }
    /// Only the pre-READY reconciliation session may reuse a positive receipt.
    fn resuming(&self) -> bool {
        false
    }
    /// Repeating an old Prepared descriptor requires reliable local absence.
    fn replaying(&self, _: &AllocationRecord) -> bool {
        false
    }
    fn prepare(
        &mut self,
        observation: &AllocationObservation,
    ) -> AllocationResult<AllocationRecord>;
    /// Positive child outcome: no create syscall ran, or its exclusive create
    /// returned EEXIST on a proven non-NFS parent. Unknown/after-create failures
    /// and NFS EEXIST must never call this.
    fn no_create(&mut self, record: &AllocationRecord) -> AllocationResult<()>;
    fn receipt(
        &mut self,
        record: &AllocationRecord,
        receipt: &AllocationReceipt,
    ) -> AllocationResult<()>;
    /// A bounded, already-Attached writer snapshot may avoid a redundant
    /// lookup. Caller still checks fresh named identity/mode and ancestry.
    fn known_directory(
        &self,
        _: &AllocationObservation,
        _: &ObjectIdentity,
        _: u32,
    ) -> AllocationResult<bool> {
        Ok(false)
    }
    fn existing(
        &mut self,
        observation: &AllocationObservation,
        object: &ObjectIdentity,
    ) -> AllocationResult<()>;
}
pub fn checkpoint(stage: &'static str) -> std::io::Result<()> {
    crate::delivery_timing::point(stage);
    qualification_pause(stage).map_err(std::io::Error::other)
}
// Pin every traversed directory in memory while the writer commits. The durable
// descriptor pins root/immediate parent/namespace; layout receipts pin each new
// component. A moved parent, swapped recording area or changed mode must refuse
// before create, and again before a positive receipt.
fn path_snapshot(
    t: &mover_core::Transfer,
    root: &OwnedFd,
    parent: &OwnedFd,
    namespace_fd: &OwnedFd,
    observation: &AllocationObservation,
) -> AllocationResult<Vec<(u64, u64, u32, u32)>> {
    let fresh_root = super::root(&t.destination_root)?;
    let fresh_namespace = namespace(&fresh_root)?;
    for (fd, wanted, mode) in [
        (root, &observation.root, observation.directory_modes[0]),
        (
            &fresh_root,
            &observation.root,
            observation.directory_modes[0],
        ),
        (parent, &observation.parent, observation.directory_modes[1]),
        (
            namespace_fd,
            &observation.namespace,
            observation.directory_modes[2],
        ),
        (
            &fresh_namespace,
            &observation.namespace,
            observation.directory_modes[2],
        ),
    ] {
        let (actual, actual_mode) = owned_directory_mode(fd, false)?;
        same_allocation_directory(&actual, wanted, actual_mode, mode)?;
    }
    let components = observation.relative_path.split('/').collect::<Vec<_>>();
    let mut current = rustix::io::dup(&fresh_root)?;
    let mut chain = Vec::new();
    for (index, component) in components[..components.len() - 1].iter().enumerate() {
        current = fs::openat(&current, *component, DIRECTORY, Mode::empty())?;
        let private = index == 0 || components.get(1) == Some(&".staging");
        let (object, mode) = owned_directory_mode(&current, private)?;
        if object.device != observation.root.device {
            return Err("layout mount changed".into());
        }
        if index == 0 {
            same_directory(&object, &t.area)?;
        }
        chain.push((object.device, object.inode, object.uid, mode));
    }
    let (actual, mode) = owned_directory_mode(&current, false)?;
    same_allocation_directory(
        &actual,
        &observation.parent,
        mode,
        observation.directory_modes[1],
    )?;
    Ok(chain)
}
fn local_eexist(parent: &OwnedFd) -> bool {
    // NFS MKDIR can succeed, lose its reply, then return EEXIST on replay
    // after a duplicate-request-cache miss. Neither that nor failed fstatfs
    // proves non-creation. Inspect the pinned parent, never a pathname.
    let local = fs::fstatfs(parent).is_ok_and(|s| s.f_type != 0x6969);
    #[cfg(feature = "nfs-qualification")]
    if std::env::var("FILE_MOVER_QUALIFICATION_DESTINATION_NFS_EEXIST")
        .ok()
        .as_deref()
        == Some("1")
    {
        // Fail-closed policy injection only; never converts NFS to local.
        return false;
    }
    local
}
fn exclusive<T>(
    parent: &OwnedFd,
    sink: &mut dyn AllocationSink,
    record: &AllocationRecord,
    operation: &'static str,
    call: impl FnOnce() -> rustix::io::Result<T>,
) -> AllocationResult<T> {
    let mut no_create = true;
    let result = payload_io::native(operation, || {
        // Clear BEFORE entering the syscall. Only non-NFS EEXIST restores
        // NoCreate. A failed/lost/ambiguous result is not rollback.
        no_create = false;
        let result = call();
        if matches!(&result, Err(Errno::EXIST)) && local_eexist(parent) {
            no_create = true;
        }
        result
    });
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if no_create {
                sink.no_create(record)?;
            }
            Err(error.into())
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub(super) fn create(
    t: &mover_core::Transfer,
    root: &OwnedFd,
    parent: &OwnedFd,
    relative: &str,
    kind: AllocationKind,
    shared: bool,
    sink: &mut dyn AllocationSink,
) -> AllocationResult<OwnedFd> {
    let name = relative
        .rsplit('/')
        .next()
        .ok_or("missing allocation name")?;
    let namespace = namespace(root)?;
    let (root_object, root_mode) = owned_directory_mode(root, false)?;
    let (parent_object, parent_mode) = owned_directory_mode(parent, false)?;
    let (namespace_object, namespace_mode) = owned_directory_mode(&namespace, true)?;
    let directory = kind == AllocationKind::Directory;
    let observation = AllocationObservation {
        kind,
        job_id: t.job_id,
        file_index: if directory || kind == AllocationKind::Manifest {
            -1
        } else {
            t.file_index as i64
        },
        attempt: if directory { 0 } else { t.attempt },
        root_path: t.destination_root.clone(),
        relative_path: relative.into(),
        root: root_object,
        parent: parent_object,
        namespace: namespace_object,
        directory_modes: [root_mode, parent_mode, namespace_mode],
        source_name: None,
        source: None,
        expected_size: None,
        size_policy_enabled: false,
    };
    observation.encode()?;
    if shared && directory {
        match fs::openat(parent, name, DIRECTORY, Mode::empty()) {
            Ok(fd) => {
                let object = owned_directory(&fd, false)?;
                if object.device != observation.root.device {
                    return Err("layout mount changed".into());
                }
                let before = path_snapshot(t, root, parent, &namespace, &observation)?;
                let mode = fs::fstat(&fd)?.st_mode & 0o7777;
                if !sink.known_directory(&observation, &object, mode)? {
                    sink.existing(&observation, &object)?;
                }
                if path_snapshot(t, root, parent, &namespace, &observation)? != before {
                    return Err(ClaimError::ObservationChanged.into());
                }
                let named = fs::openat(parent, name, DIRECTORY, Mode::empty())?;
                same_directory(&owned_directory(&named, false)?, &object)?;
                if fs::fstat(&named)?.st_mode & 0o7777 != mode {
                    return Err(ClaimError::ObservationChanged.into());
                }
                return Ok(fd);
            }
            Err(Errno::NOENT) => (),
            Err(e) => return Err(ClaimError::Operation("staging_parent_open", e).into()),
        }
    }
    let observed_path = path_snapshot(t, root, parent, &namespace, &observation)?;
    sink.begin_chain(t, &observation)?;
    let prepared = sink.prepare(&observation)?;
    let same_scope = if sink.resuming() {
        mover_store::allocations::same_allocation_scope(&prepared.observation, &observation)
    } else {
        prepared.observation == observation
    };
    if !same_scope || prepared.id <= 0 {
        return Err("invalid allocation permission".into());
    }
    if sink.resuming() && prepared.phase == AllocationPhase::Receipted {
        let receipt = prepared
            .receipt
            .as_ref()
            .ok_or("missing recovery receipt")?;
        if receipt.allocation_id != prepared.id
            || !receipt.synced
            || receipt.descriptor_sha256
                != allocation_digest(&prepared.authorization, &prepared.observation)?
        {
            return Err("invalid recovery receipt".into());
        }
        let fd = fs::openat(
            parent,
            name,
            if directory { DIRECTORY } else { FILE },
            Mode::empty(),
        )?;
        let actual = if directory {
            owned_directory(&fd, true)?
        } else {
            source(&fd)?
        };
        if (actual.device, actual.inode, actual.uid)
            != (
                receipt.object.device,
                receipt.object.inode,
                receipt.object.uid,
            )
            || !directory && actual != receipt.object
            || fs::fstat(&fd)?.st_mode & 0o7777 != receipt.mode
        {
            return Err("recovery object changed".into());
        }
        if path_snapshot(t, root, parent, &namespace, &prepared.observation)? != observed_path {
            return Err(ClaimError::ObservationChanged.into());
        }
        return Ok(fd);
    }
    if prepared.phase != AllocationPhase::Prepared || prepared.receipt.is_some() {
        return Err("invalid allocation permission".into());
    }
    if sink.replaying(&prepared) && fs::fstatfs(root)?.f_type == 0x6969 {
        return Err("remote exclusive absence is not established".into());
    }
    // The original committed descriptor remains the digest authority after
    // restart; mutable directory metadata must not rewrite that descriptor.
    let observation = prepared.observation.clone();
    let before_create = (|| -> AllocationResult<()> {
        qualification_pause(allocation_checkpoint(
            kind,
            relative,
            AllocationBoundary::Prepared,
        ))?;
        if path_snapshot(t, root, parent, &namespace, &observation)? != observed_path {
            return Err(ClaimError::ObservationChanged.into());
        }
        Ok(())
    })();
    if let Err(error) = before_create {
        sink.no_create(&prepared)?;
        return Err(error);
    }
    let create_timing = crate::delivery_timing::span(
        "allocation_create",
        t.job_id,
        t.file_index as i64,
        prepared.id,
    );
    let fd = if directory {
        exclusive(parent, sink, &prepared, "staging_directory_create", || {
            fs::mkdirat(parent, name, Mode::RWXU)
        })?;
        qualification_pause(allocation_checkpoint(
            kind,
            relative,
            AllocationBoundary::Created,
        ))?;
        fs::openat(parent, name, DIRECTORY, Mode::empty())?
    } else {
        let operation = if kind == AllocationKind::Manifest {
            "manifest_allocate"
        } else {
            "staging_allocate"
        };
        let fd = exclusive(parent, sink, &prepared, operation, || {
            fs::openat(
                parent,
                name,
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
        })?;
        qualification_pause(allocation_checkpoint(
            kind,
            relative,
            AllocationBoundary::Created,
        ))?;
        fd
    };
    drop(create_timing);
    #[cfg(feature = "nfs-qualification")]
    if std::env::var("FILE_MOVER_QUALIFICATION_DESTINATION_ALLOCATION_SYNC_FAILURE")
        .ok()
        .as_deref()
        == Some(match kind {
            AllocationKind::Directory => "directory",
            AllocationKind::Payload => "payload",
            _ => "manifest",
        })
    {
        return Err(ClaimError::Operation("staging_allocation_sync", Errno::IO).into());
    }
    let object_sync = match kind {
        AllocationKind::Manifest => "manifest_allocation_sync",
        AllocationKind::Payload => "staging_allocation_sync",
        _ => "staging_directory_sync",
    };
    {
        let _timing = crate::delivery_timing::span(
            "allocation_object_sync",
            t.job_id,
            t.file_index as i64,
            prepared.id,
        );
        payload_io::native(object_sync, || fs::fsync(&fd))?;
    }
    let parent_sync = match kind {
        AllocationKind::Manifest => "manifest_staging_sync",
        AllocationKind::Payload => "staging_allocation_directory_sync",
        _ => "staging_directory_sync",
    };
    {
        let _timing = crate::delivery_timing::span(
            "allocation_parent_sync",
            t.job_id,
            t.file_index as i64,
            prepared.id,
        );
        payload_io::native(parent_sync, || fs::fsync(parent))?;
    }
    {
        let _timing = crate::delivery_timing::span(
            "allocation_root_sync",
            t.job_id,
            t.file_index as i64,
            prepared.id,
        );
        payload_io::native("staging_directory_sync", || fs::fsync(root))?;
    }
    let postcheck_timing = crate::delivery_timing::span(
        "allocation_postcheck",
        t.job_id,
        t.file_index as i64,
        prepared.id,
    );
    let stat = fs::fstat(&fd)?;
    let mode = stat.st_mode & 0o7777;
    if mode != if directory { 0o700 } else { 0o600 } {
        return Err("allocated object mode refused".into());
    }
    if path_snapshot(t, root, parent, &namespace, &observation)? != observed_path {
        return Err(ClaimError::ObservationChanged.into());
    }
    let named = fs::openat(
        parent,
        name,
        if directory { DIRECTORY } else { FILE },
        Mode::empty(),
    )?;
    if directory {
        same_directory(
            &owned_directory(&named, true)?,
            &owned_directory(&fd, true)?,
        )?;
    } else if source(&named)? != source(&fd)? {
        return Err(ClaimError::ObservationChanged.into());
    }
    let receipt = AllocationReceipt {
        allocation_id: prepared.id,
        descriptor_sha256: allocation_digest(&prepared.authorization, &observation)?,
        object: if directory {
            owned_directory(&fd, true)?
        } else {
            source(&fd)?
        },
        mode,
        synced: true,
    };
    drop(postcheck_timing);
    sink.receipt(&prepared, &receipt)?;
    if sink.receipts_deferred() {
        qualification_pause("destination_chain_member_synced")?;
    } else {
        qualification_pause(allocation_checkpoint(
            kind,
            relative,
            AllocationBoundary::Receipted,
        ))?;
    }
    Ok(fd)
}

/// Guarded single-transfer CLI uses the same writer protocol in-process.
/// Legacy unbound filesystem fixtures retain the explicitly unjournaled helpers.
pub(super) struct LocalJournal<'a> {
    store: &'a Store,
    authorization: mover_store::allocations::AllocationAuthorization,
    records: Vec<AllocationRecord>,
}
impl<'a> LocalJournal<'a> {
    pub(super) fn new(
        store: &'a Store,
        source: &LocalClaimLock,
        destination: &LocalClaimLock,
    ) -> AllocationResult<Self> {
        let bound = source
            .source_authorization()
            .ok_or("source authorization required")?;
        let receipt: EnrollmentReceipt = serde_json::from_str(
            &bound
                .enrollment
                .as_ref()
                .ok_or("enrollment required")?
                .receipt,
        )?;
        receipt.validate(bound)?;
        let dest = destination
            .destination_authorization()
            .ok_or("destination authorization required")?;
        source.instance()?.prepare_workers()?;
        Ok(Self {
            store,
            authorization: mover_store::allocations::AllocationAuthorization {
                instance_id: receipt.state_instance_id,
                worker_epoch: source.instance()?.worker_epoch()?,
                binding: dest.binding.encode(),
                scope_pin: dest.observation.clone(),
            },
            records: Vec::new(),
        })
    }
    pub(super) fn save(&mut self, t: &mover_core::Transfer) -> AllocationResult<()> {
        self.store
            .save_allocated_transfer(t, &std::mem::take(&mut self.records))?;
        qualification_pause("destination_allocation_attached")?;
        Ok(())
    }
}
impl AllocationSink for LocalJournal<'_> {
    fn prepare(&mut self, obs: &AllocationObservation) -> AllocationResult<AllocationRecord> {
        let r = self.store.prepare_destination_allocation(
            self.authorization.clone(),
            obs.clone(),
            checkpoint,
        )?;
        self.records.push(r.clone());
        Ok(r)
    }
    fn no_create(&mut self, record: &AllocationRecord) -> AllocationResult<()> {
        let slot = self
            .records
            .iter()
            .position(|r| r == record)
            .ok_or("unknown local allocation NoCreate")?;
        if record.authorization != self.authorization {
            return Err("local NoCreate authority mismatch".into());
        }
        self.store
            .retire_destination_allocation_no_create(record, checkpoint)?;
        self.records.remove(slot);
        Ok(())
    }
    fn receipt(
        &mut self,
        record: &AllocationRecord,
        receipt: &AllocationReceipt,
    ) -> AllocationResult<()> {
        let slot = self
            .records
            .iter()
            .position(|r| r == record)
            .ok_or("unknown local allocation")?;
        self.records[slot] =
            self.store
                .receipt_destination_allocation(record, receipt.clone(), checkpoint)?;
        Ok(())
    }
    fn existing(
        &mut self,
        obs: &AllocationObservation,
        object: &ObjectIdentity,
    ) -> AllocationResult<()> {
        if let Some(record) =
            self.store
                .validate_destination_directory(obs.job_id, &obs.relative_path, object)?
            && record.phase == AllocationPhase::Receipted
            && !self.records.iter().any(|r| r.id == record.id)
        {
            self.records.push(record);
        }
        Ok(())
    }
}

/// Runs only after the normal fact and Attached rows committed atomically.
pub fn attached(records: &[AllocationRecord]) -> AllocationResult<()> {
    let mut seen = std::collections::BTreeSet::new();
    for record in records {
        let point = allocation_checkpoint(
            record.observation.kind,
            &record.observation.relative_path,
            AllocationBoundary::Attached,
        );
        if seen.insert(point) {
            qualification_pause(point)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Sink(usize);
    impl AllocationSink for Sink {
        fn prepare(&mut self, _: &AllocationObservation) -> AllocationResult<AllocationRecord> {
            panic!("exclusive syscall control already has preparation")
        }
        fn no_create(&mut self, record: &AllocationRecord) -> AllocationResult<()> {
            assert_eq!(record.phase, AllocationPhase::Prepared);
            self.0 += 1;
            Ok(())
        }
        fn receipt(&mut self, _: &AllocationRecord, _: &AllocationReceipt) -> AllocationResult<()> {
            panic!("exclusive helper cannot fabricate a positive receipt")
        }
        fn existing(
            &mut self,
            _: &AllocationObservation,
            _: &ObjectIdentity,
        ) -> AllocationResult<()> {
            panic!("exclusive helper cannot adopt an existing object")
        }
    }
    fn record() -> AllocationRecord {
        let object = ObjectIdentity {
            birth_time: None,
            device: 1,
            inode: 2,
            uid: 1000,
            size: 0,
            modified_seconds: 1,
            modified_nanos: 0,
            links: 1,
        };
        AllocationRecord {
            id: 1,
            authorization: mover_store::allocations::AllocationAuthorization {
                instance_id: "a".repeat(32),
                worker_epoch: "epoch".into(),
                binding: "binding".into(),
                scope_pin: "pin".into(),
            },
            observation: AllocationObservation {
                kind: AllocationKind::Directory,
                job_id: 1,
                file_index: -1,
                attempt: 0,
                root_path: "/destination".into(),
                relative_path: "1".into(),
                root: object.clone(),
                parent: object.clone(),
                namespace: object,
                directory_modes: [0o700; 3],
                source_name: None,
                source: None,
                expected_size: None,
                size_policy_enabled: false,
            },
            phase: AllocationPhase::Prepared,
            receipt: None,
        }
    }
    #[test]
    fn exclusive_no_create_is_not_inferred_from_ambiguous_syscall_errors() {
        use std::os::unix::fs::DirBuilderExt;
        // The shared temp directory is sticky and world-writable, so custody
        // refuses it; use a private, owned scratch directory instead.
        let scratch = std::env::temp_dir().join(format!(
            "mover-fs-no-create-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&scratch)
            .unwrap();
        let parent = root(scratch.to_str().unwrap()).unwrap();
        assert_ne!(fs::fstatfs(&parent).unwrap().f_type, 0x6969);
        for (error, expected) in [
            (Errno::EXIST, 1),
            (Errno::IO, 0),
            (Errno::TIMEDOUT, 0),
            (Errno::INTR, 0),
            (Errno::NOSPC, 0),
        ] {
            let mut sink = Sink(0);
            assert!(
                exclusive::<()>(&parent, &mut sink, &record(), "no_create_control", || Err(
                    error
                ))
                .is_err()
            );
            assert_eq!(sink.0, expected, "{error}");
        }
        let mut sink = Sink(0);
        exclusive(
            &parent,
            &mut sink,
            &record(),
            "no_create_control",
            || Ok(()),
        )
        .unwrap();
        assert_eq!(
            sink.0, 0,
            "successful create never permits NoCreate retirement"
        );
        drop(parent);
        let _ = std::fs::remove_dir(&scratch);
    }
    #[cfg(feature = "nfs-qualification")]
    #[test]
    #[ignore = "requires FILE_MOVER_TEST_NFS_DIRECTORY on a disposable mounted NFS fixture"]
    fn nfs_exclusive_eexist_never_reports_no_create() {
        let path = std::env::var("FILE_MOVER_TEST_NFS_DIRECTORY").unwrap();
        let parent = root(&path).unwrap();
        assert_eq!(fs::fstatfs(&parent).unwrap().f_type, 0x6969);
        let mut sink = Sink(0);
        let error = exclusive::<()>(&parent, &mut sink, &record(), "no_create_control", || {
            Err(Errno::EXIST)
        })
        .expect_err("NFS EEXIST is ambiguous even with a live child");
        assert!(error.to_string().contains("errno=17"));
        assert_eq!(sink.0, 0, "NFS collision must keep Prepared/fenced");
    }
    #[test]
    fn recovery_parent_accepts_reserved_layout_but_refuses_escape_and_symlinks() {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let scratch = std::env::temp_dir().join(format!(
            "mover-fs-recovery-parent-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&scratch)
            .unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(scratch.join("1"))
            .unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(scratch.join("1/.staging"))
            .unwrap();
        let root = root(scratch.to_str().unwrap()).unwrap();
        let mut observation = record().observation;
        observation.relative_path = "1/.staging/COMMITTED.part".into();
        assert!(FileSpec::new(&observation.relative_path, None).is_err());
        let (parent, name) = recovery::destination_parent(&root, &observation).unwrap();
        assert_eq!(name, "COMMITTED.part");
        assert_eq!(
            fs::fstat(&parent).unwrap().st_ino,
            std::fs::metadata(scratch.join("1/.staging")).unwrap().ino()
        );
        for path in ["1/../escape", "/absolute", "1//empty", "1/./dot"] {
            observation.relative_path = path.into();
            assert!(
                recovery::destination_parent(&root, &observation).is_err(),
                "{path}"
            );
        }
        std::os::unix::fs::symlink(".staging", scratch.join("1/link")).unwrap();
        observation.relative_path = "1/link/COMMITTED.part".into();
        assert!(recovery::destination_parent(&root, &observation).is_err());
        std::fs::remove_dir_all(scratch).unwrap();
    }
}
