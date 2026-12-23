import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import {
  type Application,
  type Deployment,
  type Project,
  type Settings,
  type VariableDraft,
  post,
  put,
  saveVariable,
} from "../api";
import { EnvironmentUpload } from "../components/environment-upload";
import { DomainInput, toHostname } from "../components/domain-input";
import { SLUG_PATTERN, useProjectChoice } from "../components/project-choice";
import {
  DEFAULT_SETTINGS,
  FormSection,
  SettingsFields,
  memoryLabel,
} from "../components/settings-fields";
import { ErrorNotice, Field, Loading } from "../components/ui";
import { VariableInputs } from "../components/variable-inputs";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";
import { readRepositoryLink } from "../repository";
import { useDomains } from "./domains";

export function CreateApplication() {
  const { data: projects, error, reload } = useResource<Project[]>("/projects");
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  return projects ? <CreateApplicationForm projects={projects} reload={reload} /> : <Loading />;
}

function CreateApplicationForm({
  projects,
  reload,
}: {
  projects: Project[];
  reload: () => void;
}) {
  const messages = useMessages();
  const { form } = messages;
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [settings, setSettings] = useState<Settings>(DEFAULT_SETTINGS);
  const [variables, setVariables] = useState<VariableDraft[]>([]);
  const [skipped, setSkipped] = useState<string[]>([]);
  const [domain, setDomain] = useState("");
  const [isPublic, setPublic] = useState(true);
  const { data: domains } = useDomains();
  const [created, setCreated] = useState<Application>();
  const project = useProjectChoice({ projects, reload, isDisabled: created !== undefined });
  const { isBusy, error, run } = useAction();

  const save = async (): Promise<Application> => {
    const source = readRepositoryLink(settings);
    setSettings(source);
    if (created) {
      return put<Application>(`/apps/${created.id}`, source);
    }
    const application = await post<Application>(`/projects/${await project.save()}/apps`, {
      name,
      is_public: isPublic,
      ...source,
    });
    setCreated(application);
    return application;
  };

  const addVariable = (is_secret: boolean) =>
    setVariables([...variables, { name: "", value: "", is_secret }]);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      const application = await save();
      for (const variable of variables) {
        await saveVariable(application.id, variable);
      }
      if (domain) {
        await post(`/apps/${application.id}/domains`, { hostname: toHostname(domain) });
        setDomain("");
      }
      const deployment = await post<Deployment>(`/apps/${application.id}/deploy`);
      await navigate(`/deployments/${deployment.id}`);
    });
  };

  const server = domains?.server_domain?.hostname;
  const hostname =
    server && isPublic
      ? `${name || "app"}.${server}`
      : `${name || "app"}.${project.name || "project"}.localhost`;
  return (
    <>
      <h1>{form.title}</h1>
      <form className="form-layout" onSubmit={submit}>
        <div className="form-main">
          <FormSection title={form.project} hint={form.projectHint}>
            {project.fields}
            <Field label={form.name} hint={form.slugHint}>
              <input
                required
                name="name"
                disabled={created !== undefined}
                pattern={SLUG_PATTERN}
                title={form.slugHint}
                autoComplete="off"
                value={name}
                onChange={(event) => setName(event.target.value.trim())}
              />
            </Field>
          </FormSection>
          <SettingsFields settings={settings} onChange={setSettings} />
          <FormSection title={messages.environment.title} hint={messages.environment.formHint}>
            {variables.map((variable, position) => (
              <div key={position} className="variable">
                <VariableInputs
                  draft={variable}
                  onChange={(next) => setVariables(variables.with(position, next))}
                />
                <button
                  type="button"
                  className="button"
                  onClick={() => setVariables(variables.toSpliced(position, 1))}
                >
                  {messages.environment.remove}
                </button>
              </div>
            ))}
            <div className="actions">
              <button type="button" className="button" onClick={() => addVariable(false)}>
                {messages.environment.addVariable}
              </button>
              <button type="button" className="button" onClick={() => addVariable(true)}>
                {messages.environment.addSecret}
              </button>
              <EnvironmentUpload
                onRead={(file) => {
                  const names = new Set(file.variables.map((variable) => variable.name));
                  setVariables([
                    ...variables.filter((variable) => !names.has(variable.name)),
                    ...file.variables,
                  ]);
                  setSkipped(file.skipped);
                }}
              />
            </div>
            {skipped.length > 0 && (
              <p className="muted" role="status">
                {messages.environment.fileSkipped(skipped.join(", "))}
              </p>
            )}
          </FormSection>
          {domains?.server_address && (
            <FormSection title={messages.domains.singular} hint={messages.domains.formHint}>
              {server && (
                <label className="check">
                  <input
                    type="checkbox"
                    disabled={created !== undefined}
                    checked={isPublic}
                    onChange={(event) => setPublic(event.target.checked)}
                  />
                  {messages.domains.visibility.onCreate(`${name || "app"}.${server}`)}
                </label>
              )}
              <DomainInput isRequired={false} value={domain} onChange={setDomain} />
            </FormSection>
          )}
        </div>
        <aside className="card form-aside">
          <h2>{form.next}</h2>
          <ol>
            <li>{form.sources[settings.source].step(settings.branch)}</li>
            <li>
              {form.stepStart(
                memoryLabel(settings.memory_mb),
                messages.application.cores(settings.cpu_millis / 1000),
              )}
            </li>
            <li>{form.stepHealth(settings.health_path)}</li>
            <li>{form.stepOpen(domain ? toHostname(domain) : hostname)}</li>
          </ol>
          {error && <ErrorNotice error={error} />}
          <button type="submit" className="button button-primary" disabled={isBusy}>
            {form.deploy}
          </button>
        </aside>
      </form>
    </>
  );
}
