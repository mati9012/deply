import type { ReactNode } from "react";
import { Link } from "react-router";
import type { Application, Deployment, Sample, ServiceStatus } from "../api";
import { memoryLabel } from "../components/settings-fields";
import { DeploymentResult } from "../components/ui";
import {
  formatDuration,
  formatMemory,
  formatMoment,
  formatPercent,
  secondsBetween,
  shortCommit,
} from "../format";
import { useLanguage, useMessages } from "../language";
import { useResource } from "../live";
import { type ApplicationContext, useApplication } from "./application";

const METRICS_REFRESH_MS = 10_000;
const RECENT_DEPLOYMENTS = 3;
const CHART_WIDTH = 440;
const CHART_HEIGHT = 72;

export function ApplicationOverview() {
  const context = useApplication();
  return (
    <>
      <Traffic {...context} />
      <Services {...context} />
      <Resources {...context} />
      <div className="columns">
        <RecentDeployments {...context} />
        <HowItDeploys {...context} />
      </div>
    </>
  );
}

function Traffic({ application, deployments }: ApplicationContext) {
  const { messages, language } = useLanguage();
  const texts = messages.application;
  const live = deployments.find(({ id }) => id === application.live_deployment_id);
  const latest = deployments[0];
  const isServing = live !== undefined && !application.is_stopped;
  return (
    <section aria-label={texts.traffic} className="card traffic">
      <div className="traffic-path">
        <div>
          {live ? (
            <a href={application.url} target="_blank" rel="noreferrer" className="traffic-name">
              {application.hostname}
            </a>
          ) : (
            <span className="traffic-name">{application.hostname}</span>
          )}
          <span className="small muted">{application.domain ? texts.secureAddress : texts.localAddress}</span>
        </div>
        <div aria-hidden="true" className="traffic-line" data-active={isServing} />
        <div className="traffic-version" data-active={isServing}>
          {live ? (
            <>
              <div className="title-row">
                <span className={`dot ${isServing ? "tone-good" : "tone-muted"}`} aria-hidden />
                <Link to={`/deployments/${live.id}`} className="traffic-name">
                  {live.version}
                </Link>
                {live.commit_sha && (
                  <span className="mono small muted">{shortCommit(live.commit_sha)}</span>
                )}
              </div>
              <span className="small muted">
                {texts.liveSince(
                  formatMoment(live.finished_at ?? live.created_at, language),
                  live.health_path,
                )}
              </span>
            </>
          ) : (
            <>
              <span className="traffic-name">{texts.nothingLive}</span>
              <span className="small muted">{texts.nothingLiveHint}</span>
            </>
          )}
        </div>
        {application.database_id && (
          <>
            <div aria-hidden="true" className="traffic-line" data-active={isServing} />
            <div>
              <Link to={`/databases/${application.database_id}`} className="traffic-name">
                {application.database_name}
              </Link>
              <span className="small muted">{texts.privateDatabase}</span>
            </div>
          </>
        )}
      </div>
      {latest && latest.finished_at === null && (
        <TrafficNote deployment={latest} link={texts.seeProgress}>
          {texts.inProgress(latest.version)}
        </TrafficNote>
      )}
      {latest?.status === "failed" && (
        <TrafficNote deployment={latest} link={texts.seeWhatWentWrong}>
          <svg aria-hidden="true" className="tone-bad" width="16" height="16" viewBox="0 0 16 16">
            <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.6" />
          </svg>
          {texts.neverLive(latest.version, formatMoment(latest.created_at, language))}
        </TrafficNote>
      )}
    </section>
  );
}

function TrafficNote({
  deployment,
  link,
  children,
}: {
  deployment: Deployment;
  link: string;
  children: ReactNode;
}) {
  return (
    <div className="traffic-note">
      <div className="title-row">{children}</div>
      <Link to={`/deployments/${deployment.id}`}>{link}</Link>
    </div>
  );
}

const SERVICE_TONES: Record<ServiceStatus["state"], string> = {
  starting: "tone-muted",
  running: "tone-good",
  healthy: "tone-good",
  unhealthy: "tone-bad",
  finished: "tone-muted",
  crashed: "tone-bad",
  stopped: "tone-muted",
};

function Services({ application }: ApplicationContext) {
  const texts = useMessages().services;
  const { data: services = [] } = useResource<ServiceStatus[]>(
    `/apps/${application.id}/services`,
    { everyMs: METRICS_REFRESH_MS },
  );
  const links = new Map(application.links.map((link) => [link.service, link]));
  if (services.length === 0) {
    return null;
  }
  return (
    <section aria-label={texts.title}>
      <div className="section-head">
        <h2>{texts.title}</h2>
      </div>
      {services.map((service) => (
        <div key={service.name} className="list-row">
          <span className="strong">{service.name}</span>
          <ServiceRole service={service} link={links.get(service.name)} />
          <span className="title-row">
            <span className={`dot ${SERVICE_TONES[service.state]}`} aria-hidden />
            {texts.state[service.state]}
          </span>
        </div>
      ))}
    </section>
  );
}

function ServiceRole({
  service,
  link,
}: {
  service: ServiceStatus;
  link: Application["links"][number] | undefined;
}) {
  const texts = useMessages().services;
  if (link && !service.is_main) {
    return (
      <a href={link.url} target="_blank" rel="noreferrer">
        {link.hostname}
      </a>
    );
  }
  return (
    <span className="muted">
      {service.is_main ? texts.main : service.keeps_data ? texts.keepsData : texts.private}
    </span>
  );
}

function Resources({ application, status }: ApplicationContext) {
  const messages = useMessages();
  const texts = messages.application;
  const { data: samples = [] } = useResource<Sample[]>(`/apps/${application.id}/metrics`, {
    everyMs: METRICS_REFRESH_MS,
  });
  const isRunning = status?.state === "running";
  return (
    <section aria-label={texts.resources} className="resource-grid">
      <Chart
        title={messages.columns.cpu}
        limit={texts.lastHour(texts.cores(application.cpu_millis / 1000))}
        values={samples.map((sample) => sample.cpu_percent)}
        isRunning={isRunning}
        format={formatPercent}
        describe={texts.cpuChart}
      />
      <Chart
        title={messages.columns.memory}
        limit={texts.lastHour(memoryLabel(application.memory_mb))}
        values={samples.map((sample) => sample.memory_bytes)}
        isRunning={isRunning}
        format={formatMemory}
        describe={texts.memoryChart}
      />
      <div className="card facts">
        <div>
          <h2>{texts.uptime}</h2>
          <div className="fact">
            {isRunning && status.started_at
              ? formatDuration(secondsBetween(status.started_at, Date.now()))
              : "–"}
          </div>
        </div>
        <div>
          <h2>{texts.restarts}</h2>
          <div className="fact">{status?.restarts ?? "–"}</div>
        </div>
      </div>
    </section>
  );
}

function Chart({
  title,
  limit,
  values,
  isRunning,
  format,
  describe,
}: {
  title: string;
  limit: string;
  values: number[];
  isRunning: boolean;
  format: (value: number) => string;
  describe: (low: string, high: string) => string;
}) {
  const messages = useMessages();
  const latest = values.at(-1);
  const line = linePath(values);
  return (
    <div className="card metric">
      <div className="metric-head">
        <h2>{title}</h2>
        <span className="small muted">{limit}</span>
      </div>
      <div className="metric-value">
        {isRunning && latest !== undefined ? format(latest) : "–"}
      </div>
      {line ? (
        <svg
          role="img"
          aria-label={describe(format(Math.min(...values)), format(Math.max(...values)))}
          viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
          preserveAspectRatio="none"
        >
          <path className="chart-area" d={`${line} L${CHART_WIDTH} ${CHART_HEIGHT} L0 ${CHART_HEIGHT} Z`} />
          <path className="chart-line" d={line} />
        </svg>
      ) : (
        <p className="metric-empty small muted">{messages.application.noSamples}</p>
      )}
    </div>
  );
}

function linePath(values: number[]): string | null {
  if (values.length < 2) {
    return null;
  }
  const ceiling = Math.max(...values) * 1.25 || 1;
  const step = CHART_WIDTH / (values.length - 1);
  return values
    .map((value, index) => {
      const x = (index * step).toFixed(1);
      const y = (CHART_HEIGHT - 2 - (value / ceiling) * (CHART_HEIGHT - 6)).toFixed(1);
      return `${index === 0 ? "M" : "L"}${x} ${y}`;
    })
    .join(" ");
}

function RecentDeployments({ application, deployments }: ApplicationContext) {
  const messages = useMessages();
  const texts = messages.application;
  return (
    <section>
      <div className="section-head">
        <h2>{texts.recentDeployments}</h2>
        <Link to={`/applications/${application.id}/deployments`}>{texts.allDeployments}</Link>
      </div>
      {deployments.length === 0 && <p className="muted">{texts.noDeployments}</p>}
      {deployments.slice(0, RECENT_DEPLOYMENTS).map((deployment) => (
        <Link key={deployment.id} to={`/deployments/${deployment.id}`} className="list-row">
          <span className="strong">{deployment.version}</span>
          <span className="muted ellipsis">{deployment.commit_message}</span>
          <DeploymentResult status={deployment.status} />
        </Link>
      ))}
    </section>
  );
}

function HowItDeploys({ application }: ApplicationContext) {
  const messages = useMessages();
  const texts = messages.application;
  const rows = [
    [texts.source, texts.sourceValue(application.repository, application.branch)],
    [texts.build, messages.form.sources[application.source].name],
    [texts.healthCheck, texts.healthCheckValue(application.health_path, application.port)],
  ];
  return (
    <section>
      <div className="section-head">
        <h2>{texts.howItDeploys}</h2>
        <Link to={`/applications/${application.id}/settings`}>{texts.edit}</Link>
      </div>
      <dl>
        {rows.map(([term, value]) => (
          <div key={term} className="list-row">
            <dt className="muted">{term}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
