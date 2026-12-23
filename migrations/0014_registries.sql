CREATE TABLE registries (
    id UUID PRIMARY KEY,
    host TEXT NOT NULL UNIQUE,
    username TEXT NOT NULL,
    sealed_password BYTEA NOT NULL
);
