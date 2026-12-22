import { useMessages } from "../language";
import { Field } from "./ui";

export function DomainInput({
  isRequired,
  value,
  onChange,
}: {
  isRequired: boolean;
  value: string;
  onChange: (value: string) => void;
}) {
  const { domains } = useMessages();
  return (
    <Field label={domains.address} hint={domains.terms}>
      <input
        required={isRequired}
        name="domain"
        inputMode="url"
        placeholder="www.example.com"
        autoComplete="off"
        autoCapitalize="none"
        spellCheck={false}
        maxLength={253}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </Field>
  );
}

export function toHostname(value: string): string {
  const address = value.trim();
  const url = address.includes("://") ? address : `https://${address}`;
  return URL.canParse(url) ? new URL(url).hostname : address;
}
