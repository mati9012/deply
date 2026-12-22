import { Link } from "react-router";
import type { DeploymentSummary } from "../api";
import { DeploymentResult, ErrorNotice, Loading } from "../components/ui";
import { formatMoment } from "../format";
import { useLanguage } from "../language";
import { useResource } from "../live";

export function Deployments() {
  const { messages, language } = useLanguage();
  const { data, error, reload } = useResource<DeploymentSummary[]>("/deployments", {
    reloadOn: (event) => event.type === "deployment.changed",
  });
  const { columns } = messages;
  return (
    <>
      <header>
        <h1>{messages.deployments.title}</h1>
        <p className="muted">{messages.deployments.description}</p>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {!data && !error && <Loading />}
      {data?.length === 0 && <p className="muted">{messages.application.noDeployments}</p>}
      {data && data.length > 0 && (
        <div className="table-frame">
          <table>
            <thead>
              <tr>
                <th scope="col">{columns.application}</th>
                <th scope="col">{columns.version}</th>
                <th scope="col">{columns.change}</th>
                <th scope="col">{columns.result}</th>
                <th scope="col">{columns.when}</th>
              </tr>
            </thead>
            <tbody>
              {data.map((deployment) => (
                <tr key={deployment.id}>
                  <th scope="row">
                    <Link to={`/applications/${deployment.application_id}`} className="row-link">
                      {deployment.application_name}
                    </Link>
                    <div className="small muted">{deployment.project_name}</div>
                  </th>
                  <td>
                    <Link to={`/deployments/${deployment.id}`}>{deployment.version}</Link>
                  </td>
                  <td>{deployment.commit_message}</td>
                  <td>
                    <DeploymentResult status={deployment.status} />
                  </td>
                  <td className="muted moment">{formatMoment(deployment.created_at, language)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );
}
