//! Guarded pending-object observations. No deletion, adoption or payload reads.
use super::*;
use mover_store::allocations::AllocationChild;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectState {
    Absent,
    UnreceiptedPresent,
    ReceiptMatches,
    ReceiptChanged,
    ExtraContent,
    RenamedReceipt,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub state: ObjectState,
    pub object: Option<String>,
    pub mode: Option<u32>,
    pub local_visibility: bool,
}
fn stable(object: &ObjectIdentity) -> (u64, u64, u32) {
    (object.device, object.inode, object.uid)
}
fn child_inventory(fd: &OwnedFd, expected: &[AllocationChild]) -> AllocationResult<bool> {
    let expected = expected
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect::<std::collections::BTreeMap<_, _>>();
    // A missing expected child is not adopted or fabricated. Each pending row
    // is inspected separately. Only actual extra/changed entries refuse here.
    for entry in fs::Dir::read_from(fd)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if [b".".as_slice(), b".."].contains(&name) {
            continue;
        }
        let Some(name) = std::str::from_utf8(name).ok() else {
            return Ok(false);
        };
        let Some(wanted) = expected.get(name) else {
            return Ok(false);
        };
        let directory = wanted.mode == Some(0o700);
        let child = fs::openat(
            fd,
            name,
            if directory { DIRECTORY } else { FILE },
            Mode::empty(),
        )?;
        let actual = if directory {
            owned_directory(&child, true)?
        } else {
            source(&child)?
        };
        let mode = fs::fstat(&child)?.st_mode & 0o7777;
        if stable(&actual) != stable(&wanted.object)
            || wanted.mode.is_some_and(|m| m != mode)
            || wanted.mode == Some(0o600) && actual != wanted.object
        {
            return Ok(false);
        }
    }
    Ok(true)
}
fn renamed_receipt(namespace: &OwnedFd, receipt: &AllocationReceipt) -> AllocationResult<bool> {
    // The area namespace is flat. An observable moved inode must remain fenced,
    // rather than treating its missing old name as proof of removal.
    for entry in fs::Dir::read_from(namespace)? {
        let entry = entry?;
        if [b".".as_slice(), b".."].contains(&entry.file_name().to_bytes()) {
            continue;
        }
        let stat = fs::statat(namespace, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)?;
        if (stat.st_dev, stat.st_ino, stat.st_uid) == stable(&receipt.object) {
            return Ok(true);
        }
    }
    Ok(false)
}
fn authority(
    record: &AllocationRecord,
    source_root: &str,
    source_auth: &SourceAuthorization,
    destination_auth: Option<&DestinationAuthorization>,
) -> AllocationResult<()> {
    record.authorization.encode()?;
    record.observation.encode()?;
    match (&record.receipt, record.phase) {
        (None, AllocationPhase::Prepared) => (),
        (Some(receipt), AllocationPhase::Receipted | AllocationPhase::Retiring)
            if receipt.allocation_id == record.id
                && receipt.synced
                && receipt.descriptor_sha256
                    == allocation_digest(&record.authorization, &record.observation)? => {}
        _ => return Err("invalid pending allocation proof".into()),
    }
    validate_worker_source(source_root, Some(source_auth))?;
    validate_payload_locks(source_root, &record.observation.root_path)?;
    let enrollment = source_auth
        .enrollment
        .as_ref()
        .ok_or("source enrollment required")?;
    let receipt: EnrollmentReceipt = serde_json::from_str(&enrollment.receipt)?;
    receipt.validate(source_auth)?;
    if receipt.state_instance_id != record.authorization.instance_id {
        return Err("allocation state instance changed".into());
    }
    let (binding, pin) = if record.observation.kind == AllocationKind::Claim {
        if source_root != record.observation.root_path {
            return Err("source scope changed".into());
        }
        (
            source_auth.binding.encode(),
            source_auth.observation.as_str(),
        )
    } else {
        let destination = destination_auth.ok_or("destination authorization required")?;
        destination.validate(&record.observation.root_path)?;
        (
            destination.binding.encode(),
            destination.observation.as_str(),
        )
    };
    if binding != record.authorization.binding || pin != record.authorization.scope_pin {
        return Err("allocation binding or pin changed".into());
    }
    Ok(())
}
struct Locations {
    root: OwnedFd,
    parent: OwnedFd,
    namespace: OwnedFd,
    name: String,
    claim: bool,
}
impl Locations {
    fn target(&self) -> &OwnedFd {
        if self.claim {
            &self.namespace
        } else {
            &self.parent
        }
    }
}
// Producer FileSpec deliberately rejects reserved names such as .staging.
// Journal paths use a different, canonical descriptor grammar. Traverse only
// validated components through owned, same-device, no-follow directory FDs.
pub(super) fn destination_parent(
    root: &OwnedFd,
    observation: &AllocationObservation,
) -> AllocationResult<(OwnedFd, String)> {
    observation.encode()?;
    let mut current = rustix::io::dup(root)?;
    let device = fs::fstat(root)?.st_dev;
    let mut parts = observation.relative_path.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return Ok((current, part.to_owned()));
        }
        current = fs::openat(&current, part, DIRECTORY, Mode::empty())?;
        if owned_directory(&current, false)?.device != device {
            return Err("allocation cross-device traversal".into());
        }
    }
    Err("empty allocation path".into())
}
fn locations(o: &AllocationObservation) -> AllocationResult<Locations> {
    let root = root(&o.root_path)?;
    let namespace = namespace(&root)?;
    let claim = o.kind == AllocationKind::Claim;
    let (parent, name) = if claim {
        let source_name = o.source_name.as_ref().ok_or("claim source name missing")?;
        let (parent, _) = parent(&root, source_name)?;
        (
            parent,
            o.relative_path.rsplit('/').next().unwrap().to_owned(),
        )
    } else {
        destination_parent(&root, o)?
    };
    for ((fd, wanted), mode) in [&root, &parent, &namespace]
        .into_iter()
        .zip([&o.root, &o.parent, &o.namespace])
        .zip(o.directory_modes)
    {
        let (actual, actual_mode) = owned_directory_mode(fd, false)?;
        same_allocation_directory(&actual, wanted, actual_mode, mode)?;
    }
    Ok(Locations {
        root,
        parent,
        namespace,
        name,
        claim,
    })
}
fn claim_source(record: &AllocationRecord) -> AllocationResult<()> {
    let o = &record.observation;
    // Retiring proves only the fate of an already refused empty claim area.
    // Original source availability is not authority for metadata retirement;
    // cancellation/producer reuse may legitimately have removed or changed it.
    if o.kind == AllocationKind::Claim && record.phase != AllocationPhase::Retiring {
        let observed = observe_claim(
            o.job_id,
            o.file_index as usize,
            &o.root_path,
            o.source_name
                .as_deref()
                .ok_or("claim source name missing")?,
            None,
        )?;
        if !o
            .source
            .as_ref()
            .is_some_and(|expected| expected.same_object_observation(&observed.intent.source))
        {
            return Err("original source changed during allocation recovery".into());
        }
    }
    Ok(())
}
/// Caller owns actual InstanceGuard/worker lifetime; inherited stdin/stdout must
/// be the current source/target custody descriptions. Never interprets timeout
/// or a negative NFS lookup as a receipt or permission to remove/create.
pub fn inspect(
    record: &AllocationRecord,
    source_root: &str,
    source_auth: &SourceAuthorization,
    destination_auth: Option<&DestinationAuthorization>,
    children: &[AllocationChild],
) -> AllocationResult<Probe> {
    authority(record, source_root, source_auth, destination_auth)?;
    claim_source(record)?;
    let o = &record.observation;
    let at = locations(o)?;
    let local = fs::fstatfs(&at.root)?.f_type != 0x6969;
    let directory = matches!(o.kind, AllocationKind::Claim | AllocationKind::Directory);
    let flags = if directory { DIRECTORY } else { FILE };
    let fd = match fs::openat(at.target(), at.name.as_str(), flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => {
            let state = match &record.receipt {
                Some(receipt)
                    if o.kind == AllocationKind::Claim
                        && renamed_receipt(&at.namespace, receipt)? =>
                {
                    ObjectState::RenamedReceipt
                }
                _ => ObjectState::Absent,
            };
            authority(record, source_root, source_auth, destination_auth)?;
            claim_source(record)?;
            let fresh = locations(o)?;
            if !matches!(
                fs::openat(fresh.target(), &fresh.name, flags, Mode::empty()),
                Err(Errno::NOENT)
            ) {
                return Err("allocation absence changed during inspection".into());
            }
            return Ok(Probe {
                state,
                object: None,
                mode: None,
                local_visibility: local,
            });
        }
        Err(error) => return Err(error.into()),
    };
    let actual = if directory {
        owned_directory(&fd, true)?
    } else {
        source(&fd)?
    };
    let mode = fs::fstat(&fd)?.st_mode & 0o7777;
    let state = if let Some(receipt) = &record.receipt {
        let matches = mode == receipt.mode
            && stable(&actual) == stable(&receipt.object)
            && (directory || actual == receipt.object);
        if !matches {
            ObjectState::ReceiptChanged
        } else if directory && !child_inventory(&fd, children)? {
            ObjectState::ExtraContent
        } else {
            ObjectState::ReceiptMatches
        }
    } else {
        ObjectState::UnreceiptedPresent
    };
    authority(record, source_root, source_auth, destination_auth)?;
    claim_source(record)?;
    let fresh_at = locations(o)?;
    let fresh = fs::openat(fresh_at.target(), &fresh_at.name, flags, Mode::empty())?;
    let current = if directory {
        owned_directory(&fresh, true)?
    } else {
        source(&fresh)?
    };
    if stable(&current) != stable(&actual)
        || !directory && current != actual
        || fs::fstat(&fresh)?.st_mode & 0o7777 != mode
    {
        return Err("allocation name or mode changed during inspection".into());
    }
    Ok(Probe {
        state,
        object: Some(actual.encode()),
        mode: Some(mode),
        local_visibility: local,
    })
}

/// Repeat only a positively absent LOCAL exclusive create under its original
/// committed Prepared descriptor. No receipt means no existing inode is usable.
pub fn create_absent(
    record: &AllocationRecord,
    source_root: &str,
    source_auth: &SourceAuthorization,
) -> AllocationResult<AllocationReceipt> {
    if record.phase != AllocationPhase::Prepared
        || record.receipt.is_some()
        || record.observation.kind != AllocationKind::Claim
    {
        return Err("allocation is not a Prepared claim".into());
    }
    let observed = inspect(record, source_root, source_auth, None, &[])?;
    if observed.state != ObjectState::Absent || !observed.local_visibility {
        return Err("exclusive absence is not established".into());
    }
    qualification_pause("allocation_recovery_before_create")?;
    let o = &record.observation;
    let observed = ClaimObservation {
        intent: record.intent()?,
        directory_modes: o.directory_modes,
    };
    // Reuses the original exclusive mkdir/sync implementation and its actual
    // created/synced fault cuts. Destination continuation uses its normal session.
    let (claim, mode) = allocate_claim_report(&observed)?;
    authority(record, source_root, source_auth, None)?;
    claim_source(record)?;
    let fresh = locations(o)?;
    let named = fs::openat(fresh.target(), &fresh.name, DIRECTORY, Mode::empty())?;
    let (actual, actual_mode) = owned_directory_mode(&named, true)?;
    same_allocation_directory(&actual, &claim.area, actual_mode, mode)?;
    if !child_inventory(&named, &[])? {
        return Err("recovered claim is no longer empty".into());
    }
    Ok(AllocationReceipt {
        allocation_id: record.id,
        descriptor_sha256: allocation_digest(&record.authorization, o)?,
        object: claim.area,
        mode,
        synced: true,
    })
}

/// Metadata retirement proof only. No rmdir/unlink or adoption is performed.
/// NFS/renamed/changed names cannot produce this proof. Caller also proves the
/// old worker epoch has actually exited through InstanceGuard before dispatch.
pub fn confirm_retired_absent(
    record: &AllocationRecord,
    source_root: &str,
    source_auth: &SourceAuthorization,
) -> AllocationResult<()> {
    if record.phase != AllocationPhase::Retiring || record.observation.kind != AllocationKind::Claim
    {
        return Err("allocation is not a Retiring claim".into());
    }
    let before = inspect(record, source_root, source_auth, None, &[])?;
    if before.state != ObjectState::Absent || !before.local_visibility {
        return Err("durable local retirement absence is not established".into());
    }
    let at = locations(&record.observation)?;
    fs::fsync(&at.namespace)?;
    fs::fsync(&at.root)?;
    let after = inspect(record, source_root, source_auth, None, &[])?;
    if after.state != ObjectState::Absent || !after.local_visibility {
        return Err("retirement absence changed".into());
    }
    Ok(())
}
