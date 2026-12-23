import { type FormEvent, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { remove } from "../api";
import { useMessages } from "../language";
import { useAction } from "../live";
import { ErrorNotice, Field } from "./ui";

interface DeletionProps {
  path: string;
  name: string;
  explanation: string;
  returnTo: string;
}

export function Deletion(props: DeletionProps) {
  const { deletion } = useMessages();
  const [isOpen, setOpen] = useState(false);
  return (
    <section className="card domain" aria-label={deletion.title(props.name)}>
      <div className="page-header">
        <div>
          <h2>{deletion.title(props.name)}</h2>
          <p className="muted">{props.explanation}</p>
        </div>
        <button type="button" className="button button-danger" onClick={() => setOpen(true)}>
          {deletion.open}
        </button>
      </div>
      {isOpen && <DeletionDialog {...props} onClose={() => setOpen(false)} />}
    </section>
  );
}

function DeletionDialog({
  path,
  name,
  explanation,
  returnTo,
  onClose,
}: DeletionProps & { onClose: () => void }) {
  const { deletion, cancel } = useMessages();
  const navigate = useNavigate();
  const dialog = useRef<HTMLDialogElement>(null);
  const [typed, setTyped] = useState("");
  const { isBusy, error, run } = useAction();
  useEffect(() => dialog.current?.showModal(), []);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      await remove(path);
      await navigate(returnTo);
    });
  };
  return (
    <dialog ref={dialog} aria-labelledby="deletion-title" onClose={onClose}>
      <h2 id="deletion-title">{deletion.question(name)}</h2>
      <p>{explanation}</p>
      <form className="stack" onSubmit={submit}>
        <Field label={deletion.typeName(name)}>
          <input
            required
            autoComplete="off"
            value={typed}
            onChange={(event) => setTyped(event.target.value)}
          />
        </Field>
        {error && <ErrorNotice error={error} />}
        <div className="actions dialog-actions">
          <button type="button" className="button" onClick={() => dialog.current?.close()}>
            {cancel}
          </button>
          <button type="submit" className="button button-danger" disabled={isBusy || typed !== name}>
            {deletion.confirm}
          </button>
        </div>
      </form>
    </dialog>
  );
}
