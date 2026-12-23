import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import { type Domain, type DomainList, type ServerDomain, put, remove } from "../api";
import { DnsRecord } from "../components/dns-record";
import { DomainInput, toHostname } from "../components/domain-input";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";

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
    reloadOn: (event) =>
      event.type === "application.changed" || event.type === "server_domain.changed",
  });
}

export function Domains({ isOwner }: { isOwner: boolean }) {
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
      {isOwner && data?.server_address && (
        <ServerDomainCard
          key={data.server_domain?.hostname}
          domain={data.server_domain}
          serverAddress={data.server_address}
          reload={reload}
        />
      )}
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

function ServerDomainCard({
  domain,
  serverAddress,
  reload,
}: {
  domain: ServerDomain | null;
  serverAddress: string;
  reload: () => void;
}) {
  const { domains: texts } = useMessages();
  const { server } = texts;
  const [hostname, setHostname] = useState(domain?.hostname ?? "");
  const [isConfirming, setConfirming] = useState(false);
  const { isBusy, error, run } = useAction();
  const testAddress = `${serverAddress.replaceAll(".", "-")}.sslip.io`;
  const save = (chosen: string) =>
    run(async () => {
      await put("/server/domain", { hostname: toHostname(chosen) });
      reload();
    });
  const submit = (event: FormEvent) => {
    event.preventDefault();
    save(hostname);
  };
  const discard = () =>
    run(async () => {
      await remove("/server/domain");
      reload();
    });
  return (
    <section className="card domain" aria-label={server.title}>
      <div className="page-header">
        <div>
          <h2>{server.title}</h2>
          <p className="muted">{server.hint(domain?.hostname ?? "example.com")}</p>
        </div>
        {domain && (
          <span className={`strong ${domain.is_verified ? "tone-good" : "tone-warning"}`}>
            {domain.is_verified ? server.ready : texts.state.dns}
          </span>
        )}
      </div>
      <form className="domain-form" onSubmit={submit}>
        <DomainInput
          isRequired
          label={server.title}
          placeholder="example.com"
          value={hostname}
          onChange={setHostname}
        />
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {domain && toHostname(hostname) === domain.hostname ? texts.checkNow : server.save}
        </button>
      </form>
      {!domain && (
        <div className="page-header">
          <p className="muted">{server.testHint(testAddress)}</p>
          <button
            type="button"
            className="button"
            disabled={isBusy}
            onClick={() => save(testAddress)}
          >
            {server.useTest}
          </button>
        </div>
      )}
      {domain && !domain.is_verified && (
        <>
          <p className="muted">{texts.addRecord}</p>
          <DnsRecord hostname={`*.${domain.hostname}`} address={serverAddress} />
          <p className="muted">
            {domain.found_addresses.length > 0
              ? texts.pointsElsewhere(domain.found_addresses.join(", "))
              : texts.notFound}
          </p>
        </>
      )}
      {error && <ErrorNotice error={error} />}
      {domain?.is_verified && <PanelAccess domain={domain} reload={reload} />}
      {domain && (
        <div className="actions">
          {isConfirming && <p>{server.removeWarning}</p>}
          <button
            type="button"
            className="button"
            disabled={isBusy}
            onClick={isConfirming ? discard : () => setConfirming(true)}
          >
            {isConfirming ? server.confirmRemove : server.remove}
          </button>
        </div>
      )}
    </section>
  );
}

function PanelAccess({ domain, reload }: { domain: ServerDomain; reload: () => void }) {
  const { panel } = useMessages().domains;
  const { isBusy, error, run } = useAction();
  const { panel_hostname, is_panel_public } = domain;
  const url = `https://${panel_hostname}`;
  const change = () =>
    run(async () => {
      await put("/server/panel", { is_public: !is_panel_public });
      reload();
    });
  return (
    <>
      <div className="page-header">
        <div>
          <h3>{is_panel_public ? panel.public : panel.private}</h3>
          <p className="muted">
            {is_panel_public ? (
              <>
                {panel.publicHint} <a href={url}>{panel_hostname}</a>
              </>
            ) : (
              <>
                {panel.privateHint(panel_hostname)} <Link to="/account">{panel.account}</Link>
              </>
            )}
          </p>
        </div>
        <button type="button" className="button" disabled={isBusy} onClick={change}>
          {is_panel_public ? panel.hide : panel.publish}
        </button>
      </div>
      {error && <ErrorNotice error={error} />}
    </>
  );
}
