//! Typed allocation journal and serialized custody attachment.
//! A name or descriptor never substitutes for guarded filesystem custody.
use super::*;

pub mod chain;
mod claims;
mod pending;
pub(crate) mod pending_group;
pub use pending::{AllocationChild, PENDING_PAGE_LIMIT, PendingJobsPage};
pub use pending_group::PendingAllocation;
pub(super) mod destination;
/// Shared canonical envelope; retain the R04-2 name for claim-only transitions.
pub type AllocationRecord = ClaimAllocation;
pub(super) use claims::unresolved;
pub use claims::{
    AllocationCheckpoint, ClaimAllocation, ClaimAllocationCommit, ClaimAllocationRetirement,
    ClaimAttachOutcome,
};

const LIMIT: usize = 65536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum AllocationKind {
    Claim = 0,
    Directory = 1,
    Payload = 2,
    Manifest = 3,
}
/// Shared qualification cuts; no new runtime setting or protocol deadline.
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum AllocationBoundary {
    PrepareBeforeCommit,
    PrepareAfterCommit,
    Prepared,
    Created,
    ReceiptBeforeCommit,
    ReceiptAfterCommit,
    Receipted,
    Attached,
}
pub fn allocation_checkpoint(
    kind: AllocationKind,
    relative: &str,
    boundary: AllocationBoundary,
) -> &'static str {
    let tail = relative.split_once('/').map(|(_, tail)| tail);
    let prefix = match kind {
        AllocationKind::Directory => match tail {
            None => 0,
            Some(".staging") => 1,
            Some(tail) if tail.starts_with(".staging/") => 2,
            _ => 3,
        },
        AllocationKind::Payload => 4,
        AllocationKind::Manifest => 5,
        AllocationKind::Claim => 6,
    };
    const LABELS: [[&str; 8]; 7] = [
        [
            "directory_allocation_prepare_before_commit",
            "directory_allocation_prepare_after_commit",
            "directory_allocation_prepared",
            "directory_allocation_created",
            "directory_allocation_receipt_before_commit",
            "directory_allocation_receipt_after_commit",
            "directory_allocation_receipted",
            "directory_allocation_attached",
        ],
        [
            "layout_staging_allocation_prepare_before_commit",
            "layout_staging_allocation_prepare_after_commit",
            "layout_staging_allocation_prepared",
            "layout_staging_allocation_created",
            "layout_staging_allocation_receipt_before_commit",
            "layout_staging_allocation_receipt_after_commit",
            "layout_staging_allocation_receipted",
            "layout_staging_allocation_attached",
        ],
        [
            "layout_file_staging_allocation_prepare_before_commit",
            "layout_file_staging_allocation_prepare_after_commit",
            "layout_file_staging_allocation_prepared",
            "layout_file_staging_allocation_created",
            "layout_file_staging_allocation_receipt_before_commit",
            "layout_file_staging_allocation_receipt_after_commit",
            "layout_file_staging_allocation_receipted",
            "layout_file_staging_allocation_attached",
        ],
        [
            "layout_parent_allocation_prepare_before_commit",
            "layout_parent_allocation_prepare_after_commit",
            "layout_parent_allocation_prepared",
            "layout_parent_allocation_created",
            "layout_parent_allocation_receipt_before_commit",
            "layout_parent_allocation_receipt_after_commit",
            "layout_parent_allocation_receipted",
            "layout_parent_allocation_attached",
        ],
        [
            "payload_allocation_prepare_before_commit",
            "payload_allocation_prepare_after_commit",
            "payload_allocation_prepared",
            "payload_allocation_created",
            "payload_allocation_receipt_before_commit",
            "payload_allocation_receipt_after_commit",
            "payload_allocation_receipted",
            "payload_allocation_attached",
        ],
        [
            "manifest_allocation_prepare_before_commit",
            "manifest_allocation_prepare_after_commit",
            "manifest_allocation_prepared",
            "manifest_allocation_created",
            "manifest_allocation_receipt_before_commit",
            "manifest_allocation_receipt_after_commit",
            "manifest_allocation_receipted",
            "manifest_allocation_attached",
        ],
        [
            "claim_allocation_prepare_before_commit",
            "claim_allocation_prepare_after_commit",
            "claim_allocation_prepared",
            "claim_allocation_created",
            "claim_allocation_receipt_before_commit",
            "claim_allocation_receipt_after_commit",
            "claim_allocation_receipted",
            "claim_allocation_attached",
        ],
    ];
    LABELS[prefix][boundary as usize]
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum AllocationPhase {
    Prepared = 0,
    Receipted = 1,
    Attached = 2,
    Retiring = 3,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationAuthorization {
    pub instance_id: String,
    /// Existing worker-epoch bytes, interpreted by the guarded filesystem layer.
    pub worker_epoch: String,
    /// Existing binding/pin bytes; this envelope never substitutes for FS validation.
    pub binding: String,
    pub scope_pin: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationObservation {
    pub kind: AllocationKind,
    pub job_id: i64,
    pub file_index: i64,
    pub attempt: i64,
    pub root_path: String,
    pub relative_path: String,
    pub root: ObjectIdentity,
    pub parent: ObjectIdentity,
    pub namespace: ObjectIdentity,
    pub directory_modes: [u32; 3],
    pub source_name: Option<String>,
    pub source: Option<ObjectIdentity>,
    pub expected_size: Option<u64>,
    pub size_policy_enabled: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationReceipt {
    pub allocation_id: i64,
    pub descriptor_sha256: String,
    pub object: ObjectIdentity,
    pub mode: u32,
    pub synced: bool,
}

fn corrupt<T>() -> Result<T> {
    Err(StoreError::CorruptState)
}
fn text(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.contains('\0')
}
fn path(value: &str, absolute: bool) -> bool {
    text(value, 8192)
        && value.starts_with('/') == absolute
        && value.trim_start_matches('/').split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.contains('\\')
                && !part.chars().any(char::is_control)
        })
        && (!absolute || !value.starts_with("//"))
}
fn hex(value: &str, size: usize) -> bool {
    value.len() == size
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn object(value: &ObjectIdentity) -> bool {
    value.inode > 0
        && value.links > 0
        && value.uid != u32::MAX
        && value.modified_nanos < 1_000_000_000
}
pub(crate) fn pack(tag: &str, fields: &[String]) -> String {
    let mut result = tag.to_owned();
    for field in fields {
        result.push_str(&format!("{}:{field}", field.len()));
    }
    result
}
pub(crate) fn unpack<'a>(value: &'a str, tag: &str, count: usize) -> Result<Vec<&'a str>> {
    if value.len() > LIMIT {
        return corrupt();
    }
    let mut rest = value.strip_prefix(tag).ok_or(StoreError::CorruptState)?;
    let mut result = Vec::with_capacity(count);
    for _ in 0..count {
        let (size, tail) = rest.split_once(':').ok_or(StoreError::CorruptState)?;
        let size: usize = size.parse().map_err(|_| StoreError::CorruptState)?;
        if size > tail.len() || !tail.is_char_boundary(size) {
            return corrupt();
        }
        let (field, tail) = tail.split_at(size);
        result.push(field);
        rest = tail;
    }
    if !rest.is_empty() {
        return corrupt();
    }
    Ok(result)
}
fn number<T: std::str::FromStr>(value: &str) -> Result<T> {
    value.parse().map_err(|_| StoreError::CorruptState)
}
fn identity(value: &str) -> Result<ObjectIdentity> {
    ObjectIdentity::decode(value).ok_or(StoreError::CorruptState)
}
impl AllocationAuthorization {
    pub fn encode(&self) -> Result<String> {
        if !hex(&self.instance_id, 32)
            || !text(&self.worker_epoch, 4096)
            || !text(&self.binding, 4096)
            || !text(&self.scope_pin, 2048)
        {
            return corrupt();
        }
        Ok(pack(
            "A1;",
            &[
                self.instance_id.clone(),
                self.worker_epoch.clone(),
                self.binding.clone(),
                self.scope_pin.clone(),
            ],
        ))
    }
    pub fn decode(value: &str) -> Result<Self> {
        let f = unpack(value, "A1;", 4)?;
        let result = Self {
            instance_id: f[0].into(),
            worker_epoch: f[1].into(),
            binding: f[2].into(),
            scope_pin: f[3].into(),
        };
        if result.encode()? != value {
            return corrupt();
        }
        Ok(result)
    }
}
impl AllocationObservation {
    pub fn encode(&self) -> Result<String> {
        let shape = match self.kind {
            AllocationKind::Claim => (0..256).contains(&self.file_index) && self.attempt == 0,
            AllocationKind::Directory => self.file_index == -1 && self.attempt == 0,
            AllocationKind::Payload => {
                (0..256).contains(&self.file_index) && (1..=100).contains(&self.attempt)
            }
            AllocationKind::Manifest => self.file_index == -1 && (1..=100).contains(&self.attempt),
        };
        if !shape
            || self.job_id <= 0
            || !path(&self.root_path, true)
            || !path(&self.relative_path, false)
            || [&self.root, &self.parent, &self.namespace]
                .iter()
                .any(|v| !object(v))
            || self.parent.device != self.root.device
            || self.namespace.device != self.root.device
            || self.parent.uid != self.root.uid
            || self.namespace.uid != self.root.uid
            || self
                .directory_modes
                .iter()
                .any(|m| *m > 0o7777 || m & 0o022 != 0)
            || self.directory_modes[2] & 0o077 != 0
        {
            return corrupt();
        }
        match (&self.source_name, &self.source, self.kind) {
            (Some(name), Some(source), AllocationKind::Claim)
                if path(name, false)
                    && object(source)
                    && source.links == 1
                    && source.device == self.root.device
                    && source.uid == self.root.uid
                    && !(self.size_policy_enabled
                        && self.expected_size.is_some_and(|size| size != source.size)) => {}
            (None, None, kind)
                if kind != AllocationKind::Claim
                    && self.expected_size.is_none()
                    && !self.size_policy_enabled => {}
            _ => return corrupt(),
        }
        Ok(pack(
            "O1;",
            &[
                (self.kind as i64).to_string(),
                self.job_id.to_string(),
                self.file_index.to_string(),
                self.attempt.to_string(),
                self.root_path.clone(),
                self.relative_path.clone(),
                self.root.encode(),
                self.parent.encode(),
                self.namespace.encode(),
                self.directory_modes[0].to_string(),
                self.directory_modes[1].to_string(),
                self.directory_modes[2].to_string(),
                self.source_name.clone().unwrap_or_default(),
                self.source
                    .as_ref()
                    .map(ObjectIdentity::encode)
                    .unwrap_or_default(),
                self.expected_size
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                u8::from(self.size_policy_enabled).to_string(),
            ],
        ))
    }
    pub fn decode(value: &str) -> Result<Self> {
        let f = unpack(value, "O1;", 16)?;
        let kind = match number::<i64>(f[0])? {
            0 => AllocationKind::Claim,
            1 => AllocationKind::Directory,
            2 => AllocationKind::Payload,
            3 => AllocationKind::Manifest,
            _ => return corrupt(),
        };
        let result = Self {
            kind,
            job_id: number(f[1])?,
            file_index: number(f[2])?,
            attempt: number(f[3])?,
            root_path: f[4].into(),
            relative_path: f[5].into(),
            root: identity(f[6])?,
            parent: identity(f[7])?,
            namespace: identity(f[8])?,
            directory_modes: [number(f[9])?, number(f[10])?, number(f[11])?],
            source_name: (!f[12].is_empty()).then(|| f[12].into()),
            source: if f[13].is_empty() {
                None
            } else {
                Some(identity(f[13])?)
            },
            expected_size: if f[14].is_empty() {
                None
            } else {
                Some(number(f[14])?)
            },
            size_policy_enabled: match f[15] {
                "0" => false,
                "1" => true,
                _ => return corrupt(),
            },
        };
        if result.encode()? != value {
            return corrupt();
        }
        Ok(result)
    }
}
impl AllocationReceipt {
    pub fn encode(&self) -> Result<String> {
        if self.allocation_id <= 0
            || !hex(&self.descriptor_sha256, 64)
            || !object(&self.object)
            || ![0o600, 0o700].contains(&self.mode)
            || !self.synced
        {
            return corrupt();
        }
        Ok(pack(
            "R1;",
            &[
                self.allocation_id.to_string(),
                self.descriptor_sha256.clone(),
                self.object.encode(),
                self.mode.to_string(),
                "1".into(),
            ],
        ))
    }
    pub fn decode(value: &str) -> Result<Self> {
        let f = unpack(value, "R1;", 5)?;
        let result = Self {
            allocation_id: number(f[0])?,
            descriptor_sha256: f[1].into(),
            object: identity(f[2])?,
            mode: number(f[3])?,
            synced: f[4] == "1",
        };
        if result.encode()? != value {
            return corrupt();
        }
        Ok(result)
    }
}
/// Directory metadata legitimately changes when descendants are created. Only
/// stable directory identity plus exact modes may match a committed create
/// descriptor on restart. File/source assertions remain exact.
pub fn same_allocation_scope(a: &AllocationObservation, b: &AllocationObservation) -> bool {
    let stable = |o: &ObjectIdentity| (o.device, o.inode, o.uid);
    a.kind == b.kind
        && a.job_id == b.job_id
        && a.file_index == b.file_index
        && a.attempt == b.attempt
        && a.root_path == b.root_path
        && a.relative_path == b.relative_path
        && stable(&a.root) == stable(&b.root)
        && stable(&a.parent) == stable(&b.parent)
        && stable(&a.namespace) == stable(&b.namespace)
        && a.directory_modes == b.directory_modes
        && a.source_name == b.source_name
        && a.source == b.source
        && a.expected_size == b.expected_size
        && a.size_policy_enabled == b.size_policy_enabled
}
pub fn allocation_digest(
    authorization: &AllocationAuthorization,
    observation: &AllocationObservation,
) -> Result<String> {
    let frame = pack("D1;", &[authorization.encode()?, observation.encode()?]);
    Ok(format!("{:x}", Sha256::digest(frame.as_bytes())))
}

pub(super) fn any_pending(c: &Connection) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM allocation_intents \
         INDEXED BY allocation_pending WHERE phase IN (0,1,3))",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn validate(c: &Connection, instance: &str) -> Result<()> {
    validate_selected(c, instance, None)
}
fn validate_one(c: &Connection, instance: &str, id: i64) -> Result<()> {
    validate_selected(c, instance, Some(&[id]))
}
fn validate_selected(c: &Connection, instance: &str, selected: Option<&[i64]>) -> Result<()> {
    let (count, next, maximum): (i64, Option<i64>, Option<i64>) = c.query_row(
        concat!(
            "SELECT count(*),max(CASE WHEN singleton=1 THEN next_id END),",
            "(SELECT max(allocation_id) FROM allocation_intents) FROM allocation_sequence"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let next = next.ok_or(StoreError::CorruptState)?;
    if count != 1 || next <= 0 || maximum.is_some_and(|id| id <= 0 || next <= id) {
        return corrupt();
    }
    // NULL max means no rows, unlike coalescing to zero (which can conceal a
    // corrupt nonpositive ID). Avoid even preparing job/file linkage when empty.
    if maximum.is_none() {
        return Ok(());
    }
    let mut sql = concat!(
        "SELECT a.*,j.source_root_path,j.destination_path,j.file_count,",
        "j.source_relative_directory,f.relative_path,j.identity_kind,j.recording_uuid,",
        "d.binding,e.binding,e.observation,d.observation,",
        "c.area_identity,c.source_identity,p.stage_identity,m.object_identity,f.expected_size,",
        "p.root_identity,p.staging_directory_identity,",
        "CASE WHEN a.kind=3 THEN (SELECT root_identity FROM transfers WHERE job_id=a.job_id ",
        "AND file_index=0 ORDER BY attempt DESC LIMIT 1) END,",
        "CASE WHEN a.kind=3 THEN (SELECT staging_directory_identity FROM transfers ",
        "WHERE job_id=a.job_id AND file_index=0 ORDER BY attempt DESC LIMIT 1) END ",
        "FROM allocation_intents a CROSS JOIN jobs j ON j.job_id=a.job_id ",
        "LEFT JOIN files f ON f.job_id=a.job_id AND f.file_index=a.file_index ",
        "LEFT JOIN destination_bindings d ON d.job_id=a.job_id ",
        "LEFT JOIN source_enrollment e ON e.singleton=1 ",
        "LEFT JOIN claims c ON c.job_id=a.job_id AND c.file_index=a.file_index ",
        "LEFT JOIN transfers p ON p.job_id=a.job_id AND p.file_index=a.file_index ",
        "AND p.attempt=a.attempt LEFT JOIN manifests m ON m.job_id=a.job_id ",
    )
    .to_owned();
    if let Some(ids) = selected {
        if ids.is_empty() {
            return Ok(());
        }
        sql.push_str("WHERE a.allocation_id IN (");
        sql.push_str(&vec!["?"; ids.len()].join(","));
        sql.push_str(") ");
    }
    sql.push_str("ORDER BY a.job_id,a.allocation_id");
    let mut statement = c.prepare(&sql)?;
    let mut rows = match selected {
        Some(ids) => statement.query(rusqlite::params_from_iter(ids.iter()))?,
        None => statement.query([])?,
    };
    let mut directory_job = 0;
    let mut directories = std::collections::BTreeSet::new();
    let mut directory_roots = std::collections::BTreeSet::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let auth = AllocationAuthorization::decode(&row.get::<_, String>(7)?)?;
        let raw_observation: String = row.get(8)?;
        if raw_observation.starts_with("P1;") {
            // Preserve the full per-member group cross-check. In particular,
            // a later orphan cannot hide behind an earlier valid batch ID.
            chain::validate_pending(c, instance, id)?;
            continue;
        }
        let obs = AllocationObservation::decode(&raw_observation)?;
        let phase = match row.get::<_, i64>(9)? {
            0 => AllocationPhase::Prepared,
            1 => AllocationPhase::Receipted,
            2 => AllocationPhase::Attached,
            3 => AllocationPhase::Retiring,
            _ => return corrupt(),
        };
        if id <= 0
            || auth.instance_id != instance
            || obs.job_id != row.get::<_, i64>(1)?
            || obs.kind as i64 != row.get::<_, i64>(2)?
            || obs.file_index != row.get::<_, i64>(3)?
            || obs.attempt != row.get::<_, i64>(4)?
            || obs.root_path != row.get::<_, String>(5)?
            || obs.relative_path != row.get::<_, String>(6)?
            || (obs.file_index >= row.get::<_, i64>(13)?)
            || (phase == AllocationPhase::Retiring && obs.kind != AllocationKind::Claim)
        {
            return corrupt();
        }
        if obs.kind == AllocationKind::Claim {
            if phase != AllocationPhase::Attached && row.get::<_, Option<String>>(22)?.is_some() {
                return corrupt();
            }
            let relative: String = row.get(14)?;
            let file: String = row
                .get::<_, Option<String>>(15)?
                .ok_or(StoreError::CorruptState)?;
            let name = if relative.is_empty() {
                file
            } else {
                format!("{relative}/{file}")
            };
            if obs.root_path != row.get::<_, String>(11)?
                || obs.source_name.as_ref() != Some(&name)
                || obs.relative_path != format!(".file-mover/{}-{}", obs.job_id, obs.file_index)
                || obs.expected_size.map(|v| v.to_string()) != row.get::<_, Option<String>>(26)?
                || Some(auth.binding.clone()) != row.get::<_, Option<String>>(19)?
                || Some(auth.scope_pin.clone()) != row.get::<_, Option<String>>(20)?
            {
                return corrupt();
            }
        } else {
            let component = match row.get::<_, i64>(16)? {
                0 => obs.job_id.to_string(),
                1 => {
                    let uuid: Vec<u8> = row.get(17)?;
                    let uuid: [u8; 16] = uuid.try_into().map_err(|_| StoreError::CorruptState)?;
                    RecordingId::from_bytes(uuid).to_string()
                }
                _ => return corrupt(),
            };
            let file_count: i64 = row.get(13)?;
            let staging = if obs.file_index > 0 {
                format!("{component}/.staging/{}", obs.file_index)
            } else {
                format!("{component}/.staging")
            };
            let named = match obs.kind {
                AllocationKind::Payload => {
                    obs.relative_path == format!("{staging}/{}.part", obs.attempt)
                }
                AllocationKind::Manifest => {
                    obs.relative_path == format!("{component}/.staging/COMMITTED.part")
                }
                AllocationKind::Directory => {
                    let suffix = obs.relative_path.strip_prefix(&(component.clone() + "/"));
                    obs.relative_path == component
                        || suffix == Some(".staging")
                        || suffix.is_some_and(|s| {
                            s.strip_prefix(".staging/").is_some_and(|i| {
                                i.parse::<i64>()
                                    .is_ok_and(|n| n > 0 && n < file_count && n.to_string() == i)
                            })
                        })
                        || match suffix {
                            Some(parent) => c.query_row(
                                concat!(
                                    "SELECT EXISTS(SELECT 1 FROM files WHERE job_id=?1 ",
                                    "AND substr(relative_path,1,length(?2)+1)=?2||'/')"
                                ),
                                params![obs.job_id, parent],
                                |r| r.get::<_, bool>(0),
                            )?,
                            None => false,
                        }
                }
                AllocationKind::Claim => false,
            };
            if !named
                || obs.root_path != row.get::<_, String>(12)?
                || !(obs.relative_path == component
                    || obs.relative_path.starts_with(&(component + "/")))
                || Some(auth.binding.clone()) != row.get::<_, Option<String>>(18)?
                || Some(auth.scope_pin.clone()) != row.get::<_, Option<String>>(21)?
            {
                return corrupt();
            }
        }
        let raw: Option<String> = row.get(10)?;
        match (phase, raw) {
            (AllocationPhase::Prepared, None) => {}
            (AllocationPhase::Prepared, Some(_)) | (_, None) => return corrupt(),
            (_, Some(raw)) => {
                let receipt = AllocationReceipt::decode(&raw)?;
                let mode = if matches!(obs.kind, AllocationKind::Claim | AllocationKind::Directory)
                {
                    0o700
                } else {
                    0o600
                };
                if receipt.allocation_id != id
                    || receipt.descriptor_sha256 != allocation_digest(&auth, &obs)?
                    || receipt.mode != mode
                    || receipt.object.device != obs.root.device
                    || receipt.object.uid != obs.root.uid
                    || [&obs.root, &obs.parent, &obs.namespace]
                        .iter()
                        .any(|v| v.inode == receipt.object.inode)
                    || (mode == 0o600 && receipt.object.size != 0)
                {
                    return corrupt();
                }
                if phase == AllocationPhase::Attached {
                    let stable = |v: &ObjectIdentity| (v.device, v.inode, v.uid);
                    match obs.kind {
                        AllocationKind::Directory => {
                            if directory_job != obs.job_id {
                                directories.clear();
                                directory_roots.clear();
                                let mut q = c.prepare(concat!(
                                    "SELECT root_identity,area_identity,parent_identity,",
                                    "staging_directory_identity FROM transfers WHERE job_id=?1"
                                ))?;
                                let mut transfers = q.query([obs.job_id])?;
                                while let Some(t) = transfers.next()? {
                                    directory_roots
                                        .insert(stable(&identity(&t.get::<_, String>(0)?)?));
                                    for column in 0..4 {
                                        directories.insert(stable(&identity(
                                            &t.get::<_, String>(column)?,
                                        )?));
                                    }
                                }
                                // Intermediate layout directories have no separate normal
                                // transfer column. Walk attached descendants from deepest
                                // name to shallowest, rooted in normal custody above.
                                let mut q = c.prepare(concat!(
                                    "SELECT observation,receipt FROM allocation_intents ",
                                    "WHERE job_id=?1 AND phase=2 ",
                                    "ORDER BY length(relative_path) DESC"
                                ))?;
                                let mut children = q.query([obs.job_id])?;
                                while let Some(child) = children.next()? {
                                    let observation =
                                        AllocationObservation::decode(&child.get::<_, String>(0)?)?;
                                    let receipt =
                                        AllocationReceipt::decode(&child.get::<_, String>(1)?)?;
                                    if directories.contains(&stable(&receipt.object)) {
                                        directories.insert(stable(&observation.parent));
                                    }
                                }
                                directory_job = obs.job_id;
                            }
                            if !directories.contains(&stable(&receipt.object))
                                || !directory_roots.contains(&stable(&obs.root))
                            {
                                return corrupt();
                            }
                        }
                        kind => {
                            let column = match kind {
                                AllocationKind::Claim => 22,
                                AllocationKind::Payload => 24,
                                _ => 25,
                            };
                            let normal = row
                                .get::<_, Option<String>>(column)?
                                .ok_or(StoreError::CorruptState)?;
                            // Mutable metadata changes legitimately after allocation.
                            if stable(&identity(&normal)?) != stable(&receipt.object) {
                                return corrupt();
                            }
                            if kind != AllocationKind::Claim {
                                let (root_column, parent_column) =
                                    if kind == AllocationKind::Payload {
                                        (27, 28)
                                    } else {
                                        (29, 30)
                                    };
                                let root = row
                                    .get::<_, Option<String>>(root_column)?
                                    .ok_or(StoreError::CorruptState)?;
                                let parent = row
                                    .get::<_, Option<String>>(parent_column)?
                                    .ok_or(StoreError::CorruptState)?;
                                if stable(&identity(&root)?) != stable(&obs.root)
                                    || stable(&identity(&parent)?) != stable(&obs.parent)
                                {
                                    return corrupt();
                                }
                            }
                            if kind == AllocationKind::Claim
                                && row.get::<_, Option<String>>(23)?
                                    != obs.source.as_ref().map(ObjectIdentity::encode)
                            {
                                return corrupt();
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
