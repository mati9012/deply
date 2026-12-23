CREATE TABLE github_connections (
    is_current BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (is_current),
    app_id BIGINT NOT NULL,
    slug TEXT NOT NULL,
    owner TEXT NOT NULL,
    sealed_private_key BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
