import { useMessages } from "../language";
import { Field } from "./ui";

export function DomainInput({
  isRequired,
  label,
  placeholder = "www.example.com",
  value,
  onChange,
}: {
  isRequired: boolean;
  label?: string;
  placeholder?: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const { domains } = useMessages();
  return (
    <Field label={label ?? domains.address} hint={domains.terms}>
      <input
        required={isRequired}
        name="domain"
        inputMode="url"
        placeholder={placeholder}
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
