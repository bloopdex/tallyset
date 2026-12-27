-- Progressive delivery (ADR-008).

CREATE TABLE rollouts (
    id INTEGER PRIMARY KEY,
    application_id INTEGER NOT NULL REFERENCES applications(id),
    environment_id INTEGER NOT NULL REFERENCES environments(id),
    -- The version being rolled out, and the head it started from (none in an empty environment).
    version_id INTEGER NOT NULL REFERENCES versions(id),
    baseline_version_id INTEGER REFERENCES versions(id),
    -- Policy (tallyset_core::rollout::Policy) and selector, as JSON.
    policy TEXT NOT NULL,
    selector TEXT NOT NULL DEFAULT '{}',
    state TEXT NOT NULL CHECK (state IN ('pending_approval', 'scheduled', 'running', 'paused', 'completed', 'aborted', 'rolled_back')),
    step INTEGER NOT NULL DEFAULT 0,
    step_started_at TEXT,
    start_at TEXT,
    message TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_by_user INTEGER NOT NULL REFERENCES users(id),
    approved_by TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    ended_at TEXT,
    -- On abort or rollback: the version that restored the baseline's content.
    restored_version_id INTEGER REFERENCES versions(id)
);

-- At most one open rollout per application and environment.
CREATE UNIQUE INDEX rollouts_one_open ON rollouts (application_id, environment_id)
    WHERE state IN ('pending_approval', 'scheduled', 'running', 'paused');

-- Everything that happened to a rollout, by whom (NULL: the server, by policy), with the counts behind it.
CREATE TABLE rollout_events (
    id INTEGER PRIMARY KEY,
    rollout_id INTEGER NOT NULL REFERENCES rollouts(id),
    at TEXT NOT NULL,
    actor TEXT,
    action TEXT NOT NULL,
    step INTEGER NOT NULL,
    percent INTEGER NOT NULL,
    detail TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX rollout_events_rollout ON rollout_events (rollout_id, id);

CREATE TRIGGER rollout_events_immutable_u BEFORE UPDATE ON rollout_events BEGIN SELECT RAISE(ABORT, 'rollout history is append-only'); END;
CREATE TRIGGER rollout_events_immutable_d BEFORE DELETE ON rollout_events BEGIN SELECT RAISE(ABORT, 'rollout history is append-only'); END;
