CREATE TABLE environment_entries (
    application_id UUID NOT NULL REFERENCES applications (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    value TEXT,
    sealed_value BYTEA,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (application_id, name),
    CHECK ((value IS NULL) <> (sealed_value IS NULL))
);

CREATE TABLE secret_key_checks (
    is_current BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (is_current),
    sealed_value BYTEA NOT NULL
);

ALTER TABLE applications
    ADD COLUMN environment_revision INTEGER NOT NULL DEFAULT 0;

ALTER TABLE deployments
    ADD COLUMN environment_revision INTEGER NOT NULL DEFAULT 0;
