import { useEffect, useRef, useState } from "react";
import { type Backup, downloadUrl, post } from "../api";
import { formatMemory, formatMoment } from "../format";
import { useLanguage, useMessages } from "../language";
import { useAction } from "../live";
import { ErrorNotice } from "./ui";

export function BackupList({
  path,
  backups,
  isReady,
  explanation,
  onRestored,
}: {
  path: string;
  backups: Backup[];
  isReady: boolean;
  explanation: string;
  onRestored: () => void;
}) {
  const { language, messages } = useLanguage();
  const { databases: texts } = messages;
  const [restored, setRestored] = useState<Backup>();
  return (
    <>
      <p className="muted">{texts.downloadHint}</p>
      {backups.length === 0 && <p className="muted backups-empty">{texts.noBackups}</p>}
      <ul className="backups">
        {backups.map((backup) => {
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
                  <a
                    className="button"
                    href={downloadUrl(`${path}/${backup.id}/download`)}
                    aria-label={texts.downloadFrom(moment)}
                    download
                  >
                    {texts.download}
                  </a>
                  <button
                    type="button"
                    className="button"
                    aria-label={texts.restoreFrom(moment)}
                    disabled={!isReady}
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
          path={`${path}/${restored.id}/restore`}
          moment={formatMoment(restored.created_at, language)}
          explanation={explanation}
          onRestored={onRestored}
          onClose={() => setRestored(undefined)}
        />
      )}
    </>
  );
}

function RestoreDialog({
  path,
  explanation,
  moment,
  onRestored,
  onClose,
}: {
  path: string;
  explanation: string;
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
      <p>{explanation}</p>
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
