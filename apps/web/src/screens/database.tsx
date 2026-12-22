import { useEffect, useRef, useState } from "react";
import { Link, useParams } from "react-router";
import { type Backup, type Database, post, request } from "../api";
import { DatabaseState, ErrorNotice, Loading } from "../components/ui";
import { formatGigabytes, formatMemory, formatMoment, formatPercent } from "../format";
import { useLanguage, useMessages } from "../language";
import { useAction, useResource } from "../live";

const REFRESH_MS = 10_000;
const BACKUP_HOUR_UTC = 3;

interface SectionProps {
  database: Database;
  reload: () => void;
}

export function DatabaseScreen() {
  const { databases: texts } = useMessages();
  const { id = "" } = useParams();
  const { data: database, error, reload } = useResource<Database>(`/databases/${id}`, {
    reloadOn: (event) => event.type === "database.changed" && event.database_id === id,
    everyMs: REFRESH_MS,
  });
  const backup = useAction();
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!database) {
    return <Loading />;
  }
  const isBackingUp = database.backups.some(({ finished_at }) => finished_at === null);
  return (
    <>
      <header className="page-header">
        <div>
          <Link to="/databases" className="muted">
            {database.project_name}
          </Link>
          <div className="title-row">
            <h1>{database.name}</h1>
            <DatabaseState state={database.state} />
          </div>
          <p className="muted">{texts.about}</p>
        </div>
        <button
          type="button"
          className="button button-primary"
          disabled={backup.isBusy || isBackingUp || database.state !== "running"}
          onClick={() => backup.run(() => post(`/databases/${id}/backups`))}
        >
          {texts.backUp}
        </button>
      </header>
      {backup.error && <ErrorNotice error={backup.error} />}
      {database.state === "preparing" && (
        <p className="notice" role="status">
          {texts.preparing}
        </p>
      )}
      {database.is_restore_failed && (
        <p className="notice notice-error" role="alert">
          {texts.restoreFailed}
        </p>
      )}
      <Connections database={database} reload={reload} />
      <div className="columns">
        <Backups database={database} reload={reload} />
        <Storage database={database} />
      </div>
    </>
  );
}

function Connections({ database, reload }: SectionProps) {
  const { databases: texts } = useMessages();
  const { isBusy, error, run } = useAction();
  const change = (applicationId: string, isConnected: boolean) =>
    run(async () => {
      const path = `/databases/${database.id}/apps/${applicationId}`;
      await request(isConnected ? "DELETE" : "PUT", path);
      reload();
    });
  return (
    <section className="stack">
      <div>
        <h2>{texts.applications}</h2>
        <p className="muted">{texts.applicationsHint}</p>
      </div>
      {error && <ErrorNotice error={error} />}
      {database.applications.length === 0 ? (
        <p className="muted">{texts.noApplications}</p>
      ) : (
        <ul className="card connections">
          {database.applications.map(({ id, name, is_connected }) => (
            <li key={id}>
              <Link to={`/applications/${id}`} className="traffic-name">
                {name}
              </Link>
              <span className={is_connected ? "tone-good" : "muted"}>
                {is_connected ? texts.connected : texts.notConnected}
              </span>
              <button
                type="button"
                className="button"
                aria-label={is_connected ? texts.disconnectFrom(name) : texts.connectTo(name)}
                disabled={isBusy || database.state !== "running"}
                onClick={() => change(id, is_connected)}
              >
                {is_connected ? texts.disconnect : texts.connect}
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function Backups({ database, reload }: SectionProps) {
  const { language, messages } = useLanguage();
  const { databases: texts } = messages;
  const [restored, setRestored] = useState<Backup>();
  const time = new Date(new Date().setUTCHours(BACKUP_HOUR_UTC, 0)).toLocaleTimeString(language, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  return (
    <section>
      <h2>{texts.backups}</h2>
      <p className="muted">{texts.schedule(time)}</p>
      <p className="muted">{texts.encrypted}</p>
      {database.backups.length === 0 && <p className="muted backups-empty">{texts.noBackups}</p>}
      <ul className="backups">
        {database.backups.map((backup) => {
          const moment = formatMoment(backup.created_at, language);
          return (
            <li key={backup.id}>
              <div>
                <div className="moment">{moment}</div>
                <div className="small muted">{texts.kind[backup.kind]}</div>
              </div>
              {backup.size_bytes !== null ? (
                <>
                  <span className="muted">{formatMemory(backup.size_bytes)}</span>
                  <button
                    type="button"
                    className="button"
                    aria-label={texts.restoreFrom(moment)}
                    disabled={database.state !== "running"}
                    onClick={() => setRestored(backup)}
                  >
                    {texts.restore}
                  </button>
                </>
              ) : (
                <span className={backup.finished_at ? "tone-bad" : "tone-accent"}>
                  {backup.finished_at ? texts.failed : texts.inProgress}
                </span>
              )}
            </li>
          );
        })}
      </ul>
      {restored && (
        <RestoreDialog
          path={`/databases/${database.id}/backups/${restored.id}/restore`}
          moment={formatMoment(restored.created_at, language)}
          onRestored={reload}
          onClose={() => setRestored(undefined)}
        />
      )}
    </section>
  );
}

function RestoreDialog({
  path,
  moment,
  onRestored,
  onClose,
}: {
  path: string;
  moment: string;
  onRestored: () => void;
  onClose: () => void;
}) {
  const { databases: texts } = useMessages();
  const dialog = useRef<HTMLDialogElement>(null);
  const { isBusy, error, run } = useAction();
  useEffect(() => dialog.current?.showModal(), []);
  const restore = () =>
    run(async () => {
      await post(path);
      onRestored();
      dialog.current?.close();
    });
  return (
    <dialog ref={dialog} aria-labelledby="restore-title" onClose={onClose}>
      <h2 id="restore-title">{texts.restoreTitle(moment)}</h2>
      <p>{texts.explanation}</p>
      {error && <ErrorNotice error={error} />}
      <div className="actions dialog-actions">
        <button type="button" className="button" onClick={() => dialog.current?.close()}>
          {texts.keep}
        </button>
        <button
          type="button"
          className="button button-primary"
          disabled={isBusy}
          onClick={restore}
        >
          {texts.confirm}
        </button>
      </div>
    </dialog>
  );
}

function Storage({ database }: { database: Database }) {
  const { databases: texts } = useMessages();
  const { size_bytes: size, free_bytes: free } = database;
  const percent = size === null ? 0 : (size / (size + free)) * 100;
  return (
    <section className="storage">
      <h2>{texts.storage}</h2>
      {size !== null && (
        <>
          <p className="muted">{texts.used(formatMemory(size), formatGigabytes(free))}</p>
          <div
            role="img"
            aria-label={texts.usedPercent(formatPercent(percent))}
            className="meter-track"
          >
            <div style={{ width: `${percent}%` }} />
          </div>
        </>
      )}
      <p className="soft">{texts.volume}</p>
    </section>
  );
}
