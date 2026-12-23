import { type ApplicationBackups, post } from "../api";
import { BackupList } from "../components/backup-list";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";
import { useApplication } from "./application";

export function ApplicationBackupsScreen() {
  const { backups: texts, databases } = useMessages();
  const { application, deployments } = useApplication();
  const path = `/apps/${application.id}/backups`;
  const { data, error, reload } = useResource<ApplicationBackups>(path, {
    reloadOn: (event) => "application_id" in event && event.application_id === application.id,
  });
  const backup = useAction();
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!data) {
    return <Loading />;
  }
  const isBusy = data.is_restoring || data.backups.some(({ finished_at }) => finished_at === null);
  const isDeploying = deployments[0]?.finished_at === null;
  const names = data.volumes.map((volume) =>
    volume === "files" ? texts.files : volume.replace(/^volumes\//, ""),
  );
  return (
    <section className="stack">
      <div className="page-header">
        <div>
          <h2>{databases.backups}</h2>
          {names.length > 0 ? (
            <>
              <p className="muted">{texts.contents(names.join(", "))}</p>
              <p className="muted">{texts.pause}</p>
              <p className="muted">{databases.encrypted}</p>
            </>
          ) : (
            <p className="muted">{texts.nothing}</p>
          )}
          {data.skipped.length > 0 && (
            <p className="muted">{texts.skipped(data.skipped.join(", "))}</p>
          )}
        </div>
        {names.length > 0 && (
          <button
            type="button"
            className="button button-primary"
            disabled={backup.isBusy || isBusy}
            onClick={() =>
              backup.run(async () => {
                await post(path);
                reload();
              })
            }
          >
            {databases.backUp}
          </button>
        )}
      </div>
      {backup.error && <ErrorNotice error={backup.error} />}
      {data.is_restoring && (
        <p className="notice" role="status">
          {texts.restoring}
        </p>
      )}
      {data.is_restore_failed && (
        <p className="notice notice-error" role="alert">
          {databases.restoreFailed}
        </p>
      )}
      {(names.length > 0 || data.backups.length > 0) && (
        <BackupList
          path={path}
          backups={data.backups}
          isReady={!isBusy && !isDeploying}
          explanation={texts.explanation}
          onRestored={reload}
        />
      )}
    </section>
  );
}
