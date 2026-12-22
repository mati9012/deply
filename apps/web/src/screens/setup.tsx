import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import { type Session, post } from "../api";
import { ErrorNotice, Field } from "../components/ui";
import { Welcome } from "../components/welcome";
import { useMessages } from "../language";
import { useAction } from "../live";

const MIN_PASSWORD_LENGTH = 12;

export function Setup({ onSignedIn }: { onSignedIn: (session: Session) => void }) {
  const messages = useMessages();
  const [code, setCode] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const { isBusy, error, run } = useAction();

  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(() =>
      post<Session>("/auth/register", { setup_code: code.trim(), email, password }).then(
        onSignedIn,
      ),
    );
  };

  return (
    <Welcome>
      <form className="welcome-form" onSubmit={submit}>
        <div>
          <h1>{messages.setup.title}</h1>
          <p className="muted">{messages.setup.description}</p>
        </div>
        <Field label={messages.setup.code} hint={messages.setup.codeHint}>
          <input
            required
            name="setup_code"
            className="mono"
            placeholder="XXXX-XXXX-XXXX"
            autoComplete="one-time-code"
            spellCheck={false}
            value={code}
            onChange={(event) => setCode(event.target.value)}
          />
        </Field>
        <Field label={messages.welcome.email}>
          <input
            required
            type="email"
            name="email"
            autoComplete="username"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
          />
        </Field>
        <Field label={messages.welcome.password} hint={messages.setup.passwordHint}>
          <input
            required
            type="password"
            name="password"
            minLength={MIN_PASSWORD_LENGTH}
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
          />
        </Field>
        {error && <ErrorNotice error={error} />}
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {messages.setup.submit}
        </button>
        <p className="muted">{messages.setup.next}</p>
        <Link to="/">{messages.setup.haveAccount}</Link>
      </form>
    </Welcome>
  );
}
