import { type FormEvent, useState } from "react";
import { type Application, type Domain, post, put, remove } from "../api";
import { DnsRecord } from "../components/dns-record";
import { DomainInput, toHostname } from "../components/domain-input";
import { ErrorNotice, Field, Loading } from "../components/ui";
import { formatMoment } from "../format";
import { useLanguage, useMessages } from "../language";
import { useAction } from "../live";
import { useApplication } from "./application";
import { DomainStatus, domainState, useDomains } from "./domains";

export function ApplicationDomains() {
  const { domains: texts } = useMessages();
  const { application } = useApplication();
  const { data, error, reload } = useDomains();
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!data) {
    return <Loading />;
  }
  const domains = data.domains.filter(({ application_id }) => application_id === application.id);
  return (
    <>
      {data.server_address ? (
        <>
          {data.server_domain && (
            <Visibility application={application} hostname={data.server_domain.hostname} />
          )}
          <AddDomain application={application} onAdded={reload} />
        </>
      ) : (
        <p className="notice">{texts.unavailable}</p>
      )}
      {domains.length === 0 && data.server_address && <p className="muted">{texts.empty}</p>}
      {domains.map((domain) => (
        <DomainCard
          key={domain.id}
          domain={domain}
          serverAddress={data.server_address}
          reload={reload}
        />
      ))}
    </>
  );
}

function Visibility({ application, hostname }: { application: Application; hostname: string }) {
  const { domains: texts } = useMessages();
  const { isBusy, error, run } = useAction();
  const { is_public } = application;
  const change = () =>
    run(() => put(`/apps/${application.id}/visibility`, { is_public: !is_public }));
  return (
    <section className="card domain" aria-label={texts.visibility.title}>
      <div className="page-header">
        <div>
          <h2>{is_public ? texts.visibility.public : texts.visibility.private}</h2>
          <p className="muted">
            {is_public ? texts.visibility.publicHint : texts.visibility.privateHint(hostname)}
          </p>
        </div>
        <button type="button" className="button" disabled={isBusy} onClick={change}>
          {is_public ? texts.visibility.hide : texts.visibility.publish}
        </button>
      </div>
      {error && <ErrorNotice error={error} />}
    </section>
  );
}

function AddDomain({ application, onAdded }: { application: Application; onAdded: () => void }) {
  const { domains: texts } = useMessages();
  const [hostname, setHostname] = useState("");
  const [service, setService] = useState("");
  const { isBusy, error, run } = useAction();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      await post(`/apps/${application.id}/domains`, {
        hostname: toHostname(hostname),
        service: service || null,
      });
      setHostname("");
      onAdded();
    });
  };
  return (
    <form className="stack" onSubmit={submit}>
      <div className="domain-form">
        <DomainInput isRequired value={hostname} onChange={setHostname} />
        {application.links.length > 0 && (
          <Field label={texts.service}>
            <select value={service} onChange={(event) => setService(event.target.value)}>
              <option value="">{texts.mainService}</option>
              {application.links.map((link) => (
                <option key={link.service} value={link.service}>
                  {link.service}
                </option>
              ))}
            </select>
          </Field>
        )}
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {texts.add}
        </button>
      </div>
      {error && <ErrorNotice error={error} />}
    </form>
  );
}

function DomainCard({
  domain,
  serverAddress,
  reload,
}: {
  domain: Domain;
  serverAddress: string | null;
  reload: () => void;
}) {
  const { language, messages } = useLanguage();
  const { domains: texts } = messages;
  const { isBusy, error, run } = useAction();
  const state = domainState(domain);
  const discard = () =>
    run(async () => {
      await remove(`/domains/${domain.id}`);
      reload();
    });
  const check = () =>
    run(async () => {
      await post(`/domains/${domain.id}/check`);
      reload();
    });
  return (
    <section className="card domain" aria-label={domain.hostname}>
      <div className="page-header">
        <div>
          <h2>
            {state === "live" ? (
              <a href={`https://${domain.hostname}`} target="_blank" rel="noreferrer">
                {domain.hostname}
              </a>
            ) : (
              domain.hostname
            )}
          </h2>
          {domain.service && <p>{texts.opens(domain.service)}</p>}
          <p className="muted">
            {state === "live" && domain.certificate_expires_at
              ? texts.renews(formatMoment(domain.certificate_expires_at, language))
              : state === "dns"
                ? texts.addRecord
                : texts.requesting}
          </p>
        </div>
        <DomainStatus domain={domain} />
      </div>
      {state === "dns" && serverAddress && (
        <DnsRecord hostname={domain.hostname} address={serverAddress} />
      )}
      {state !== "live" && (
        <ol className="steps">
          <Step state="done" title={texts.steps.added}>
            {formatMoment(domain.created_at, language)}
          </Step>
          <Step state={domain.verified_at ? "done" : "current"} title={texts.steps.dns}>
            {domain.verified_at
              ? formatMoment(domain.verified_at, language)
              : domain.found_addresses.length > 0
                ? texts.pointsElsewhere(domain.found_addresses.join(", "))
                : texts.notFound}
          </Step>
          <Step state={domain.verified_at ? "current" : "pending"} title={texts.steps.certificate}>
            {domain.verified_at ? texts.inProgress : texts.afterDns}
          </Step>
          <Step state="pending" title={texts.state.live} />
        </ol>
      )}
      {error && <ErrorNotice error={error} />}
      <div className="actions">
        {state !== "live" && (
          <button type="button" className="button" disabled={isBusy} onClick={check}>
            {texts.checkNow}
          </button>
        )}
        {!domain.is_managed && (
          <button type="button" className="button" disabled={isBusy} onClick={discard}>
            {texts.remove}
          </button>
        )}
      </div>
    </section>
  );
}

function Step({
  state,
  title,
  children,
}: {
  state: "done" | "current" | "pending";
  title: string;
  children?: string;
}) {
  return (
    <li data-state={state} aria-current={state === "current" ? "step" : undefined}>
      <svg aria-hidden="true" width="20" height="20" viewBox="0 0 20 20">
        <circle cx="10" cy="10" r="8.5" />
        {state === "done" && <path d="M6.5 10.2l2.4 2.4 4.6-4.8" />}
      </svg>
      <span>{title}</span>
      <span className="small muted">{children}</span>
    </li>
  );
}
