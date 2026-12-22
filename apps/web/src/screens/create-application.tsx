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
import { DomainInput, toHostname } from "../components/domain-input";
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
import { useDomains } from "./domains";

const NEW_PROJECT = "";
const SLUG_PATTERN = "[a-z0-9]([a-z0-9\\-]{0,38}[a-z0-9])?";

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
  const [projectId, setProjectId] = useState(projects[0]?.id ?? NEW_PROJECT);
  const [projectName, setProjectName] = useState("");
  const [name, setName] = useState("");
  const [settings, setSettings] = useState<Settings>(DEFAULT_SETTINGS);
  const [variables, setVariables] = useState<VariableDraft[]>([]);
  const [domain, setDomain] = useState("");
  const { data: domains } = useDomains();
  const [created, setCreated] = useState<Application>();
  const { isBusy, error, run } = useAction();

  const save = async (): Promise<Application> => {
    if (created) {
      return put<Application>(`/apps/${created.id}`, settings);
    }
    let target = projectId;
    if (target === NEW_PROJECT) {
      target = (await post<Project>("/projects", { name: projectName })).id;
      setProjectId(target);
      reload();
    }
    const application = await post<Application>(`/projects/${target}/apps`, {
      name,
      ...settings,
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

  const knownProject = projects.find(({ id }) => id === projectId)?.name ?? projectName;
  const hostname = `${name || "app"}.${knownProject || "project"}.localhost`;
  return (
    <>
      <h1>{form.title}</h1>
      <form className="form-layout" onSubmit={submit}>
        <div className="form-main">
          <FormSection title={form.project} hint={form.projectHint}>
            <div className="field-row">
              {projects.length > 0 && (
                <Field label={form.project}>
                  <select
                    name="project"
                    disabled={created !== undefined}
                    value={projectId}
                    onChange={(event) => setProjectId(event.target.value)}
                  >
                    {projects.map((project) => (
                      <option key={project.id} value={project.id}>
                        {project.name}
                      </option>
                    ))}
                    <option value={NEW_PROJECT}>{form.newProject}</option>
                  </select>
                </Field>
              )}
              {projectId === NEW_PROJECT && (
                <Field label={form.projectName} hint={form.slugHint}>
                  <input
                    required
                    name="project_name"
                    pattern={SLUG_PATTERN}
                    title={form.slugHint}
                    autoComplete="off"
                    value={projectName}
                    onChange={(event) => setProjectName(event.target.value.trim())}
                  />
                </Field>
              )}
            </div>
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
            </div>
          </FormSection>
          {domains?.server_address && (
            <FormSection title={messages.domains.singular} hint={messages.domains.formHint}>
              <DomainInput isRequired={false} value={domain} onChange={setDomain} />
            </FormSection>
          )}
        </div>
        <aside className="card form-aside">
          <h2>{form.next}</h2>
          <ol>
            <li>{form.stepBuild(settings.branch)}</li>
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
