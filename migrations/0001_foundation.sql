CREATE TABLE users (
    id UUID PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL UNIQUE DEFAULT 'owner' CHECK (role = 'owner'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE setup_codes (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    code_hash TEXT NOT NULL,
    remaining_attempts INTEGER NOT NULL CHECK (remaining_attempts >= 0),
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE TABLE projects (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE applications (
    id UUID PRIMARY KEY,
    project_id UUID NOT NULL REFERENCES projects (id),
    name TEXT NOT NULL,
    repository TEXT NOT NULL,
    branch TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    health_path TEXT NOT NULL,
    memory_mb INTEGER NOT NULL CHECK (memory_mb BETWEEN 64 AND 65536),
    cpu_millis INTEGER NOT NULL CHECK (cpu_millis BETWEEN 100 AND 64000),
    live_deployment_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (project_id, name)
);

CREATE TABLE deployments (
    id UUID PRIMARY KEY,
    application_id UUID NOT NULL REFERENCES applications (id),
    number INTEGER NOT NULL,
    status TEXT NOT NULL,
    commit_sha TEXT,
    image_id TEXT,
    failure_code TEXT,
    failure_message TEXT,
    idempotency_key TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    UNIQUE (application_id, number),
    UNIQUE (application_id, idempotency_key),
    UNIQUE (application_id, id)
);

CREATE UNIQUE INDEX one_active_deployment_per_application
    ON deployments (application_id)
    WHERE status IN ('queued', 'preparing', 'building', 'built', 'starting', 'health_checking', 'switching_traffic');

ALTER TABLE applications
    ADD FOREIGN KEY (id, live_deployment_id) REFERENCES deployments (application_id, id);

CREATE TABLE deployment_logs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    deployment_id UUID NOT NULL REFERENCES deployments (id) ON DELETE CASCADE,
    message TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX deployment_logs_by_deployment ON deployment_logs (deployment_id, id);

CREATE TABLE jobs (
    id UUID PRIMARY KEY,
    deployment_id UUID NOT NULL UNIQUE REFERENCES deployments (id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    run_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    error TEXT,
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ
);

CREATE INDEX runnable_jobs ON jobs (run_at) WHERE state = 'queued';

CREATE TABLE audit_logs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id UUID REFERENCES users (id),
    action TEXT NOT NULL,
    resource TEXT NOT NULL,
    ip TEXT NOT NULL,
    result TEXT NOT NULL CHECK (result IN ('success', 'failure')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
