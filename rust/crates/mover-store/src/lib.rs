//! Local SQLite acceptance/replay. One bounded-command owner thread holds SQL.
//! Calls block; dispatch them outside an async executor. Filesystem I/O is separate.

use mover_core::{
    ClaimIntent, DeliveryFailureKind, DeliveryPolicy, FileSpec, ObjectIdentity, ProtocolError,
    Recording, Submission,
};
use mover_core::{ManifestRecord, Transfer, TransferPhase};
use mover_core::{ProducerRequest, RecordingId};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
mod admin_retry;
pub mod allocations;
mod cancellations;
mod custody;
pub use custody::QuarantineState;
pub mod custody_facts;
pub mod custody_review;
mod deletions;
pub mod liveness;
mod private_leftovers;
mod source_cleanups;
mod worker_state;
pub use deletions::{
    DeleteKind, DeleteTarget, DeletionScope, DeletionStart, DeletionView, DestinationWork,
};
pub use private_leftovers::{PRIVATE_LEFTOVERS, PrivateLeftover};
pub use source_cleanups::{CleanupWork, SourceCleanupView, backoff_seconds};
pub use worker_state::{
    ClaimStartState, DeliveryFileState, KNOWN_DIRECTORY_LIMIT, KnownAllocationDirectory,
};
mod pre_effect_retry;
pub use pre_effect_retry::retry_pre_effect;
mod problems;
mod replay_hint;
pub use cancellations::{CancelOutcome, CancelState, Cancellation};
pub use problems::{JobProblem, ProblemStage, valid_diagnostic};
mod history;
pub use history::ClearOutcome;
mod inspection;
mod loaded;
mod migration;
pub use admin_retry::{MAX_RETRY_CONTEXTS_PER_JOB, RetryOccurrence, RetryOutcome, RetryResult};
pub use inspection::{InspectedEnrollment, InspectionSummary, StateInspection};
mod missing_resets;
mod missing_retry;
mod search;
pub use search::{FileSearchChunk, SEARCH_CHUNK_BYTES, SEARCH_CHUNK_ROWS};
mod operators;
pub mod read;
mod retention;
mod source_ownership;
mod writer_queue;
pub use missing_resets::{MissingResetAudit, MissingResetReceipt, MissingResetRequest};
pub use operators::{ResumeAudit, ResumeReceipt, ResumeRequest};
pub use retention::RetentionSnapshot;
pub use source_ownership::SourceOwnership;
pub use writer_queue::ClaimTurn;

const APPLICATION_ID: i64 = 0x42464d52;
pub const SCHEMA_VERSION: i64 = 20;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    Protocol(ProtocolError),
    UnsupportedSchema,
    MigrationRequired,
    UnsupportedIdentity,
    UnsupportedSqliteConfiguration,
    InvalidContext,
    CorruptState,
    AllocationRecoveryRequired,
    Quarantined,
    SourceReserved,
    SourcePermitMissing,
    SourceObjectFenced,
    SourceRootChanged,
    SourceEnrollmentRequired,
    DestinationEnrollmentRequired,
    DestinationBindingChanged,
    WorkerStopped,
    AdmissionFull,
    SourceSpaceLow,
    SourceSpaceUnavailable,
    SourceCustodyRefused,
    NotFound,
    ReviewConflict,
    ActionConflict,
    AuditFull,
    /// Retry receipt storage for this job is full; refuse rather than evict.
    ReceiptCapacity,
    /// The job has a cancellation; no new claim, delivery or operator action.
    Cancelled,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(error) => write!(f, "SQLite: {error}"),
            Self::Io(error) => write!(f, "I/O: {error}"),
            Self::UnsupportedSchema => write!(
                f,
                concat!(
                    "UnsupportedSchema: schema 19 mover state required; automatic upgrades are ",
                    "disabled. Preserve original state and use compatible software; do not ",
                    "reinitialize or restore a stale database."
                )
            ),
            Self::AllocationRecoveryRequired => write!(
                f,
                concat!(
                    "AllocationRecoveryRequired: this job has a fenced allocation; ",
                    "inspect pending allocations and preserve all state and objects; ",
                    "no automatic adoption or deletion"
                )
            ),
            Self::Quarantined => write!(
                f,
                "Quarantined: preserved job cannot resume, retry or perform normal effects"
            ),
            Self::Cancelled => write!(
                f,
                "Cancelled: the job was cancelled; no further work starts"
            ),
            Self::MigrationRequired => write!(
                f,
                concat!(
                    "MigrationRequired: older state is preserved; explicit offline migration to ",
                    "schema 19 is required (file-mover --migrate-state); normal startup never ",
                    "applies it. Do not reinitialize or replace original state."
                )
            ),
            Self::UnsupportedIdentity => write!(
                f,
                "UnsupportedIdentity: legacy handoff is incomplete. Preserve original state/custody and finish handoff with the predecessor binary before starting this runtime."
            ),
            other => write!(f, "{other:?}"),
        }
    }
}
impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}
impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<ProtocolError> for StoreError {
    fn from(e: ProtocolError) -> Self {
        Self::Protocol(e)
    }
}
pub type Result<T> = std::result::Result<T, StoreError>;

/// Process-local observation permit, evaluated inside the acceptance transaction.
#[derive(Clone, Copy, Debug)]
pub enum NewJobAdmission {
    Unrestricted,
    SourceSpace {
        expires_at: std::time::Instant,
        sufficient: bool,
    },
    Unavailable,
    CustodyRefused,
}
impl NewJobAdmission {
    fn check(self) -> Result<()> {
        match self {
            Self::Unrestricted => Ok(()),
            Self::SourceSpace {
                expires_at,
                sufficient,
            } if std::time::Instant::now() <= expires_at => {
                if sufficient {
                    Ok(())
                } else {
                    Err(StoreError::SourceSpaceLow)
                }
            }
            Self::CustodyRefused => Err(StoreError::SourceCustodyRefused),
            _ => Err(StoreError::SourceSpaceUnavailable),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptanceContext {
    pub source_root_id: String,
    pub source_root_path: String,
    pub source_relative_directory: String,
    pub destination_path: String,
    pub destination_binding: Option<String>,
    pub policy: DeliveryPolicy,
    pub missing_retry_seconds: u32,
}

impl AcceptanceContext {
    fn validate(&self) -> Result<()> {
        if self
            .destination_binding
            .as_ref()
            .is_some_and(|b| b.is_empty() || b.len() > 4096)
            || self.source_root_id.trim().is_empty()
            || self.policy.destination_id.trim().is_empty()
            || !self.source_root_path.starts_with('/')
            || !self.destination_path.starts_with('/')
        {
            return Err(StoreError::InvalidContext);
        }
        if !self.source_relative_directory.is_empty() {
            FileSpec::new(&self.source_relative_directory, None)?;
        }
        Ok(())
    }
    fn source_name(&self, file: &FileSpec) -> String {
        if self.source_relative_directory.is_empty() {
            file.relative_path().to_owned()
        } else {
            format!(
                "{}/{}",
                self.source_relative_directory,
                file.relative_path()
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub job_id: i64,
    pub recording: Recording,
    pub context: AcceptanceContext,
    pub replay: bool,
}

/// One database-owner snapshot; no filesystem observations or state changes.
pub struct JobStatus {
    pub private_leftovers: Vec<PrivateLeftover>,
    pub job: Accepted,
    pub transfers: Vec<Option<Transfer>>,
    pub missing: Vec<(usize, i64, bool)>,
    pub delivery: Option<(u32, i64, String)>,
    pub manifest_phase: Option<i64>,
    pub review_epoch: u32,
    pub latest_resume: Option<ResumeAudit>,
    pub missing_review_epoch: u32,
    pub latest_missing_reset: Option<MissingResetAudit>,
    /// Latest recorded claim/delivery problem (informational).
    pub problem: Option<JobProblem>,
    /// Admin cancellation, if requested.
    pub cancellation: Option<Cancellation>,
    /// Latest retained-data deletion pass, if any.
    pub deletion: Option<DeletionView>,
    /// Move-mode source cleanup progress (move jobs only).
    pub source_cleanup: Option<SourceCleanupView>,
}

fn status_in(tx: &rusqlite::Transaction<'_>, job_id: i64) -> Result<Option<JobStatus>> {
    let count: Option<i64> = tx
        .query_row(
            "SELECT file_count FROM jobs WHERE job_id=?1",
            [job_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(count) = count else {
        return Ok(None);
    };
    if !(1..=256).contains(&count) {
        return Err(StoreError::InvalidContext);
    }
    let job = load(tx, job_id)?.ok_or(StoreError::CorruptState)?;
    let transfers = (0..count as usize)
        .map(|i| load_transfer(tx, job_id, i))
        .collect::<Result<Vec<_>>>()?;
    let missing = {
        let mut s = tx.prepare(
            "SELECT file_index,deadline,blocked FROM missing WHERE job_id=?1 ORDER BY file_index",
        )?;
        s.query_map([job_id], |r| {
            Ok((r.get::<_, u32>(0)? as usize, r.get(1)?, r.get(2)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?
    };
    let delivery = tx
        .query_row(
            "SELECT failures,retry_after,code FROM delivery_failures WHERE job_id=?1",
            [job_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let manifest_phase = load_manifest(tx, job_id)?.map(|m| m.phase);
    let review_epoch = operators::epoch(tx, job_id)?;
    let latest_resume = operators::latest(tx, job_id)?;
    let missing_review_epoch = missing_resets::epoch(tx, job_id)?;
    let latest_missing_reset = missing_resets::latest(tx, job_id)?;
    let problem = problems::latest(tx, job_id)?;
    let cancellation = cancellations::get(tx, job_id)?;
    let deletion = deletions::view(tx, job_id)?;
    let source_cleanup = source_cleanups::view(tx, &job)?;
    let private_leftovers = private_leftovers::view(tx, job_id)?;
    Ok(Some(JobStatus {
        job,
        transfers,
        missing,
        delivery,
        manifest_phase,
        review_epoch,
        latest_resume,
        missing_review_epoch,
        latest_missing_reset,
        problem,
        cancellation,
        deletion,
        source_cleanup,
        private_leftovers,
    }))
}

/// Dedicated connection owner. Queue capacity bounds admitted commands, not
/// external request allocation. Never call blocking methods on Tokio's executor.
pub struct Store {
    commands: writer_queue::Sender<Command>,
    worker: Option<thread::JoinHandle<()>>,
    listener: ChangeListener,
    hints: Arc<std::sync::atomic::AtomicUsize>,
}
/// Called on the store worker thread after any operation that changed rows.
/// It must be quick and must not call back into the store.
type ChangeListener = Arc<std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync>>>>;
// A completed operation can defer its typed reply without exposing it to the
// caller until the owner has delivered the change notification.
type Completion = Box<dyn FnOnce() + Send>;
type Operation = Box<dyn FnOnce(&mut Database) -> Option<Completion> + Send>;
enum Command {
    Run(Operation),
    Stop,
}

impl Store {
    /// Service startup refuses legacy jobs without an explicitly pinned policy.
    pub fn require_destination_bindings(&self) -> Result<()> {
        self.call(|db| {
            let missing:bool=db.connection.query_row("SELECT EXISTS(SELECT 1 FROM jobs LEFT JOIN destination_bindings USING(job_id) WHERE binding IS NULL)",[],|r|r.get(0))?;
            if missing { return Err(StoreError::DestinationEnrollmentRequired); } Ok(())
        })
    }
    pub fn destination_observation(&self, id: i64) -> Result<Option<String>> {
        self.call(move |db| {
            Ok(db
                .connection
                .query_row(
                    "SELECT observation FROM destination_bindings WHERE job_id=?1",
                    [id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten())
        })
    }
    /// Persist validated worker custody before issuing any allocation/effect.
    pub fn pin_destination(&self, id: i64, binding: &str, observation: &str) -> Result<()> {
        if binding.is_empty()
            || binding.len() > 4096
            || observation.is_empty()
            || observation.len() > 2048
        {
            return Err(StoreError::InvalidContext);
        }
        let (binding, observation) = (binding.to_owned(), observation.to_owned());
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, id)?;
            let prior: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT binding,observation FROM destination_bindings WHERE job_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((policy, pin)) = prior else {
                return Err(StoreError::DestinationEnrollmentRequired);
            };
            if policy != binding || pin.as_ref().is_some_and(|p| p != &observation) {
                return Err(StoreError::DestinationBindingChanged);
            }
            if pin.is_none() {
                let effects: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM transfers WHERE job_id=?1)",
                    [id],
                    |r| r.get(0),
                )?;
                if effects {
                    return Err(StoreError::DestinationEnrollmentRequired);
                }
                tx.execute(
                    "UPDATE destination_bindings SET observation=?2 WHERE job_id=?1",
                    params![id, observation],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Called before service threads/readiness. Existing jobs cannot be silently
    /// enrolled; a changed binding has no automatic replacement/repair path.
    pub fn enroll_source(&self, path: &str, binding: &str, observation: &str) -> Result<()> {
        if !path.starts_with('/')
            || !(2..=8192).contains(&path.len())
            || binding.is_empty()
            || binding.len() > 4096
            || observation.is_empty()
            || observation.len() > 2048
        {
            return Err(StoreError::InvalidContext);
        }
        let (path, binding, observation) =
            (path.to_owned(), binding.to_owned(), observation.to_owned());
        self.call(move |db| {
            let tx=db.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let instance:String=tx.query_row("SELECT value FROM metadata WHERE key='instance_id'",[],|r|r.get(0))?;
            let prior:Option<(String,String,String,String)>=tx.query_row("SELECT source_path,binding,observation,state_instance_id FROM source_enrollment WHERE singleton=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            if let Some(prior)=prior {
                if prior != (path,binding,observation,instance) {return Err(StoreError::SourceRootChanged);}
            } else {
                let jobs:i64=tx.query_row("SELECT count(*) FROM jobs",[],|r|r.get(0))?;
                if jobs!=0 {return Err(StoreError::SourceEnrollmentRequired);}
                tx.execute("INSERT INTO source_enrollment VALUES(1,?1,?2,?3,?4)",params![path,binding,observation,instance])?;
            }
            tx.commit()?;
            Ok(())
        })
    }
    /// Check existing state before payload bootstrap, under caller-held instance
    /// and lifetime exclusion. Missing/empty state is allowed only for explicit
    /// initialization. Never create, migrate or initialize state in this check.
    pub fn check_compatibility(path: impl AsRef<Path>, initialize: bool) -> Result<()> {
        let path = path.as_ref();
        let fresh = match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && initialize => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(StoreError::SourceEnrollmentRequired);
            }
            Err(e) => return Err(e.into()),
            Ok(metadata) => metadata.is_file() && metadata.len() == 0 && initialize,
        };
        if fresh {
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut recovery = path.as_os_str().to_owned();
                recovery.push(suffix);
                match std::fs::symlink_metadata(Path::new(&recovery)) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                    Ok(_) => return Err(StoreError::UnsupportedSchema),
                }
            }
            return Ok(());
        }
        let database = Database::open(path, true)?;
        let integrity: String =
            database
                .connection
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(StoreError::CorruptState);
        }
        Ok(())
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::start(path.as_ref().to_owned(), false, false)
    }
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        Self::start(path.as_ref().to_owned(), true, false)
    }
    /// Existing current-schema state only; never create or migrate it here.
    /// The caller must hold exclusive instance/lifetime admission throughout.
    /// Do not attach this maintenance connection to a running coordinator.
    pub fn open_for_history_clear(path: impl AsRef<Path>) -> Result<Self> {
        Self::start(path.as_ref().to_owned(), false, true)
    }
    /// Install the runtime owner capability on the actual SQLite owner thread.
    pub fn track_progress(&self, progress: liveness::Progress) -> Result<()> {
        self.call(move |_| {
            liveness::install(Some(progress));
            Ok(())
        })
    }
    /// Register the change listener (replaces any previous one). A change means
    /// "state may have changed": a rolled-back write can also trigger it.
    /// Notification completes before the originating call returns its result.
    /// The listener must be quick, nonblocking and never call back into Store.
    pub fn set_change_listener(&self, listener: impl Fn() + Send + Sync + 'static) {
        *self.listener.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(listener));
    }
    /// Reserve fair SQLite-owner access for the serialized runtime claim loop.
    /// All calls on this thread use the claim lane until the guard is dropped.
    /// Do not use from delivery, discovery workers or external request threads.
    pub fn claim_turn(&self) -> ClaimTurn {
        ClaimTurn::enter()
    }
    fn start(path: PathBuf, read_only: bool, history_clear: bool) -> Result<Self> {
        let (commands, mut receiver) = writer_queue::channel();
        let listener: ChangeListener = Arc::new(std::sync::Mutex::new(None));
        let worker_listener = listener.clone();
        let (startup, ready) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("mover-sqlite".into())
            .spawn(move || {
                let opened = if history_clear {
                    Database::open_mode(&path, false, true)
                } else {
                    Database::open(&path, read_only)
                };
                let mut database = match opened {
                    Ok(database) => {
                        if startup.send(Ok(())).is_err() {
                            return;
                        }
                        database
                    }
                    Err(error) => {
                        let _ = startup.send(Err(error));
                        return;
                    }
                };
                while let Ok(command) = receiver.receive() {
                    liveness::pulse();
                    match command {
                        Command::Run(operation) => {
                            #[cfg(test)]
                            OWNER_COMMANDS.with(|count| count.set(count.get() + 1));
                            let before = database.connection.total_changes();
                            let completion = operation(&mut database);
                            if database.connection.total_changes() != before
                                && let Some(notify) = worker_listener
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .as_ref()
                            {
                                notify();
                            }
                            if let Some(complete) = completion {
                                complete();
                            }
                        }
                        Command::Stop => break,
                    }
                    liveness::pulse();
                }
            })?;
        match ready.recv().map_err(|_| StoreError::WorkerStopped)? {
            Ok(()) => Ok(Self {
                commands,
                worker: Some(worker),
                listener,
                hints: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            }),
            Err(error) => {
                let _ = worker.join();
                Err(error)
            }
        }
    }
    fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Database) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = mpsc::sync_channel(1);
        self.commands
            .send(Command::Run(Box::new(move |db| {
                let outcome = operation(db);
                let complete: Completion = Box::new(move || {
                    let _ = reply.send(outcome);
                });
                Some(complete)
            })))
            .map_err(|_| StoreError::WorkerStopped)?;
        result.recv().map_err(|_| StoreError::WorkerStopped)?
    }
    pub fn accept(&self, submission: &Submission, context: &AcceptanceContext) -> Result<Accepted> {
        let submission = submission.clone();
        let context = context.clone();
        self.call(move |db| db.accept(&submission, &context))
    }
    /// Advisory lookup only: final acceptance repeats this check transactionally.
    pub fn replay(&self, submission: &Submission) -> Result<bool> {
        let submission = submission.clone();
        self.call(move |db| {
            let tx = db.connection.transaction()?;
            let id = identity_lookup(&tx, &submission)?;
            if let Some(id) = id {
                load(&tx, id)?
                    .ok_or(StoreError::CorruptState)?
                    .recording
                    .replay(&submission)?;
            }
            tx.commit()?;
            Ok(id.is_some())
        })
    }
    pub fn accept_with_admission(
        &self,
        submission: &Submission,
        context: &AcceptanceContext,
        admission: NewJobAdmission,
    ) -> Result<Accepted> {
        let submission = submission.clone();
        let context = context.clone();
        self.call(move |db| db.accept_guarded(&submission, &context, admission))
    }
    /// Current job plus its allocation effect gate in the same owner command.
    /// Read/replay/status use get(); actors use this before starting new effects.
    pub fn get_for_effect(&self, job_id: i64) -> Result<Option<Accepted>> {
        self.call(move |db| {
            custody::require_normal_effects(&db.connection, job_id)?;
            if allocations::unresolved(&db.connection, job_id)? {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            load(&db.connection, job_id)
        })
    }
    pub fn get(&self, job_id: i64) -> Result<Option<Accepted>> {
        self.call(move |db| load(&db.connection, job_id))
    }
    pub fn status(&self, job_id: i64) -> Result<Option<JobStatus>> {
        self.call(move |db| {
            let tx = db.connection.transaction()?;
            let status = status_in(&tx, job_id)?;
            tx.commit()?;
            Ok(status)
        })
    }
    /// One bounded page of retained jobs, read in a single transaction.
    /// Ascending: IDs after `cursor`; descending: IDs before `cursor`. Returns
    /// whether more rows follow. No cross-request snapshot; cleared jobs are absent.
    pub fn status_page(
        &self,
        cursor: i64,
        limit: usize,
        descending: bool,
    ) -> Result<(Vec<(i64, JobStatus)>, bool)> {
        if !(1..=256).contains(&limit) {
            return Err(StoreError::InvalidContext);
        }
        self.call(move |db| {
            let tx = db.connection.transaction()?;
            let ids = {
                let mut s = tx.prepare(if descending {
                    "SELECT job_id FROM jobs WHERE job_id<?1 ORDER BY job_id DESC LIMIT ?2"
                } else {
                    "SELECT job_id FROM jobs WHERE job_id>?1 ORDER BY job_id LIMIT ?2"
                })?;
                s.query_map(rusqlite::params![cursor, limit as i64 + 1], |r| {
                    r.get::<_, i64>(0)
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
            };
            let more = ids.len() > limit;
            let mut page = Vec::with_capacity(limit);
            for id in ids.into_iter().take(limit) {
                let status = status_in(&tx, id)?.ok_or(StoreError::CorruptState)?;
                page.push((id, status));
            }
            tx.commit()?;
            Ok((page, more))
        })
    }
    pub fn claim_intent(
        &self,
        job_id: i64,
        file_index: usize,
    ) -> Result<Option<(ClaimIntent, bool)>> {
        self.call(move |db| load_claim(&db.connection, job_id, file_index))
    }
    pub fn begin_claim(&self, intent: &ClaimIntent) -> Result<()> {
        let intent = intent.clone();
        self.call(move |db| db.begin_claim(&intent))
    }
    /// Only a worker that validated custody and synchronized the completed
    /// effect may call this. SQLite cannot establish filesystem durability.
    pub fn finish_claim(&self, intent: &ClaimIntent) -> Result<Accepted> {
        let intent = intent.clone();
        self.call(move |db| db.finish_claim(&intent))
    }
    pub fn job_count(&self) -> Result<u64> {
        self.call(|db| {
            let count: i64 = db
                .connection
                .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))?;
            u64::try_from(count).map_err(|_| StoreError::CorruptState)
        })
    }
    /// Persist first confirmed absence. Replays never extend its deadline.
    pub fn note_missing(&self, job_id: i64, index: usize, now: i64) -> Result<bool> {
        self.call(move |db| {
            if now < 0 { return Err(StoreError::InvalidContext); }
            let tx = db.connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, job_id)?;
            let job = load(&tx, job_id)?.ok_or(StoreError::InvalidContext)?;
            if job.recording.file_phase(index) != Some(mover_core::FilePhase::Pending) { return Err(StoreError::InvalidContext); }
            let deadline = now.checked_add(i64::from(job.context.missing_retry_seconds)).ok_or(StoreError::InvalidContext)?;
            tx.execute("INSERT INTO missing(job_id,file_index,deadline) VALUES(?1,?2,?3) ON CONFLICT(job_id,file_index) DO NOTHING",params![job_id,index as i64,deadline])?;
            tx.commit()?;
            db.claim_blocked(job_id, now)
        })
    }
    pub fn claim_blocked(&self, job_id: i64, now: i64) -> Result<bool> {
        self.call(move |db| db.claim_blocked(job_id, now))
    }
    pub fn transfer(&self, job_id: i64, index: usize) -> Result<Option<Transfer>> {
        self.call(move |db| load_transfer(&db.connection, job_id, index))
    }
    /// Trusted synchronous worker results; caller proves custody/synchronization.
    /// Saves a transfer. Saving a new attempt turns its pending destination
    /// reservation (see `transfer_capacity`) into the durable ledger entry.
    pub fn save_transfer(&self, transfer: &Transfer) -> Result<()> {
        let transfer = transfer.clone();
        self.call(move |db| {
            db.save_transfer(&transfer)?;
            db.pending.remove(&(transfer.job_id, transfer.file_index));
            Ok(())
        })
    }
    pub fn configure_limits(&self, jobs: u64, bytes: u64) -> Result<()> {
        self.call(move |db| {
            if jobs == 0 || bytes == 0 {
                return Err(StoreError::InvalidContext);
            }
            db.limits = Some((jobs, bytes));
            Ok(())
        })
    }
    pub fn claim_capacity(&self, extra: u64) -> Result<()> {
        self.call(move |db| {
            if let Some((_, bytes)) = db.limits {
                check_retained_bytes(&db.connection, extra, bytes, false, 0)?;
            }
            Ok(())
        })
    }
    /// Checks destination capacity for a new attempt of file `index` and
    /// reserves it, in one store step, so concurrent deliveries cannot both
    /// pass the check before either creates a staging file. The reservation
    /// lasts until the attempt is saved (`save_transfer` consumes it) or the
    /// returned hold is dropped. Holders whose effect runs in a worker child
    /// must keep the hold until that child has exited. Reservations are in
    /// memory only: they cover work in flight, never durable state.
    pub fn transfer_capacity(&self, id: i64, index: usize) -> Result<CapacityHold<'_>> {
        let token = self.call(move |db| {
            custody::require_normal_effects(&db.connection, id)?;
            let Some((_, bytes)) = db.limits else {
                return Ok(None);
            };
            let claim = load_claim(&db.connection, id, index)?
                .ok_or(StoreError::CorruptState)?
                .0;
            let pending = db.pending_bytes(Some((id, index)));
            check_retained_bytes(&db.connection, claim.source.size, bytes, true, pending)?;
            db.next_reservation += 1;
            let token = db.next_reservation;
            db.pending.insert((id, index), (claim.source.size, token));
            Ok(Some(token))
        })?;
        Ok(CapacityHold {
            store: self,
            key: (id, index),
            token,
        })
    }
    pub fn instance_id(&self) -> Result<String> {
        self.call(|db| {
            db.connection
                .query_row(
                    "SELECT value FROM metadata WHERE key='instance_id'",
                    [],
                    |r| r.get(0),
                )
                .map_err(Into::into)
        })
    }
    pub fn manifest(&self, id: i64) -> Result<Option<ManifestRecord>> {
        self.call(move |db| load_manifest(&db.connection, id))
    }
    pub fn save_manifest(&self, m: &ManifestRecord) -> Result<()> {
        let m = m.clone();
        self.call(move |db| db.save_manifest(&m))
    }
    pub fn delivery_candidates(&self, now: i64, limit: u32) -> Result<Vec<i64>> {
        self.call(move |db| {
            if now < 0 || limit == 0 || limit > 64 {
                return Err(StoreError::InvalidContext);
            }
            let mut s = db.connection.prepare(&format!(
                "SELECT j.job_id {DELIVERY_CANDIDATES} ORDER BY j.job_id LIMIT ?2"
            ))?;
            Ok(s.query_map(params![now, limit], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?)
        })
    }
    /// Whether job `id` is still ready for delivery at `now` (same rule as
    /// `delivery_candidates`). A delivery worker rechecks after taking a job,
    /// because its candidate list may predate another worker finishing it.
    pub fn is_delivery_candidate(&self, id: i64, now: i64) -> Result<bool> {
        self.call(move |db| {
            if now < 0 {
                return Err(StoreError::InvalidContext);
            }
            let n: i64 = db.connection.query_row(
                &format!("SELECT count(*) {DELIVERY_CANDIDATES} AND j.job_id=?2"),
                params![now, id],
                |r| r.get(0),
            )?;
            Ok(n == 1)
        })
    }
    pub fn delivery_failed(&self, id: i64, now: i64) -> Result<()> {
        self.delivery_failed_with_kind(id, now, DeliveryFailureKind::Unclassified)
    }
    pub fn delivery_failed_with_kind(
        &self,
        id: i64,
        now: i64,
        kind: DeliveryFailureKind,
    ) -> Result<()> {
        self.call(move |db| {
            if now < 0 {
                return Err(StoreError::InvalidContext);
            }
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, id)?;
            if allocations::unresolved(&tx, id)? {
                // A failed create/attachment is now fenced, not a timer retry.
                // Preserve its existing detailed problem; do not hide it in an
                // indefinitely Retrying view after candidate filtering stops it.
                tx.execute(
                    "INSERT INTO delivery_failures VALUES(?1,3,?2,'delivery_requires_review') \
                     ON CONFLICT(job_id) DO UPDATE SET failures=3, \
                     retry_after=excluded.retry_after,code=excluded.code",
                    params![id, now],
                )?;
                tx.commit()?;
                return Ok(());
            }
            let [first, second, third] = kind.delays().map(|delay| now.saturating_add(delay));
            // One atomic statement persists count, classification and absolute deadline.
            // A late capacity result cannot replace an already durable review reason.
            tx.execute(
                "INSERT INTO delivery_failures VALUES(?1,1,?2,?5)
                ON CONFLICT(job_id) DO UPDATE SET failures=min(3,failures+1),
                retry_after=CASE min(3,failures+1) WHEN 1 THEN ?2 WHEN 2 THEN ?3 ELSE ?4 END,
                code=excluded.code WHERE ?6=0 OR delivery_failures.failures<3",
                params![
                    id,
                    first,
                    second,
                    third,
                    kind.code(),
                    i64::from(kind == DeliveryFailureKind::DestinationCapacity)
                ],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
    pub fn destination_binding_refused(&self, id: i64, now: i64) -> Result<()> {
        self.call(move |db| {
            if now < 0 {
                return Err(StoreError::InvalidContext);
            }
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, id)?;
            tx.execute(
                concat!(
                    "INSERT INTO delivery_failures ",
                    "VALUES(?1,3,?2,'destination_binding_requires_review') ",
                    "ON CONFLICT(job_id) DO UPDATE SET failures=3, ",
                    "retry_after=excluded.retry_after,code=excluded.code"
                ),
                params![id, now],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
    pub fn delivery_deferred(&self, id: i64, now: i64) -> Result<()> {
        self.call(move |db| {
            if now < 0 {
                return Err(StoreError::InvalidContext);
            }
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, id)?;
            tx.execute(
                concat!(
                    "INSERT INTO delivery_failures VALUES(?1,0,?2,'destination_unavailable') ",
                    "ON CONFLICT(job_id) DO UPDATE SET ",
                    "retry_after=excluded.retry_after,code=excluded.code"
                ),
                params![id, now.saturating_add(5)],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.commands.send_in(Command::Stop, false);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Current schema (20): preserved reservations and inactive custody foundation.
fn create_tables(connection: &Connection) -> Result<()> {
    create_tables_v19(connection)?;
    custody::create(connection)
}
fn create_tables_v19(connection: &Connection) -> Result<()> {
    create_tables_v18(connection)?;
    create_allocation_tables(connection)
}
fn create_tables_v18(connection: &Connection) -> Result<()> {
    create_tables_v17(connection)?;
    create_source_cleanup_tables(connection)
}
fn create_allocation_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("allocations.sql"))?)
}
/// Schema 17: schema 16 plus unfinished destination deletion targets.
fn create_tables_v17(connection: &Connection) -> Result<()> {
    create_tables_v16(connection)?;
    create_destination_deletion_tables(connection)
}
fn create_source_cleanup_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("source_cleanups.sql"))?)
}
/// Schema 16: schema 15 plus retained-data deletion passes.
fn create_tables_v16(connection: &Connection) -> Result<()> {
    create_tables_v15(connection)?;
    create_deletion_tables(connection)
}
fn create_destination_deletion_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("destination_deletions.sql"))?)
}
/// Schema 15: schema 14 plus admin cancellations.
fn create_tables_v15(connection: &Connection) -> Result<()> {
    create_tables_v14(connection)?;
    create_cancellation_tables(connection)
}
fn create_deletion_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("deletions.sql"))?)
}
/// Schema 14: schema 13 plus the per-job problem record.
fn create_tables_v14(connection: &Connection) -> Result<()> {
    create_tables_v13(connection)?;
    create_problem_tables(connection)
}
fn create_cancellation_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("cancellations.sql"))?)
}
/// Schema 13: schema 12 tables plus the admin retry receipts.
fn create_tables_v13(connection: &Connection) -> Result<()> {
    create_tables_v12(connection)?;
    create_retry_receipt_tables(connection)
}
fn create_problem_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("job_problems.sql"))?)
}
fn create_tables_v12(connection: &Connection) -> Result<()> {
    connection.execute_batch(include_str!("jobs.sql"))?;
    create_dependent_tables(connection)
}
fn create_retry_receipt_tables(connection: &Connection) -> Result<()> {
    Ok(connection.execute_batch(include_str!("retry_receipts.sql"))?)
}

fn create_dependent_tables(connection: &Connection) -> Result<()> {
    for sql in [
        include_str!("schema.sql"),
        include_str!("claims.sql"),
        include_str!("missing.sql"),
        include_str!("transfers.sql"),
        include_str!("coordination.sql"),
        include_str!("operators.sql"),
        include_str!("missing_resets.sql"),
        include_str!("source_enrollment.sql"),
        include_str!("destination_bindings.sql"),
        include_str!("source_ownership.sql"),
        include_str!("capacity_retries.sql"),
    ] {
        connection.execute_batch(sql)?;
    }
    Ok(())
}

fn schema_definitions(connection: &Connection) -> Result<Vec<(String, String, String, String)>> {
    let mut statement = connection.prepare(
        "SELECT type,name,tbl_name,sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY type,name",
    )?;
    Ok(statement
        .query_map([], |row| {
            let sql: String = row.get(3)?;
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                sql.split_whitespace().collect::<Vec<_>>().join(" "),
            ))
        })?
        .collect::<std::result::Result<_, _>>()?)
}

// A version label alone cannot establish compatibility. Compare the complete
// supported DDL, allowing whitespace differences only. Unknown triggers/views/
// indexes or changed constraints refuse; no user SQL is executed for conversion.
fn validate_schema(connection: &Connection) -> Result<()> {
    validate_schema_for(connection, SCHEMA_VERSION)
}
fn validate_schema_for(connection: &Connection, version: i64) -> Result<()> {
    let reference = Connection::open_in_memory()?;
    match version {
        11 => {
            reference.execute_batch(include_str!("jobs_v11.sql"))?;
            create_dependent_tables(&reference)?;
        }
        12 => create_tables_v12(&reference)?,
        13 => create_tables_v13(&reference)?,
        14 => create_tables_v14(&reference)?,
        15 => create_tables_v15(&reference)?,
        16 => create_tables_v16(&reference)?,
        17 => create_tables_v17(&reference)?,
        18 => create_tables_v18(&reference)?,
        19 => create_tables_v19(&reference)?,
        20 => create_tables(&reference)?,
        _ => return Err(StoreError::UnsupportedSchema),
    }
    if schema_definitions(connection)? != schema_definitions(&reference)? {
        return Err(StoreError::UnsupportedSchema);
    }
    Ok(())
}

// Validate every identity/assertion before writable settings or payload effects.
fn validate_identities(connection: &Connection) -> Result<()> {
    let mut s = connection.prepare("SELECT job_id FROM jobs ORDER BY job_id")?;
    for id in s.query_map([], |r| r.get::<_, i64>(0))? {
        load(connection, id?)?.ok_or(StoreError::CorruptState)?;
    }
    Ok(())
}
fn identity_lookup(c: &Connection, s: &Submission) -> Result<Option<i64>> {
    if let Some(r) = s.producer() {
        Ok(c.query_row(
            "SELECT job_id FROM jobs WHERE identity_kind=1 AND recording_uuid=?1",
            [r.recording_id().as_bytes().as_slice()],
            |r| r.get(0),
        )
        .optional()?)
    } else {
        Ok(c.query_row("SELECT job_id FROM jobs WHERE identity_kind=0 AND generator_id=?1 AND submission_id=?2", params![s.generator_id(),s.submission_id()], |r| r.get(0)).optional()?)
    }
}
fn request_digest(r: &ProducerRequest) -> Vec<u8> {
    Sha256::digest(mover_core::identity_frame(r)).to_vec()
}

fn validate_job_sequence(connection: &Connection) -> Result<()> {
    let (count, minimum, maximum): (i64, Option<i64>, Option<i64>) = connection.query_row(
        "SELECT count(*),min(job_id),max(job_id) FROM jobs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let sequences: Vec<rusqlite::types::Value> = connection
        .prepare("SELECT seq FROM sqlite_sequence WHERE name='jobs'")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let sequence = match sequences.as_slice() {
        [] if count == 0 => return Ok(()),
        [rusqlite::types::Value::Integer(value)] if *value >= 0 => *value,
        _ => return Err(StoreError::CorruptState),
    };
    if minimum.is_some_and(|id| id <= 0) || maximum.is_some_and(|id| id > sequence) {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

#[cfg(test)]
std::thread_local! {
    static OWNER_COMMANDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static JOB_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CLAIM_POINT_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Test-side phase attribution only: no production clocks or logging.
    static VALIDATION_TIMES: std::cell::Cell<[Duration; 5]> =
        const { std::cell::Cell::new([Duration::ZERO; 5]) };
}
fn validate_contents(connection: &Connection, version: i64) -> Result<String> {
    validate_contents_with(connection, version, |_, _, _, _| Ok(()))
}
fn validate_contents_with(
    connection: &Connection,
    version: i64,
    mut visit: impl FnMut(&Accepted, Option<&ManifestRecord>, &[Option<Transfer>], &str) -> Result<()>,
) -> Result<String> {
    if version >= 20 {
        custody::validate_foundation(connection)?;
    }
    #[cfg(test)]
    CONTENT_VALIDATIONS.with(|count| count.set(count.get() + 1));
    #[cfg(test)]
    let started = std::time::Instant::now();
    let damaged: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM jobs j WHERE j.file_count != (SELECT count(*) FROM files f WHERE f.job_id=j.job_id) OR (SELECT count(*) FROM reservations r WHERE r.job_id=j.job_id) != CASE WHEN j.file_count=(SELECT count(*) FROM claims c WHERE c.job_id=j.job_id AND c.done=1) THEN 0 ELSE j.file_count END) OR EXISTS(SELECT 1 FROM reservations r JOIN jobs j ON j.job_id=r.job_id JOIN files f ON f.job_id=r.job_id AND f.file_index=r.file_index WHERE r.source_root_id != j.source_root_id OR r.source_relative_path != CASE WHEN j.source_relative_directory='' THEN f.relative_path ELSE j.source_relative_directory || '/' || f.relative_path END)", [], |r| r.get(0))?;
    #[cfg(test)]
    let aggregates = started.elapsed();
    let foreign_key_errors: i64 =
        connection.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })?;
    #[cfg(test)]
    let foreign_keys = started.elapsed();
    if damaged || foreign_key_errors != 0 {
        return Err(StoreError::CorruptState);
    }
    let ids: Vec<i64> = connection
        .prepare("SELECT job_id FROM jobs ORDER BY job_id")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let instance: String = connection.query_row(
        "SELECT value FROM metadata WHERE key='instance_id'",
        [],
        |r| r.get(0),
    )?;
    if instance.len() != 32
        || !instance
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StoreError::CorruptState);
    }
    #[cfg(test)]
    let identities = started.elapsed();
    if version >= 19 {
        allocations::validate(connection, &instance)?;
    }
    #[cfg(test)]
    let allocations = started.elapsed();
    for id in ids {
        let loaded =
            load_records(connection, id, version != 11)?.ok_or(StoreError::CorruptState)?;
        visit(
            &loaded.job,
            loaded.manifest.as_ref(),
            &loaded.transfers,
            &instance,
        )?;
    }
    #[cfg(test)]
    VALIDATION_TIMES.with(|times| {
        times.set([
            aggregates,
            foreign_keys - aggregates,
            identities - foreign_keys,
            allocations - identities,
            started.elapsed() - allocations,
        ]);
    });
    Ok(instance)
}

fn check_sqlite_options(connection: &Connection) -> Result<()> {
    for option in [
        "THREADSAFE=1",
        "OMIT_LOAD_EXTENSION",
        "DQS=0",
        "DEFAULT_MEMSTATUS=0",
        "ENABLE_API_ARMOR",
    ] {
        let enabled: i64 =
            connection.query_row("SELECT sqlite_compileoption_used(?1)", [option], |r| {
                r.get(0)
            })?;
        if enabled != 1 {
            return Err(StoreError::UnsupportedSqliteConfiguration);
        }
    }
    Ok(())
}

struct Database {
    path: PathBuf,
    connection: Connection,
    limits: Option<(u64, u64)>,
    history_clear: bool,
    /// Allocation IDs already present on this owner startup. Normal create
    /// callers cannot bypass those unresolved rows; only startup reconciliation
    /// can continue their exact guarded descriptors.
    allocation_cutoff: i64,
    /// Destination reservations for attempts in flight, by (job, file):
    /// checked and taken in one store step, cleared when the attempt is saved
    /// or released. In memory only.
    pending: std::collections::BTreeMap<(i64, usize), (u64, u64)>,
    next_reservation: u64,
}
impl Database {
    fn pending_bytes(&self, except: Option<(i64, usize)>) -> u128 {
        self.pending
            .iter()
            .filter(|(k, _)| Some(**k) != except)
            .map(|(_, (size, _))| u128::from(*size))
            .sum()
    }
    fn boot_allocation_fenced(&self, job: i64) -> Result<bool> {
        if self.allocation_cutoff == 0 {
            return Ok(false);
        }
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM allocation_intents \
             WHERE job_id=?1 AND allocation_id<=?2 AND phase IN (0,1,3))",
            params![job, self.allocation_cutoff],
            |r| r.get(0),
        )?)
    }
    fn open(path: &Path, read_only: bool) -> Result<Self> {
        Self::open_mode(path, read_only, false)
    }
    fn open_mode(path: &Path, read_only: bool, history_clear: bool) -> Result<Self> {
        let flags = if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else if history_clear {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        };
        let mut connection = Connection::open_with_flags(
            path,
            flags | OpenFlags::SQLITE_OPEN_FULL_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // A refused writable connection must not checkpoint committed WAL on
        // close. Set this before the first database read; keep it on every error.
        let no_close_checkpoint = rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;
        connection.set_db_config(no_close_checkpoint, true)?;
        connection.busy_timeout(Duration::from_millis(250))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let application: i64 =
            connection.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if (11..SCHEMA_VERSION).contains(&version) && application == APPLICATION_ID {
            return Err(StoreError::MigrationRequired);
        }
        if history_clear && (version != SCHEMA_VERSION || application != APPLICATION_ID) {
            return Err(StoreError::UnsupportedSchema);
        }
        let fresh = version == 0 && application == 0 && !read_only && !history_clear;
        if fresh {
            let objects: i64 = connection.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
                [],
                |r| r.get(0),
            )?;
            if objects != 0 {
                return Err(StoreError::UnsupportedSchema);
            }
        } else if version != SCHEMA_VERSION || application != APPLICATION_ID {
            return Err(StoreError::UnsupportedSchema);
        }
        connection.pragma_update(None, "trusted_schema", "OFF")?;
        if !fresh {
            // Refuse changed DDL before writable settings or typed-state reads.
            validate_schema(&connection)?;
            validate_job_sequence(&connection)?;
            // load_records validates identities AND all typed file state in one
            // pass. Keep it before writable settings, as identity refusal was.
            validate_contents(&connection, SCHEMA_VERSION)?;
        }
        if !read_only {
            connection.pragma_update(None, "journal_mode", "WAL")?;
        }
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let journal: String = connection.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        let sync: i64 = connection.pragma_query_value(None, "synchronous", |r| r.get(0))?;
        let fk: i64 = connection.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
        if journal != "wal" || sync != 2 || fk != 1 {
            return Err(StoreError::UnsupportedSqliteConfiguration);
        }
        check_sqlite_options(&connection)?;
        if fresh {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            create_tables(&tx)?;
            initialize_instance(&tx)?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        // Persist the initial directory entries too; local Linux state storage
        // and a protected existing parent directory are deployment prerequisites.
        if !read_only {
            std::fs::File::open(
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
            )?
            .sync_all()?;
        }
        if fresh {
            validate_contents(&connection, SCHEMA_VERSION)?;
        }
        let allocation_cutoff = connection.query_row(
            "SELECT CASE WHEN EXISTS(SELECT 1 FROM allocation_intents \
             INDEXED BY allocation_pending WHERE phase IN (0,1,3)) \
             THEN next_id-1 ELSE 0 END FROM allocation_sequence WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        // No fallible startup work follows: successful owners keep the normal
        // close checkpoint behavior, including fresh-state initialization.
        connection.set_db_config(no_close_checkpoint, false)?;
        Ok(Self {
            path: path.to_owned(),
            connection,
            allocation_cutoff,
            limits: None,
            pending: Default::default(),
            next_reservation: 0,
            history_clear,
        })
    }

    fn begin_claim(&mut self, intent: &ClaimIntent) -> Result<()> {
        self.begin_claim_inner(intent, None).map(|_| ())
    }
    /// `admission`: also refuse (Ok(false), nothing recorded) when the job is
    /// blocked or its deadline has passed at that wall time (the block is
    /// persisted), in the same transaction that records the intent.
    fn begin_claim_inner(
        &mut self,
        intent: &ClaimIntent,
        admission: Option<Box<dyn FnOnce() -> i64 + Send>>,
    ) -> Result<bool> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let admitted = begin_claim_in(&tx, intent, admission, self.limits)?;
        tx.commit()?;
        Ok(admitted)
    }
    fn claim_blocked(&mut self, job_id: i64, now: i64) -> Result<bool> {
        if now < 0 {
            return Err(StoreError::InvalidContext);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        custody::require_normal_effects(&tx, job_id)?;
        tx.execute(
            "UPDATE missing SET blocked=1 WHERE job_id=?1 AND deadline<=?2",
            params![job_id, now],
        )?;
        let blocked = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM missing WHERE job_id=?1 AND blocked=1)",
            [job_id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(blocked)
    }
    fn finish_claim(&mut self, intent: &ClaimIntent) -> Result<Accepted> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        custody::require_normal_effects(&tx, intent.job_id)?;
        let (prior, _) =
            load_claim(&tx, intent.job_id, intent.file_index)?.ok_or(StoreError::InvalidContext)?;
        if prior != *intent {
            return Err(StoreError::CorruptState);
        }
        tx.execute(
            "UPDATE claims SET done=1 WHERE job_id=?1 AND file_index=?2",
            params![intent.job_id, intent.file_index as i64],
        )?;
        tx.execute(
            "DELETE FROM missing WHERE job_id=?1 AND file_index=?2",
            params![intent.job_id, intent.file_index as i64],
        )?;
        // Retry discovery uses file 0's reservation as incomplete-handoff proof.
        // Keep the ENTIRE ledger until the last claim receipt commits; a per-file
        // release would hide uncertain claims. Regression:
        // tests::failed_last_receipt_rolls_back_claim_fact_and_reservation_release.
        tx.execute("DELETE FROM reservations WHERE job_id=?1 AND (SELECT count(*) FROM claims WHERE job_id=?1 AND done=1)=(SELECT file_count FROM jobs WHERE job_id=?1)", [intent.job_id])?;
        let result = load(&tx, intent.job_id)?.ok_or(StoreError::CorruptState)?;
        tx.commit()?;
        Ok(result)
    }

    fn accept(&mut self, submission: &Submission, context: &AcceptanceContext) -> Result<Accepted> {
        self.accept_guarded(submission, context, NewJobAdmission::Unrestricted)
    }
    fn accept_guarded(
        &mut self,
        submission: &Submission,
        context: &AcceptanceContext,
        admission: NewJobAdmission,
    ) -> Result<Accepted> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior = identity_lookup(&tx, submission)?;
        if let Some(id) = prior {
            let mut saved = load(&tx, id)?.ok_or(StoreError::CorruptState)?;
            saved.recording.replay(submission)?;
            tx.commit()?;
            saved.replay = true;
            return Ok(saved);
        }
        context.validate()?;
        if submission.producer().is_some()
            && submission.source_directory()
                != format!(
                    "{}/{}",
                    context.source_root_path.trim_end_matches('/'),
                    context.source_relative_directory
                )
                .trim_end_matches('/')
        {
            return Err(StoreError::InvalidContext);
        }
        admission.check()?;
        let enrolled_path: Option<String> = tx
            .query_row(
                "SELECT source_path FROM source_enrollment WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if enrolled_path
            .as_ref()
            .is_some_and(|path| path != &context.source_root_path)
        {
            return Err(StoreError::SourceRootChanged);
        }
        if let Some((jobs, _)) = self.limits {
            let count: i64 = tx.query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))?;
            if count as u64 >= jobs {
                return Err(StoreError::AdmissionFull);
            }
        }
        let mut recording = Recording::new(submission.clone(), context.policy.clone())?;
        let previous_root: Option<String> = tx
            .query_row(
                "SELECT source_root_path FROM jobs WHERE source_root_id=?1 LIMIT 1",
                [&context.source_root_id],
                |r| r.get(0),
            )
            .optional()?;
        if previous_root
            .as_ref()
            .is_some_and(|root| root != &context.source_root_path)
        {
            return Err(StoreError::SourceRootChanged);
        }
        // Active-permit conflicts keep SourceReserved precedence. The later
        // NFS derived-hold check follows this check, not the other way around.
        for file in submission.files() {
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM active_source_reservations \
                 WHERE source_root_id=?1 AND source_relative_path=?2)",
                params![context.source_root_id, context.source_name(file)],
                |r| r.get(0),
            )?;
            if occupied {
                return Err(StoreError::SourceReserved);
            }
        }
        let request = submission.producer();
        tx.execute("INSERT INTO jobs(generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count,identity_kind,recording_uuid,request_identity_version,request_identity_sha256) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            params![submission.generator_id(), if request.is_none() {Some(submission.submission_id())} else {None}, submission.source_directory(), context.source_root_id,
                context.source_root_path, context.source_relative_directory, context.policy.destination_id,
                context.destination_path, context.policy.group_by_generator, context.policy.delete_source_after_commit,
                context.missing_retry_seconds, submission.files().len() as i64, i64::from(request.is_some()),
                request.map(|r| r.recording_id().as_bytes().to_vec()), request.map(|_| 1), request.map(request_digest)])?;
        let job_id = tx.last_insert_rowid();
        if let Some(binding) = &context.destination_binding {
            tx.execute(
                "INSERT INTO destination_bindings(job_id,binding) VALUES(?1,?2)",
                params![job_id, binding],
            )?;
        }
        for (index, file) in submission.files().iter().enumerate() {
            let index = i64::try_from(index).map_err(|_| StoreError::InvalidContext)?;
            tx.execute(
                "INSERT INTO files VALUES(?1,?2,?3,?4)",
                params![
                    job_id,
                    index,
                    file.relative_path(),
                    file.expected_size().map(|size| size.to_string())
                ],
            )?;
            tx.execute(
                "INSERT INTO reservations VALUES(?1,?2,?3,?4)",
                params![
                    context.source_root_id,
                    context.source_name(file),
                    job_id,
                    index
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO active_source_reservations SELECT * FROM reservations WHERE job_id=?1",
            [job_id],
        )?;
        tx.commit()?;
        recording.confirm_acceptance();
        Ok(Accepted {
            job_id,
            recording,
            context: context.clone(),
            replay: false,
        })
    }
    fn save_transfer(&mut self, t: &Transfer) -> Result<()> {
        self.save_transfer_allocations(t, &[])
    }
    fn save_transfer_allocations(
        &mut self,
        t: &Transfer,
        records: &[allocations::AllocationRecord],
    ) -> Result<()> {
        self.save_transfer_allocations_checked(t, records, None)
    }
    fn save_transfer_allocations_checked(
        &mut self,
        t: &Transfer,
        records: &[allocations::AllocationRecord],
        checkpoint: Option<allocations::AllocationCheckpoint>,
    ) -> Result<()> {
        let pending = self.pending_bytes(Some((t.job_id, t.file_index)));
        let limits = self.limits;
        let mut tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        custody::require_normal_effects(&tx, t.job_id)?;
        let chain = allocations::chain::resolve(&tx, records)?;
        let refusal = if chain {
            let mut attach = tx.savepoint()?;
            match Self::attach_transfer_in(&attach, t, records, limits, pending) {
                Ok(()) => {
                    attach.commit()?;
                    None
                }
                Err(error @ (StoreError::Cancelled | StoreError::AdmissionFull)) => {
                    attach.rollback()?;
                    attach.commit()?;
                    Some(error)
                }
                Err(error) => return Err(error),
            }
        } else {
            Self::attach_transfer_in(&tx, t, records, limits, pending)?;
            None
        };
        finish_destination_chain_commit(tx, chain, refusal, checkpoint)
    }
    fn attach_transfer_in(
        tx: &Connection,
        t: &Transfer,
        records: &[allocations::AllocationRecord],
        limits: Option<(u64, u64)>,
        pending: u128,
    ) -> Result<()> {
        allocations::destination::guard_transfer(tx, t, records)?;
        if !records.is_empty() && cancellations::requested(tx, t.job_id)? {
            return Err(StoreError::Cancelled);
        }
        allocations::destination::promote(tx, t.job_id, records, false)?;
        let job = load(tx, t.job_id)?.ok_or(StoreError::InvalidContext)?;
        validate_transfer(&job, t)?;
        let prior = load_transfer(tx, t.job_id, t.file_index)?;
        if prior.as_ref().is_none_or(|p| p.attempt != t.attempt)
            && let Some((_, bytes)) = limits
        {
            let claim = load_claim(tx, t.job_id, t.file_index)?
                .ok_or(StoreError::CorruptState)?
                .0;
            check_retained_bytes(tx, claim.source.size, bytes, true, pending)?;
        }
        if let Some(p) = &prior {
            if p == t {
                if !records.is_empty() {
                    return Err(StoreError::CorruptState);
                }
                return Ok(());
            }
            let mut unchanged = t.clone();
            unchanged.phase = p.phase;
            unchanged.stage = p.stage.clone();
            unchanged.sha256 = p.sha256.clone();
            unchanged.attempt = p.attempt;
            if unchanged != *p {
                return Err(StoreError::CorruptState);
            }
            if t.attempt == p.attempt {
                if t.phase as i64 != p.phase as i64 + 1
                    || (p.phase != TransferPhase::Intent
                        && (t.stage != p.stage || t.sha256 != p.sha256))
                    || t.stage.device != p.stage.device
                    || t.stage.inode != p.stage.inode
                    || t.stage.uid != p.stage.uid
                {
                    return Err(StoreError::CorruptState);
                }
            } else if p.phase != TransferPhase::Intent
                || t.phase != TransferPhase::Intent
                || t.attempt != p.attempt + 1
            {
                return Err(StoreError::CorruptState);
            }
        } else if t.phase != TransferPhase::Intent || t.attempt != 1 {
            return Err(StoreError::InvalidContext);
        }
        tx.execute("INSERT INTO transfers VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(job_id,file_index,attempt) DO UPDATE SET stage_identity=excluded.stage_identity,sha256=excluded.sha256,phase=excluded.phase",params![t.job_id,t.file_index as i64,t.attempt,t.destination_root,t.relative_name,t.root.encode(),t.area.encode(),t.parent.encode(),t.staging_directory.encode(),t.stage.encode(),t.sha256,t.phase as i64])?;
        allocations::destination::validate_attached(tx, records)?;
        Ok(())
    }
    fn save_manifest(&mut self, m: &ManifestRecord) -> Result<()> {
        self.save_manifest_allocations(m, &[])
    }
    fn save_manifest_allocations(
        &mut self,
        m: &ManifestRecord,
        records: &[allocations::AllocationRecord],
    ) -> Result<()> {
        self.save_manifest_allocations_checked(m, records, None)
    }
    fn save_manifest_allocations_checked(
        &mut self,
        m: &ManifestRecord,
        records: &[allocations::AllocationRecord],
        checkpoint: Option<allocations::AllocationCheckpoint>,
    ) -> Result<()> {
        let mut tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        custody::require_normal_effects(&tx, m.job_id)?;
        let chain = allocations::chain::resolve(&tx, records)?;
        let refusal = if chain {
            let mut attach = tx.savepoint()?;
            match Self::attach_manifest_in(&attach, m, records) {
                Ok(()) => {
                    attach.commit()?;
                    None
                }
                Err(error @ (StoreError::Cancelled | StoreError::AdmissionFull)) => {
                    attach.rollback()?;
                    attach.commit()?;
                    Some(error)
                }
                Err(error) => return Err(error),
            }
        } else {
            Self::attach_manifest_in(&tx, m, records)?;
            None
        };
        finish_destination_chain_commit(tx, chain, refusal, checkpoint)
    }
    fn attach_manifest_in(
        tx: &Connection,
        m: &ManifestRecord,
        records: &[allocations::AllocationRecord],
    ) -> Result<()> {
        allocations::destination::guard_manifest(tx, m, records)?;
        if !records.is_empty() && cancellations::requested(tx, m.job_id)? {
            return Err(StoreError::Cancelled);
        }
        allocations::destination::promote(tx, m.job_id, records, true)?;
        let job = load(tx, m.job_id)?.ok_or(StoreError::InvalidContext)?;
        if (0..job.recording.submission().files().len())
            .any(|i| job.recording.file_phase(i) != Some(mover_core::FilePhase::Published))
        {
            return Err(StoreError::InvalidContext);
        }
        validate_manifest(m)?;
        if let Some(p) = load_manifest(tx, m.job_id)? {
            if p == *m {
                if !records.is_empty() {
                    return Err(StoreError::CorruptState);
                }
                return Ok(());
            }
            if m.bytes != p.bytes || m.sha256 != p.sha256 || m.phase != p.phase + 1 {
                return Err(StoreError::CorruptState);
            }
            if p.phase > 0 {
                let a = p.object.ok_or(StoreError::CorruptState)?;
                let b = m.object.as_ref().ok_or(StoreError::CorruptState)?;
                if a.device != b.device
                    || a.inode != b.inode
                    || a.uid != b.uid
                    || (p.phase >= 2 && a != *b)
                {
                    return Err(StoreError::CorruptState);
                }
            }
        } else if m.phase != 0 {
            return Err(StoreError::InvalidContext);
        }
        tx.execute("INSERT INTO manifests VALUES(?1,?2,?3,?4,?5) ON CONFLICT(job_id) DO UPDATE SET phase=excluded.phase,object_identity=excluded.object_identity",params![m.job_id,m.bytes,m.sha256,m.phase,m.object.as_ref().map(ObjectIdentity::encode)])?;
        allocations::destination::validate_attached(tx, records)?;
        Ok(())
    }
}

// Resolve lives outside the attach savepoint: a policy refusal preserves synced
// positive receipts, never a normal permission. SQL/corruption errors drop the
// outer transaction. Successful chains still use one receipt/attach COMMIT.
fn finish_destination_chain_commit(
    tx: rusqlite::Transaction<'_>,
    chain: bool,
    refusal: Option<StoreError>,
    checkpoint: Option<allocations::AllocationCheckpoint>,
) -> Result<()> {
    let refused = refusal.is_some();
    if chain && let Some(checkpoint) = checkpoint {
        checkpoint(if refused {
            "destination_chain_receipt_refused_before_commit"
        } else {
            "destination_chain_attach_before_commit"
        })?;
    }
    tx.commit()?;
    if chain && let Some(checkpoint) = checkpoint {
        checkpoint(if refused {
            "destination_chain_receipt_refused_after_commit"
        } else {
            "destination_chain_attach_after_commit"
        })?;
    }
    match refusal {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn load(connection: &Connection, job_id: i64) -> Result<Option<Accepted>> {
    Ok(load_records(connection, job_id, true)?.map(|loaded| loaded.job))
}

fn load_records(
    connection: &Connection,
    job_id: i64,
    uuid_schema: bool,
) -> Result<Option<loaded::Loaded>> {
    #[cfg(test)]
    JOB_LOADS.with(|count| count.set(count.get() + 1));
    let header = connection.query_row("SELECT generator_id,submission_id,source_directory,source_root_id,source_root_path,source_relative_directory,destination_id,destination_path,group_by_generator,delete_source_after_commit,missing_retry_seconds,file_count FROM jobs WHERE job_id=?1",
        [job_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, AcceptanceContext {
            source_root_id: r.get(3)?, source_root_path: r.get(4)?, source_relative_directory: r.get(5)?,
            policy: DeliveryPolicy { destination_id: r.get(6)?, group_by_generator: r.get(8)?, delete_source_after_commit: r.get(9)? },
            destination_path: r.get(7)?, destination_binding: None, missing_retry_seconds: r.get(10)?,
        }, r.get::<_, i64>(11)?))).optional()?;
    let Some((generator, submission, source, mut context, file_count)) = header else {
        return Ok(None);
    };
    context.destination_binding = connection
        .query_row(
            "SELECT binding FROM destination_bindings WHERE job_id=?1",
            [job_id],
            |r| r.get(0),
        )
        .optional()?;
    let mut statement = connection.prepare("SELECT file_index,relative_path,expected_size FROM files WHERE job_id=?1 ORDER BY file_index")?;
    let rows = statement.query_map([job_id], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    let mut files = Vec::new();
    let mut canonical_sizes = true;
    for row in rows {
        let (index, path, expected) = row?;
        if usize::try_from(index).ok() != Some(files.len()) {
            return Err(StoreError::CorruptState);
        }
        let size = expected
            .map(|value| {
                let n = value.parse::<u64>().map_err(|_| StoreError::CorruptState)?;
                canonical_sizes &= value == n.to_string();
                Ok::<u64, StoreError>(n)
            })
            .transpose()?;
        files.push(FileSpec::new(path, size)?);
    }
    if usize::try_from(file_count).ok() != Some(files.len()) {
        return Err(StoreError::CorruptState);
    }
    context.validate()?;
    type IdentityColumns = (i64, Option<Vec<u8>>, Option<i64>, Option<Vec<u8>>);
    let (kind, uuid, version, digest): IdentityColumns = if uuid_schema {
        connection.query_row("SELECT identity_kind,recording_uuid,request_identity_version,request_identity_sha256 FROM jobs WHERE job_id=?1", [job_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?
    } else {
        (0, None, None, None)
    };
    let input = match (kind, submission, uuid, version, digest) {
        (0, Some(id), None, None, None) => Submission::new(generator, id, source, files)?,
        (1, None, Some(uuid), Some(1), Some(digest)) => {
            if !canonical_sizes
                || source
                    != format!(
                        "{}/{}",
                        context.source_root_path.trim_end_matches('/'),
                        context.source_relative_directory
                    )
                    .trim_end_matches('/')
            {
                return Err(StoreError::CorruptState);
            }
            let uuid: [u8; 16] = uuid.try_into().map_err(|_| StoreError::CorruptState)?;
            let paths = files.iter().map(|f| f.relative_path().to_owned()).collect();
            let sizes = if files.iter().any(|f| f.expected_size().is_some()) {
                Some(
                    files
                        .iter()
                        .map(|f| {
                            Ok((
                                f.relative_path().to_owned(),
                                f.expected_size().ok_or(StoreError::CorruptState)?,
                            ))
                        })
                        .collect::<Result<_>>()?,
                )
            } else {
                None
            };
            let r = ProducerRequest::new(
                generator,
                RecordingId::from_bytes(uuid),
                source,
                paths,
                sizes,
            )
            .map_err(|_| StoreError::CorruptState)?;
            if request_digest(&r) != digest {
                return Err(StoreError::CorruptState);
            }
            Submission::from_producer(r)
        }
        _ => return Err(StoreError::CorruptState),
    };
    let mut recording = Recording::new(input, context.policy.clone())?;
    recording.confirm_acceptance();
    let mut result = Accepted {
        job_id,
        recording,
        context,
        replay: false,
    };
    for (intent, done) in loaded::claims(connection, job_id)? {
        validate_claim(&result, &intent)?;
        if done {
            result
                .recording
                .confirm_claim(intent.file_index, intent.source.size)?;
        }
    }
    let transfers = loaded::transfers(connection, &result)?;
    for t in transfers.iter().flatten() {
        validate_transfer(&result, t)?;
        if t.phase >= TransferPhase::Verified {
            result.recording.confirm_verification(t.file_index)?;
        }
        if t.phase == TransferPhase::Published {
            result.recording.confirm_publication(t.file_index)?;
        }
    }
    let manifest = load_manifest(connection, job_id)?;
    if let Some(m) = &manifest
        && m.phase == 4
    {
        result.recording.confirm_commit()?;
        // Move mode: recorded removals of held source copies (schema 18).
        for index in source_cleanups::removed(connection, job_id)? {
            result.recording.confirm_source_removed(index, true)?;
        }
    }
    Ok(Some(loaded::Loaded {
        job: result,
        manifest,
        transfers,
    }))
}

fn validate_transfer(job: &Accepted, t: &Transfer) -> Result<()> {
    if t.job_id != job.job_id
        || t.file_index >= job.recording.submission().files().len()
        || job.recording.handoff() != mover_core::Handoff::Ready202
        || job.context.policy.group_by_generator
        || t.destination_root != job.context.destination_path
        || t.recording_directory != job.recording.submission().destination_component(job.job_id)
        || t.relative_name != job.recording.submission().files()[t.file_index].relative_path()
        || !(1..=100).contains(&t.attempt)
        || t.stage.links != 1
        || t.stage.device != t.root.device
        || t.area.device != t.root.device
        || t.parent.device != t.root.device
        || (t.phase == TransferPhase::Intent && (t.sha256.is_some() || t.stage.size != 0))
        || (t.phase != TransferPhase::Intent
            && (Some(t.stage.size) != job.recording.file_size(t.file_index)
                || t.sha256.as_ref().is_none_or(|s| {
                    s.len() != 64
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })))
    {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
fn destination_component(c: &Connection, id: i64) -> Result<String> {
    let modern: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='recording_uuid')",
        [],
        |r| r.get(0),
    )?;
    if !modern {
        return Ok(id.to_string());
    }
    let (kind, uuid): (i64, Option<Vec<u8>>) = c.query_row(
        "SELECT identity_kind,recording_uuid FROM jobs WHERE job_id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    match (kind, uuid) {
        (0, None) => Ok(id.to_string()),
        (1, Some(b)) => Ok(RecordingId::from_bytes(
            b.try_into().map_err(|_| StoreError::CorruptState)?,
        )
        .to_string()),
        _ => Err(StoreError::CorruptState),
    }
}
fn load_transfer(c: &Connection, job: i64, index: usize) -> Result<Option<Transfer>> {
    load_transfer_attempt(c, job, index, None)
}
/// One recorded attempt of a file (`None`: the latest).
fn load_transfer_attempt(
    c: &Connection,
    job: i64,
    index: usize,
    attempt: Option<i64>,
) -> Result<Option<Transfer>> {
    let row=c.query_row("SELECT attempt,destination_root,relative_name,root_identity,area_identity,parent_identity,staging_directory_identity,stage_identity,sha256,phase FROM transfers WHERE job_id=?1 AND file_index=?2 AND (?3 IS NULL OR attempt=?3) ORDER BY attempt DESC LIMIT 1",params![job,index as i64,attempt],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,Option<String>>(8)?,r.get::<_,i64>(9)?))).optional()?;
    row.map(
        |(
            attempt,
            destination_root,
            relative_name,
            root,
            area,
            parent,
            staging,
            stage,
            sha256,
            phase,
        )| {
            let decode = |s: &str| ObjectIdentity::decode(s).ok_or(StoreError::CorruptState);
            Ok(Transfer {
                job_id: job,
                recording_directory: destination_component(c, job)?,
                file_index: index,
                attempt,
                destination_root,
                relative_name,
                root: decode(&root)?,
                area: decode(&area)?,
                parent: decode(&parent)?,
                staging_directory: decode(&staging)?,
                stage: decode(&stage)?,
                sha256,
                phase: TransferPhase::decode(phase).ok_or(StoreError::CorruptState)?,
            })
        },
    )
    .transpose()
}

fn validate_claim(job: &Accepted, intent: &ClaimIntent) -> Result<()> {
    let file = job
        .recording
        .submission()
        .files()
        .get(intent.file_index)
        .ok_or(StoreError::CorruptState)?;
    if intent.job_id != job.job_id
        || intent.root_path != job.context.source_root_path
        || intent.source_name != job.context.source_name(file)
        || intent.private_name != format!("{}-{}", job.job_id, intent.file_index)
        || intent.source.links != 1
        || intent.source.device != intent.root.device
        || intent.parent.device != intent.root.device
        || intent.area.device != intent.root.device
        || (job.recording.submission().producer().is_none()
            && file
                .expected_size()
                .is_some_and(|size| size != intent.source.size))
    {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

fn load_claim(
    connection: &Connection,
    job_id: i64,
    file_index: usize,
) -> Result<Option<(ClaimIntent, bool)>> {
    #[cfg(test)]
    CLAIM_POINT_LOADS.with(|count| count.set(count.get() + 1));
    let row = connection.query_row("SELECT root_path,source_name,private_name,root_identity,parent_identity,area_identity,source_identity,done FROM claims WHERE job_id=?1 AND file_index=?2",
        params![job_id, i64::try_from(file_index).map_err(|_| StoreError::InvalidContext)?], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,bool>(7)?))).optional()?;
    row.map(
        |(root_path, source_name, private_name, root, parent, area, source, done)| {
            let decode = |s: &str| ObjectIdentity::decode(s).ok_or(StoreError::CorruptState);
            Ok((
                ClaimIntent {
                    job_id,
                    file_index,
                    root_path,
                    source_name,
                    private_name,
                    root: decode(&root)?,
                    parent: decode(&parent)?,
                    area: decode(&area)?,
                    source: decode(&source)?,
                },
                done,
            ))
        },
    )
    .transpose()
}

#[cfg(test)]
mod tests;

fn initialize_instance(c: &Connection) -> Result<()> {
    use std::io::Read;
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    c.execute("INSERT INTO metadata VALUES('instance_id',?1)", [id])?;
    Ok(())
}
fn validate_manifest(m: &ManifestRecord) -> Result<()> {
    if m.bytes.is_empty()
        || m.bytes.len() > 131072
        || m.sha256.len() != 64
        || !m
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !(0..=4).contains(&m.phase)
        || (m.phase == 0) != m.object.is_none()
        || m.object.as_ref().is_some_and(|o| {
            o.links != 1
                || (m.phase == 1 && o.size != 0)
                || (m.phase >= 2 && o.size != m.bytes.len() as u64)
        })
    {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
fn load_manifest(c: &Connection, id: i64) -> Result<Option<ManifestRecord>> {
    let row = c
        .query_row(
            "SELECT bytes,sha256,phase,object_identity FROM manifests WHERE job_id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    row.map(|(bytes, sha256, phase, object)| {
        let object = object
            .map(|s| ObjectIdentity::decode(&s).ok_or(StoreError::CorruptState))
            .transpose()?;
        let m = ManifestRecord {
            job_id: id,
            bytes,
            sha256,
            phase,
            object,
        };
        validate_manifest(&m)?;
        Ok(m)
    })
    .transpose()
}
/// Jobs ready for delivery at `?1`: fully claimed, not cancelled or being
/// cancelled, not committed, under the failure budget and past any retry time.
const DELIVERY_CANDIDATES: &str = concat!(
    "FROM jobs j LEFT JOIN manifests m ON m.job_id=j.job_id ",
    "LEFT JOIN delivery_failures d ON d.job_id=j.job_id ",
    "WHERE NOT EXISTS(SELECT 1 FROM job_quarantines q WHERE q.job_id=j.job_id) ",
    "AND NOT EXISTS(SELECT 1 FROM allocation_intents a WHERE a.job_id=j.job_id ",
    "AND a.phase IN (0,1,3)) ",
    "AND NOT EXISTS(SELECT 1 FROM cancellations x WHERE x.job_id=j.job_id) ",
    "AND j.file_count=(SELECT count(*) FROM claims c WHERE c.job_id=j.job_id AND c.done=1) ",
    "AND coalesce(m.phase,0)<4 AND coalesce(d.failures,0)<3 AND coalesce(d.retry_after,0)<=?1"
);
/// A destination capacity reservation for one attempt (see
/// `Store::transfer_capacity`). Dropping it releases the reservation unless the
/// attempt was saved; a newer reservation of the same file is never released
/// by an older hold.
#[must_use = "dropping the hold releases the reservation"]
pub struct CapacityHold<'a> {
    store: &'a Store,
    key: (i64, usize),
    token: Option<u64>,
}
impl Drop for CapacityHold<'_> {
    fn drop(&mut self) {
        let (key, Some(token)) = (self.key, self.token) else {
            return;
        };
        let _ = self.store.call(move |db| {
            if db.pending.get(&key).is_some_and(|(_, t)| *t == token) {
                db.pending.remove(&key);
            }
            Ok(())
        });
    }
}
/// `pending` adds in-memory reservations not yet in the ledger.
fn check_retained_bytes(
    c: &Connection,
    extra: u64,
    limit: u64,
    destination: bool,
    pending: u128,
) -> Result<()> {
    let total = retention::reserved_bytes(c, destination, None)?
        .checked_add(pending)
        .and_then(|t| t.checked_add(u128::from(extra)))
        .ok_or(StoreError::CorruptState)?;
    if total > u128::from(limit) {
        return Err(StoreError::AdmissionFull);
    }
    Ok(())
}

fn begin_claim_in(
    tx: &Connection,
    intent: &ClaimIntent,
    admission: Option<Box<dyn FnOnce() -> i64 + Send>>,
    limits: Option<(u64, u64)>,
) -> Result<bool> {
    custody::require_normal_effects(tx, intent.job_id)?;
    if allocations::unresolved(tx, intent.job_id)? {
        return Err(StoreError::AllocationRecoveryRequired);
    }
    let job = load(tx, intent.job_id)?.ok_or(StoreError::InvalidContext)?;
    validate_claim(&job, intent)?;
    custody::require_claim_object(
        tx,
        &intent.root,
        &intent.source,
        &format!(".file-mover/{}", intent.private_name),
    )?;
    if let Some(clock) = admission
        && load_claim(tx, intent.job_id, intent.file_index)?.is_none()
    {
        // Sampled inside the transaction, immediately before the check.
        let now = clock();
        if now < 0 {
            return Err(StoreError::InvalidContext);
        }
        if !missing_retry::admissible(tx, intent.job_id, now)? {
            return Ok(false);
        }
    }
    if cancellations::requested(tx, intent.job_id)? {
        return Err(StoreError::Cancelled);
    }
    if let Some((prior, _)) = load_claim(tx, intent.job_id, intent.file_index)? {
        if prior != *intent {
            return Err(StoreError::CorruptState);
        }
    } else {
        // Preserved reservation facts are not an active source permit. A stale
        // worker must not begin a new source effect after its permit is released.
        let permitted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_source_reservations \
             WHERE job_id=?1 AND file_index=?2 AND source_root_id=?3 \
             AND source_relative_path=?4)",
            params![
                intent.job_id,
                intent.file_index as i64,
                job.context.source_root_id,
                intent.source_name
            ],
            |r| r.get(0),
        )?;
        if !permitted {
            return Err(StoreError::SourcePermitMissing);
        }
        if let Some((_, bytes)) = limits {
            check_retained_bytes(tx, intent.source.size, bytes, false, 0)?;
        }
        tx.execute(
            concat!(
                "INSERT INTO claims(job_id,file_index,root_path,source_name,private_name,",
                "root_identity,parent_identity,area_identity,source_identity) ",
                "VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)"
            ),
            params![
                intent.job_id,
                intent.file_index as i64,
                intent.root_path,
                intent.source_name,
                intent.private_name,
                intent.root.encode(),
                intent.parent.encode(),
                intent.area.encode(),
                intent.source.encode()
            ],
        )?;
    }
    Ok(true)
}
