import { type FormEvent, useState } from "react";
import { useNavigate } from "react-router";
import { type DatabaseSummary, type Project, post } from "../api";
import { SLUG_PATTERN, useProjectChoice } from "../components/project-choice";
import { FormSection } from "../components/settings-fields";
import { ErrorNotice, Field, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";

export function CreateDatabase() {
  const { data: projects, error, reload } = useResource<Project[]>("/projects");
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  return projects ? <CreateDatabaseForm projects={projects} reload={reload} /> : <Loading />;
}

function CreateDatabaseForm({ projects, reload }: { projects: Project[]; reload: () => void }) {
  const { form, databases: texts } = useMessages();
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const project = useProjectChoice({ projects, reload });
  const { isBusy, error, run } = useAction();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      const created = await post<DatabaseSummary>(`/projects/${await project.save()}/databases`, {
        name,
      });
      await navigate(`/databases/${created.id}`);
    });
  };
  return (
    <>
      <h1>{texts.create}</h1>
      <form className="form-layout" onSubmit={submit}>
        <div className="form-main">
          <FormSection title={form.project} hint={texts.projectHint}>
            {project.fields}
          </FormSection>
          <FormSection title={texts.database} hint={texts.nameHint}>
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
        </div>
        <aside className="card form-aside">
          <h2>{texts.next}</h2>
          <ol>
            {texts.steps.map((step) => (
              <li key={step}>{step}</li>
            ))}
          </ol>
          {error && <ErrorNotice error={error} />}
          <button type="submit" className="button button-primary" disabled={isBusy}>
            {texts.create}
          </button>
        </aside>
      </form>
    </>
  );
}
