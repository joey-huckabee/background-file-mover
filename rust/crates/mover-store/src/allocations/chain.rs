//! Prepared chain permissions use observed anchors or earlier allocation slots,
//! never an invented parent inode. Positive resolution/normal attach is atomic.
use super::*;
pub const CHAIN_LIMIT: usize = 16;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainParent {
    Known(ObjectIdentity, u32),
    Prior(usize),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainPlan {
    pub batch: i64,
    pub slot: usize,
    pub count: usize,
    pub job: i64,
    pub file: usize,
    pub kind: AllocationKind,
    pub attempt: i64,
    pub root_path: String,
    pub relative_path: String,
    pub root: ObjectIdentity,
    pub namespace: ObjectIdentity,
    pub root_mode: u32,
    pub namespace_mode: u32,
    pub parent: ChainParent,
}
impl ChainPlan {
    pub fn id(&self) -> i64 {
        self.batch.checked_add(self.slot as i64).unwrap_or(0)
    }
    pub fn file_index(&self) -> i64 {
        if self.kind == AllocationKind::Payload {
            self.file as i64
        } else {
            -1
        }
    }
    pub fn encode(&self) -> Result<String> {
        let (tag, parent, mode) = match &self.parent {
            ChainParent::Known(p, mode)
                if object(p)
                    && p.device == self.root.device
                    && p.uid == self.root.uid
                    && *mode <= 0o7777
                    && mode & 0o022 == 0 =>
            {
                ("known", p.encode(), mode.to_string())
            }
            ChainParent::Prior(slot) if *slot < self.slot => {
                ("prior", slot.to_string(), String::new())
            }
            _ => return corrupt(),
        };
        if self.batch < 0
            || self.count == 0
            || self.count > CHAIN_LIMIT
            || self.slot >= self.count
            || self.batch.checked_add(self.count as i64).is_none()
            || self.job <= 0
            || self.file >= 256
            || !path(&self.root_path, true)
            || !path(&self.relative_path, false)
            || !object(&self.root)
            || !object(&self.namespace)
            || self.root.device != self.namespace.device
            || self.root.uid != self.namespace.uid
            || self.root_mode > 0o7777
            || self.root_mode & 0o022 != 0
            || self.namespace_mode > 0o7777
            || self.namespace_mode & 0o077 != 0
            || !matches!(
                (self.kind, self.attempt),
                (AllocationKind::Directory, 0)
                    | (AllocationKind::Payload | AllocationKind::Manifest, 1..=100)
            )
        {
            return corrupt();
        }
        Ok(pack(
            "P1;",
            &[
                self.batch.to_string(),
                self.slot.to_string(),
                self.count.to_string(),
                self.job.to_string(),
                self.file.to_string(),
                (self.kind as i64).to_string(),
                self.attempt.to_string(),
                self.root_path.clone(),
                self.relative_path.clone(),
                self.root.encode(),
                self.namespace.encode(),
                self.root_mode.to_string(),
                self.namespace_mode.to_string(),
                tag.into(),
                parent,
                mode,
            ],
        ))
    }
    pub fn decode(raw: &str) -> Result<Self> {
        let f = unpack(raw, "P1;", 16)?;
        let p = Self {
            batch: number(f[0])?,
            slot: number(f[1])?,
            count: number(f[2])?,
            job: number(f[3])?,
            file: number(f[4])?,
            kind: match f[5] {
                "1" => AllocationKind::Directory,
                "2" => AllocationKind::Payload,
                "3" => AllocationKind::Manifest,
                _ => return corrupt(),
            },
            attempt: number(f[6])?,
            root_path: f[7].into(),
            relative_path: f[8].into(),
            root: identity(f[9])?,
            namespace: identity(f[10])?,
            root_mode: number(f[11])?,
            namespace_mode: number(f[12])?,
            parent: match f[13] {
                "known" => ChainParent::Known(identity(f[14])?, number(f[15])?),
                "prior" if f[15].is_empty() => ChainParent::Prior(number(f[14])?),
                _ => return corrupt(),
            },
        };
        if p.encode()? != raw {
            return corrupt();
        }
        Ok(p)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedChain {
    pub authorization: AllocationAuthorization,
    pub plans: Vec<ChainPlan>,
}
fn stable(a: &ObjectIdentity, b: &ObjectIdentity) -> bool {
    (a.device, a.inode, a.uid) == (b.device, b.inode, b.uid)
}
impl PreparedChain {
    pub fn observation_matches(
        &self,
        slot: usize,
        obs: &AllocationObservation,
        completed: &[AllocationRecord],
    ) -> Result<bool> {
        let p = self.plans.get(slot).ok_or(StoreError::CorruptState)?;
        let (parent, mode) = match &p.parent {
            ChainParent::Known(o, mode) => (o, *mode),
            ChainParent::Prior(index) => {
                let prior = completed.get(*index).ok_or(StoreError::CorruptState)?;
                if prior.observation.kind != AllocationKind::Directory {
                    return corrupt();
                }
                let receipt = prior.receipt.as_ref().ok_or(StoreError::CorruptState)?;
                (&receipt.object, receipt.mode)
            }
        };
        Ok(obs.kind == p.kind
            && obs.job_id == p.job
            && obs.file_index == p.file_index()
            && obs.attempt == p.attempt
            && obs.root_path == p.root_path
            && obs.relative_path == p.relative_path
            && stable(&obs.root, &p.root)
            && stable(&obs.namespace, &p.namespace)
            && stable(&obs.parent, parent)
            && obs.directory_modes == [p.root_mode, mode, p.namespace_mode]
            && obs.source.is_none()
            && obs.source_name.is_none()
            && obs.expected_size.is_none()
            && !obs.size_policy_enabled)
    }
    pub fn check_records(&self, records: &[AllocationRecord]) -> Result<()> {
        if records.len() != self.plans.len() || records.is_empty() {
            return corrupt();
        }
        let mut inodes = std::collections::BTreeSet::new();
        for (index, r) in records.iter().enumerate() {
            let p = &self.plans[index];
            let proof = r.receipt.as_ref().ok_or(StoreError::CorruptState)?;
            r.observation.encode()?;
            proof.encode()?;
            if r.id != p.id()
                || r.authorization != self.authorization
                || r.phase != AllocationPhase::Receipted
                || !self.observation_matches(index, &r.observation, &records[..index])?
                || proof.allocation_id != r.id
                || proof.descriptor_sha256 != allocation_digest(&r.authorization, &r.observation)?
                || proof.mode
                    != if p.kind == AllocationKind::Directory {
                        0o700
                    } else {
                        0o600
                    }
                || proof.object.device != p.root.device
                || proof.object.uid != p.root.uid
                || (p.kind != AllocationKind::Directory && proof.object.size != 0)
                || [
                    &r.observation.root,
                    &r.observation.parent,
                    &r.observation.namespace,
                ]
                .iter()
                .any(|o| o.inode == proof.object.inode)
                || !inodes.insert((proof.object.device, proof.object.inode))
            {
                return corrupt();
            }
        }
        Ok(())
    }
}
fn graph(c: &Connection, chain: &PreparedChain) -> Result<()> {
    let first = chain.plans.first().ok_or(StoreError::CorruptState)?;
    let count = chain.plans.len();
    if count > CHAIN_LIMIT {
        return corrupt();
    }
    chain.authorization.encode()?;
    let job = load(c, first.job)?.ok_or(StoreError::CorruptState)?;
    let binding: (String, Option<String>) = c.query_row(
        "SELECT binding,observation FROM destination_bindings WHERE job_id=?1",
        [first.job],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if binding
        != (
            chain.authorization.binding.clone(),
            Some(chain.authorization.scope_pin.clone()),
        )
        || job.context.policy.group_by_generator
        || job.context.destination_path != first.root_path
        || first.file >= job.recording.submission().files().len()
    {
        return corrupt();
    }
    let ready: bool = c.query_row(
        concat!(
            "SELECT file_count=(SELECT count(*) FROM claims WHERE job_id=?1 AND done=1) ",
            "FROM jobs WHERE job_id=?1"
        ),
        [first.job],
        |r| r.get(0),
    )?;
    if !ready {
        return Err(StoreError::InvalidContext);
    }
    let component = job.recording.submission().destination_component(first.job);
    let staging = if first.file == 0 {
        format!("{component}/.staging")
    } else {
        format!("{component}/.staging/{}", first.file)
    };
    let last = chain.plans.last().unwrap();
    let mut expected: Vec<(AllocationKind, String, ChainParent)> = Vec::new();
    if last.kind == AllocationKind::Manifest {
        let anchor = load_transfer(c, first.job, 0)?.ok_or(StoreError::InvalidContext)?;
        if count != 1
            || first.file != 0
            || first.attempt != anchor.attempt
            || anchor.phase != TransferPhase::Published
            || !stable(&first.root, &anchor.root)
            || !load_manifest(c, first.job)?.is_some_and(|m| m.phase == 0)
        {
            return Err(StoreError::InvalidContext);
        }
        expected.push((
            AllocationKind::Manifest,
            format!("{component}/.staging/COMMITTED.part"),
            ChainParent::Known(anchor.staging_directory, 0o700),
        ));
    } else if last.kind == AllocationKind::Payload {
        match load_transfer(c, first.job, first.file)? {
            Some(t) if t.phase == TransferPhase::Intent && last.attempt == t.attempt + 1 => {
                if count != 1 || !stable(&first.root, &t.root) {
                    return corrupt();
                }
                expected.push((
                    AllocationKind::Payload,
                    format!("{staging}/{}.part", last.attempt),
                    ChainParent::Known(t.staging_directory, 0o700),
                ));
            }
            None if last.attempt == 1 => {
                if first.file == 0 {
                    expected.push((
                        AllocationKind::Directory,
                        component.clone(),
                        ChainParent::Known(first.root.clone(), first.root_mode),
                    ));
                    expected.push((
                        AllocationKind::Directory,
                        staging.clone(),
                        ChainParent::Prior(0),
                    ));
                    let relative = job.recording.submission().files()[0].relative_path();
                    let parts = relative.split('/').collect::<Vec<_>>();
                    let mut parent = 0;
                    let mut path = component.clone();
                    for part in &parts[..parts.len() - 1] {
                        path.push('/');
                        path.push_str(part);
                        expected.push((
                            AllocationKind::Directory,
                            path.clone(),
                            ChainParent::Prior(parent),
                        ));
                        parent = expected.len() - 1;
                    }
                    expected.push((
                        AllocationKind::Payload,
                        format!("{staging}/1.part"),
                        ChainParent::Prior(1),
                    ));
                } else {
                    if job.recording.submission().files()[first.file]
                        .relative_path()
                        .contains('/')
                    {
                        return Err(StoreError::InvalidContext);
                    }
                    let anchor =
                        load_transfer(c, first.job, 0)?.ok_or(StoreError::InvalidContext)?;
                    if !stable(&first.root, &anchor.root) {
                        return corrupt();
                    }
                    expected.push((
                        AllocationKind::Directory,
                        staging.clone(),
                        ChainParent::Known(anchor.staging_directory, 0o700),
                    ));
                    expected.push((
                        AllocationKind::Payload,
                        format!("{staging}/1.part"),
                        ChainParent::Prior(0),
                    ));
                }
            }
            _ => return Err(StoreError::InvalidContext),
        }
    } else {
        return corrupt();
    }
    if count != expected.len() {
        return corrupt();
    }
    for (slot, (p, (kind, path, parent))) in chain.plans.iter().zip(expected).enumerate() {
        p.encode()?;
        let same_parent = match (&p.parent, &parent) {
            (ChainParent::Known(a, am), ChainParent::Known(b, bm)) => stable(a, b) && am == bm,
            (ChainParent::Prior(a), ChainParent::Prior(b)) => a == b,
            _ => false,
        };
        if p.slot != slot
            || p.count != count
            || p.batch != first.batch
            || p.job != first.job
            || p.file != first.file
            || p.root_path != first.root_path
            || p.root != first.root
            || p.namespace != first.namespace
            || p.root_mode != first.root_mode
            || p.namespace_mode != first.namespace_mode
            || p.kind != kind
            || p.relative_path != path
            || p.attempt
                != if kind == AllocationKind::Directory {
                    0
                } else {
                    last.attempt
                }
            || !same_parent
        {
            return corrupt();
        }
    }
    Ok(())
}
fn read(c: &Connection, id: i64) -> Result<PreparedChain> {
    let raw: String = c.query_row(
        "SELECT observation FROM allocation_intents WHERE allocation_id=?1",
        [id],
        |r| r.get(0),
    )?;
    let first = ChainPlan::decode(&raw)?;
    if first.batch <= 0 || first.id() != id {
        return corrupt();
    }
    let mut plans = Vec::new();
    let mut authorization = None;
    for slot in 0..first.count {
        type PendingRow = (
            i64,
            i64,
            i64,
            i64,
            String,
            String,
            String,
            String,
            i64,
            Option<String>,
        );
        let (job, kind, file, attempt, root, path, auth, obs, phase, receipt): PendingRow = c
            .query_row(
                concat!(
                    "SELECT job_id,kind,file_index,attempt,root_path,relative_path,",
                    "authorization,observation,phase,receipt FROM allocation_intents ",
                    "WHERE allocation_id=?1"
                ),
                [first.batch + slot as i64],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()?
            .ok_or(StoreError::CorruptState)?;
        let plan = ChainPlan::decode(&obs)?;
        let auth = AllocationAuthorization::decode(&auth)?;
        if plan.batch != first.batch
            || plan.slot != slot
            || plan.count != first.count
            || (job, kind, file, attempt, root, path)
                != (
                    plan.job,
                    plan.kind as i64,
                    plan.file_index(),
                    plan.attempt,
                    plan.root_path.clone(),
                    plan.relative_path.clone(),
                )
            || phase != 0
            || receipt.is_some()
            || authorization.as_ref().is_some_and(|a| *a != auth)
        {
            return corrupt();
        }
        authorization = Some(auth);
        plans.push(plan);
    }
    Ok(PreparedChain {
        authorization: authorization.unwrap(),
        plans,
    })
}
pub(super) fn read_validated(c: &Connection, id: i64) -> Result<PreparedChain> {
    let chain = read(c, id)?;
    let instance: String = c.query_row(
        "SELECT value FROM metadata WHERE key='instance_id'",
        [],
        |r| r.get(0),
    )?;
    if chain.authorization.instance_id != instance {
        return corrupt();
    }
    graph(c, &chain)?;
    Ok(chain)
}
pub(super) fn validate_pending(c: &Connection, instance: &str, id: i64) -> Result<()> {
    let chain = read(c, id)?;
    if chain.authorization.instance_id != instance {
        return corrupt();
    }
    graph(c, &chain)
}
/// Convert only the complete, exact prepared permission set. The caller's same
/// transaction must attach every receipt and normal fact, or this all rolls back.
pub(crate) fn resolve(c: &Connection, records: &[AllocationRecord]) -> Result<bool> {
    let Some(record) = records.first() else {
        return Ok(false);
    };
    let raw: String = c.query_row(
        "SELECT observation FROM allocation_intents WHERE allocation_id=?1",
        [record.id],
        |r| r.get(0),
    )?;
    if !raw.starts_with("P1;") {
        return Ok(false);
    }
    let chain = read(c, record.id)?;
    custody::require_normal_effects(c, chain.plans.first().ok_or(StoreError::CorruptState)?.job)?;
    graph(c, &chain)?;
    chain.check_records(records)?;
    for r in records {
        c.execute(
            concat!(
                "UPDATE allocation_intents SET observation=?2,phase=1,receipt=?3 ",
                "WHERE allocation_id=?1"
            ),
            params![
                r.id,
                r.observation.encode()?,
                r.receipt.as_ref().unwrap().encode()?
            ],
        )?;
    }
    Ok(true)
}
impl Store {
    pub fn prepare_destination_chain(
        &self,
        mut chain: PreparedChain,
        checkpoint: AllocationCheckpoint,
    ) -> Result<PreparedChain> {
        self.call(move |db| {
            if chain.plans.iter().any(|p| p.batch != 0) {
                return corrupt();
            }
            let leaf = chain
                .plans
                .last()
                .ok_or(StoreError::InvalidContext)?
                .clone();
            if db.boot_allocation_fenced(leaf.job)? {
                return Err(StoreError::AllocationRecoveryRequired);
            }
            let pending = db.pending_bytes(Some((leaf.job, leaf.file)));
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            custody::require_normal_effects(&tx, leaf.job)?;
            graph(&tx, &chain)?;
            let instance: String = tx.query_row(
                "SELECT value FROM metadata WHERE key='instance_id'",
                [],
                |r| r.get(0),
            )?;
            if chain.authorization.instance_id != instance {
                return corrupt();
            }
            if cancellations::requested(&tx, leaf.job)? {
                return Err(StoreError::Cancelled);
            }
            for p in &chain.plans {
                let prior: bool = tx.query_row(
                    concat!(
                        "SELECT EXISTS(SELECT 1 FROM allocation_intents ",
                        "WHERE job_id=?1 AND kind=?2 AND file_index=?3 ",
                        "AND attempt=?4 AND relative_path=?5)"
                    ),
                    params![
                        p.job,
                        p.kind as i64,
                        p.file_index(),
                        p.attempt,
                        p.relative_path
                    ],
                    |r| r.get(0),
                )?;
                if prior {
                    return Err(StoreError::AllocationRecoveryRequired);
                }
            }
            if let (AllocationKind::Payload, Some((_, bytes))) = (leaf.kind, db.limits) {
                let claim = load_claim(&tx, leaf.job, leaf.file)?
                    .ok_or(StoreError::CorruptState)?
                    .0;
                check_retained_bytes(&tx, claim.source.size, bytes, true, pending)?;
            }
            let first: i64 =
                tx.query_row("SELECT next_id FROM allocation_sequence", [], |r| r.get(0))?;
            let next = first
                .checked_add(chain.plans.len() as i64)
                .filter(|_| first > 0)
                .ok_or(StoreError::CorruptState)?;
            for p in &mut chain.plans {
                p.batch = first;
                tx.execute(
                    concat!(
                        "INSERT INTO allocation_intents ",
                        "VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,0,NULL)"
                    ),
                    params![
                        p.id(),
                        p.job,
                        p.kind as i64,
                        p.file_index(),
                        p.attempt,
                        p.root_path,
                        p.relative_path,
                        chain.authorization.encode()?,
                        p.encode()?
                    ],
                )?;
            }
            tx.execute(
                "UPDATE allocation_sequence SET next_id=?1 WHERE singleton=1",
                [next],
            )?;
            checkpoint("destination_chain_prepare_before_commit")?;
            tx.commit()?;
            checkpoint("destination_chain_prepare_after_commit")?;
            if leaf.kind == AllocationKind::Payload {
                db.pending.remove(&(leaf.job, leaf.file));
            }
            Ok(chain)
        })
    }
    pub fn retire_destination_chain_no_create(
        &self,
        chain: &PreparedChain,
        checkpoint: AllocationCheckpoint,
    ) -> Result<()> {
        let chain = chain.clone();
        self.call(move |db| {
            let tx = db
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read(
                &tx,
                chain.plans.first().ok_or(StoreError::InvalidContext)?.id(),
            )? != chain
            {
                return corrupt();
            }
            custody::require_normal_effects(
                &tx,
                chain.plans.first().ok_or(StoreError::InvalidContext)?.job,
            )?;
            for p in &chain.plans {
                tx.execute(
                    "DELETE FROM allocation_intents WHERE allocation_id=?1",
                    [p.id()],
                )?;
            }
            checkpoint("destination_allocation_no_create_before_commit")?;
            tx.commit()?;
            checkpoint("destination_allocation_no_create_after_commit")?;
            Ok(())
        })
    }
}

impl Store {
    pub fn save_destination_chain_transfer(
        &self,
        transfer: &Transfer,
        records: &[AllocationRecord],
        checkpoint: AllocationCheckpoint,
    ) -> Result<()> {
        if !records.iter().any(|r| {
            r.observation.kind == AllocationKind::Payload
                && r.observation.job_id == transfer.job_id
                && r.observation.file_index == transfer.file_index as i64
                && r.observation.attempt == transfer.attempt
        }) {
            return Err(StoreError::InvalidContext);
        }
        let transfer = transfer.clone();
        let records = records.to_vec();
        self.call(move |db| {
            db.save_transfer_allocations_checked(&transfer, &records, Some(checkpoint))?;
            db.pending.remove(&(transfer.job_id, transfer.file_index));
            Ok(())
        })
    }
    pub fn save_destination_chain_manifest(
        &self,
        manifest: &ManifestRecord,
        records: &[AllocationRecord],
        checkpoint: AllocationCheckpoint,
    ) -> Result<()> {
        if !records.iter().any(|r| {
            r.observation.kind == AllocationKind::Manifest
                && r.observation.job_id == manifest.job_id
        }) {
            return Err(StoreError::InvalidContext);
        }
        let manifest = manifest.clone();
        let records = records.to_vec();
        self.call(move |db| {
            db.save_manifest_allocations_checked(&manifest, &records, Some(checkpoint))
        })
    }
}
