import { Link } from "react-router";
import type { Settings } from "../api";
import { useMessages } from "../language";
import { REPOSITORY_PATTERN, readRepositoryLink } from "../repository";
import { type GitHubRepository, useGitHub, useRepositories } from "../screens/github";
import { ErrorNotice, Field, Loading } from "./ui";

export function RepositoryField({
  settings,
  onChange,
}: {
  settings: Settings;
  onChange: (part: Partial<Settings>) => void;
}) {
  const { form, github } = useMessages();
  const { data } = useGitHub();
  return (
    <>
      <div className="field-row">
        <Field label={form.repository} hint={form.repositoryHint}>
          <input
            required
            name="repository"
            placeholder="owner/name"
            pattern={REPOSITORY_PATTERN}
            title={form.repositoryFormat}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            value={settings.repository}
            onChange={(event) => onChange({ repository: event.target.value })}
            onBlur={() => onChange(readRepositoryLink(settings))}
          />
        </Field>
        <Field label={form.branch}>
          <input
            required
            name="branch"
            maxLength={200}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            value={settings.branch}
            onChange={(event) => onChange({ branch: event.target.value.trim() })}
          />
        </Field>
      </div>
      {data?.connection && (
        <RepositoryPicker
          text={settings.repository}
          onPick={({ name, default_branch }) =>
            onChange({ repository: name, branch: default_branch })
          }
        />
      )}
      {data && !data.connection && (
        <p className="small muted">
          {github.pickerHint} <Link to="/github">{github.connect}</Link>
        </p>
      )}
    </>
  );
}

function RepositoryPicker({
  text,
  onPick,
}: {
  text: string;
  onPick: (repository: GitHubRepository) => void;
}) {
  const { github } = useMessages();
  const { data, error, reload } = useRepositories();
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!data) {
    return <Loading />;
  }
  const wanted = text.trim().toLowerCase();
  if (data.some(({ name }) => name.toLowerCase() === wanted)) {
    return null;
  }
  const found = data.filter(({ name }) => name.toLowerCase().includes(wanted));
  return (
    <section aria-label={github.yourRepositories}>
      <RepositoryList repositories={found} onPick={onPick} />
    </section>
  );
}

function RepositoryList({
  repositories,
  onPick,
}: {
  repositories: GitHubRepository[];
  onPick: (repository: GitHubRepository) => void;
}) {
  const { github } = useMessages();
  if (repositories.length === 0) {
    return (
      <p className="small muted">
        {github.noMatch} <Link to="/github">{github.chooseRepositories}</Link>
      </p>
    );
  }
  return (
    <ul className="repository-list">
      {repositories.map((repository) => (
        <li key={repository.name}>
          <button type="button" onClick={() => onPick(repository)}>
            <span>{repository.name}</span>
            {repository.is_private && <span className="small muted">{github.private}</span>}
          </button>
        </li>
      ))}
    </ul>
  );
}
