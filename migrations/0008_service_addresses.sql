ALTER TABLE applications
    ADD COLUMN addresses JSONB NOT NULL DEFAULT '[]';

ALTER TABLE domains
    ADD COLUMN service TEXT;

UPDATE deployments
SET compose = (
    jsonb_build_object(
        'path', concat_ws('/', nullif(saved.release ->> 'directory', ''), 'compose.yaml'),
        'files', jsonb_build_object(
            concat_ws('/', nullif(saved.release ->> 'directory', ''), 'compose.yaml'),
            saved.release ->> 'file'
        ),
        'main_service', saved.release ->> 'main_service',
        'images', saved.release -> 'images',
        'repository', saved.repository,
        'commit', saved.commit_sha,
        'placed', '[]'::jsonb,
        'addresses', '[]'::jsonb
    )
)::text
FROM (
    SELECT deployments.id, deployments.compose::jsonb AS release, deployments.commit_sha,
           applications.repository
    FROM deployments
    JOIN applications ON applications.id = deployments.application_id
    WHERE deployments.compose IS NOT NULL
) AS saved
WHERE saved.id = deployments.id;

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
        ORDER BY domains.created_at
        LIMIT 1
    ) AS domain,
    (
        SELECT coalesce(jsonb_object_agg(domains.service, domains.hostname), '{}') FROM domains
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
