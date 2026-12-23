import { type FormEvent, useState } from "react";
import { type Session, post, put } from "../api";
import { CodeInput } from "../components/code-input";
import { LanguageSwitch } from "../components/language-switch";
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
  return (
    <>
      <header>
        <h1>{account.title}</h1>
        <p className="muted">{session.email}</p>
      </header>
      <TwoFactor session={session} onChange={onChange} />
      <PasswordChange hasTwoFactor={session.has_two_factor} />
    </>
  );
}

export function RequiredTwoFactor({
  session,
  onChange,
  onSignedOut,
}: AccountProps & { onSignedOut: () => void }) {
  const messages = useMessages();
  const { account } = messages;
  const { isBusy, error, run } = useAction();
  return (
    <main className="page">
      <header>
        <h1>{account.requiredTitle}</h1>
        <p className="muted">{account.requiredHint}</p>
      </header>
      <TwoFactor session={session} onChange={onChange} />
      <div className="actions">
        <LanguageSwitch />
        <button
          type="button"
          className="button"
          disabled={isBusy}
          onClick={() => run(() => post("/auth/logout").then(onSignedOut))}
        >
          {messages.signOut}
        </button>
      </div>
      {error && <ErrorNotice error={error} />}
    </main>
  );
}

function TwoFactor({ session, onChange }: AccountProps) {
  const { account } = useMessages();
  const [enrollment, setEnrollment] = useState<Enrollment | null>(null);
  const finish = (has_two_factor: boolean) => {
    setEnrollment(null);
    onChange({ ...session, has_two_factor });
  };
  return (
    <section className="card domain" aria-label={account.twoFactor}>
      <div>
        <h2>{session.has_two_factor ? account.on : account.off}</h2>
        <p className="muted">
          {session.has_two_factor
            ? session.is_owner
              ? account.onHint
              : account.memberHint
            : account.offHint}
        </p>
      </div>
      {session.has_two_factor && session.is_owner && <Disable onDisabled={() => finish(false)} />}
      {!session.has_two_factor && !enrollment && <Enroll onEnrolled={setEnrollment} />}
      {enrollment && <Confirm enrollment={enrollment} onConfirmed={() => finish(true)} />}
    </section>
  );
}

function PasswordChange({ hasTwoFactor }: { hasTwoFactor: boolean }) {
  const messages = useMessages();
  const { account } = messages;
  const [password, setPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [code, setCode] = useState("");
  const [isSaved, setSaved] = useState(false);
  const { isBusy, error, run } = useAction();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    setSaved(false);
    run(async () => {
      await put("/auth/password", {
        password,
        new_password: newPassword,
        code: hasTwoFactor ? code : null,
      });
      setPassword("");
      setNewPassword("");
      setCode("");
      setSaved(true);
    });
  };
  return (
    <section className="card domain" aria-label={account.changePassword}>
      <div>
        <h2>{account.changePassword}</h2>
        <p className="muted">{account.changePasswordHint}</p>
      </div>
      <form className="stack" onSubmit={submit}>
        <PasswordInput label={account.currentPassword} value={password} onChange={setPassword} />
        <Field label={account.newPassword} hint={messages.setup.passwordHint}>
          <input
            required
            type="password"
            name="new-password"
            minLength={12}
            autoComplete="new-password"
            value={newPassword}
            onChange={(event) => setNewPassword(event.target.value)}
          />
        </Field>
        {hasTwoFactor && <CodeInput value={code} onChange={setCode} />}
        {error && <ErrorNotice error={error} />}
        {isSaved && (
          <p className="notice" role="status">
            {account.passwordChanged}
          </p>
        )}
        <div className="actions">
          <button type="submit" className="button button-primary" disabled={isBusy}>
            {account.changePassword}
          </button>
        </div>
      </form>
    </section>
  );
}

export function PasswordInput({
  label,
  value,
  onChange,
}: {
  label?: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const messages = useMessages();
  return (
    <Field label={label ?? messages.welcome.password}>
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
