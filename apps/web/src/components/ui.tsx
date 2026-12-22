import { type ReactElement, cloneElement, useId } from "react";
import type { ApiError, ApplicationStatus, DatabaseSummary, DeploymentStatus } from "../api";
import { useMessages } from "../language";

export function Logo({ size }: { size: number }) {
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox="0 0 26 26"
      fill="none"
      strokeLinecap="round"
      stroke="currentColor"
      strokeWidth="2.6"
    >
      <path d="M2.5 11a10.5 10.5 0 0 0 21 0" />
      <path d="M7.5 11a5.5 5.5 0 0 0 11 0" />
      <circle cx="13" cy="7" r="2.6" fill="var(--accent-light)" stroke="none" />
    </svg>
  );
}

export function Loading() {
  const messages = useMessages();
  return (
    <p className="loading" role="status">
      {messages.loading}
    </p>
  );
}

export function ErrorNotice({ error, onRetry }: { error: ApiError; onRetry?: () => void }) {
  const messages = useMessages();
  return (
    <div className="notice notice-error" role="alert">
      <span>{messages.errors[error.code] ?? error.message}</span>
      {onRetry && (
        <button type="button" className="button" onClick={onRetry}>
          {messages.retry}
        </button>
      )}
    </div>
  );
}

export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactElement<{ "aria-describedby"?: string }>;
}) {
  const hintId = useId();
  return (
    <div className="field">
      <label>
        {label}
        {hint ? cloneElement(children, { "aria-describedby": hintId }) : children}
      </label>
      {hint && (
        <span id={hintId} className="field-hint">
          {hint}
        </span>
      )}
    </div>
  );
}

const STATE_TONES = {
  running: "good",
  crashed: "bad",
  stopped: "muted",
  not_deployed: "muted",
} as const;

export function ApplicationState({ state }: { state: ApplicationStatus["state"] }) {
  const messages = useMessages();
  return (
    <span className={`state tone-${STATE_TONES[state]}`}>
      <span aria-hidden="true" className="dot" />
      {messages.state[state]}
    </span>
  );
}

const DATABASE_TONES = {
  preparing: "accent",
  running: "good",
  restoring: "accent",
  unavailable: "bad",
} as const;

export function DatabaseState({ state }: { state: DatabaseSummary["state"] }) {
  const { databases } = useMessages();
  return (
    <span className={`state tone-${DATABASE_TONES[state]}`}>
      <span aria-hidden="true" className="dot" />
      {databases.state[state]}
    </span>
  );
}

export function deploymentTone(status: DeploymentStatus): string {
  switch (status) {
    case "live":
      return "tone-good";
    case "failed":
      return "tone-bad";
    case "successful":
      return "tone-plain";
    case "cancelled":
      return "tone-muted";
    default:
      return "tone-accent";
  }
}

export function DeploymentResult({ status }: { status: DeploymentStatus }) {
  const messages = useMessages();
  return <span className={deploymentTone(status)}>{messages.deploymentStatus[status]}</span>;
}
