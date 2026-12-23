import { useEffect, useRef, useState } from "react";
import { Link, useNavigate } from "react-router";
import { type Deployment, post } from "../api";
import { DeploymentResult, ErrorNotice } from "../components/ui";
import { formatMoment, shortCommit } from "../format";
import { useLanguage, useMessages } from "../language";
import { useAction } from "../live";
import { useApplication } from "./application";

export function ApplicationHistory() {
  const { messages, language } = useLanguage();
  const { application, deployments } = useApplication();
  const [restored, setRestored] = useState<Deployment>();
  const { columns } = messages;
  const live = deployments.find(({ id }) => id === application.live_deployment_id);
  if (deployments.length === 0) {
    return <p className="muted">{messages.application.noDeployments}</p>;
  }
  return (
    <>
      <div className="table-frame">
        <table>
          <thead>
            <tr>
              <th scope="col">{columns.version}</th>
              <th scope="col">{columns.change}</th>
              <th scope="col">{columns.result}</th>
              <th scope="col">{columns.when}</th>
              <th scope="col" className="numeric">
                {columns.action}
              </th>
            </tr>
          </thead>
          <tbody>
            {deployments.map((deployment) => (
              <tr key={deployment.id} data-live={deployment.id === live?.id}>
                <th scope="row">
                  <Link to={`/deployments/${deployment.id}`} className="row-link">
                    {deployment.version}
                  </Link>
                  <div className="small muted">
                    #{deployment.number}
                    {deployment.is_restore && ` · ${messages.history.restored}`}
                  </div>
                </th>
                <td>
                  <div>{deployment.commit_message}</div>
                  {deployment.commit_sha && (
                    <div className="mono small muted">{shortCommit(deployment.commit_sha)}</div>
                  )}
                </td>
                <td>
                  <DeploymentResult status={deployment.status} />
                </td>
                <td className="muted moment">{formatMoment(deployment.created_at, language)}</td>
                <td className="numeric">
                  <HistoryAction deployment={deployment} onRestore={setRestored} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="muted">{messages.history.note}</p>
      {restored && (
        <RestoreDialog
          deployment={restored}
          live={live}
          onClose={() => setRestored(undefined)}
        />
      )}
    </>
  );
}

function HistoryAction({
  deployment,
  onRestore,
}: {
  deployment: Deployment;
  onRestore: (deployment: Deployment) => void;
}) {
  const messages = useMessages();
  switch (deployment.status) {
    case "live":
      return <span className="muted">{messages.history.servingTraffic}</span>;
    case "successful":
      return deployment.image_id === null ? (
        <span className="muted">{messages.history.removed}</span>
      ) : (
        <button type="button" className="button" onClick={() => onRestore(deployment)}>
          {messages.history.restore}
        </button>
      );
    case "failed":
      return (
        <Link to={`/deployments/${deployment.id}`}>{messages.application.seeWhatWentWrong}</Link>
      );
    default:
      return <Link to={`/deployments/${deployment.id}`}>{messages.history.open}</Link>;
  }
}

function RestoreDialog({
  deployment,
  live,
  onClose,
}: {
  deployment: Deployment;
  live: Deployment | undefined;
  onClose: () => void;
}) {
  const messages = useMessages();
  const navigate = useNavigate();
  const dialog = useRef<HTMLDialogElement>(null);
  const { isBusy, error, run } = useAction();
  const { history } = messages;
  useEffect(() => dialog.current?.showModal(), []);

  const restore = () =>
    run(async () => {
      const created = await post<Deployment>(`/deployments/${deployment.id}/restore`);
      await navigate(`/deployments/${created.id}`);
    });

  return (
    <dialog ref={dialog} aria-labelledby="restore-title" onClose={onClose}>
      <h2 id="restore-title">{history.restoreTitle(deployment.version)}</h2>
      <div className="version-change">
        <div>
          <div className="small muted">{history.liveNow}</div>
          <div className="traffic-name">{live?.version ?? history.nothing}</div>
        </div>
        <svg aria-hidden="true" width="32" height="16" viewBox="0 0 32 16">
          <path d="M2 8h28M23 2l7 6-7 6" />
        </svg>
        <div>
          <div className="small muted">{history.afterRestore}</div>
          <div className="traffic-name">{deployment.version}</div>
        </div>
      </div>
      <p>{history.explanation(deployment.version)}</p>
      {error && <ErrorNotice error={error} />}
      <div className="actions dialog-actions">
        <button type="button" className="button" onClick={() => dialog.current?.close()}>
          {live ? history.keep(live.version) : messages.cancel}
        </button>
        <button
          type="button"
          className="button button-primary"
          disabled={isBusy}
          onClick={restore}
        >
          {history.confirm(deployment.version)}
        </button>
      </div>
    </dialog>
  );
}
