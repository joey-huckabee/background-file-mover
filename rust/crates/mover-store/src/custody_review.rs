//! Read-only new-operation selection and immutable retirement request identity.
//! Not a final review token, eligibility verdict, filesystem proof or apply API.
//! A future guarded command must look up the request audit BEFORE using selection.
use super::*;
use allocations::{AllocationKind, AllocationPhase, PendingAllocation};
use rusqlite::types::ValueRef;

pub const MAX_SELECTION_UNITS: usize = 64;
pub const MAX_SELECTION_MEMBERS: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationSelection(Vec<i64>);
impl AllocationSelection {
    pub fn new(mut ids: Vec<i64>) -> Result<Self> {
        if ids.is_empty() || ids.len() > MAX_SELECTION_UNITS || ids.iter().any(|id| *id <= 0) {
            return Err(StoreError::InvalidContext);
        }
        ids.sort_unstable();
        if ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(StoreError::InvalidContext);
        }
        Ok(Self(ids))
    }
    pub fn ids(&self) -> &[i64] {
        &self.0
    }
    fn canonical(&self) -> String {
        self.0
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }
}
fn hex(value: &str, size: usize) -> bool {
    value.len() == size
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Immutable APPLY inputs only. Can be decoded/digested without the old job,
/// pending allocations or a recomputed preview. It authorizes no action itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetirementCommand {
    instance: String,
    request: RecordingId,
    selection: AllocationSelection,
    confirmation: String,
}
impl RetirementCommand {
    pub fn new(
        instance: String,
        request: RecordingId,
        selection: AllocationSelection,
        confirmation: String,
    ) -> Result<Self> {
        if !hex(&instance, 32) || !hex(&confirmation, 64) {
            return Err(StoreError::InvalidContext);
        }
        Ok(Self {
            instance,
            request,
            selection,
            confirmation,
        })
    }
    pub fn encode(&self) -> String {
        allocations::pack(
            "CR1;",
            &[
                "retire".into(),
                self.instance.clone(),
                self.request.to_string(),
                self.selection.canonical(),
                self.confirmation.clone(),
            ],
        )
    }
    pub fn decode(raw: &str) -> Result<Self> {
        if raw.len() > 4096 {
            return Err(StoreError::CorruptState);
        }
        let f = allocations::unpack(raw, "CR1;", 5)?;
        if f[0] != "retire" {
            return Err(StoreError::CorruptState);
        }
        let ids = f[3]
            .split(',')
            .take(MAX_SELECTION_UNITS + 1)
            .map(|id| id.parse::<i64>().map_err(|_| StoreError::CorruptState))
            .collect::<Result<Vec<_>>>()?;
        let command = Self::new(
            f[1].into(),
            RecordingId::parse(f[2]).map_err(|_| StoreError::CorruptState)?,
            AllocationSelection::new(ids).map_err(|_| StoreError::CorruptState)?,
            f[4].into(),
        )
        .map_err(|_| StoreError::CorruptState)?;
        if command.encode() != raw {
            return Err(StoreError::CorruptState);
        }
        Ok(command)
    }
    pub fn request_id(&self) -> RecordingId {
        self.request
    }
    pub fn selection(&self) -> &AllocationSelection {
        &self.selection
    }
    pub fn confirmation(&self) -> &str {
        &self.confirmation
    }
    pub fn request_digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(b"custody-retirement-request-v1\0");
        hash.update(self.encode().as_bytes());
        format!("{:x}", hash.finalize())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitEncoding {
    Object(AllocationKind),
    PreparedChain,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationUnitSummary {
    pub first_id: i64,
    pub last_id: i64,
    pub members: usize,
    pub encoding: UnitEncoding,
    pub phase: AllocationPhase,
    pub positive_receipt: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllocationSelectionSnapshot {
    pub schema_version: i64,
    pub instance_id: String,
    pub job_id: i64,
    pub units: Vec<AllocationUnitSummary>,
    pub physical_members: usize,
    pub committed: bool,
    pub cancellation: Option<Cancellation>,
    /// Intermediate metadata only. A final review must also bind current
    /// configuration/authority and full eligibility/dependency checks.
    pub metadata_digest: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AllocationSelectionInspection {
    Available(Box<AllocationSelectionSnapshot>),
    /// No success, rollback or history-clear inference. A future command maps
    /// this only AFTER audit miss to no-longer-tracked/outcome-unknown.
    Missing(Vec<i64>),
}

fn field(hash: &mut Sha256, tag: u8, bytes: &[u8]) {
    hash.update([tag]);
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}
fn rows(hash: &mut Sha256, c: &Connection, label: &str, sql: &str, job: i64) -> Result<()> {
    field(hash, b'T', label.as_bytes());
    let mut q = c.prepare(sql)?;
    let width = q.column_count();
    let mut rows = if q.parameter_count() == 0 {
        q.query([])?
    } else {
        q.query([job])?
    };
    while let Some(row) = rows.next()? {
        hash.update(b"R");
        for column in 0..width {
            match row.get_ref(column)? {
                ValueRef::Null => field(hash, b'N', &[]),
                ValueRef::Integer(v) => field(hash, b'I', &v.to_be_bytes()),
                ValueRef::Text(v) => {
                    std::str::from_utf8(v).map_err(|_| StoreError::CorruptState)?;
                    field(hash, b'S', v);
                }
                ValueRef::Blob(v) => field(hash, b'B', v),
                ValueRef::Real(_) => return Err(StoreError::CorruptState),
            }
        }
        hash.update(b"E");
    }
    hash.update(b"Z");
    Ok(())
}
// One registry drives hashing and the schema-inventory regression. Every new
// job-scoped table must be included here or explicitly excluded with a reason.
pub(crate) const JOB_SNAPSHOT_TABLES: &[(&str, &str)] = &[
    ("jobs", "job_id"),
    ("files", "file_index"),
    ("reservations", "file_index"),
    ("active_source_reservations", "file_index"),
    ("claims", "file_index"),
    ("missing", "file_index"),
    ("transfers", "file_index,attempt"),
    ("manifests", "job_id"),
    ("destination_bindings", "job_id"),
    ("delivery_failures", "job_id"),
    ("cancellations", "job_id"),
    ("job_problems", "job_id"),
    ("operator_resumes", "command_id"),
    ("missing_resets", "command_id"),
    ("retry_contexts", "context_key"),
    ("retry_outcomes", "context_key,occurrence"),
    ("deletion_passes", "job_id"),
    ("deletion_targets", "file_index,kind"),
    ("destination_deletion_targets", "kind,file_index,attempt"),
    ("source_cleanups", "file_index"),
    ("allocation_intents", "allocation_id"),
    ("custody_resolution_audit", "operation_id"),
    ("job_quarantines", "job_id"),
    ("quarantine_work_cancellations", "job_id"),
    ("quarantine_claim_fences", "source_scope,fence_key"),
    (
        "source_path_releases",
        "operation_id,source_scope,source_path,fact_kind,fact_key",
    ),
];

pub(crate) fn metadata_digest(
    c: &Connection,
    instance: &str,
    ids: &AllocationSelection,
    job: i64,
) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"custody-allocation-metadata-v2\0");
    field(&mut hash, b'V', &SCHEMA_VERSION.to_be_bytes());
    field(&mut hash, b'S', instance.as_bytes());
    field(&mut hash, b'U', ids.canonical().as_bytes());
    // All rows are streamed in stable key order, with indexed job predicates.
    // Include unselected allocations: a changed retained dependency stales the
    // metadata snapshot. No whole-history scan or source/destination I/O.
    for (table, order) in JOB_SNAPSHOT_TABLES {
        rows(
            &mut hash,
            c,
            table,
            &format!("SELECT * FROM {table} WHERE job_id=?1 ORDER BY {order}"),
            job,
        )?;
    }
    for table in ["source_enrollment", "source_ownership"] {
        rows(
            &mut hash,
            c,
            table,
            &format!("SELECT * FROM {table} ORDER BY singleton"),
            job,
        )?;
    }
    rows(
        &mut hash,
        c,
        "allocation_problem_starts",
        "SELECT s.* FROM allocation_problem_starts s JOIN allocation_intents a \
         USING(allocation_id) WHERE a.job_id=?1 ORDER BY s.allocation_id",
        job,
    )?;
    rows(
        &mut hash,
        c,
        "custody_resolution_members",
        "SELECT m.* FROM custody_resolution_members m \
         JOIN custody_resolution_audit a USING(operation_id) \
         WHERE a.job_id=?1 ORDER BY m.operation_id,m.fact_kind,m.fact_key",
        job,
    )?;
    Ok(format!("{:x}", hash.finalize()))
}
impl StateInspection {
    /// New-operation metadata only, under caller-held lifetime exclusion. Never
    /// call before the future command's UUID audit lookup. This is not an apply
    /// eligibility verdict; no payload roots are opened and no facts are changed.
    pub fn inspect_allocation_selection(
        &self,
        selection: &AllocationSelection,
    ) -> Result<AllocationSelectionInspection> {
        if self.summary.schema_version != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema);
        }
        let tx = self.connection.unchecked_transaction()?;
        let mut missing = Vec::new();
        for id in selection.ids() {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM allocation_intents WHERE allocation_id=?1)",
                [id],
                |r| r.get(0),
            )?;
            if !exists {
                missing.push(*id);
            }
        }
        if !missing.is_empty() {
            return Ok(AllocationSelectionInspection::Missing(missing));
        }
        let mut summaries = Vec::new();
        let mut job_id = None;
        let mut physical_members = 0_usize;
        let mut last = 0;
        for id in selection.ids() {
            if *id <= last {
                return Err(StoreError::InvalidContext);
            }
            let unit = allocations::pending_group::read(&tx, *id)?;
            if job_id.is_some_and(|job| job != unit.job_id()) {
                return Err(StoreError::InvalidContext);
            }
            job_id = Some(unit.job_id());
            physical_members = physical_members
                .checked_add(unit.member_count())
                .filter(|n| *n <= MAX_SELECTION_MEMBERS)
                .ok_or(StoreError::InvalidContext)?;
            let (encoding, phase, positive_receipt) = match &unit {
                PendingAllocation::Object(record) => (
                    UnitEncoding::Object(record.observation.kind),
                    record.phase,
                    record.receipt.is_some(),
                ),
                PendingAllocation::Chain(_) => (
                    UnitEncoding::PreparedChain,
                    AllocationPhase::Prepared,
                    false,
                ),
            };
            if phase == AllocationPhase::Attached {
                return Err(StoreError::InvalidContext);
            }
            summaries.push(AllocationUnitSummary {
                first_id: *id,
                last_id: unit.last_id(),
                members: unit.member_count(),
                encoding,
                phase,
                positive_receipt,
            });
            last = unit.last_id();
        }
        let job_id = job_id.ok_or(StoreError::InvalidContext)?;
        let job = load(&tx, job_id)?.ok_or(StoreError::CorruptState)?;
        let snapshot = AllocationSelectionSnapshot {
            schema_version: SCHEMA_VERSION,
            instance_id: self.summary.instance_id.clone(),
            job_id,
            units: summaries,
            physical_members,
            committed: job.recording.is_committed(),
            cancellation: cancellations::get(&tx, job_id)?,
            metadata_digest: metadata_digest(&tx, &self.summary.instance_id, selection, job_id)?,
        };
        tx.commit()?; // read-only transaction; never a custody/retirement commit
        Ok(AllocationSelectionInspection::Available(Box::new(snapshot)))
    }
}
