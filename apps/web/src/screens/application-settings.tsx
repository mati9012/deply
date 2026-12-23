import { type FormEvent, useState } from "react";
import { type Application, type Settings, put } from "../api";
import { Deletion } from "../components/deletion";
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
    <>
      <DeployOnPush application={application} />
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
      <Deletion
        path={`/apps/${application.id}`}
        name={application.name}
        explanation={messages.deletion.application}
        returnTo="/applications"
      />
    </>
  );
}

function DeployOnPush({ application }: { application: Application }) {
  const { settings: texts } = useMessages();
  const { reload } = useApplication();
  const { isBusy, error, run } = useAction();
  const { deploys_on_push, branch } = application;
  const change = () =>
    run(async () => {
      await put(`/apps/${application.id}/deploy-on-push`, { is_enabled: !deploys_on_push });
      reload();
    });
  return (
    <section className="card domain" aria-label={texts.push.title}>
      <div className="page-header">
        <div>
          <h2>{deploys_on_push ? texts.push.on : texts.push.off}</h2>
          <p className="muted">{deploys_on_push ? texts.push.onHint(branch) : texts.push.offHint}</p>
        </div>
        <button type="button" className="button" disabled={isBusy} onClick={change}>
          {deploys_on_push ? texts.push.disable : texts.push.enable}
        </button>
      </div>
      {error && <ErrorNotice error={error} />}
    </section>
  );
}
