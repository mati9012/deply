import { useMessages } from "../language";
import { Field } from "./ui";

export function CodeInput({
  value,
  onChange,
}: {
  value: string;
  onChange: (value: string) => void;
}) {
  const { account } = useMessages();
  return (
    <Field label={account.code} hint={account.codeHint}>
      <input
        required
        name="code"
        inputMode="numeric"
        autoComplete="one-time-code"
        pattern="[0-9 ]{6,7}"
        maxLength={7}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </Field>
  );
}
