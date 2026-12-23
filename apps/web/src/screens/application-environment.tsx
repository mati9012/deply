import { type FormEvent, useState } from "react";
import { type Environment, type Variable, post, remove, saveVariable } from "../api";
import { EnvironmentUpload } from "../components/environment-upload";
import { ErrorNotice, Loading } from "../components/ui";
import { ValueInput, VariableInputs } from "../components/variable-inputs";
import type { EnvironmentFile } from "../environment-file";
import { formatMoment } from "../format";
import { useLanguage, useMessages } from "../language";
import { useAction, useResource } from "../live";
import { useApplication } from "./application";

export function ApplicationEnvironment() {
  const { environment: texts } = useMessages();
  const { application } = useApplication();
  const { data, error, reload } = useResource<Environment>(`/apps/${application.id}/environment`, {
    reloadOn: (event) => "application_id" in event && event.application_id === application.id,
  });
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!data) {
    return <Loading />;
  }
  const group = (isSecret: boolean) => ({
    applicationId: application.id,
    isSecret,
    variables: data.variables.filter((variable) => variable.is_secret === isSecret),
    reload,
  });
  return (
    <>
      {data.is_restart_needed && (
        <RestartNotice applicationId={application.id} onRestarted={reload} />
      )}
      <FileImport applicationId={application.id} saved={data.variables} reload={reload} />
      <section className="stack" aria-label={texts.addresses}>
        <h2>{texts.addresses}</h2>
        <p className="muted">{texts.addressesHint}</p>
        <dl className="address-variables">
          {data.addresses.map(({ name, value }) => (
            <div key={name}>
              <dt className="mono">{name}</dt>
              <dd className="mono">{value}</dd>
            </div>
          ))}
        </dl>
      </section>
      <VariableGroup title={texts.variables} hint={texts.variablesHint} {...group(false)} />
      <VariableGroup title={texts.secrets} hint={texts.secretsHint} {...group(true)} />
    </>
  );
}

function RestartNotice({
  applicationId,
  onRestarted,
}: {
  applicationId: string;
  onRestarted: () => void;
}) {
  const { environment: texts } = useMessages();
  const [isPostponed, setPostponed] = useState(false);
  const { isBusy, error, run } = useAction();
  const restart = () =>
    run(async () => {
      await post(`/apps/${applicationId}/restart`);
      onRestarted();
    });
  if (isPostponed) {
    return null;
  }
  return (
    <>
      <div className="notice notice-warning" role="status">
        <div>
          <p className="strong">{texts.restartTitle}</p>
          <p>{texts.restartHint}</p>
        </div>
        <div className="actions">
          <button type="button" className="button" onClick={() => setPostponed(true)}>
            {texts.later}
          </button>
          <button
            type="button"
            className="button button-primary"
            disabled={isBusy}
            onClick={restart}
          >
            {texts.restartNow}
          </button>
        </div>
      </div>
      {error && <ErrorNotice error={error} />}
    </>
  );
}

function FileImport({
  applicationId,
  saved,
  reload,
}: {
  applicationId: string;
  saved: Variable[];
  reload: () => void;
}) {
  const messages = useMessages();
  const { environment: texts } = messages;
  const [file, setFile] = useState<EnvironmentFile>();
  const { isBusy, error, run } = useAction();
  const existing = new Map(saved.map((variable) => [variable.name, variable]));
  const managed = (file?.variables ?? []).filter(({ name }) => existing.get(name)?.database_name);
  const variables = (file?.variables ?? []).filter((variable) => !managed.includes(variable));
  const replaced = variables.filter(({ name }) => existing.has(name));
  const skipped = [...(file?.skipped ?? []), ...managed.map(({ name }) => name)];
  const names = (list: { name: string }[]) => list.map(({ name }) => name).join(", ");
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      try {
        for (const variable of variables) {
          const isPlain = existing.get(variable.name)?.is_secret === false;
          await saveVariable(applicationId, {
            ...variable,
            is_secret: variable.is_secret && !isPlain,
          });
        }
        setFile(undefined);
      } finally {
        reload();
      }
    });
  };
  return (
    <section className="stack">
      <div className="actions upload-row">
        <EnvironmentUpload onRead={setFile} />
        <span className="muted">{texts.uploadHint}</span>
      </div>
      {file && (
        <form className="card stack upload-review" aria-label={texts.upload} onSubmit={submit}>
          <p className="strong">{texts.fileFound(variables.length)}</p>
          <p className="mono">{names(variables)}</p>
          {replaced.length > 0 && <p>{texts.fileReplaces(names(replaced))}</p>}
          {skipped.length > 0 && <p className="muted">{texts.fileSkipped(skipped.join(", "))}</p>}
          <div className="actions">
            <button type="button" className="button" onClick={() => setFile(undefined)}>
              {messages.cancel}
            </button>
            <button
              type="submit"
              className="button button-primary"
              disabled={isBusy || variables.length === 0}
            >
              {texts.saveAll}
            </button>
          </div>
          {error && <ErrorNotice error={error} />}
        </form>
      )}
    </section>
  );
}

interface GroupProps {
  applicationId: string;
  isSecret: boolean;
  variables: Variable[];
  reload: () => void;
}

function VariableGroup({
  title,
  hint,
  ...group
}: GroupProps & { title: string; hint: string }) {
  const { environment: texts } = useMessages();
  const { applicationId, isSecret, variables, reload } = group;
  const [isAdding, setAdding] = useState(false);
  return (
    <section className="stack">
      <div className="page-header">
        <div>
          <h2>{title}</h2>
          <p className="muted">{hint}</p>
        </div>
        <button
          type="button"
          className="button"
          disabled={isAdding}
          onClick={() => setAdding(true)}
        >
          {isSecret ? texts.addSecret : texts.addVariable}
        </button>
      </div>
      {isAdding && <NewVariable {...group} onClose={() => setAdding(false)} />}
      {variables.length === 0 && !isAdding && <p className="muted">{texts.empty}</p>}
      {variables.map((variable) =>
        variable.database_name ? (
          <ManagedVariable key={variable.name} name={variable.name} source={variable.database_name} />
        ) : (
          <SavedVariable
            key={variable.name}
            applicationId={applicationId}
            variable={variable}
            reload={reload}
          />
        ),
      )}
    </section>
  );
}

function NewVariable({
  applicationId,
  isSecret,
  variables,
  reload,
  onClose,
}: GroupProps & { onClose: () => void }) {
  const messages = useMessages();
  const [draft, setDraft] = useState({ name: "", value: "", is_secret: isSecret });
  const { isBusy, error, run } = useAction();
  const isTaken = variables.some(({ name }) => name === draft.name);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      await saveVariable(applicationId, draft);
      reload();
      onClose();
    });
  };
  return (
    <form className="variable card" onSubmit={submit}>
      <VariableInputs draft={draft} onChange={setDraft} />
      <div className="actions">
        <button type="button" className="button" onClick={onClose}>
          {messages.cancel}
        </button>
        <button type="submit" className="button button-primary" disabled={isBusy || isTaken}>
          {messages.save}
        </button>
      </div>
      {isTaken && (
        <p className="tone-bad" role="alert">
          {messages.environment.taken(draft.name)}
        </p>
      )}
      {error && <ErrorNotice error={error} />}
    </form>
  );
}

function ManagedVariable({ name, source }: { name: string; source: string }) {
  const { environment: texts } = useMessages();
  return (
    <div className="variable card">
      <span className="mono variable-name">{name}</span>
      <span className="muted">{texts.setBy(source)}</span>
      <span className="muted">{texts.managed}</span>
    </div>
  );
}

function SavedVariable({
  applicationId,
  variable,
  reload,
}: {
  applicationId: string;
  variable: Variable;
  reload: () => void;
}) {
  const { language, messages } = useLanguage();
  const { environment: texts } = messages;
  const { name, is_secret } = variable;
  const [draft, setDraft] = useState<string>();
  const { isBusy, error, run } = useAction();
  const isEditing = draft !== undefined;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run(async () => {
      await saveVariable(applicationId, { name, value: draft ?? "", is_secret });
      reload();
      setDraft(undefined);
    });
  };
  const discard = () =>
    run(async () => {
      await remove(`/apps/${applicationId}/environment/${name}`);
      reload();
    });
  return (
    <form className="variable card" aria-label={name} onSubmit={submit}>
      <span className="mono variable-name">{name}</span>
      {is_secret && !isEditing ? (
        <span className="muted">{texts.saved(formatMoment(variable.updated_at, language))}</span>
      ) : (
        <ValueInput
          label={texts.valueOf(name)}
          isSecret={is_secret}
          value={draft ?? variable.value ?? ""}
          onChange={setDraft}
        />
      )}
      <div className="actions">
        {isEditing ? (
          <>
            <button type="button" className="button" onClick={() => setDraft(undefined)}>
              {messages.cancel}
            </button>
            <button type="submit" className="button button-primary" disabled={isBusy}>
              {messages.save}
            </button>
          </>
        ) : (
          <>
            {is_secret && (
              <button type="button" className="button" onClick={() => setDraft("")}>
                {texts.replace}
              </button>
            )}
            <button type="button" className="button" disabled={isBusy} onClick={discard}>
              {texts.remove}
            </button>
          </>
        )}
      </div>
      {error && <ErrorNotice error={error} />}
    </form>
  );
}
