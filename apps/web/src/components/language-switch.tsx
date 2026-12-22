import { type Language, useLanguage } from "../language";

const OPTIONS: [Language, string][] = [
  ["en", "English"],
  ["pl", "Polski"],
];

export function LanguageSwitch() {
  const { language, messages, setLanguage } = useLanguage();
  return (
    <div role="group" aria-label={messages.language} className="segments">
      {OPTIONS.map(([value, label]) => (
        <button
          key={value}
          type="button"
          lang={value}
          aria-pressed={language === value}
          onClick={() => setLanguage(value)}
        >
          {label}
        </button>
      ))}
    </div>
  );
}
