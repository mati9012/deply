import { Link } from "react-router";
import type { DatabaseSummary } from "../api";
import { ApplicationTables } from "../components/application-tables";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useResource } from "../live";

const USAGE_REFRESH_MS = 10_000;

export const useDatabases = () =>
  useResource<DatabaseSummary[]>("/databases", {
    reloadOn: (event) => event.type === "database.changed",
    everyMs: USAGE_REFRESH_MS,
  });

export function Databases() {
  const { databases: texts } = useMessages();
  const { data, error, reload } = useDatabases();
  return (
    <>
      <header className="page-header">
        <div>
          <h1>{texts.title}</h1>
          <p className="muted">{texts.description}</p>
        </div>
        <Link to="/databases/new" className="button button-primary">
          {texts.create}
        </Link>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {!data && !error && <Loading />}
      {data?.length === 0 && <p className="muted">{texts.empty}</p>}
      {data && <ApplicationTables applications={[]} databases={data} />}
    </>
  );
}
