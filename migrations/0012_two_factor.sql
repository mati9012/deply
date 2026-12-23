ALTER TABLE users
    ADD COLUMN sealed_two_factor_secret BYTEA,
    ADD COLUMN pending_two_factor_secret BYTEA,
    ADD COLUMN last_two_factor_step BIGINT NOT NULL DEFAULT 0;
