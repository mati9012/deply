ALTER TABLE applications
    ADD COLUMN source TEXT NOT NULL DEFAULT 'dockerfile'
        CHECK (source IN ('dockerfile', 'compose')),
    ADD COLUMN compose_file TEXT,
    ADD COLUMN main_service TEXT;

ALTER TABLE deployments
    ADD COLUMN compose TEXT;

DROP VIEW application_details;

CREATE VIEW application_details AS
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
