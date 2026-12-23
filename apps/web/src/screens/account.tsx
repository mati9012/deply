import { type FormEvent, useState } from "react";
import { type Session, post } from "../api";
import { CodeInput } from "../components/code-input";
import { ErrorNotice, Field } from "../components/ui";
import { useMessages } from "../language";
import { useAction } from "../live";

interface Enrollment {
  secret: string;
  qr_size: number;
  qr_path: string;
}

interface AccountProps {
  session: Session;
  onChange: (session: Session) => void;
}

export function Account({ session, onChange }: AccountProps) {
  const { account } = useMessages();
  const [enrollment, setEnrollment] = useState<Enrollment | null>(null);
  const finish = (has_two_factor: boolean) => {
    setEnrollment(null);
    onChange({ ...session, has_two_factor });
  };
  return (
    <>
      <header>
        <h1>{account.title}</h1>
        <p className="muted">{session.email}</p>
      </header>
      <section className="card domain" aria-label={account.twoFactor}>
        <div>
          <h2>{session.has_two_factor ? account.on : account.off}</h2>
          <p className="muted">{session.has_two_factor ? account.onHint : account.offHint}</p>
        </div>
        {session.has_two_factor && <Disable onDisabled={() => finish(false)} />}
        {!session.has_two_factor && !enrollment && <Enroll onEnrolled={setEnrollment} />}
        {enrollment && <Confirm enrollment={enrollment} onConfirmed={() => finish(true)} />}
      </section>
    </>
  );
}

function PasswordInput({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const messages = useMessages();
  return (
    <Field label={messages.welcome.password}>
      <input
        required
        type="password"
        name="password"
        autoComplete="current-password"
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </Field>
  );
}

function Enroll({ onEnrolled }: { onEnrolled: (enrollment: Enrollment) => void }) {
  const { account } = useMessages();
  const [password, setPassword] = useState("");
  const { isBusy, error, run } = useAction();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(() => post<Enrollment>("/auth/two-factor", { password }).then(onEnrolled));
  };
  return (
    <form className="stack" onSubmit={submit}>
      <PasswordInput value={password} onChange={setPassword} />
      {error && <ErrorNotice error={error} />}
      <div className="actions">
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {account.enable}
        </button>
      </div>
    </form>
  );
}

function Confirm({
  enrollment,
  onConfirmed,
}: {
  enrollment: Enrollment;
  onConfirmed: () => void;
}) {
  const { account } = useMessages();
  const [code, setCode] = useState("");
  const { isBusy, error, run } = useAction();
  const { secret, qr_size, qr_path } = enrollment;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(() => post("/auth/two-factor/confirm", { code }).then(onConfirmed));
  };
  return (
    <form className="stack" onSubmit={submit}>
      <p>{account.scan}</p>
      <svg
        className="qr-code"
        role="img"
        aria-label={account.qrCode}
        viewBox={`-4 -4 ${qr_size + 8} ${qr_size + 8}`}
        shapeRendering="crispEdges"
      >
        <path d={qr_path} />
      </svg>
      <p>
        {account.manual} <code className="mono">{secret}</code>
      </p>
      <CodeInput value={code} onChange={setCode} />
      {error && <ErrorNotice error={error} />}
      <div className="actions">
        <button type="submit" className="button button-primary" disabled={isBusy}>
          {account.confirm}
        </button>
      </div>
    </form>
  );
}

function Disable({ onDisabled }: { onDisabled: () => void }) {
  const { account } = useMessages();
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const { isBusy, error, run } = useAction();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(() => post("/auth/two-factor/disable", { password, code }).then(onDisabled));
  };
  return (
    <form className="stack" onSubmit={submit}>
      <PasswordInput value={password} onChange={setPassword} />
      <CodeInput value={code} onChange={setCode} />
      {error && <ErrorNotice error={error} />}
      <div className="actions">
        <button type="submit" className="button" disabled={isBusy}>
          {account.disable}
        </button>
      </div>
    </form>
  );
}
