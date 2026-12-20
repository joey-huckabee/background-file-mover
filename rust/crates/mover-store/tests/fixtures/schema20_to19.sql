-- Disposable predecessor reconstruction ONLY. Never an operational downgrade.
PRAGMA foreign_keys=OFF;
DROP TRIGGER allocation_problem_started;
DROP TRIGGER allocation_problem_attached;
DROP TABLE allocation_problem_starts;
DROP TABLE source_path_releases;
DROP TABLE quarantine_claim_fences;
DROP TABLE quarantine_work_cancellations;
DROP TABLE job_quarantines;
DROP TABLE custody_resolution_members;
DROP TABLE custody_resolution_audit;
DROP TABLE custody_resolution_sequence;
DROP TABLE active_source_reservations;
CREATE TEMP TABLE saved_reservations AS SELECT * FROM reservations;
DROP TABLE reservations;
CREATE TABLE reservations (
    source_root_id TEXT NOT NULL,
    source_relative_path TEXT NOT NULL,
    job_id INTEGER NOT NULL,
    file_index INTEGER NOT NULL,
    PRIMARY KEY(source_root_id, source_relative_path),
    FOREIGN KEY(job_id, file_index) REFERENCES files(job_id, file_index)
);
INSERT INTO reservations SELECT * FROM saved_reservations;
DROP TABLE saved_reservations;
PRAGMA user_version=19;
PRAGMA foreign_keys=ON;
