CREATE TABLE application_backups (
    id UUID PRIMARY KEY,
    application_id UUID NOT NULL REFERENCES applications (id),
    kind TEXT NOT NULL CHECK (kind IN ('manual', 'before_restore')),
    volumes TEXT[] NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    size_bytes BIGINT,
    CHECK (size_bytes IS NULL OR finished_at IS NOT NULL)
);

CREATE INDEX application_backups_application
    ON application_backups (application_id, created_at DESC);
CREATE UNIQUE INDEX application_backups_unfinished
    ON application_backups (application_id, kind) WHERE finished_at IS NULL;

CREATE TABLE application_restores (
    application_id UUID PRIMARY KEY REFERENCES applications (id),
    backup_id UUID NOT NULL REFERENCES application_backups (id) ON DELETE CASCADE,
    safety_backup_id UUID REFERENCES application_backups (id) ON DELETE CASCADE,
    is_failed BOOLEAN NOT NULL DEFAULT FALSE
);
