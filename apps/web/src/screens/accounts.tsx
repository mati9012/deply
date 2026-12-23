import { type FormEvent, useState } from "react";
import { type AccountSummary, type Session, post, remove } from "../api";
import { CodeInput } from "../components/code-input";
import { ErrorNotice, Field, Loading } from "../components/ui";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";
import { PasswordInput } from "./account";

const EMPTY = { email: "", new_password: "", password: "", code: "" };

export function Accounts({ session }: { session: Session }) {
  const { accounts } = useMessages();
  const { data, error, reload } = useResource<AccountSummary[]>("/accounts");
  return (
    <>
      <header>
        <h1>{accounts.title}</h1>
        <p className="muted">{accounts.description}</p>
      </header>
      {error && <ErrorNotice error={error} onRetry={reload} />}
      {!data && !error && <Loading />}
      {data && (
        <section className="card connection">
          <h2>{accounts.existing}</h2>
          <ul className="connections">
            {data.map((account) => (
              <ExistingAccount key={account.id} account={account} onRemoved={reload} />
            ))}
          </ul>
        </section>
      )}
      <AddAccount hasTwoFactor={session.has_two_factor} onCreated={reload} />
    </>
  );
}

function ExistingAccount({
  account,
  onRemoved,
}: {
  account: AccountSummary;
  onRemoved: () => void;
}) {
  const { accounts, cancel } = useMessages();
  const { isBusy, error, run } = useAction();
  const [isConfirming, setConfirming] = useState(false);
  const { id, email, is_owner, has_two_factor } = account;
  const state = has_two_factor ? accounts.ready : accounts.waiting;
  return (
    <li>
      <span>{email}</span>
      <span className="small muted">{is_owner ? accounts.owner : state}</span>
      {!is_owner && !isConfirming && (
        <button
          type="button"
          className="button button-danger"
          aria-label={accounts.removeNamed(email)}
          onClick={() => setConfirming(true)}
        >
          {accounts.remove}
        </button>
      )}
      {isConfirming && (
        <div className="stack">
          <p>{accounts.removeWarning}</p>
          <div className="actions">
            <button type="button" className="button" onClick={() => setConfirming(false)}>
              {cancel}
            </button>
            <button
              type="button"
              className="button button-danger"
              disabled={isBusy}
              onClick={() => run(() => remove(`/accounts/${id}`).then(onRemoved))}
            >
              {accounts.confirmRemove}
            </button>
          </div>
        </div>
      )}
      {error && <ErrorNotice error={error} />}
    </li>
  );
}

function AddAccount({
  hasTwoFactor,
  onCreated,
}: {
  hasTwoFactor: boolean;
  onCreated: () => void;
}) {
  const messages = useMessages();
  const { accounts } = messages;
  const { isBusy, error, run } = useAction();
  const [draft, setDraft] = useState(EMPTY);
  const [created, setCreated] = useState("");
  const change = (values: Partial<typeof EMPTY>) => setDraft({ ...draft, ...values });
  const save = (event: FormEvent) => {
    event.preventDefault();
    setCreated("");
    run(async () => {
      await post("/accounts", { ...draft, code: hasTwoFactor ? draft.code : null });
      setCreated(draft.email);
      setDraft(EMPTY);
      onCreated();
    });
  };
  return (
    <section className="card connection" aria-label={accounts.add}>
      <div>
        <h2>{accounts.add}</h2>
        <p className="muted">{accounts.addHint}</p>
      </div>
      <form className="stack" onSubmit={save}>
        <Field label={accounts.email}>
          <input
            required
            type="email"
            autoComplete="off"
            value={draft.email}
            onChange={({ target }) => change({ email: target.value })}
          />
        </Field>
        <Field label={accounts.firstPassword} hint={messages.setup.passwordHint}>
          <input
            required
            type="password"
            minLength={12}
            autoComplete="new-password"
            value={draft.new_password}
            onChange={({ target }) => change({ new_password: target.value })}
          />
        </Field>
        <PasswordInput
          label={accounts.yourPassword}
          value={draft.password}
          onChange={(password) => change({ password })}
        />
        {hasTwoFactor && <CodeInput value={draft.code} onChange={(code) => change({ code })} />}
        {error && <ErrorNotice error={error} />}
        {created && (
          <p className="notice" role="status">
            {accounts.created(created)}
          </p>
        )}
        <div className="actions">
          <button type="submit" className="button button-primary" disabled={isBusy}>
            {accounts.add}
          </button>
        </div>
      </form>
    </section>
  );
}
