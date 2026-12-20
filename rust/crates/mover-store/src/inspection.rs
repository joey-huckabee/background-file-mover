//! Offline, existing-state-only inspection. Caller must hold InstanceGuard and
//! its lifetime epoch until this connection and all snapshot handles are closed.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct InspectionSummary {
    pub schema_version: i64,
    pub instance_id: String,
    pub retained_jobs: i64,
}
pub struct InspectedEnrollment {
    pub source_path: String,
    pub binding: String,
    pub observation: String,
    pub state_instance_id: String,
}
pub struct StateInspection {
    pub(super) connection: Connection,
    pub(super) summary: InspectionSummary,
}
impl StateInspection {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_mode(path.as_ref(), true)
    }
    pub(super) fn open_mode(path: &Path, source: bool) -> Result<Self> {
        Self::open_validated(path, source, false, |_, _, _, _| Ok(()))
    }
    /// Current daemon state only. Consumers validate the same typed job records
    /// during the single full scan, before credentials, bootstrap or READY.
    /// Caller retains InstanceGuard and excludes all other writers throughout.
    /// The visitor must only validate; a later job may still fail. It must not
    /// authorize or perform any effect before this method succeeds.
    pub fn open_current_with(
        path: impl AsRef<Path>,
        visit: impl FnMut(&Accepted, Option<&ManifestRecord>, &[Option<Transfer>], &str) -> Result<()>,
    ) -> Result<Self> {
        Self::open_validated(path.as_ref(), true, true, visit)
    }
    fn open_validated(
        path: &Path,
        source: bool,
        current: bool,
        visit: impl FnMut(&Accepted, Option<&ManifestRecord>, &[Option<Transfer>], &str) -> Result<()>,
    ) -> Result<Self> {
        let c = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_FULL_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        c.busy_timeout(Duration::from_secs(5))?;
        c.pragma_update(None, "trusted_schema", "OFF")?;
        let application: i64 = c.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if application != APPLICATION_ID || !(11..=SCHEMA_VERSION).contains(&version) {
            return Err(StoreError::UnsupportedSchema);
        }
        if current && (11..SCHEMA_VERSION).contains(&version) {
            return Err(StoreError::MigrationRequired);
        }
        validate_schema_for(&c, version)?;
        check_sqlite_options(&c)?;
        let journal: String = c.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if source && journal != "wal" {
            return Err(StoreError::UnsupportedSqliteConfiguration);
        }
        c.pragma_update(None, "foreign_keys", "ON")?;
        c.pragma_update(None, "synchronous", "FULL")?;
        let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(StoreError::CorruptState);
        }
        validate_job_sequence(&c)?;
        let instance_id = validate_contents_with(&c, version, visit)?;
        let retained_jobs = c.query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))?;
        Ok(Self {
            connection: c,
            summary: InspectionSummary {
                schema_version: version,
                instance_id,
                retained_jobs,
            },
        })
    }
    pub fn summary(&self) -> &InspectionSummary {
        &self.summary
    }
    pub fn enrollment(&self) -> Result<Option<InspectedEnrollment>> {
        Ok(self.connection.query_row("SELECT source_path,binding,observation,state_instance_id FROM source_enrollment WHERE singleton=1",[],|r|Ok(InspectedEnrollment {
            source_path:r.get(0)?,binding:r.get(1)?,observation:r.get(2)?,state_instance_id:r.get(3)?
        })).optional()?)
    }
    pub fn ownership(&self) -> Result<Option<SourceOwnership>> {
        Ok(self
            .connection
            .query_row(
                "SELECT receipt,object FROM source_ownership WHERE singleton=1",
                [],
                |r| {
                    Ok(SourceOwnership {
                        receipt: r.get(0)?,
                        object: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }
    /// Stored paths only; never opens a source/destination filesystem.
    pub fn payload_roots(&self) -> Result<Vec<String>> {
        let mut s = self.connection.prepare("SELECT source_root_path FROM jobs UNION SELECT destination_path FROM jobs UNION SELECT source_path FROM source_enrollment UNION SELECT destination_root FROM transfers")?;
        Ok(s.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn visit_jobs(
        &self,
        mut visit: impl FnMut(&Accepted, Option<&ManifestRecord>, &[Option<Transfer>]) -> Result<()>,
    ) -> Result<()> {
        let mut s = self
            .connection
            .prepare("SELECT job_id FROM jobs ORDER BY job_id")?;
        let mut rows = s.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let loaded = load_records(&self.connection, id, self.summary.schema_version != 11)?
                .ok_or(StoreError::CorruptState)?;
            visit(&loaded.job, loaded.manifest.as_ref(), &loaded.transfers)?;
        }
        Ok(())
    }
    /// Output must be a new empty private file, exclusively owned by the caller.
    /// VACUUM INTO includes committed WAL frames; copying the main file does not.
    pub fn snapshot_into(&self, path: &str) -> Result<()> {
        self.connection.execute("VACUUM main INTO ?1", [path])?;
        Ok(())
    }
    /// Compare typed values in deterministic primary-key order, including shared
    /// metadata and sequence high-water marks. Physical ROWIDs are not identity.
    pub fn verify_snapshot(&self, path: impl AsRef<Path>) -> Result<()> {
        let snapshot = Self::open_mode(path.as_ref(), false)?;
        if self.summary != snapshot.summary {
            return Err(StoreError::CorruptState);
        }
        compare_rows(&self.connection, &snapshot.connection, false)
    }
}

pub(super) const LEGACY_COLUMNS: &str = "job_id,generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count";

// Stream exact typed values. Target jobs project only the original columns;
// validate_identities separately validates the four new columns.
pub(super) fn compare_rows(
    source: &Connection,
    snapshot: &Connection,
    legacy_projection: bool,
) -> Result<()> {
    for (table, order) in [
        ("jobs", "job_id"),
        ("files", "job_id,file_index"),
        ("reservations", "job_id,file_index"),
        ("claims", "job_id,file_index"),
        ("missing", "job_id,file_index"),
        ("transfers", "job_id,file_index,attempt"),
        ("metadata", "key"),
        ("manifests", "job_id"),
        ("delivery_failures", "job_id"),
        ("operator_resumes", "job_id,command_id"),
        ("missing_resets", "job_id,command_id"),
        ("source_enrollment", "singleton"),
        ("destination_bindings", "job_id"),
        ("source_ownership", "singleton"),
        ("sqlite_sequence", "name,seq"),
    ] {
        let columns = if table == "jobs" && legacy_projection {
            LEGACY_COLUMNS
        } else {
            "*"
        };
        let sql = format!("SELECT {columns} FROM {table} ORDER BY {order}");
        let mut a = source.prepare(&sql)?;
        let mut b = snapshot.prepare(&sql)?;
        let width = a.column_count();
        if width != b.column_count() {
            return Err(StoreError::CorruptState);
        }
        let mut ar = a.query([])?;
        let mut br = b.query([])?;
        loop {
            match (ar.next()?, br.next()?) {
                (None, None) => break,
                (Some(a), Some(b)) => {
                    for i in 0..width {
                        if a.get_ref(i)? != b.get_ref(i)? {
                            return Err(StoreError::CorruptState);
                        }
                    }
                }
                _ => return Err(StoreError::CorruptState),
            }
        }
    }
    compare_active_permits(source, snapshot)?;
    // Tables added by later additive schemas (13: receipts, 14: problems).
    compare_added_tables(
        source,
        snapshot,
        &[
            ("retry_contexts", "job_id,context_key"),
            ("retry_outcomes", "job_id,context_key,occurrence"),
        ],
    )?;
    compare_added_tables(source, snapshot, &[("job_problems", "job_id")])?;
    compare_added_tables(source, snapshot, &[("cancellations", "job_id")])?;
    compare_added_tables(
        source,
        snapshot,
        &[
            ("deletion_passes", "job_id"),
            ("deletion_targets", "job_id,file_index,kind"),
        ],
    )?;
    compare_added_tables(
        source,
        snapshot,
        &[(
            "destination_deletion_targets",
            "job_id,kind,file_index,attempt",
        )],
    )?;
    compare_added_tables(
        source,
        snapshot,
        &[("source_cleanups", "job_id,file_index")],
    )?;
    compare_added_tables(
        source,
        snapshot,
        &[
            ("allocation_sequence", "singleton"),
            ("allocation_intents", "allocation_id"),
        ],
    )?;
    compare_added_tables(
        source,
        snapshot,
        &[
            ("allocation_problem_starts", "allocation_id"),
            ("custody_resolution_sequence", "singleton"),
            ("custody_resolution_audit", "operation_id"),
            (
                "custody_resolution_members",
                "operation_id,fact_kind,fact_key",
            ),
            ("job_quarantines", "job_id"),
            ("quarantine_work_cancellations", "job_id"),
            ("quarantine_claim_fences", "job_id,source_scope,fence_key"),
            (
                "source_path_releases",
                "operation_id,source_scope,source_path,fact_kind,fact_key",
            ),
        ],
    )
}

// Schema 20's active permits must equal their predecessor's reservation
// projection. Compare both explicitly; checking the rekeyed facts alone misses
// a dropped/changed permit during backup or migration.
fn compare_active_permits(source: &Connection, snapshot: &Connection) -> Result<()> {
    let query = |c: &Connection| -> Result<String> {
        let has: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master \
             WHERE type='table' AND name='active_source_reservations')",
            [],
            |r| r.get(0),
        )?;
        let table = if has {
            "active_source_reservations"
        } else {
            "reservations"
        };
        Ok(format!(
            "SELECT source_root_id,source_relative_path,job_id,file_index FROM {table} \
             ORDER BY source_root_id,source_relative_path,job_id,file_index"
        ))
    };
    let mut a = source.prepare(&query(source)?)?;
    let mut b = snapshot.prepare(&query(snapshot)?)?;
    let mut ar = a.query([])?;
    let mut br = b.query([])?;
    loop {
        match (ar.next()?, br.next()?) {
            (None, None) => return Ok(()),
            (Some(a), Some(b)) => {
                for col in 0..4 {
                    if a.get_ref(col)? != b.get_ref(col)? {
                        return Err(StoreError::CorruptState);
                    }
                }
            }
            _ => return Err(StoreError::CorruptState),
        }
    }
}

// When both sides have the tables, every typed row must match (backup
// verification protects exact replay and recorded problems). A side without
// them is an older database, equivalent only to empty new tables (and the
// untouched allocation singleton). Consumed allocation IDs are never equivalent
// to an older database with no sequence.
fn compare_added_tables(
    source: &Connection,
    snapshot: &Connection,
    tables: &[(&str, &str)],
) -> Result<()> {
    let has = |c: &Connection| -> Result<bool> {
        let mut n = 0;
        for (table, _) in tables {
            n += c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get::<_, i64>(0),
            )?;
        }
        Ok(n == tables.len() as i64)
    };
    let empty = |c: &Connection| -> Result<bool> {
        for (table, _) in tables {
            if ["allocation_sequence", "custody_resolution_sequence"].contains(table) {
                let sql = format!(
                    "SELECT count(*)=1 AND coalesce(min(singleton)=1 AND min(next_id)=1,0) \
                     FROM {table}"
                );
                let initial: bool = c.query_row(&sql, [], |r| r.get(0))?;
                if !initial {
                    return Ok(false);
                }
                continue;
            }
            let n: i64 = c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            if n != 0 {
                return Ok(false);
            }
        }
        Ok(true)
    };
    match (has(source)?, has(snapshot)?) {
        (false, false) => return Ok(()),
        (true, true) => {}
        (in_source, _) => {
            let side = if in_source { source } else { snapshot };
            return empty(side)?.then_some(()).ok_or(StoreError::CorruptState);
        }
    }
    for (table, order) in tables {
        let sql = format!("SELECT * FROM {table} ORDER BY {order}");
        let sql = sql.as_str();
        let mut a = source.prepare(sql)?;
        let mut b = snapshot.prepare(sql)?;
        let width = a.column_count();
        if width != b.column_count() {
            return Err(StoreError::CorruptState);
        }
        let mut ar = a.query([])?;
        let mut br = b.query([])?;
        loop {
            match (ar.next()?, br.next()?) {
                (None, None) => break,
                (Some(a), Some(b)) => {
                    for i in 0..width {
                        if a.get_ref(i)? != b.get_ref(i)? {
                            return Err(StoreError::CorruptState);
                        }
                    }
                }
                _ => return Err(StoreError::CorruptState),
            }
        }
    }
    Ok(())
}
