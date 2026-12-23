ALTER TABLE applications
    ADD COLUMN deploys_on_push BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN watched_commit TEXT;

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
