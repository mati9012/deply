import type { VariableDraft } from "../api";
import { useMessages } from "../language";

export function VariableInputs({
  draft,
  onChange,
}: {
  draft: VariableDraft;
  onChange: (draft: VariableDraft) => void;
}) {
  const { environment } = useMessages();
  return (
    <>
      <input
        required
        className="mono"
        aria-label={draft.is_secret ? environment.secretName : environment.variableName}
        placeholder={draft.is_secret ? "API_TOKEN" : "LOG_LEVEL"}
        pattern="(?!PORT$)[A-Za-z_][A-Za-z0-9_]{0,127}"
        title={environment.nameHint}
        autoComplete="off"
        spellCheck={false}
        value={draft.name}
        onChange={(event) => onChange({ ...draft, name: event.target.value.trim() })}
      />
      <ValueInput
        label={draft.is_secret ? environment.secretValue : environment.variableValue}
        isSecret={draft.is_secret}
        value={draft.value}
        onChange={(value) => onChange({ ...draft, value })}
      />
    </>
  );
}

export function ValueInput({
  label,
  isSecret,
  value,
  onChange,
}: {
  label: string;
  isSecret: boolean;
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <textarea
      rows={1}
      className={isSecret ? "mono concealed" : "mono"}
      aria-label={label}
      maxLength={16384}
      required={isSecret}
      autoComplete="off"
      spellCheck={false}
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  );
}
