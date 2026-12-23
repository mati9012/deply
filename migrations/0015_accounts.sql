ALTER TABLE users
    DROP CONSTRAINT users_role_key,
    DROP CONSTRAINT users_role_check,
    ALTER COLUMN role DROP DEFAULT,
    ADD CHECK (role IN ('owner', 'member'));

CREATE UNIQUE INDEX only_owner ON users (role) WHERE role = 'owner';

ALTER TABLE audit_logs DROP CONSTRAINT audit_logs_user_id_fkey;

ALTER TABLE github_connections
    ADD COLUMN user_id UUID REFERENCES users (id) ON DELETE CASCADE;

UPDATE github_connections SET user_id = (SELECT id FROM users);

ALTER TABLE github_connections
    DROP COLUMN is_current,
    ADD PRIMARY KEY (user_id);

ALTER TABLE applications
    ADD COLUMN github_user_id UUID REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN is_owner_controlled BOOLEAN NOT NULL DEFAULT TRUE;

UPDATE applications SET github_user_id = (SELECT id FROM users);

ALTER TABLE applications ALTER COLUMN is_owner_controlled DROP DEFAULT;

DROP VIEW application_details;

CREATE VIEW application_details AS
SELECT
    applications.*,
    projects.name AS project_name,
    (
        SELECT domains.hostname FROM domains
        WHERE domains.application_id = applications.id
            AND domains.service IS NULL
            AND domains.certificate_expires_at > now()
        ORDER BY domains.is_managed, domains.created_at
        LIMIT 1
    ) AS domain,
    (
        SELECT coalesce(
            jsonb_object_agg(
                domains.service, domains.hostname
                ORDER BY domains.is_managed DESC, domains.created_at DESC
            ),
            '{}'
        )
        FROM domains
        WHERE domains.application_id = applications.id
            AND domains.service IS NOT NULL
            AND domains.certificate_expires_at > now()
    ) AS service_domains,
    databases.id AS database_id,
    databases.name AS database_name
FROM applications
JOIN projects ON projects.id = applications.project_id
LEFT JOIN environment_entries
    ON environment_entries.application_id = applications.id
    AND environment_entries.database_id IS NOT NULL
LEFT JOIN databases ON databases.id = environment_entries.database_id;
