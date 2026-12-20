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
