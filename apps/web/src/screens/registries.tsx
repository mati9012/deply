import { type FormEvent, useState } from "react";
import { put, remove } from "../api";
import { ErrorNotice, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";

interface Registry {
  id: string;
  host: string;
  username: string;
}

const EMPTY = { host: "", username: "", password: "" };

export function Registries() {
  const { registries } = useMessages();
  const { data, error, reload } = useResource<Registry[]>("/registries");
  return (
    <>
      <header>
        <h1>{registries.title}</h1>
        <p className="muted">{registries.description}</p>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {!data && !error && <Loading />}
      {data && data.length > 0 && (
        <section className="card connection">
          <h2>{registries.saved}</h2>
          <ul className="connections">
            {data.map((registry) => (
              <SavedRegistry key={registry.id} registry={registry} onRemoved={reload} />
            ))}
          </ul>
        </section>
      )}
      {data && <AddRegistry onSaved={reload} />}
    </>
  );
}

function SavedRegistry({ registry, onRemoved }: { registry: Registry; onRemoved: () => void }) {
  const { registries } = useMessages();
  const { isBusy, error, run } = useAction();
  return (
    <li>
      <span>{registry.host}</span>
      <span className="small muted">{registry.username}</span>
      <button
        type="button"
        className="button"
        aria-label={registries.removeNamed(registry.host)}
        disabled={isBusy}
        onClick={() => run(() => remove(`/registries/${registry.id}`).then(onRemoved))}
      >
        {registries.remove}
      </button>
      {error && <ErrorNotice error={error} />}
    </li>
  );
}

function AddRegistry({ onSaved }: { onSaved: () => void }) {
  const { registries } = useMessages();
  const { isBusy, error, run } = useAction();
  const [draft, setDraft] = useState(EMPTY);
  const change = (values: Partial<typeof EMPTY>) => setDraft({ ...draft, ...values });
  const save = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      await put("/registries", draft);
      setDraft(EMPTY);
      onSaved();
    });
  };
  return (
    <form className="card connection" onSubmit={save}>
      <h2>{registries.add}</h2>
      <label>
        {registries.host}
        <input
          required
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          placeholder="ghcr.io"
          value={draft.host}
          onChange={({ target }) => change({ host: target.value.trim().toLowerCase() })}
        />
      </label>
      <label>
        {registries.username}
        <input
          required
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          value={draft.username}
          onChange={({ target }) => change({ username: target.value })}
        />
      </label>
      <label>
        {registries.password}
        <input
          required
          type="password"
          autoComplete="new-password"
          value={draft.password}
          onChange={({ target }) => change({ password: target.value })}
        />
      </label>
      <p className="muted">{registries.hint}</p>
      {error && <ErrorNotice error={error} />}
      <div className="actions">
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {registries.save}
        </button>
      </div>
    </form>
  );
}
