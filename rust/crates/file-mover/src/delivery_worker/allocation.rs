//! Bounded rendezvous on the inherited delivery channel. No child SQLite access.
use super::*;
use mover_store::allocations::{
    AllocationAuthorization, AllocationKind, AllocationObservation, AllocationPhase,
    AllocationReceipt, AllocationRecord,
};
pub(super) const EVENT_LIMIT: usize = 65536;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    id: i64,
    authorization: String,
    observation: String,
    phase: i64,
    receipt: Option<String>,
}
impl Wire {
    fn new(r: &AllocationRecord) -> Result<Self> {
        Ok(Self {
            id: r.id,
            authorization: r.authorization.encode()?,
            observation: r.observation.encode()?,
            phase: r.phase as i64,
            receipt: r
                .receipt
                .as_ref()
                .map(AllocationReceipt::encode)
                .transpose()?,
        })
    }
    fn decode(self) -> Result<AllocationRecord> {
        Ok(AllocationRecord {
            id: self.id,
            authorization: AllocationAuthorization::decode(&self.authorization)?,
            observation: AllocationObservation::decode(&self.observation)?,
            phase: match self.phase {
                0 => AllocationPhase::Prepared,
                1 => AllocationPhase::Receipted,
                _ => return Err("invalid allocation phase".into()),
            },
            receipt: self
                .receipt
                .as_deref()
                .map(AllocationReceipt::decode)
                .transpose()?,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Prepare { observation: String },
    Receipt { record: Wire, receipt: String },
    NoCreate { record: Wire },
    Existing { observation: String, object: String },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Envelope {
    allocation_event: Event,
    version: u32,
    sequence: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    version: u32,
    sequence: u64,
    record: Option<Wire>,
}
pub(super) struct Scope {
    template: Transfer,
    manifest: bool,
}
impl Scope {
    pub(super) fn command(command: &Operation) -> Result<Self> {
        let (assignment, restart, manifest) = match command {
            Operation::Prepare { assignment } => (assignment, false, false),
            Operation::Restart { assignment } => (assignment, true, false),
            Operation::Manifest {
                assignment,
                manifest,
            } if manifest.phase == 0 => (assignment, false, true),
            _ => return Err("allocation exchange outside create command".into()),
        };
        let (mut template, _, embedded) = assignment.clone().decode()?;
        if embedded.is_some() {
            return Err("unexpected embedded manifest".into());
        }
        if restart {
            template.attempt += 1;
        }
        Ok(Self { template, manifest })
    }
    pub(super) fn complete(&self, records: &[AllocationRecord]) -> Result<()> {
        let required = if self.manifest {
            AllocationKind::Manifest
        } else {
            AllocationKind::Payload
        };
        if !records.iter().any(|r| r.observation.kind == required)
            || records.iter().any(|r| {
                r.phase != AllocationPhase::Receipted
                    || r.receipt.is_none()
                    || !self.allows(&r.observation)
            })
        {
            return Err("create receipt lacks committed allocation receipts".into());
        }
        Ok(())
    }
    fn allows(&self, o: &AllocationObservation) -> bool {
        let t = &self.template;
        if o.job_id != t.job_id || o.root_path != t.destination_root {
            return false;
        }
        let staging = if t.file_index == 0 {
            format!("{}/.staging", t.recording_directory)
        } else {
            format!("{}/.staging/{}", t.recording_directory, t.file_index)
        };
        match o.kind {
            AllocationKind::Claim => false,
            AllocationKind::Manifest => {
                self.manifest
                    && o.attempt == t.attempt
                    && o.relative_path
                        == format!("{}/.staging/COMMITTED.part", t.recording_directory)
            }
            AllocationKind::Payload => {
                !self.manifest
                    && o.file_index == t.file_index as i64
                    && o.attempt == t.attempt
                    && o.relative_path == format!("{staging}/{}.part", t.attempt)
            }
            AllocationKind::Directory => {
                !self.manifest
                    && (o.relative_path == t.recording_directory
                        || o.relative_path == staging
                        || o.relative_path == format!("{}/.staging", t.recording_directory)
                        || format!("{}/{}", t.recording_directory, t.relative_name)
                            .starts_with(&(o.relative_path.clone() + "/")))
            }
        }
    }
}
impl Session {
    pub(super) fn allocation_auth(&self) -> Result<AllocationAuthorization> {
        let source = self
            .source_authorization
            .as_ref()
            .ok_or("source authorization required")?;
        let receipt: mover_fs::EnrollmentReceipt = serde_json::from_str(
            &source
                .enrollment
                .as_ref()
                .ok_or("enrollment required")?
                .receipt,
        )?;
        receipt.validate(source)?;
        let dest = self
            .destination_authorization
            .as_ref()
            .ok_or("destination authorization required")?;
        Ok(AllocationAuthorization {
            instance_id: receipt.state_instance_id,
            worker_epoch: self.worker_epoch.clone(),
            binding: dest.binding.encode(),
            scope_pin: dest.observation.clone(),
        })
    }
    pub(super) fn allocation_event(
        &mut self,
        store: &Store,
        scope: &Scope,
        envelope: Envelope,
    ) -> Result<()> {
        if envelope.version != 2 || envelope.sequence != self.sequence {
            return Err("allocation event sequence mismatch".into());
        }
        let auth = self.allocation_auth()?;
        let record = match envelope.allocation_event {
            Event::Prepare { observation } => {
                let obs = AllocationObservation::decode(&observation)?;
                if !scope.allows(&obs) {
                    return Err("allocation scope mismatch".into());
                }
                let record = store
                    .prepare_destination_allocation(auth, obs, mover_fs::allocation::checkpoint)
                    .map_err(store_error)?;
                self.allocations.push(record.clone());
                Some(record)
            }
            Event::Receipt { record, receipt } => {
                let record = record.decode()?;
                let receipt = AllocationReceipt::decode(&receipt)?;
                let slot = self
                    .allocations
                    .iter()
                    .position(|r| *r == record)
                    .ok_or("allocation receipt has no current preparation")?;
                if record.authorization != auth || !scope.allows(&record.observation) {
                    return Err("allocation receipt scope mismatch".into());
                }
                let record = store.receipt_destination_allocation(
                    &record,
                    receipt,
                    mover_fs::allocation::checkpoint,
                )?;
                self.allocations[slot] = record.clone();
                Some(record)
            }
            Event::NoCreate { record } => {
                let record = record.decode()?;
                let slot = self
                    .allocations
                    .iter()
                    .position(|r| *r == record)
                    .ok_or("allocation NoCreate has no current preparation")?;
                if record.authorization != auth
                    || !scope.allows(&record.observation)
                    || record.phase != AllocationPhase::Prepared
                    || record.receipt.is_some()
                {
                    return Err("allocation NoCreate scope mismatch".into());
                }
                store.retire_destination_allocation_no_create(
                    &record,
                    mover_fs::allocation::checkpoint,
                )?;
                self.allocations.remove(slot);
                None
            }
            Event::Existing {
                observation,
                object,
            } => {
                let obs = AllocationObservation::decode(&observation)?;
                if obs.kind != AllocationKind::Directory || !scope.allows(&obs) {
                    return Err("shared directory scope mismatch".into());
                }
                let object = ObjectIdentity::decode(&object).ok_or("invalid directory identity")?;
                if let Some(record) =
                    store.validate_destination_directory(obs.job_id, &obs.relative_path, &object)?
                    && record.phase == AllocationPhase::Receipted
                    && !self.allocations.iter().any(|r| r.id == record.id)
                {
                    self.allocations.push(record);
                }
                None
            }
        };
        write_frame(
            &mut self.channel,
            &serde_json::to_vec(&Ack {
                version: 2,
                sequence: self.sequence,
                record: record.as_ref().map(Wire::new).transpose()?,
            })?,
            EVENT_LIMIT,
        )
    }
}
pub(super) struct ChildSink<'a> {
    pub(super) channel: &'a mut UnixStream,
    pub(super) sequence: u64,
    pub(super) authorization: AllocationAuthorization,
}
impl ChildSink<'_> {
    fn exchange(&mut self, event: Event) -> Result<Option<AllocationRecord>> {
        write_frame(
            self.channel,
            &serde_json::to_vec(&Envelope {
                version: 2,
                sequence: self.sequence,
                allocation_event: event,
            })?,
            EVENT_LIMIT,
        )?;
        let bytes = child_frame(self.channel)?.ok_or("allocation acknowledgement missing")?;
        if bytes.len() > EVENT_LIMIT {
            return Err("allocation acknowledgement too large".into());
        }
        let ack: Ack = serde_json::from_slice(&bytes)?;
        if ack.version != 2 || ack.sequence != self.sequence {
            return Err("allocation acknowledgement sequence mismatch".into());
        }
        ack.record.map(Wire::decode).transpose()
    }
}
impl mover_fs::allocation::AllocationSink for ChildSink<'_> {
    fn prepare(&mut self, obs: &AllocationObservation) -> Result<AllocationRecord> {
        let record = self
            .exchange(Event::Prepare {
                observation: obs.encode()?,
            })?
            .ok_or("missing prepared allocation")?;
        if record.authorization != self.authorization
            || record.observation != *obs
            || record.phase != AllocationPhase::Prepared
            || record.receipt.is_some()
            || record.id <= 0
        {
            return Err("allocation acknowledgement authority mismatch".into());
        }
        Ok(record)
    }
    fn no_create(&mut self, record: &AllocationRecord) -> Result<()> {
        if self
            .exchange(Event::NoCreate {
                record: Wire::new(record)?,
            })?
            .is_some()
        {
            return Err("invalid NoCreate acknowledgement".into());
        }
        Ok(())
    }
    fn receipt(&mut self, record: &AllocationRecord, receipt: &AllocationReceipt) -> Result<()> {
        let ack = self
            .exchange(Event::Receipt {
                record: Wire::new(record)?,
                receipt: receipt.encode()?,
            })?
            .ok_or("missing allocation receipt acknowledgement")?;
        let mut expected = record.clone();
        expected.phase = AllocationPhase::Receipted;
        expected.receipt = Some(receipt.clone());
        if ack != expected {
            return Err("allocation receipt acknowledgement mismatch".into());
        }
        Ok(())
    }
    fn existing(&mut self, obs: &AllocationObservation, object: &ObjectIdentity) -> Result<()> {
        if self
            .exchange(Event::Existing {
                observation: obs.encode()?,
                object: object.encode(),
            })?
            .is_some()
        {
            return Err("invalid shared directory acknowledgement".into());
        }
        Ok(())
    }
}

fn store_error(error: mover_store::StoreError) -> Box<dyn std::error::Error> {
    if matches!(error, mover_store::StoreError::Cancelled) {
        Box::new(DeliveryCancelled)
    } else {
        Box::new(error)
    }
}
pub(super) fn save_transfer(
    store: &Store,
    t: &Transfer,
    allocations: &mut Vec<AllocationRecord>,
) -> Result<()> {
    let records = std::mem::take(allocations);
    store
        .save_allocated_transfer(t, &records)
        .map_err(store_error)?;
    mover_fs::allocation::attached(&records)
}
pub(super) fn save_manifest(
    store: &Store,
    m: &ManifestRecord,
    allocations: &mut Vec<AllocationRecord>,
) -> Result<()> {
    let records = std::mem::take(allocations);
    store
        .save_allocated_manifest(m, &records)
        .map_err(store_error)?;
    mover_fs::allocation::attached(&records)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_policy_cancellation_is_not_a_delivery_failure() {
        assert!(store_error(mover_store::StoreError::Cancelled).is::<DeliveryCancelled>());
        let capacity = store_error(mover_store::StoreError::AdmissionFull);
        assert!(capacity.is::<mover_store::StoreError>());
    }
    fn record() -> AllocationRecord {
        let id = |inode| ObjectIdentity {
            device: 1,
            inode,
            uid: 1000,
            size: 0,
            modified_seconds: 1,
            modified_nanos: 0,
            links: 1,
        };
        AllocationRecord {
            id: 1,
            authorization: AllocationAuthorization {
                instance_id: "a".repeat(32),
                worker_epoch: "epoch".into(),
                binding: "binding".into(),
                scope_pin: "pin".into(),
            },
            observation: AllocationObservation {
                kind: AllocationKind::Payload,
                job_id: 1,
                file_index: 0,
                attempt: 1,
                root_path: "/destination".into(),
                relative_path: "1/.staging/1.part".into(),
                root: id(10),
                parent: id(11),
                namespace: id(12),
                directory_modes: [0o755, 0o700, 0o700],
                source_name: None,
                source: None,
                expected_size: None,
                size_policy_enabled: false,
            },
            phase: AllocationPhase::Prepared,
            receipt: None,
        }
    }
    fn scope() -> Scope {
        let r = record();
        let o = r.observation;
        Scope {
            template: Transfer {
                job_id: 1,
                recording_directory: "1".into(),
                file_index: 0,
                attempt: 1,
                destination_root: o.root_path,
                relative_name: "nested/data".into(),
                root: o.root,
                area: o.parent.clone(),
                parent: o.parent.clone(),
                staging_directory: o.parent,
                stage: o.namespace,
                sha256: None,
                phase: TransferPhase::Intent,
            },
            manifest: false,
        }
    }
    #[test]
    fn create_cannot_complete_without_a_receipted_in_scope_payload() {
        let scope = scope();
        let mut r = record();
        assert!(scope.complete(&[]).is_err());
        assert!(scope.complete(&[r.clone()]).is_err());
        r.phase = AllocationPhase::Receipted;
        let mut object = r.observation.root.clone();
        object.inode = 20;
        r.receipt = Some(AllocationReceipt {
            allocation_id: r.id,
            descriptor_sha256: mover_store::allocations::allocation_digest(
                &r.authorization,
                &r.observation,
            )
            .unwrap(),
            object,
            mode: 0o600,
            synced: true,
        });
        scope.complete(&[r.clone()]).unwrap();
        r.observation.file_index = 1;
        assert!(scope.complete(&[r]).is_err());
    }
    #[test]
    fn normal_message_scope_rejects_cross_job_root_attempt_and_class() {
        let scope = scope();
        let good = record().observation;
        assert!(scope.allows(&good));
        for case in 0..4 {
            let mut bad = good.clone();
            match case {
                0 => bad.job_id = 2,
                1 => bad.root_path = "/other".into(),
                2 => bad.attempt = 2,
                _ => bad.kind = AllocationKind::Manifest,
            }
            assert!(!scope.allows(&bad));
        }
    }
    #[test]
    fn maximum_canonical_allocation_frames_fit_the_private_event_bound() {
        let mut r = record();
        r.authorization.worker_epoch = "e".repeat(4096);
        r.authorization.binding = "b".repeat(4096);
        r.authorization.scope_pin = "p".repeat(2048);
        r.observation.root_path = format!("/{}", "r".repeat(8191));
        let receipt = AllocationReceipt {
            allocation_id: r.id,
            descriptor_sha256: mover_store::allocations::allocation_digest(
                &r.authorization,
                &r.observation,
            )
            .unwrap(),
            object: r.observation.root.clone(),
            mode: 0o600,
            synced: true,
        };
        let event = Envelope {
            version: 2,
            sequence: 2048,
            allocation_event: Event::Receipt {
                record: Wire::new(&r).unwrap(),
                receipt: receipt.encode().unwrap(),
            },
        };
        assert!(serde_json::to_vec(&event).unwrap().len() <= EVENT_LIMIT);
        let ack = Ack {
            version: 2,
            sequence: 2048,
            record: Some(Wire::new(&r).unwrap()),
        };
        assert!(serde_json::to_vec(&ack).unwrap().len() <= EVENT_LIMIT);
    }
    #[test]
    fn no_create_is_a_scoped_event_and_cannot_complete_a_payload_command() {
        let record = record();
        let event = Envelope {
            version: 2,
            sequence: 1,
            allocation_event: Event::NoCreate {
                record: Wire::new(&record).unwrap(),
            },
        };
        let bytes = serde_json::to_vec(&event).unwrap();
        assert!(bytes.len() <= EVENT_LIMIT);
        let parsed: Envelope = serde_json::from_slice(&bytes).unwrap();
        let Event::NoCreate { record: wire } = parsed.allocation_event else {
            panic!("NoCreate event changed")
        };
        assert_eq!(wire.decode().unwrap(), record);
        assert!(scope().complete(&[]).is_err());
    }
    #[test]
    fn acknowledgement_cannot_grant_an_attached_or_retiring_create() {
        let r = record();
        for phase in [2, 3, 99] {
            let mut wire = Wire::new(&r).unwrap();
            wire.phase = phase;
            assert!(wire.decode().is_err());
        }
    }
}
