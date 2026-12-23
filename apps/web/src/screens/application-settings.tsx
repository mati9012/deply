import { type FormEvent, useState } from "react";
import { type Settings, put } from "../api";
import { SettingsFields } from "../components/settings-fields";
import { ErrorNotice } from "../components/ui";
import { useMessages } from "../language";
import { useAction } from "../live";
import { readRepositoryLink } from "../repository";
import { useApplication } from "./application";

export function ApplicationSettings() {
  const messages = useMessages();
  const { application, reload } = useApplication();
  const { repository, branch, port, health_path, memory_mb, cpu_millis } = application;
  const { source, compose_file, main_service, addresses } = application;
  const [settings, setSettings] = useState<Settings>({
    repository,
    branch,
    port,
    health_path,
    memory_mb,
    cpu_millis,
    source,
    compose_file,
    main_service,
    addresses,
  });
  const [isSaved, setSaved] = useState(false);
  const { isBusy, error, run } = useAction();

  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      const next = readRepositoryLink(settings);
      await put(`/apps/${application.id}`, next);
      setSettings(next);
      setSaved(true);
      reload();
    });
  };

  return (
    <form className="form-main" onSubmit={submit}>
      <p className="muted">{messages.settings.description}</p>
      <SettingsFields
        settings={settings}
        onChange={(next) => {
          setSaved(false);
          setSettings(next);
        }}
      />
      {error && <ErrorNotice error={error} />}
      {isSaved && (
        <p className="notice" role="status">
          {messages.settings.saved}
        </p>
      )}
      <div className="actions">
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {messages.save}
        </button>
      </div>
    </form>
  );
}
