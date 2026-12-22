import { Link } from "react-router";
import type { Domain, DomainList } from "../api";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useResource } from "../live";

export type DomainState = "dns" | "certificate" | "live";

export function domainState(domain: Domain): DomainState {
  if (!domain.verified_at) {
    return "dns";
  }
  const expires = domain.certificate_expires_at;
  return expires && new Date(expires) > new Date() ? "live" : "certificate";
}

export function DomainStatus({ domain }: { domain: Domain }) {
  const { domains: texts } = useMessages();
  const state = domainState(domain);
  return (
    <span className={`strong ${state === "live" ? "tone-good" : "tone-warning"}`}>
      {texts.state[state]}
    </span>
  );
}

export function useDomains() {
  return useResource<DomainList>("/domains", {
    reloadOn: (event) => event.type === "application.changed",
  });
}

export function Domains() {
  const { domains: texts, columns } = useMessages();
  const { data, error, reload } = useDomains();
  return (
    <>
      <header>
        <h1>{texts.title}</h1>
        <p className="muted">{texts.description}</p>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {!data && !error && <Loading />}
      {data?.domains.length === 0 && (
        <p className="muted">{data.server_address ? texts.empty : texts.unavailable}</p>
      )}
      {data && data.domains.length > 0 && (
        <div className="table-frame">
          <table>
            <thead>
              <tr>
                <th scope="col">{texts.address}</th>
                <th scope="col">{columns.application}</th>
                <th scope="col">{columns.status}</th>
              </tr>
            </thead>
            <tbody>
              {data.domains.map((domain) => (
                <tr key={domain.id}>
                  <th scope="row">
                    <Link
                      to={`/applications/${domain.application_id}/domains`}
                      className="row-link"
                    >
                      {domain.hostname}
                    </Link>
                  </th>
                  <td>
                    {domain.application_name}
                    <div className="small muted">{domain.project_name}</div>
                  </td>
                  <td>
                    <DomainStatus domain={domain} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );
}
