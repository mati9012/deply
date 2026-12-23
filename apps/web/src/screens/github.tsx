import { useEffect, useRef } from "react";
import { useSearchParams } from "react-router";
import { post, remove } from "../api";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";

interface Connection {
  slug: string;
  owner: string;
  access_url: string;
  settings_url: string;
}

export interface GitHubRepository {
  name: string;
  is_private: boolean;
  default_branch: string;
}

export function useGitHub() {
  return useResource<{ connection: Connection | null }>("/github");
}

export function useRepositories() {
  return useResource<GitHubRepository[]>("/github/repositories");
}

export function GitHub() {
  const { github } = useMessages();
  const { data, error, reload } = useGitHub();
  return (
    <>
      <header>
        <h1>GitHub</h1>
        <p className="muted">{github.description}</p>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {!data && !error && <Loading />}
      {data?.connection && <Connected connection={data.connection} onRemoved={reload} />}
      {data && !data.connection && <Connect />}
    </>
  );
}

function Connect() {
  const { github } = useMessages();
  const [search, setSearch] = useSearchParams();
  const { isBusy, error, run } = useAction();
  const code = search.get("code");
  const state = search.get("state");
  const isStarted = useRef(false);

  useEffect(() => {
    if (!code || !state || isStarted.current) {
      return;
    }
    isStarted.current = true;
    run(async () => {
      setSearch({}, { replace: true });
      const connection = await post<Connection>("/github", { code, state });
      location.assign(connection.access_url);
    });
  }, [code, state, run, setSearch]);

  const register = () =>
    run(async () => {
      const { url, manifest } = await post<{ url: string; manifest: string }>(
        "/github/registration",
      );
      submitManifest(url, manifest);
    });

  return (
    <section className="card connection">
      <h2>{github.connectTitle}</h2>
      <ol>
        {github.steps.map((step) => (
          <li key={step}>{step}</li>
        ))}
      </ol>
      <p className="muted">{github.readOnly}</p>
      {error && <ErrorNotice error={error} />}
      <div className="actions">
        <button
          type="button"
          className="button button-primary"
          disabled={isBusy}
          onClick={register}
        >
          {github.connect}
        </button>
      </div>
    </section>
  );
}

function Connected({ connection, onRemoved }: { connection: Connection; onRemoved: () => void }) {
  const { github } = useMessages();
  const { data: repositories, error, reload } = useRepositories();
  const disconnect = useAction();
  return (
    <section className="card connection">
      <h2>{github.connectedTo(connection.owner)}</h2>
      {repositories && <p className="muted">{github.available(repositories.length)}</p>}
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {repositories && repositories.length > 0 && (
        <ul className="repository-list">
          {repositories.map(({ name, is_private }) => (
            <li key={name}>
              <span>{name}</span>
              {is_private && <span className="small muted">{github.private}</span>}
            </li>
          ))}
        </ul>
      )}
      {disconnect.error && <ErrorNotice error={disconnect.error} />}
      <div className="actions">
        <a href={connection.access_url} className="button">
          {github.chooseRepositories}
        </a>
        <button
          type="button"
          className="button"
          disabled={disconnect.isBusy}
          onClick={() => disconnect.run(() => remove("/github").then(onRemoved))}
        >
          {github.disconnect}
        </button>
      </div>
      <p className="small muted">
        {github.disconnectHint}{" "}
        <a href={connection.settings_url} target="_blank" rel="noreferrer">
          {github.appSettings}
        </a>
      </p>
    </section>
  );
}

function submitManifest(url: string, manifest: string) {
  const form = document.createElement("form");
  form.method = "post";
  form.action = url;
  const field = document.createElement("input");
  field.type = "hidden";
  field.name = "manifest";
  field.value = manifest;
  form.append(field);
  document.body.append(form);
  form.submit();
}
