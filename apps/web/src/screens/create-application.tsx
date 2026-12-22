import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import { type Application, type Deployment, type Project, type Settings, post } from "../api";
import {
  DEFAULT_SETTINGS,
  FormSection,
  SettingsFields,
  memoryLabel,
} from "../components/settings-fields";
import { ErrorNotice, Field, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";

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
  const { isBusy, error, run } = useAction();

  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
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
                pattern={SLUG_PATTERN}
                title={form.slugHint}
                autoComplete="off"
                value={name}
                onChange={(event) => setName(event.target.value.trim())}
              />
            </Field>
          </FormSection>
          <SettingsFields settings={settings} onChange={setSettings} />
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
            <li>{form.stepOpen(hostname)}</li>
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
