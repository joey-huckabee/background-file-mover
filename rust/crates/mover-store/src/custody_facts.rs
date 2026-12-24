//! Bounded native fact references for offline custody review. Not eligibility,
//! an observation, a final review digest, or a filesystem/effect capability.
use super::*;

pub const NORMAL_FACT_PAGE_LIMIT: u32 = 64;

/// Native tables, not uncertainty verdicts. A pending phase alone does not
/// prove an effect unprovable; later guarded review must establish that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NormalFactKind {
    Claim,
    Transfer,
    Manifest,
    DeletionTarget,
    DestinationDeletion,
    SourceCleanup,
    DeletionPass,
}
impl NormalFactKind {
    pub const ALL: [Self; 7] = [
        Self::Claim,
        Self::Transfer,
        Self::Manifest,
        Self::DeletionTarget,
        Self::DestinationDeletion,
        Self::SourceCleanup,
        Self::DeletionPass,
    ];
    pub fn table(self) -> &'static str {
        match self {
            Self::Claim => "claims",
            Self::Transfer => "transfers",
            Self::Manifest => "manifests",
            Self::DeletionTarget => "deletion_targets",
            Self::DestinationDeletion => "destination_deletion_targets",
            Self::SourceCleanup => "source_cleanups",
            Self::DeletionPass => "deletion_passes",
        }
    }
    fn projection(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Claim | Self::SourceCleanup => ("file_index,'',0", "file_index", "file_index>?2"),
            Self::Transfer => (
                "file_index,'',attempt",
                "file_index,attempt",
                "(file_index,attempt)>(?2,?4)",
            ),
            Self::DeletionTarget => (
                "file_index,kind,0",
                "file_index,kind",
                "(file_index,kind)>(?2,?3)",
            ),
            Self::DestinationDeletion => (
                "file_index,kind,attempt",
                "kind,file_index,attempt",
                "(kind,file_index,attempt)>(?3,?2,?4)",
            ),
            Self::Manifest | Self::DeletionPass => ("0,'',0", "job_id", "0>?2"),
        }
    }
    pub(crate) fn sql(self) -> String {
        let (columns, order, after) = self.projection();
        format!(
            "SELECT {columns} FROM {} WHERE job_id=?1 AND {after} \
             ORDER BY {order} LIMIT ?5",
            self.table()
        )
    }
}

/// Exact native row key within the page's job. Old transfer attempts and
/// destination deletion attempts remain distinct. No fake allocation IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NormalFactKey {
    Claim {
        file_index: usize,
    },
    Transfer {
        file_index: usize,
        attempt: i64,
    },
    Manifest,
    DeletionTarget {
        file_index: usize,
        kind: DeleteKind,
    },
    DestinationDeletion {
        file_index: Option<usize>,
        kind: DeleteKind,
        attempt: Option<i64>,
    },
    SourceCleanup {
        file_index: usize,
    },
    DeletionPass,
}
impl NormalFactKey {
    pub fn kind(&self) -> NormalFactKind {
        match self {
            Self::Claim { .. } => NormalFactKind::Claim,
            Self::Transfer { .. } => NormalFactKind::Transfer,
            Self::Manifest => NormalFactKind::Manifest,
            Self::DeletionTarget { .. } => NormalFactKind::DeletionTarget,
            Self::DestinationDeletion { .. } => NormalFactKind::DestinationDeletion,
            Self::SourceCleanup { .. } => NormalFactKind::SourceCleanup,
            Self::DeletionPass => NormalFactKind::DeletionPass,
        }
    }
    fn decode(kind: NormalFactKind, i: i64, name: String, attempt: i64) -> Result<Self> {
        let index = || {
            usize::try_from(i)
                .ok()
                .filter(|i| *i <= 255)
                .ok_or(StoreError::CorruptState)
        };
        let target = || DeleteKind::decode(&name).ok_or(StoreError::CorruptState);
        Ok(match kind {
            NormalFactKind::Claim => Self::Claim {
                file_index: index()?,
            },
            NormalFactKind::Transfer if (1..=100).contains(&attempt) => Self::Transfer {
                file_index: index()?,
                attempt,
            },
            NormalFactKind::Manifest => Self::Manifest,
            NormalFactKind::DeletionTarget => Self::DeletionTarget {
                file_index: index()?,
                kind: target()?,
            },
            NormalFactKind::DestinationDeletion => {
                let kind = target()?;
                if kind == DeleteKind::ManifestStaging && i == -1 && attempt == 0 {
                    Self::DestinationDeletion {
                        file_index: None,
                        kind,
                        attempt: None,
                    }
                } else if matches!(
                    kind,
                    DeleteKind::DestinationStaging | DeleteKind::DestinationPayload
                ) && (1..=100).contains(&attempt)
                {
                    Self::DestinationDeletion {
                        file_index: Some(index()?),
                        kind,
                        attempt: Some(attempt),
                    }
                } else {
                    return Err(StoreError::CorruptState);
                }
            }
            NormalFactKind::SourceCleanup => Self::SourceCleanup {
                file_index: index()?,
            },
            NormalFactKind::DeletionPass => Self::DeletionPass,
            _ => return Err(StoreError::CorruptState),
        })
    }
    fn tuple(&self) -> (i64, &str, i64) {
        match self {
            Self::Claim { file_index } | Self::SourceCleanup { file_index } => {
                (*file_index as i64, "", 0)
            }
            Self::Transfer {
                file_index,
                attempt,
            } => (*file_index as i64, "", *attempt),
            Self::Manifest | Self::DeletionPass => (0, "", 0),
            Self::DeletionTarget { file_index, kind } => (*file_index as i64, kind.code(), 0),
            Self::DestinationDeletion {
                file_index,
                kind,
                attempt,
            } => (
                file_index.map_or(-1, |i| i as i64),
                kind.code(),
                attempt.unwrap_or(0),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalFactCursor {
    instance_id: String,
    job_id: i64,
    key: NormalFactKey,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalFactPage {
    pub job_id: i64,
    pub kind: NormalFactKind,
    pub keys: Vec<NormalFactKey>,
    pub next: Option<NormalFactCursor>,
}
impl StateInspection {
    /// Existing validated state under caller-held exclusion. Page every ALL
    /// kind separately. References alone authorize no quarantine or settlement.
    /// Allocation O1/P1 units use the separate indivisible-unit reader.
    pub fn normal_custody_facts(
        &self,
        job_id: i64,
        kind: NormalFactKind,
        after: Option<&NormalFactCursor>,
        limit: u32,
    ) -> Result<Option<NormalFactPage>> {
        if self.summary.schema_version != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema);
        }
        if job_id <= 0
            || limit == 0
            || limit > NORMAL_FACT_PAGE_LIMIT
            || after.is_some_and(|c| {
                c.instance_id != self.summary.instance_id
                    || c.job_id != job_id
                    || c.key.kind() != kind
            })
        {
            return Err(StoreError::InvalidContext);
        }
        let tx = self.connection.unchecked_transaction()?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE job_id=?1)",
            [job_id],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let (i, name, attempt) = after.map_or((-1, "", -1), |c| c.key.tuple());
        let mut q = tx.prepare(&kind.sql())?;
        let rows = q.query_map(params![job_id, i, name, attempt, limit + 1], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        let mut keys = Vec::new();
        for row in rows {
            let (i, name, attempt) = row?;
            keys.push(NormalFactKey::decode(kind, i, name, attempt)?);
        }
        drop(q);
        let more = keys.len() > limit as usize;
        keys.truncate(limit as usize);
        let next = more.then(|| NormalFactCursor {
            instance_id: self.summary.instance_id.clone(),
            job_id,
            key: keys.last().expect("nonempty bounded page").clone(),
        });
        tx.commit()?;
        Ok(Some(NormalFactPage {
            job_id,
            kind,
            keys,
            next,
        }))
    }
}
