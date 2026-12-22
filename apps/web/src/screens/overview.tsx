import { Link } from "react-router";
import type { ApplicationSummary, ServerUsage } from "../api";
import { ApplicationTables } from "../components/application-tables";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { type LiveEvent, useResource } from "../live";
import { useDatabases } from "./databases";

const USAGE_REFRESH_MS = 10_000;
const isChange = (event: LiveEvent) => event.type !== "deployment.log";

export const useApplications = () =>
  useResource<ApplicationSummary[]>("/apps", { reloadOn: isChange, everyMs: USAGE_REFRESH_MS });

export function Overview() {
  const messages = useMessages();
  const { data: applications, error, reload } = useApplications();
  const { data: databases = [] } = useDatabases();
  const { data: server } = useResource<ServerUsage>("/server");
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!applications) {
    return <Loading />;
  }
  const isEmpty = applications.length === 0;
  const count = (matches: (application: ApplicationSummary) => boolean) =>
    applications.filter(matches).length;
  const crashed = count(({ status }) => status.state === "crashed");
  const idle = count(({ status }) => ["stopped", "not_deployed"].includes(status.state));
  const broken = databases.filter(({ state }) => state === "unavailable").length;
  const failed = count(({ latest_deployment }) => latest_deployment?.status === "failed");
  const { overview } = messages;
  const title = isEmpty
    ? overview.empty
    : crashed + idle + broken === 0
      ? overview.allRunning
      : crashed + broken > 0
        ? overview.needsAttention
        : messages.nav.overview;
  const description = isEmpty
    ? overview.emptyHint
    : [
        overview.summary(applications.length, databases.length, server?.name ?? null),
        crashed > 0 && overview.crashed(crashed),
        broken > 0 && overview.unavailable(broken),
        idle > 0 && overview.stopped(idle),
        failed > 0 && overview.failed(failed),
      ]
        .filter(Boolean)
        .join(" ");
  return (
    <>
      <header className="page-header">
        <div>
          <h1>{title}</h1>
          <p className="muted">{description}</p>
        </div>
        <Link to="/applications/new" className="button button-primary">
          {messages.form.title}
        </Link>
      </header>
      <ApplicationTables applications={applications} databases={databases} />
    </>
  );
}
