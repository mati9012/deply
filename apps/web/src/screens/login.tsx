import { type FormEvent, useState } from "react";
import { Link } from "react-router";
import { type Session, post } from "../api";
import { ErrorNotice, Field } from "../components/ui";
import { Welcome } from "../components/welcome";
import { useMessages } from "../language";
import { useAction } from "../live";

export function Login({ onSignedIn }: { onSignedIn: (session: Session) => void }) {
  const messages = useMessages();
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const { isBusy, error, run } = useAction();

  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(() => post<Session>("/auth/login", { email, password }).then(onSignedIn));
  };

  return (
    <Welcome>
      <form className="welcome-form" onSubmit={submit}>
        <div>
          <h1>{messages.login.title}</h1>
          <p className="muted">{messages.login.description}</p>
        </div>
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
        <Field label={messages.welcome.password}>
          <input
            required
            type="password"
            name="password"
            autoComplete="current-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
          />
        </Field>
        {error && <ErrorNotice error={error} />}
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {messages.login.submit}
        </button>
        <Link to="/setup">{messages.login.firstTime}</Link>
      </form>
    </Welcome>
  );
}
