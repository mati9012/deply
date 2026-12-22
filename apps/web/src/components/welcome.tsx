import type { ReactNode } from "react";
import { useMessages } from "../language";
import { LanguageSwitch } from "./language-switch";
import { Logo } from "./ui";

export function Welcome({ children }: { children: ReactNode }) {
  const messages = useMessages();
  return (
    <div className="welcome">
      <div className="welcome-brand">
        <div className="brand">
          <Logo size={28} />
          Deply
        </div>
        <div className="welcome-hero">
          <svg aria-hidden="true" viewBox="0 0 400 230" fill="none" strokeLinecap="round">
            <path d="M10 40a190 180 0 0 0 380 0" stroke="#262B38" strokeWidth="22" />
            <path d="M58 40a142 132 0 0 0 284 0" stroke="#3A4052" strokeWidth="22" />
            <path d="M106 40a94 84 0 0 0 188 0" stroke="#F2F3F5" strokeWidth="22" />
            <circle cx="200" cy="44" r="30" fill="#A78BFA" />
          </svg>
          <p>
            {messages.welcome.tagline.map((line) => (
              <span key={line}>{line}</span>
            ))}
          </p>
        </div>
        <LanguageSwitch />
      </div>
      <main className="welcome-main">{children}</main>
    </div>
  );
}
