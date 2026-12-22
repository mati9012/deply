import { Link } from "react-router";
import { ApplicationTables } from "../components/application-tables";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useApplications } from "./overview";

export function Applications() {
  const messages = useMessages();
  const { data: applications, error, reload } = useApplications();
  return (
    <>
      <header className="page-header">
        <h1>{messages.applications.title}</h1>
        <Link to="/applications/new" className="button button-primary">
          {messages.form.title}
        </Link>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {applications ? <ApplicationTables applications={applications} /> : !error && <Loading />}
      {applications?.length === 0 && <p className="muted">{messages.overview.emptyHint}</p>}
    </>
  );
}
