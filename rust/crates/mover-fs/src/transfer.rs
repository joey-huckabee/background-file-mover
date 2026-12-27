//! Single-file local transfer, with durable boundaries for crash reconciliation.
//! Hold source/destination LocalClaimLocks and fence workers around these calls.
use super::payload_io::{self, Operation};
use super::*;
use mover_core::{Handoff, Transfer, TransferPhase};
use sha2::{Digest, Sha256};
use std::fs::File;
type TransferResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn matching(store: &Store, t: &Transfer, phase: TransferPhase) -> TransferResult<()> {
    if t.phase != phase || store.transfer(t.job_id, t.file_index)? != Some(t.clone()) {
        return Err("matching durable transfer boundary required".into());
    }
    Ok(())
}
pub(super) fn claimed(store: &Store, id: i64, index: usize) -> TransferResult<OwnedFd> {
    let (intent, done) = store
        .claim_intent(id, index)?
        .ok_or("missing claim receipt")?;
    if !done {
        return Err("claim incomplete".into());
    }
    claimed_intent(&intent)
}
pub(super) fn claimed_intent(intent: &ClaimIntent) -> TransferResult<OwnedFd> {
    let root = root(&intent.root_path)?;
    same_directory(&owned_directory(&root, false)?, &intent.root)?;
    let namespace = namespace(&root)?;
    let area = fs::openat(
        &namespace,
        intent.private_name.as_str(),
        DIRECTORY,
        Mode::empty(),
    )?;
    same_directory(&owned_directory(&area, true)?, &intent.area)?;
    let fd = fs::openat(&area, "data", FILE, Mode::empty())?;
    if !claim_source_observation(&fd)?.same_object_observation(&intent.source) {
        return Err("claimed source changed".into());
    }
    Ok(fd)
}
pub(super) fn directories(
    t: &Transfer,
) -> TransferResult<(OwnedFd, OwnedFd, OwnedFd, OwnedFd, String)> {
    let root = root(&t.destination_root)?;
    same_directory(&owned_directory(&root, false)?, &t.root)?;
    let area = fs::openat(
        &root,
        t.recording_directory.as_str(),
        DIRECTORY,
        Mode::empty(),
    )?;
    same_directory(&owned_directory(&area, true)?, &t.area)?;
    let mut staging = fs::openat(&area, ".staging", DIRECTORY, Mode::empty())?;
    if t.file_index > 0 {
        staging = fs::openat(&staging, t.file_index.to_string(), DIRECTORY, Mode::empty())?;
    }
    same_directory(&owned_directory(&staging, true)?, &t.staging_directory)?;
    if owned_directory(&staging, true)?.device != t.root.device {
        return Err("staging device changed".into());
    }
    let (parent, name) = parent(&area, &t.relative_name)?;
    same_directory(&owned_directory(&parent, false)?, &t.parent)?;
    Ok((root, area, staging, parent, name))
}
fn allocate(staging: &OwnedFd, attempt: i64) -> TransferResult<ObjectIdentity> {
    let fd = payload_io::native("staging_allocate", || {
        fs::openat(
            staging,
            format!("{attempt}.part"),
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
    })?;
    payload_io::native("staging_allocation_sync", || fs::fsync(&fd))?;
    payload_io::native("staging_allocation_directory_sync", || fs::fsync(staging))?;
    Ok(source(&fd)?)
}
pub fn prepare_transfer(store: &Store, id: i64) -> TransferResult<Transfer> {
    prepare_transfer_file(store, id, 0)
}
pub fn prepare_transfer_file(store: &Store, id: i64, index: usize) -> TransferResult<Transfer> {
    prepare_transfer_file_inner(store, id, index, None)
}
fn prepare_transfer_file_inner(
    store: &Store,
    id: i64,
    index: usize,
    journal: Option<&mut crate::allocation::LocalJournal<'_>>,
) -> TransferResult<Transfer> {
    let job = store.get(id)?.ok_or("unknown job")?;
    if job.recording.handoff() != Handoff::Ready202
        || index >= job.recording.submission().files().len()
        || job.context.policy.group_by_generator
        || store.transfer(id, index)?.is_some()
    {
        return Err("first transfer requires one fully claimed ungrouped file".into());
    }
    claimed(store, id, index)?;
    // Held to the end: released on every error path, consumed by the save.
    let _capacity = store.transfer_capacity(id, index)?;
    let first = if index > 0 {
        store
            .transfer(id, 0)?
            .ok_or("first file owns recording directory")?
    } else {
        Transfer {
            job_id: id,
            recording_directory: job.recording.submission().destination_component(id),
            file_index: index,
            attempt: 1,
            destination_root: job.context.destination_path.clone(),
            relative_name: String::new(),
            root: job_claim(store, id, index)?.root.clone(),
            area: job_claim(store, id, index)?.root.clone(),
            parent: job_claim(store, id, index)?.root.clone(),
            staging_directory: job_claim(store, id, index)?.root.clone(),
            stage: job_claim(store, id, index)?.root,
            sha256: None,
            phase: TransferPhase::Intent,
        }
    };
    let mut template = first;
    template.file_index = index;
    template.relative_name = job.recording.submission().files()[index]
        .relative_path()
        .into();
    let c = job_claim(store, id, index)?;
    let t = if let Some(journal) = journal {
        let t = prepare_transfer_effect_journaled(&template, &c, journal)?;
        journal.save(&t)?;
        t
    } else {
        let t = prepare_transfer_effect(&template, &c)?;
        store.save_transfer(&t)?;
        t
    };
    Ok(t)
}
fn job_claim(store: &Store, id: i64, index: usize) -> TransferResult<ClaimIntent> {
    let (c, done) = store.claim_intent(id, index)?.ok_or("missing claim")?;
    if !done {
        return Err("claim incomplete".into());
    }
    Ok(c)
}
pub fn prepare_transfer_effect(
    template: &Transfer,
    claim: &ClaimIntent,
) -> TransferResult<Transfer> {
    prepare_transfer_effect_inner(template, claim, None)
}
pub fn prepare_transfer_effect_journaled(
    template: &Transfer,
    claim: &ClaimIntent,
    sink: &mut dyn crate::allocation::AllocationSink,
) -> TransferResult<Transfer> {
    prepare_transfer_effect_inner(template, claim, Some(sink))
}
fn prepare_transfer_effect_inner(
    template: &Transfer,
    claim: &ClaimIntent,
    mut sink: Option<&mut dyn crate::allocation::AllocationSink>,
) -> TransferResult<Transfer> {
    let id = template.job_id;
    let index = template.file_index;
    if id != claim.job_id || index != claim.file_index || id <= 0 || index >= 256 {
        return Err("invalid staging assignment".into());
    }
    if !mover_core::valid_recording_directory(id, &template.recording_directory) {
        return Err("invalid recording directory".into());
    }
    mover_core::FileSpec::new(&template.relative_name, None).map_err(|_| "invalid staging name")?;
    claimed_intent(claim)?;
    let root = root(&template.destination_root)?;
    namespace(&root)?;
    let first = (index > 0).then_some(template);
    if first.is_none() {
        if let Some(sink) = sink.as_deref_mut() {
            crate::allocation::create(
                template,
                &root,
                &root,
                &template.recording_directory,
                mover_store::allocations::AllocationKind::Directory,
                false,
                sink,
            )?;
        } else {
            payload_io::native("staging_directory_create", || {
                fs::mkdirat(&root, template.recording_directory.as_str(), Mode::RWXU)
            })?;
        }
    }
    let area = fs::openat(
        &root,
        template.recording_directory.as_str(),
        DIRECTORY,
        Mode::empty(),
    )?;
    if let Some(first) = &first {
        same_directory(&owned_directory(&root, false)?, &first.root)?;
        same_directory(&owned_directory(&area, true)?, &first.area)?;
    }
    let mut layout = template.clone();
    layout.root = owned_directory(&root, false)?;
    layout.area = owned_directory(&area, true)?;
    layout.attempt = 1;
    if first.is_none() {
        if let Some(sink) = sink.as_deref_mut() {
            crate::allocation::create(
                &layout,
                &root,
                &area,
                &format!("{}/.staging", template.recording_directory),
                mover_store::allocations::AllocationKind::Directory,
                false,
                sink,
            )?;
        } else {
            payload_io::native("staging_directory_create", || {
                fs::mkdirat(&area, ".staging", Mode::RWXU)
            })?;
        }
    }
    let mut staging = fs::openat(&area, ".staging", DIRECTORY, Mode::empty())?;
    if index > 0 {
        same_directory(
            &owned_directory(&staging, true)?,
            &template.staging_directory,
        )?;
        if let Some(sink) = sink.as_deref_mut() {
            crate::allocation::create(
                &layout,
                &root,
                &staging,
                &format!("{}/.staging/{index}", template.recording_directory),
                mover_store::allocations::AllocationKind::Directory,
                false,
                sink,
            )?;
        } else {
            payload_io::native("staging_directory_create", || {
                fs::mkdirat(&staging, index.to_string(), Mode::RWXU)
            })?;
        }
        let child = fs::openat(&staging, index.to_string(), DIRECTORY, Mode::empty())?;
        payload_io::native("staging_directory_sync", || fs::fsync(&staging))?;
        staging = child;
    }
    let relative_name = template.relative_name.clone();
    let mut current = rustix::io::dup(&area)?;
    let components: Vec<_> = relative_name.split('/').collect();
    let mut relative_parent = template.recording_directory.clone();
    for component in &components[..components.len() - 1] {
        relative_parent.push('/');
        relative_parent.push_str(component);
        if let Some(sink) = sink.as_deref_mut() {
            current = crate::allocation::create(
                &layout,
                &root,
                &current,
                &relative_parent,
                mover_store::allocations::AllocationKind::Directory,
                index > 0,
                sink,
            )?;
            continue;
        }
        match fs::mkdirat(&current, *component, Mode::RWXU) {
            Ok(()) => (),
            Err(Errno::EXIST) if index > 0 => (),
            Err(e) => return Err(ClaimError::Operation("staging_parent_create", e).into()),
        }
        let child = fs::openat(&current, *component, DIRECTORY, Mode::empty())?;
        payload_io::native("staging_directory_sync", || fs::fsync(&child))?;
        payload_io::native("staging_directory_sync", || fs::fsync(&current))?;
        current = child;
    }
    let stage = if let Some(sink) = sink {
        let relative = staging_name(template, 1);
        source(&crate::allocation::create(
            &layout,
            &root,
            &staging,
            &relative,
            mover_store::allocations::AllocationKind::Payload,
            false,
            sink,
        )?)?
    } else {
        allocate(&staging, 1)?
    };
    payload_io::native("staging_directory_sync", || fs::fsync(&area))?;
    payload_io::native("staging_directory_sync", || fs::fsync(&root))?;
    let t = Transfer {
        job_id: id,
        recording_directory: template.recording_directory.clone(),
        file_index: index,
        attempt: 1,
        destination_root: template.destination_root.clone(),
        relative_name,
        root: owned_directory(&root, false)?,
        area: owned_directory(&area, true)?,
        parent: owned_directory(&current, false)?,
        staging_directory: owned_directory(&staging, true)?,
        stage,
        sha256: None,
        phase: TransferPhase::Intent,
    };
    Ok(t)
}
pub fn restart_transfer(store: &Store, t: &Transfer) -> TransferResult<Transfer> {
    restart_transfer_inner(store, t, None)
}
fn restart_transfer_inner(
    store: &Store,
    t: &Transfer,
    journal: Option<&mut crate::allocation::LocalJournal<'_>>,
) -> TransferResult<Transfer> {
    matching(store, t, TransferPhase::Intent)?;
    if t.attempt >= 100 {
        return Err("attempt budget exhausted; operator review required".into());
    }
    claimed(store, t.job_id, t.file_index)?;
    let _capacity = store.transfer_capacity(t.job_id, t.file_index)?;
    let c = job_claim(store, t.job_id, t.file_index)?;
    let next = if let Some(journal) = journal {
        let next = restart_transfer_effect_journaled(t, &c, journal)?;
        journal.save(&next)?;
        next
    } else {
        let next = restart_transfer_effect(t, &c)?;
        store.save_transfer(&next)?;
        next
    };
    Ok(next)
}
fn staging_name(t: &Transfer, attempt: i64) -> String {
    if t.file_index == 0 {
        format!("{}/.staging/{attempt}.part", t.recording_directory)
    } else {
        format!(
            "{}/.staging/{}/{attempt}.part",
            t.recording_directory, t.file_index
        )
    }
}
pub fn restart_transfer_effect(t: &Transfer, claim: &ClaimIntent) -> TransferResult<Transfer> {
    restart_transfer_effect_inner(t, claim, None)
}
pub fn restart_transfer_effect_journaled(
    t: &Transfer,
    claim: &ClaimIntent,
    sink: &mut dyn crate::allocation::AllocationSink,
) -> TransferResult<Transfer> {
    restart_transfer_effect_inner(t, claim, Some(sink))
}
fn restart_transfer_effect_inner(
    t: &Transfer,
    claim: &ClaimIntent,
    sink: Option<&mut dyn crate::allocation::AllocationSink>,
) -> TransferResult<Transfer> {
    if t.phase != TransferPhase::Intent
        || t.attempt >= 100
        || t.job_id != claim.job_id
        || t.file_index != claim.file_index
    {
        return Err("invalid restart assignment".into());
    }
    claimed_intent(claim)?;
    let (root, area, staging, _, _) = directories(t)?;
    // Partial/ambiguous old staging stays intact. No destructive retirement yet.
    let mut next = t.clone();
    next.attempt += 1;
    next.stage = if let Some(sink) = sink {
        source(&crate::allocation::create(
            &next,
            &root,
            &staging,
            &staging_name(&next, next.attempt),
            mover_store::allocations::AllocationKind::Payload,
            false,
            sink,
        )?)?
    } else {
        allocate(&staging, next.attempt)?
    };
    fs::fsync(&area)?;
    Ok(next)
}
pub fn copy_stage(store: &Store, t: &Transfer) -> TransferResult<Transfer> {
    matching(store, t, TransferPhase::Intent)?;
    let (intent, done) = store
        .claim_intent(t.job_id, t.file_index)?
        .ok_or("missing claim")?;
    if !done {
        return Err("claim incomplete".into());
    }
    let next = copy_effect(t, &intent)?;
    store.save_transfer(&next)?;
    Ok(next)
}
/// Filesystem-only payload operation. Caller must hold custody locks and match
/// this assignment to a durable intent; this function never accesses SQLite.
/// Default copy and verification buffer (L2-COPY-002).
pub const DEFAULT_COPY_BUFFER: usize = 1024 * 1024;
/// A valid buffer size: 64 KiB to 64 MiB in whole 4 KiB pages.
pub fn valid_copy_buffer(bytes: u64) -> bool {
    (64 * 1024..=64 * 1024 * 1024).contains(&bytes) && bytes.is_multiple_of(4096)
}
fn checked_buffer(bytes: usize) -> TransferResult<Vec<u8>> {
    if !valid_copy_buffer(bytes as u64) {
        return Err("invalid copy buffer size".into());
    }
    Ok(vec![0; bytes])
}
pub fn copy_effect(t: &Transfer, intent: &ClaimIntent) -> TransferResult<Transfer> {
    copy_effect_observed(t, intent, DEFAULT_COPY_BUFFER, &mut |_| {})
}
/// `copy_effect`, reporting bytes copied so far after each chunk. `observe`
/// must be cheap and must never wait (see `ProgressSender`).
pub fn copy_effect_observed(
    t: &Transfer,
    intent: &ClaimIntent,
    buffer_bytes: usize,
    observe: &mut dyn FnMut(u64),
) -> TransferResult<Transfer> {
    if t.phase != TransferPhase::Intent
        || t.job_id != intent.job_id
        || t.file_index != intent.file_index
    {
        return Err("invalid copy assignment".into());
    }
    let source_fd = claimed_intent(intent)?;
    let expected = source(&source_fd)?;
    let mut input = File::from(source_fd);
    let (_, _, staging, _, _) = directories(t)?;
    let fd = fs::openat(
        &staging,
        format!("{}.part", t.attempt),
        OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    if source(&fd)? != t.stage || t.stage.size != 0 {
        return Err("staging changed before copy".into());
    }
    let mut output = File::from(fd);
    let mut hash = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = checked_buffer(buffer_bytes)?;
    let mut read_fixture = super::qualification::before_read(&input, "source_read")?;
    loop {
        let n = payload_io::read(&mut input, &mut buffer, Operation::SourceRead)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or("byte count overflow")?;
        if total > expected.size {
            return Err("source grew during copy".into());
        }
        hash.update(&buffer[..n]);
        payload_io::write(&mut output, &buffer[..n])?;
        observe(total);
        if total == n as u64 {
            read_fixture |= super::qualification::before_read(&input, "source_copy")?;
            super::qualification_pause("copy_chunk")?;
        }
    }
    super::qualification::after_read(read_fixture)?;
    if total != expected.size || source(&input)? != expected {
        return Err("source changed during copy".into());
    }
    fs::fchmod(&output, Mode::RUSR)?;
    payload_io::sync_file(&output)?;
    payload_io::sync_fd(&staging, Operation::CopyDirectorySync)?;
    let mut next = t.clone();
    next.stage = source(&output)?;
    next.sha256 = Some(format!("{:x}", hash.finalize()));
    next.phase = TransferPhase::Copied;
    if next.stage.size != total {
        return Err("staging size mismatch".into());
    }
    Ok(next)
}
fn digest(fd: OwnedFd, expected: &ObjectIdentity) -> TransferResult<String> {
    digest_with_fixture(fd, expected, false, DEFAULT_COPY_BUFFER, &mut |_| {})
}
fn digest_with_fixture(
    fd: OwnedFd,
    expected: &ObjectIdentity,
    verification: bool,
    buffer_bytes: usize,
    observe: &mut dyn FnMut(u64),
) -> TransferResult<String> {
    let mut file = File::from(fd);
    if source(&file)? != *expected {
        return Err("verification object changed".into());
    }
    let mut hash = Sha256::new();
    let mut count = 0_u64;
    let mut buffer = checked_buffer(buffer_bytes)?;
    let read_fixture = verification && super::qualification::before_read(&file, "verify_read")?;
    loop {
        let n = payload_io::read(&mut file, &mut buffer, Operation::VerificationRead)?;
        if n == 0 {
            break;
        }
        count = count.checked_add(n as u64).ok_or("byte count overflow")?;
        hash.update(&buffer[..n]);
        observe(count);
    }
    super::qualification::after_read(read_fixture)?;
    if count != expected.size || source(&file)? != *expected {
        return Err("verification size/identity changed".into());
    }
    Ok(format!("{:x}", hash.finalize()))
}
pub fn verify_stage(store: &Store, t: &Transfer) -> TransferResult<Transfer> {
    matching(store, t, TransferPhase::Copied)?;
    let (intent, done) = store
        .claim_intent(t.job_id, t.file_index)?
        .ok_or("missing claim")?;
    if !done {
        return Err("claim incomplete".into());
    }
    let next = verify_effect(t, &intent)?;
    store.save_transfer(&next)?;
    Ok(next)
}
/// Independent destination reread; no database access or publication.
pub fn verify_effect(t: &Transfer, intent: &ClaimIntent) -> TransferResult<Transfer> {
    verify_effect_observed(t, intent, DEFAULT_COPY_BUFFER, &mut |_| {})
}
/// `verify_effect`, reporting bytes re-read so far after each chunk.
pub fn verify_effect_observed(
    t: &Transfer,
    intent: &ClaimIntent,
    buffer_bytes: usize,
    observe: &mut dyn FnMut(u64),
) -> TransferResult<Transfer> {
    if t.phase != TransferPhase::Copied
        || t.job_id != intent.job_id
        || t.file_index != intent.file_index
    {
        return Err("invalid verification assignment".into());
    }
    claimed_intent(intent)?;
    let (_, _, staging, _, _) = directories(t)?;
    let fd = fs::openat(&staging, format!("{}.part", t.attempt), FILE, Mode::empty())?;
    if Some(digest_with_fixture(
        fd,
        &t.stage,
        true,
        buffer_bytes,
        observe,
    )?) != t.sha256
    {
        return Err("destination digest mismatch".into());
    }
    let mut next = t.clone();
    next.phase = TransferPhase::Verified;
    Ok(next)
}
pub fn authorize_publication(store: &Store, t: &Transfer) -> TransferResult<Transfer> {
    matching(store, t, TransferPhase::Verified)?;
    let mut next = t.clone();
    next.phase = TransferPhase::PublishIntent;
    store.save_transfer(&next)?;
    Ok(next)
}
pub fn publish_stage(store: &Store, t: &Transfer) -> TransferResult<Transfer> {
    matching(store, t, TransferPhase::PublishIntent)?;
    let (intent, done) = store
        .claim_intent(t.job_id, t.file_index)?
        .ok_or("missing claim")?;
    if !done {
        return Err("claim incomplete".into());
    }
    let next = publish_effect(t, &intent)?;
    store.save_transfer(&next)?;
    Ok(next)
}
pub fn publish_effect(t: &Transfer, intent: &ClaimIntent) -> TransferResult<Transfer> {
    super::qualification_pause("publish")?;
    if t.phase != TransferPhase::PublishIntent
        || t.job_id != intent.job_id
        || t.file_index != intent.file_index
    {
        return Err("invalid publication assignment".into());
    }
    claimed_intent(intent)?;
    let (_, _, staging, parent, name) = directories(t)?;
    let stage_name = format!("{}.part", t.attempt);
    let moved = super::relocate::owned(
        &staging,
        &stage_name,
        &parent,
        &name,
        &t.stage,
        &mut |_| {},
        "file_link",
    )?;
    if moved.recovered {
        // Only uncertain recovery adds a payload reread; normal transfer is 3N.
        let read_fd = fs::openat(&parent, name.as_str(), FILE, Mode::empty())?;
        if Some(digest(read_fd, &t.stage)?) != t.sha256 {
            return Err("recovered final digest mismatch".into());
        }
    }
    let fd = moved.fd;
    payload_io::sync_fd(&fd, Operation::PublicationFileSync)?;
    payload_io::sync_fd(&staging, Operation::PublicationStagingSync)?;
    payload_io::sync_fd(&parent, Operation::PublicationDirectorySync)?;
    let mut next = t.clone();
    next.phase = TransferPhase::Published;
    Ok(next)
}
pub fn transfer_one(store: &Store, id: i64) -> TransferResult<Transfer> {
    let job = store.get(id)?.ok_or("unknown job")?;
    let source_lock = LocalClaimLock::acquire(&job.context.source_root_path)?;
    transfer_one_with_guard(store, id, &source_lock)
}
pub fn transfer_one_with_guard(
    store: &Store,
    id: i64,
    source_lock: &LocalClaimLock,
) -> TransferResult<Transfer> {
    let job = store.get_for_effect(id)?.ok_or("unknown job")?;
    if job.recording.submission().files().len() != 1 {
        return Err("use recording delivery for multi-file jobs".into());
    }
    let destination_lock = match &job.context.destination_binding {
        Some(policy) => {
            let binding: DestinationBinding = serde_json::from_str(policy)?;
            let expected = store.destination_observation(id)?;
            let lock = LocalClaimLock::acquire_destination(
                &job.context.destination_path,
                &binding,
                expected.as_deref(),
            )?;
            store.pin_destination(
                id,
                policy,
                &lock
                    .destination_authorization()
                    .ok_or("destination authorization required")?
                    .observation,
            )?;
            lock
        }
        None if source_lock.source_authorization().is_none() => {
            LocalClaimLock::acquire(&job.context.destination_path)?
        }
        None => return Err("destination policy required".into()),
    };
    source_lock.validate_path(&job.context.source_root_path)?;
    destination_lock.validate()?;
    let mut journal = if source_lock.source_authorization().is_some() {
        Some(crate::allocation::LocalJournal::new(
            store,
            source_lock,
            &destination_lock,
        )?)
    } else {
        None
    };
    let result =
        transfer_file_with_payload_inner(store, id, 0, journal.as_mut(), &mut |t, intent| {
            source_lock.validate()?;
            destination_lock.validate()?;
            let next = match t.phase {
                TransferPhase::Intent => copy_effect(t, intent),
                TransferPhase::Copied => verify_effect(t, intent),
                TransferPhase::PublishIntent => publish_effect(t, intent),
                _ => Err("invalid payload phase".into()),
            }?;
            source_lock.validate()?;
            destination_lock.validate()?;
            Ok(next)
        })?;
    source_lock.validate()?;
    destination_lock.validate()?;
    Ok(result)
}
fn transfer_file_with_payload(
    store: &Store,
    id: i64,
    index: usize,
    payload: &mut impl FnMut(&Transfer, &ClaimIntent) -> TransferResult<Transfer>,
) -> TransferResult<Transfer> {
    transfer_file_with_payload_inner(store, id, index, None, payload)
}
fn transfer_file_with_payload_inner(
    store: &Store,
    id: i64,
    index: usize,
    journal: Option<&mut crate::allocation::LocalJournal<'_>>,
    payload: &mut impl FnMut(&Transfer, &ClaimIntent) -> TransferResult<Transfer>,
) -> TransferResult<Transfer> {
    let mut t = match store.transfer(id, index)? {
        Some(t) if t.phase == TransferPhase::Intent => restart_transfer_inner(store, &t, journal)?,
        Some(t) => t,
        None => prepare_transfer_file_inner(store, id, index, journal)?,
    };
    if t.phase == TransferPhase::Intent {
        t = run_payload(store, &t, payload)?;
    }
    if t.phase == TransferPhase::Copied {
        t = run_payload(store, &t, payload)?;
    }
    if t.phase == TransferPhase::Verified {
        t = authorize_publication(store, &t)?;
    }
    if t.phase == TransferPhase::PublishIntent {
        t = run_payload(store, &t, payload)?;
    }
    if t.phase == TransferPhase::Published {
        claimed(store, id, index)?;
        let (_, _, _, parent, name) = directories(&t)?;
        let fd = fs::openat(&parent, name.as_str(), FILE, Mode::empty())?;
        if source(&fd)? != t.stage {
            return Err("published custody lost".into());
        }
    }
    Ok(t)
}
fn run_payload(
    store: &Store,
    t: &Transfer,
    payload: &mut impl FnMut(&Transfer, &ClaimIntent) -> TransferResult<Transfer>,
) -> TransferResult<Transfer> {
    matching(store, t, t.phase)?;
    let (intent, done) = store
        .claim_intent(t.job_id, t.file_index)?
        .ok_or("missing claim")?;
    if !done {
        return Err("claim incomplete".into());
    }
    let next = payload(t, &intent)?;
    // The SQLite owner validates the immutable context and adjacent transition.
    store.save_transfer(&next)?;
    Ok(next)
}
pub fn deliver_recording(store: &Store, id: i64) -> TransferResult<()> {
    let job = store.get(id)?.ok_or("unknown job")?;
    let guard = LocalClaimLock::acquire(&job.context.source_root_path)?;
    deliver_recording_with_guard(store, id, &guard)
}
pub fn deliver_recording_with_guard(
    store: &Store,
    id: i64,
    guard: &LocalClaimLock,
) -> TransferResult<()> {
    deliver_recording_with_payload(store, id, guard, |t, intent, _| match t.phase {
        TransferPhase::Intent => copy_effect(t, intent),
        TransferPhase::Copied => verify_effect(t, intent),
        TransferPhase::PublishIntent => publish_effect(t, intent),
        _ => Err("invalid payload phase".into()),
    })
}
/// Hold both namespace locks across each payload assignment and its receipt.
pub fn deliver_recording_with_payload(
    store: &Store,
    id: i64,
    guard: &LocalClaimLock,
    mut payload: impl FnMut(&Transfer, &ClaimIntent, &LocalClaimLock) -> TransferResult<Transfer>,
) -> TransferResult<()> {
    deliver_recording_with_workers(store, id, guard, &mut payload, |t, m, _| {
        super::manifest::publish_manifest_effect(t, m)
    })
}
pub fn deliver_recording_with_workers(
    store: &Store,
    id: i64,
    guard: &LocalClaimLock,
    mut payload: impl FnMut(&Transfer, &ClaimIntent, &LocalClaimLock) -> TransferResult<Transfer>,
    mut publication: impl FnMut(
        &Transfer,
        &mover_core::ManifestRecord,
        &LocalClaimLock,
    ) -> TransferResult<mover_core::ManifestRecord>,
) -> TransferResult<()> {
    let job = store.get(id)?.ok_or("unknown job")?;
    guard.validate_path(&job.context.source_root_path)?;
    if job.recording.handoff() != Handoff::Ready202 {
        return Err("all claims required before delivery".into());
    }
    let destination = LocalClaimLock::acquire(&job.context.destination_path)?;
    destination.validate()?;
    for index in 0..job.recording.submission().files().len() {
        transfer_file_with_payload(store, id, index, &mut |t, intent| {
            payload(t, intent, &destination)
        })?;
    }
    super::manifest::commit_manifest_with_publication(store, id, |t, m| {
        publication(t, m, &destination)
    })?;
    Ok(())
}

pub fn published_custody_effect(t: &Transfer, claim: &ClaimIntent) -> TransferResult<Transfer> {
    if t.phase != TransferPhase::Published
        || t.job_id != claim.job_id
        || t.file_index != claim.file_index
    {
        return Err("invalid custody assignment".into());
    }
    claimed_intent(claim)?;
    let (_, _, _, parent, name) = directories(t)?;
    let fd = fs::openat(&parent, name.as_str(), FILE, Mode::empty())?;
    if source(&fd)? != t.stage {
        return Err("published custody lost".into());
    }
    Ok(t.clone())
}
