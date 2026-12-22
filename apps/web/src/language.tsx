import { createContext, type ReactNode, useContext, useEffect, useMemo, useState } from "react";
import { type Messages, en } from "./messages/en";
import { pl } from "./messages/pl";

const LANGUAGES = { en, pl };
const STORAGE_KEY = "deply.language";
export type Language = keyof typeof LANGUAGES;

interface LanguageValue {
  language: Language;
  messages: Messages;
  setLanguage: (language: Language) => void;
}

const LanguageContext = createContext<LanguageValue>({
  language: "en",
  messages: en,
  setLanguage: () => undefined,
});

function initialLanguage(): Language {
  const stored = localStorage.getItem(STORAGE_KEY);
  if (stored === "en" || stored === "pl") {
    return stored;
  }
  return navigator.language.startsWith("pl") ? "pl" : "en";
}

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [language, choose] = useState(initialLanguage);
  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);
  const value = useMemo(
    () => ({
      language,
      messages: LANGUAGES[language],
      setLanguage: (next: Language) => {
        localStorage.setItem(STORAGE_KEY, next);
        choose(next);
      },
    }),
    [language],
  );
  return <LanguageContext value={value}>{children}</LanguageContext>;
}

export const useLanguage = () => useContext(LanguageContext);
export const useMessages = () => useContext(LanguageContext).messages;
