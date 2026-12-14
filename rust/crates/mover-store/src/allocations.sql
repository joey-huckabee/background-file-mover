CREATE TABLE allocation_sequence (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    next_id INTEGER NOT NULL CHECK(next_id > 0)
);
INSERT INTO allocation_sequence(singleton,next_id) VALUES(1,1);
CREATE TABLE allocation_intents (
    allocation_id INTEGER PRIMARY KEY CHECK(allocation_id > 0),
    job_id INTEGER NOT NULL REFERENCES jobs(job_id),
    kind INTEGER NOT NULL CHECK(kind BETWEEN 0 AND 3),
    file_index INTEGER NOT NULL CHECK(file_index BETWEEN -1 AND 255),
    attempt INTEGER NOT NULL CHECK(attempt >= 0),
    root_path TEXT NOT NULL CHECK(length(root_path) BETWEEN 2 AND 8192),
    relative_path TEXT NOT NULL CHECK(length(relative_path) BETWEEN 1 AND 8192),
    authorization TEXT NOT NULL CHECK(length(authorization) BETWEEN 1 AND 65536),
    observation TEXT NOT NULL CHECK(length(observation) BETWEEN 1 AND 65536),
    phase INTEGER NOT NULL CHECK(phase BETWEEN 0 AND 3),
    receipt TEXT CHECK(receipt IS NULL OR length(receipt) BETWEEN 1 AND 65536),
    UNIQUE(job_id,kind,file_index,attempt,relative_path),
    CHECK((phase = 0 AND receipt IS NULL) OR (phase IN (1,2,3) AND receipt IS NOT NULL)),
    CHECK((kind = 0 AND file_index >= 0 AND attempt = 0)
       OR (kind = 1 AND file_index = -1 AND attempt = 0)
       OR (kind = 2 AND file_index >= 0 AND attempt BETWEEN 1 AND 100)
       OR (kind = 3 AND file_index = -1 AND attempt BETWEEN 1 AND 100)),
    CHECK(phase != 3 OR kind = 0)
);
CREATE INDEX allocation_pending ON allocation_intents(phase,allocation_id);
CREATE INDEX allocation_jobs ON allocation_intents(job_id,allocation_id);
