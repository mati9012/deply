ALTER TABLE applications
    ADD COLUMN is_stopped BOOLEAN NOT NULL DEFAULT FALSE;

ALTER TABLE deployments
    ADD COLUMN version INTEGER,
    ADD COLUMN replaces_version INTEGER,
    ADD COLUMN is_restore BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN port INTEGER CHECK (port BETWEEN 1 AND 65535),
    ADD COLUMN health_path TEXT,
    ADD COLUMN commit_message TEXT,
    ADD COLUMN failed_stage TEXT,
    ADD COLUMN is_cancel_requested BOOLEAN NOT NULL DEFAULT FALSE;

UPDATE deployments
SET version = deployments.number - 1,
    port = applications.port,
    health_path = applications.health_path
FROM applications
WHERE applications.id = deployments.application_id;

ALTER TABLE deployments
    ALTER COLUMN version SET NOT NULL,
    ALTER COLUMN port SET NOT NULL,
    ALTER COLUMN health_path SET NOT NULL;

CREATE TABLE deployment_stages (
    deployment_id UUID NOT NULL REFERENCES deployments (id) ON DELETE CASCADE,
    status TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (deployment_id, status)
);

ALTER TABLE jobs
    DROP CONSTRAINT jobs_state_check,
    ADD CONSTRAINT jobs_state_check
        CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled'));
