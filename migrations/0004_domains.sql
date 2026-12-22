CREATE TABLE domains (
    id UUID PRIMARY KEY,
    application_id UUID NOT NULL REFERENCES applications (id) ON DELETE CASCADE,
    hostname TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    checked_at TIMESTAMPTZ,
    found_addresses TEXT[] NOT NULL DEFAULT '{}',
    verified_at TIMESTAMPTZ,
    certificate_expires_at TIMESTAMPTZ
);

CREATE INDEX domains_application ON domains (application_id);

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
    ) AS domain
FROM applications
JOIN projects ON projects.id = applications.project_id;
