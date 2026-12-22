import { type ReactNode, useState } from "react";
import { type Project, post } from "../api";
import { useMessages } from "../language";
import { Field } from "./ui";

const NEW_PROJECT = "";
export const SLUG_PATTERN = "[a-z0-9]([a-z0-9\\-]{0,38}[a-z0-9])?";

interface ProjectChoice {
  name: string;
  fields: ReactNode;
  save: () => Promise<string>;
}

export function useProjectChoice({
  projects,
  reload,
  isDisabled = false,
}: {
  projects: Project[];
  reload: () => void;
  isDisabled?: boolean;
}): ProjectChoice {
  const { form } = useMessages();
  const [projectId, setProjectId] = useState(projects[0]?.id ?? NEW_PROJECT);
  const [newName, setNewName] = useState("");

  const save = async () => {
    if (projectId !== NEW_PROJECT) {
      return projectId;
    }
    const { id } = await post<Project>("/projects", { name: newName });
    setProjectId(id);
    reload();
    return id;
  };

  const fields = (
    <div className="field-row">
      {projects.length > 0 && (
        <Field label={form.project}>
          <select
            name="project"
            disabled={isDisabled}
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
            value={newName}
            onChange={(event) => setNewName(event.target.value.trim())}
          />
        </Field>
      )}
    </div>
  );
  return { name: projects.find(({ id }) => id === projectId)?.name ?? newName, fields, save };
}
