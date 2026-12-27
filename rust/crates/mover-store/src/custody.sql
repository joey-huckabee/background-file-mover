-- Schema 20: preserve reservation facts, separate exclusive active permits.
CREATE TABLE reservations_v20 (
    source_root_id TEXT NOT NULL,
    source_relative_path TEXT NOT NULL,
    job_id INTEGER NOT NULL,
    file_index INTEGER NOT NULL,
    PRIMARY KEY(job_id,file_index),
    FOREIGN KEY(job_id,file_index) REFERENCES files(job_id,file_index)
);
INSERT INTO reservations_v20 SELECT * FROM reservations;
DROP TABLE reservations;
ALTER TABLE reservations_v20 RENAME TO reservations;
CREATE INDEX reservation_paths ON reservations(source_root_id,source_relative_path,job_id);
CREATE TABLE active_source_reservations (
    source_root_id TEXT NOT NULL,
    source_relative_path TEXT NOT NULL,
    job_id INTEGER NOT NULL,
    file_index INTEGER NOT NULL,
    PRIMARY KEY(source_root_id,source_relative_path),
    UNIQUE(job_id,file_index),
    FOREIGN KEY(job_id,file_index) REFERENCES reservations(job_id,file_index) ON DELETE CASCADE
);
INSERT INTO active_source_reservations SELECT * FROM reservations;
CREATE TABLE custody_resolution_sequence (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    next_id INTEGER NOT NULL CHECK(next_id>0)
);
INSERT INTO custody_resolution_sequence VALUES(1,1);
CREATE TABLE custody_resolution_audit (
    operation_id INTEGER PRIMARY KEY CHECK(operation_id>0),
    job_id INTEGER NOT NULL REFERENCES jobs(job_id),
    request_id TEXT NOT NULL UNIQUE CHECK(length(request_id)=36),
    action INTEGER NOT NULL CHECK(action BETWEEN 0 AND 3),
    record TEXT NOT NULL CHECK(length(record)>0)
);
CREATE INDEX custody_audit_jobs ON custody_resolution_audit(job_id,operation_id);
CREATE TABLE custody_resolution_members (
    operation_id INTEGER NOT NULL REFERENCES custody_resolution_audit(operation_id),
    fact_kind INTEGER NOT NULL CHECK(fact_kind BETWEEN 0 AND 7),
    fact_key TEXT NOT NULL CHECK(length(fact_key) BETWEEN 1 AND 16384),
    allocation_id INTEGER CHECK(allocation_id IS NULL OR allocation_id>0),
    record TEXT NOT NULL CHECK(length(record)>0),
    PRIMARY KEY(operation_id,fact_kind,fact_key),
    CHECK((fact_kind=0 AND allocation_id IS NOT NULL) OR
          (fact_kind!=0 AND allocation_id IS NULL))
);
CREATE INDEX custody_member_allocations ON custody_resolution_members(allocation_id);
CREATE TABLE job_quarantines (
    job_id INTEGER PRIMARY KEY REFERENCES jobs(job_id),
    operation_id INTEGER NOT NULL UNIQUE REFERENCES custody_resolution_audit(operation_id),
    state INTEGER NOT NULL CHECK(state IN (0,1)),
    resolved_by INTEGER REFERENCES custody_resolution_audit(operation_id),
    record TEXT NOT NULL CHECK(length(record)>0),
    CHECK((state=0 AND resolved_by IS NULL) OR (state=1 AND resolved_by IS NOT NULL))
);
CREATE TABLE quarantine_work_cancellations (
    job_id INTEGER PRIMARY KEY REFERENCES job_quarantines(job_id)
        DEFERRABLE INITIALLY DEFERRED,
    operation_id INTEGER NOT NULL REFERENCES custody_resolution_audit(operation_id),
    record TEXT NOT NULL CHECK(length(record)>0)
);
CREATE TABLE quarantine_claim_fences (
    job_id INTEGER NOT NULL REFERENCES job_quarantines(job_id),
    source_scope TEXT NOT NULL CHECK(length(source_scope) BETWEEN 1 AND 16384),
    fence_key TEXT NOT NULL CHECK(length(fence_key) BETWEEN 1 AND 16384),
    kind INTEGER NOT NULL CHECK(kind IN (0,1)),
    device TEXT,
    inode TEXT,
    private_name TEXT,
    record TEXT NOT NULL CHECK(length(record)>0),
    birth_time TEXT CHECK(birth_time IS NULL OR kind=0),
    PRIMARY KEY(job_id,source_scope,fence_key),
    CHECK((kind=0 AND device IS NOT NULL AND inode IS NOT NULL AND private_name IS NULL)
       OR (kind=1 AND device IS NULL AND inode IS NULL AND private_name IS NOT NULL))
);
CREATE INDEX quarantine_objects ON quarantine_claim_fences(source_scope,device,inode);
CREATE INDEX quarantine_names ON quarantine_claim_fences(source_scope,private_name);
CREATE TABLE source_path_releases (
    operation_id INTEGER NOT NULL REFERENCES custody_resolution_audit(operation_id),
    job_id INTEGER NOT NULL REFERENCES job_quarantines(job_id),
    source_scope TEXT NOT NULL CHECK(length(source_scope) BETWEEN 1 AND 16384),
    source_path TEXT NOT NULL CHECK(length(source_path) BETWEEN 1 AND 16384),
    fact_kind INTEGER NOT NULL CHECK(fact_kind BETWEEN 0 AND 7),
    fact_key TEXT NOT NULL CHECK(length(fact_key) BETWEEN 1 AND 16384),
    fact_digest TEXT NOT NULL CHECK(length(fact_digest)=64),
    record TEXT NOT NULL CHECK(length(record)>0),
    PRIMARY KEY(operation_id,source_scope,source_path,fact_kind,fact_key)
);
CREATE INDEX source_release_paths ON source_path_releases(source_scope,source_path,job_id);
CREATE INDEX source_release_jobs ON source_path_releases
    (job_id,operation_id,source_scope,source_path,fact_kind,fact_key);

-- Optional diagnostic timing, not effect authorization. Predecessor rows have
-- unknown start times. New pending intents are stamped inside their prepare
-- transaction, and no timing row remains after attach or retirement/deletion.
CREATE TABLE allocation_problem_starts (
    allocation_id INTEGER PRIMARY KEY REFERENCES allocation_intents(allocation_id)
        ON DELETE CASCADE,
    started_at INTEGER NOT NULL CHECK(typeof(started_at)='integer' AND started_at>=0)
);
CREATE TRIGGER allocation_problem_started AFTER INSERT ON allocation_intents
WHEN NEW.phase!=2 BEGIN
    INSERT INTO allocation_problem_starts VALUES(NEW.allocation_id,unixepoch());
END;
CREATE TRIGGER allocation_problem_attached AFTER UPDATE OF phase ON allocation_intents
WHEN NEW.phase=2 BEGIN
    DELETE FROM allocation_problem_starts WHERE allocation_id=NEW.allocation_id;
END;
