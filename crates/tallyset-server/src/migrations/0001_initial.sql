CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE environments (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    position INTEGER NOT NULL,
    protected INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    UNIQUE (project_id, slug)
);

CREATE TABLE applications (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (project_id, slug)
);

-- Immutable.
CREATE TABLE schema_versions (
    id INTEGER PRIMARY KEY,
    application_id INTEGER NOT NULL REFERENCES applications(id),
    version INTEGER NOT NULL,
    body TEXT NOT NULL,
    hash TEXT NOT NULL,
    author TEXT NOT NULL,
    message TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (application_id, version)
);

-- Immutable.
CREATE TABLE versions (
    id INTEGER PRIMARY KEY,
    application_id INTEGER NOT NULL REFERENCES applications(id),
    environment_id INTEGER NOT NULL REFERENCES environments(id),
    seq INTEGER NOT NULL,
    content TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    schema_version_id INTEGER NOT NULL REFERENCES schema_versions(id),
    parent_id INTEGER REFERENCES versions(id),
    rollback_of INTEGER REFERENCES versions(id),
    promoted_from INTEGER REFERENCES versions(id),
    author TEXT NOT NULL,
    message TEXT NOT NULL,
    warnings TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (application_id, environment_id, seq)
);

-- The published version of each application in each environment.
CREATE TABLE heads (
    application_id INTEGER NOT NULL REFERENCES applications(id),
    environment_id INTEGER NOT NULL REFERENCES environments(id),
    version_id INTEGER NOT NULL REFERENCES versions(id),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (application_id, environment_id)
);

CREATE TABLE consumers (
    id INTEGER PRIMARY KEY,
    application_id INTEGER NOT NULL REFERENCES applications(id),
    environment_id INTEGER NOT NULL REFERENCES environments(id),
    instance_id TEXT NOT NULL,
    app_version TEXT,
    schema_version INTEGER,
    labels TEXT NOT NULL DEFAULT '{}',
    first_seen TEXT NOT NULL,
    last_seen TEXT NOT NULL,
    running_version_id INTEGER REFERENCES versions(id),
    UNIQUE (application_id, environment_id, instance_id)
);

-- Current state per (consumer, version).
CREATE TABLE adoptions (
    consumer_id INTEGER NOT NULL REFERENCES consumers(id),
    version_id INTEGER NOT NULL REFERENCES versions(id),
    state TEXT NOT NULL,
    reason TEXT,
    updated_at TEXT NOT NULL,
    delivered_at TEXT,
    applied_at TEXT,
    confirmed_at TEXT,
    rejected_at TEXT,
    failed_at TEXT,
    PRIMARY KEY (consumer_id, version_id)
);
CREATE INDEX adoptions_by_version ON adoptions (version_id, state);

-- Immutable: every report received, including duplicates and ignored ones.
CREATE TABLE adoption_events (
    id INTEGER PRIMARY KEY,
    consumer_id INTEGER NOT NULL REFERENCES consumers(id),
    version_id INTEGER NOT NULL REFERENCES versions(id),
    state TEXT NOT NULL,
    outcome TEXT NOT NULL,
    reason TEXT,
    at TEXT NOT NULL
);
CREATE INDEX adoption_events_by_consumer ON adoption_events (consumer_id, id);

CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    is_admin INTEGER NOT NULL DEFAULT 0,
    disabled INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

CREATE TABLE memberships (
    user_id INTEGER NOT NULL REFERENCES users(id),
    project_id INTEGER NOT NULL REFERENCES projects(id),
    role TEXT NOT NULL CHECK (role IN ('viewer', 'maintainer', 'approver', 'owner')),
    PRIMARY KEY (user_id, project_id)
);

CREATE TABLE sessions (
    id_hash TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    csrf TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE tokens (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('api', 'consumer')),
    name TEXT NOT NULL,
    hash TEXT NOT NULL UNIQUE,
    prefix TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id),
    application_id INTEGER REFERENCES applications(id),
    environment_id INTEGER REFERENCES environments(id),
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT,
    revoked_at TEXT,
    last_used_at TEXT
);

-- Immutable.
CREATE TABLE audit_events (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    project_id INTEGER,
    target TEXT NOT NULL,
    details TEXT NOT NULL
);
CREATE INDEX audit_by_project ON audit_events (project_id, id);

-- History is append-only, enforced by the database as well as by the code (tests/immutability.rs).
CREATE TRIGGER versions_immutable_u BEFORE UPDATE ON versions BEGIN SELECT RAISE(ABORT, 'versions are immutable'); END;
CREATE TRIGGER versions_immutable_d BEFORE DELETE ON versions BEGIN SELECT RAISE(ABORT, 'versions are immutable'); END;
CREATE TRIGGER schema_versions_immutable_u BEFORE UPDATE ON schema_versions BEGIN SELECT RAISE(ABORT, 'schema versions are immutable'); END;
CREATE TRIGGER schema_versions_immutable_d BEFORE DELETE ON schema_versions BEGIN SELECT RAISE(ABORT, 'schema versions are immutable'); END;
CREATE TRIGGER audit_events_immutable_u BEFORE UPDATE ON audit_events BEGIN SELECT RAISE(ABORT, 'the audit log is append-only'); END;
CREATE TRIGGER audit_events_immutable_d BEFORE DELETE ON audit_events BEGIN SELECT RAISE(ABORT, 'the audit log is append-only'); END;
CREATE TRIGGER adoption_events_immutable_u BEFORE UPDATE ON adoption_events BEGIN SELECT RAISE(ABORT, 'adoption history is append-only'); END;
CREATE TRIGGER adoption_events_immutable_d BEFORE DELETE ON adoption_events BEGIN SELECT RAISE(ABORT, 'adoption history is append-only'); END;
