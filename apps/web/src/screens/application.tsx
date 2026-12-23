import { Link, NavLink, Outlet, useNavigate, useOutletContext, useParams } from "react-router";
import { type Application, type ApplicationStatus, type Deployment, post } from "../api";
import { ApplicationState, ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { type LiveEvent, useAction, useResource } from "../live";

const STATUS_REFRESH_MS = 10_000;

export interface ApplicationContext {
  application: Application;
  status: ApplicationStatus | undefined;
  deployments: Deployment[];
  reload: () => void;
}

export const useApplication = () => useOutletContext<ApplicationContext>();

export function ApplicationLayout() {
  const { id = "" } = useParams();
  const isOwnChange = (event: LiveEvent) =>
    "application_id" in event && event.application_id === id;
  const application = useResource<Application>(`/apps/${id}`, { reloadOn: isOwnChange });
  const status = useResource<ApplicationStatus>(`/apps/${id}/status`, {
    reloadOn: isOwnChange,
    everyMs: STATUS_REFRESH_MS,
  });
  const deployments = useResource<Deployment[]>(`/apps/${id}/deployments`, {
    reloadOn: isOwnChange,
  });
  if (application.error) {
    return <ErrorNotice error={application.error} onRetry={application.reload} />;
  }
  if (!application.data || !deployments.data) {
    return <Loading />;
  }
  const context: ApplicationContext = {
    application: application.data,
    status: status.data,
    deployments: deployments.data,
    reload: application.reload,
  };
  return (
    <>
      <ApplicationHeader {...context} />
      <Outlet context={context} />
    </>
  );
}

function ApplicationHeader({ application, status, deployments }: ApplicationContext) {
  const messages = useMessages();
  const navigate = useNavigate();
  const { isBusy, error, run } = useAction();
  const texts = messages.application;
  const base = `/applications/${application.id}`;
  const isDeploying = deployments[0]?.finished_at === null;
  const isLive = application.live_deployment_id !== null;
  const control = (action: "start" | "stop" | "restart") =>
    run(() => post(`/apps/${application.id}/${action}`));
  const deploy = () =>
    run(async () => {
      const deployment = await post<Deployment>(`/apps/${application.id}/deploy`);
      await navigate(`/deployments/${deployment.id}`);
    });

  return (
    <header className="application-header">
      <div className="page-header">
        <div>
          <Link to="/applications" className="muted">
            {application.project_name}
          </Link>
          <div className="title-row">
            <h1>{application.name}</h1>
            {status && <ApplicationState state={status.state} />}
          </div>
        </div>
        <div className="actions">
          {isLive && (
            <>
              <button
                type="button"
                className="button"
                disabled={isBusy || isDeploying}
                onClick={() => control(application.is_stopped ? "start" : "stop")}
              >
                {application.is_stopped ? texts.start : texts.stop}
              </button>
              {!application.is_stopped && (
                <button
                  type="button"
                  className="button"
                  disabled={isBusy || isDeploying}
                  onClick={() => control("restart")}
                >
                  {texts.restart}
                </button>
              )}
              <Link to={`${base}/deployments`} className="button">
                {texts.rollback}
              </Link>
            </>
          )}
          <button
            type="button"
            className="button button-primary"
            disabled={isBusy || isDeploying}
            onClick={deploy}
          >
            {texts.deploy}
          </button>
        </div>
      </div>
      {error && <ErrorNotice error={error} />}
      <nav aria-label={texts.navigation} className="tabs">
        <NavLink to={base} end>
          {texts.tabs.overview}
        </NavLink>
        <NavLink to={`${base}/deployments`}>{texts.tabs.deployments}</NavLink>
        <NavLink to={`${base}/logs`}>{texts.tabs.logs}</NavLink>
        <NavLink to={`${base}/environment`}>{texts.tabs.environment}</NavLink>
        <NavLink to={`${base}/domains`}>{texts.tabs.domains}</NavLink>
        <NavLink to={`${base}/backups`}>{texts.tabs.backups}</NavLink>
        <NavLink to={`${base}/settings`}>{texts.tabs.settings}</NavLink>
      </nav>
    </header>
  );
}
