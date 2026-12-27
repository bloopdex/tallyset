-- Retention (ADR-009). Per-instance adoption history can be pruned, but only by a recorded run and
-- only before that run's cutoff: the database refuses any other delete. The runs are append-only.
CREATE TABLE retention_runs (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    actor TEXT NOT NULL,
    cutoff TEXT NOT NULL CHECK (cutoff < at),
    adoption_events INTEGER NOT NULL,
    consumers INTEGER NOT NULL
);
CREATE TRIGGER retention_runs_immutable_u BEFORE UPDATE ON retention_runs BEGIN SELECT RAISE(ABORT, 'retention runs are append-only'); END;
CREATE TRIGGER retention_runs_immutable_d BEFORE DELETE ON retention_runs BEGIN SELECT RAISE(ABORT, 'retention runs are append-only'); END;

DROP TRIGGER adoption_events_immutable_d;
CREATE TRIGGER adoption_events_immutable_d BEFORE DELETE ON adoption_events
    WHEN OLD.at >= (SELECT COALESCE(MAX(cutoff), '') FROM retention_runs)
    BEGIN SELECT RAISE(ABORT, 'adoption history is append-only'); END;

-- An API token made with another token records it, so revoking a token revokes what it made.
ALTER TABLE tokens ADD COLUMN parent_id INTEGER REFERENCES tokens(id);
