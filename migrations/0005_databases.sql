CREATE TABLE databases (
    id UUID PRIMARY KEY,
    project_id UUID NOT NULL REFERENCES projects (id),
    name TEXT NOT NULL,
    sealed_password BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ready_at TIMESTAMPTZ,
    restoring_backup_id UUID,
    is_restore_failed BOOLEAN NOT NULL DEFAULT FALSE,
    UNIQUE (project_id, name)
);

CREATE TABLE backups (
    id UUID PRIMARY KEY,
    database_id UUID NOT NULL REFERENCES databases (id),
    kind TEXT NOT NULL CHECK (kind IN ('daily', 'manual', 'before_restore')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    size_bytes BIGINT,
    CHECK (size_bytes IS NULL OR finished_at IS NOT NULL)
);

CREATE INDEX backups_database ON backups (database_id, created_at DESC);
CREATE UNIQUE INDEX backups_unfinished ON backups (database_id, kind) WHERE finished_at IS NULL;

ALTER TABLE databases
    ADD FOREIGN KEY (restoring_backup_id) REFERENCES backups (id);

ALTER TABLE environment_entries
    ADD COLUMN database_id UUID REFERENCES databases (id);

CREATE INDEX environment_entries_database ON environment_entries (database_id);

CREATE OR REPLACE VIEW application_details AS
SELECT
    applications.*,
    projects.name AS project_name,
    (
        SELECT domains.hostname FROM domains
        WHERE domains.application_id = applications.id
            AND domains.certificate_expires_at > now()
        ORDER BY domains.created_at
        LIMIT 1
    ) AS domain,
    databases.id AS database_id,
    databases.name AS database_name
FROM applications
JOIN projects ON projects.id = applications.project_id
LEFT JOIN environment_entries
    ON environment_entries.application_id = applications.id
    AND environment_entries.database_id IS NOT NULL
LEFT JOIN databases ON databases.id = environment_entries.database_id;
