import { Link } from "react-router";
import type { ApplicationSummary, DatabaseSummary } from "../api";
import { formatMemory, formatMoment, formatPercent } from "../format";
import { useLanguage } from "../language";
import { ApplicationState, DatabaseState, DeploymentResult } from "./ui";

interface Members {
  applications: ApplicationSummary[];
  databases?: DatabaseSummary[];
}

export function ApplicationTables({ applications, databases = [] }: Members) {
  const names = [...applications, ...databases].map(({ project_name }) => project_name);
  return [...new Set(names)].sort().map((project) => {
    const isMember = (member: { project_name: string }) => member.project_name === project;
    return (
      <section key={project} className="stack">
        <h2>{project}</h2>
        <ProjectTable
          applications={applications.filter(isMember)}
          databases={databases.filter(isMember)}
        />
      </section>
    );
  });
}

function ProjectTable({ applications, databases }: Required<Members>) {
  const { messages } = useLanguage();
  const { columns } = messages;
  return (
    <div className="table-frame">
      <table>
        <thead>
          <tr>
            <th scope="col">{columns.application}</th>
            <th scope="col">{columns.status}</th>
            <th scope="col">{columns.version}</th>
            <th scope="col" className="numeric">
              {columns.cpu}
            </th>
            <th scope="col" className="numeric">
              {columns.memory}
            </th>
            <th scope="col">{columns.lastDeploy}</th>
          </tr>
        </thead>
        <tbody>
          {applications.map((application) => (
            <ApplicationRow key={application.id} application={application} />
          ))}
          {databases.map((database) => (
            <DatabaseRow key={database.id} database={database} />
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ApplicationRow({ application }: { application: ApplicationSummary }) {
  const { status, usage } = application;
  const isMeasured = status.state === "running" && usage !== null;
  return (
    <tr>
      <th scope="row">
        <Link to={`/applications/${application.id}`} className="row-link">
          {application.name}
        </Link>
        <div className="small muted">{application.hostname}</div>
      </th>
      <td>
        <ApplicationState state={status.state} />
      </td>
      <td>{application.live_version}</td>
      <td className="numeric">{isMeasured && formatPercent(usage.cpu_percent)}</td>
      <td className="numeric">{isMeasured && formatMemory(usage.memory_bytes)}</td>
      <td>
        <LatestDeployment application={application} />
      </td>
    </tr>
  );
}

function DatabaseRow({ database }: { database: DatabaseSummary }) {
  const usage = database.state === "running" ? database.usage : null;
  return (
    <tr>
      <th scope="row">
        <Link to={`/databases/${database.id}`} className="row-link">
          {database.name}
        </Link>
        <div className="small muted">PostgreSQL</div>
      </th>
      <td>
        <DatabaseState state={database.state} />
      </td>
      <td>17</td>
      <td className="numeric">{usage && formatPercent(usage.cpu_percent)}</td>
      <td className="numeric">{usage && formatMemory(usage.memory_bytes)}</td>
      <td />
    </tr>
  );
}

function LatestDeployment({ application }: { application: ApplicationSummary }) {
  const { messages, language } = useLanguage();
  const deployment = application.latest_deployment;
  if (!deployment) {
    return null;
  }
  const moment = formatMoment(deployment.created_at, language);
  const isFinished = deployment.status === "live" || deployment.status === "successful";
  return (
    <Link to={`/deployments/${deployment.id}`} className="muted">
      {deployment.status === "failed" ? (
        <span className="tone-bad">{messages.failedAt(moment)}</span>
      ) : isFinished ? (
        moment
      ) : (
        <DeploymentResult status={deployment.status} />
      )}
    </Link>
  );
}
