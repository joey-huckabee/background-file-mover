//! Schema-20 foundation. Commands/typed custody protocols land in later slices.
use super::*;

pub(super) fn create(c: &Connection) -> Result<()> {
    Ok(c.execute_batch(include_str!("custody.sql"))?)
}

// Fail closed on future custody facts until their typed validators AND actor
// gates ship together. Do not mistake a valid future quarantine for empty state.
pub(super) fn validate_foundation(c: &Connection) -> Result<()> {
    let (count, singleton, next): (i64, Option<i64>, Option<i64>) = c.query_row(
        "SELECT count(*),min(singleton),min(next_id) FROM custody_resolution_sequence",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if count != 1 || singleton != Some(1) || next.is_none_or(|id| id <= 0) {
        return Err(StoreError::CorruptState);
    }
    let pending: bool = c.query_row(
        concat!(
            "SELECT EXISTS(SELECT 1 FROM custody_resolution_audit) OR ",
            "EXISTS(SELECT 1 FROM custody_resolution_members) OR ",
            "EXISTS(SELECT 1 FROM job_quarantines) OR ",
            "EXISTS(SELECT 1 FROM quarantine_work_cancellations) OR ",
            "EXISTS(SELECT 1 FROM quarantine_claim_fences) OR ",
            "EXISTS(SELECT 1 FROM source_path_releases)"
        ),
        [],
        |r| r.get(0),
    )?;
    if pending || next != Some(1) {
        return Err(StoreError::UnsupportedSchema);
    }
    // Missing timing is unknown (legacy/imported intents), never permission to
    // preserve an unrelated problem. Known rows must describe pending intents.
    let bad_timing: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM allocation_problem_starts s \
         LEFT JOIN allocation_intents a USING(allocation_id) \
         WHERE a.allocation_id IS NULL OR a.phase=2 \
         OR typeof(s.started_at)!='integer' OR s.started_at<0)",
        [],
        |r| r.get(0),
    )?;
    if bad_timing {
        return Err(StoreError::CorruptState);
    }
    // With no supported quarantine yet, every preserved reservation still has
    // exactly one matching active permit. The extra rows are not extra claims.
    let damaged: bool = c.query_row(
        concat!(
            "SELECT EXISTS(SELECT 1 FROM reservations r WHERE NOT EXISTS ",
            "(SELECT 1 FROM active_source_reservations a WHERE a.job_id=r.job_id ",
            "AND a.file_index=r.file_index AND a.source_root_id=r.source_root_id ",
            "AND a.source_relative_path=r.source_relative_path)) OR ",
            "EXISTS(SELECT 1 FROM active_source_reservations a WHERE NOT EXISTS ",
            "(SELECT 1 FROM reservations r WHERE r.job_id=a.job_id ",
            "AND r.file_index=a.file_index AND r.source_root_id=a.source_root_id ",
            "AND r.source_relative_path=a.source_relative_path))"
        ),
        [],
        |r| r.get(0),
    )?;
    if damaged {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

/// A marker is a permanent normal-effect prohibition in BOTH states. Resolved
/// means evidence resolved, never Running. Full persisted validation remains
/// disabled until the complete guard set ships.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineState {
    Fenced,
    Resolved,
}

pub(super) fn marker(c: &Connection, job: i64) -> Result<Option<QuarantineState>> {
    c.query_row(
        "SELECT state FROM job_quarantines WHERE job_id=?1",
        [job],
        |r| r.get::<_, i64>(0),
    )
    .optional()?
    .map(|state| match state {
        0 => Ok(QuarantineState::Fenced),
        1 => Ok(QuarantineState::Resolved),
        _ => Err(StoreError::CorruptState),
    })
    .transpose()
}
pub(super) fn require_normal_effects(c: &Connection, job: i64) -> Result<()> {
    if marker(c, job)?.is_some() {
        return Err(StoreError::Quarantined);
    }
    Ok(())
}
impl Store {
    pub fn quarantine_state(&self, job: i64) -> Result<Option<QuarantineState>> {
        self.call(move |db| marker(&db.connection, job))
    }
}

// Stable root authority, not mutable size/mtime or a source pathname prefix.
pub(super) fn claim_scope(root: &ObjectIdentity) -> String {
    format!("claim-root-v1:{}:{}", root.device, root.inode)
}
pub(super) fn require_claim_object(
    c: &Connection,
    root: &ObjectIdentity,
    source: &ObjectIdentity,
    private: &str,
) -> Result<()> {
    let scope = claim_scope(root);
    let blocked: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM quarantine_claim_fences \
         WHERE source_scope=?1 AND kind=0 AND device=?2 AND inode=?3 \
         AND (birth_time IS NULL OR ?5 IS NULL OR birth_time=?5)) OR \
         EXISTS(SELECT 1 FROM quarantine_claim_fences \
         WHERE source_scope=?1 AND kind=1 AND private_name=?4)",
        params![
            scope,
            source.device.to_string(),
            source.inode.to_string(),
            private,
            source.birth_time.map(|(s, n)| format!("{s}:{n}"))
        ],
        |r| r.get(0),
    )?;
    if blocked {
        return Err(StoreError::SourceObjectFenced);
    }
    Ok(())
}
