import type { ReactNode } from "react";
import type { Settings } from "../api";
import { useMessages } from "../language";
import { RepositoryField } from "./repository-field";
import { Field } from "./ui";

const MEMORY_OPTIONS = [128, 256, 512, 1024, 2048, 4096, 8192];
const CPU_OPTIONS = [250, 500, 1000, 2000, 4000];

export const DEFAULT_SETTINGS: Settings = {
  repository: "",
  branch: "main",
  port: 3000,
  health_path: "/health",
  memory_mb: 1024,
  cpu_millis: 1000,
  source: "dockerfile",
  compose_file: null,
  main_service: null,
};

const SOURCES = ["dockerfile", "compose"] as const;

export function memoryLabel(megabytes: number): string {
  return megabytes < 1024 ? `${megabytes} MB` : `${megabytes / 1024} GB`;
}

export function SettingsFields({
  settings,
  onChange,
}: {
  settings: Settings;
  onChange: (settings: Settings) => void;
}) {
  const messages = useMessages();
  const { form } = messages;
  const change = (part: Partial<Settings>) => onChange({ ...settings, ...part });
  return (
    <>
      <FormSection title={form.source} hint={form.sourceHint}>
        <RepositoryField settings={settings} onChange={change} />
      </FormSection>
      <FormSection title={form.build}>
        <div className="field-grid" role="radiogroup" aria-label={form.build}>
          {SOURCES.map((source) => (
            <label key={source} className="choice">
              <input
                type="radio"
                name="source"
                className="visually-hidden"
                checked={settings.source === source}
                onChange={() => change({ source })}
              />
              <span className="strong">{form.sources[source].name}</span>
              <span className="small muted">{form.sources[source].hint}</span>
            </label>
          ))}
        </div>
        {settings.source === "compose" && (
          <div className="field-grid">
            <Field label={form.mainService} hint={form.mainServiceHint}>
              <input
                name="main_service"
                pattern="[A-Za-z0-9][A-Za-z0-9._\-]*"
                title={form.mainServiceHint}
                maxLength={63}
                autoComplete="off"
                spellCheck={false}
                value={settings.main_service ?? ""}
                onChange={(event) => change({ main_service: event.target.value.trim() || null })}
              />
            </Field>
            <Field label={form.composeFile} hint={form.composeFileHint}>
              <input
                name="compose_file"
                pattern="[A-Za-z0-9._][A-Za-z0-9._\/\-]*\.ya?ml"
                title={form.composeFileHint}
                maxLength={200}
                autoComplete="off"
                spellCheck={false}
                value={settings.compose_file ?? ""}
                onChange={(event) => change({ compose_file: event.target.value.trim() || null })}
              />
            </Field>
          </div>
        )}
      </FormSection>
      <FormSection title={form.runtime}>
        <div className="field-grid">
          <Field label={form.port}>
            <input
              required
              name="port"
              type="number"
              min={1}
              max={65535}
              value={settings.port || ""}
              onChange={(event) => change({ port: event.target.valueAsNumber || 0 })}
            />
          </Field>
          <Field label={form.healthCheck}>
            <input
              required
              name="health_path"
              pattern="/[A-Za-z0-9_.\/\-]*"
              title={form.healthFormat}
              maxLength={200}
              autoComplete="off"
              spellCheck={false}
              value={settings.health_path}
              onChange={(event) => change({ health_path: event.target.value.trim() })}
            />
          </Field>
          <Field label={form.memory}>
            <select
              name="memory"
              value={settings.memory_mb}
              onChange={(event) => change({ memory_mb: Number(event.target.value) })}
            >
              {withCurrent(MEMORY_OPTIONS, settings.memory_mb).map((value) => (
                <option key={value} value={value}>
                  {memoryLabel(value)}
                </option>
              ))}
            </select>
          </Field>
          <Field label={form.cpu}>
            <select
              name="cpu"
              value={settings.cpu_millis}
              onChange={(event) => change({ cpu_millis: Number(event.target.value) })}
            >
              {withCurrent(CPU_OPTIONS, settings.cpu_millis).map((value) => (
                <option key={value} value={value}>
                  {messages.application.cores(value / 1000)}
                </option>
              ))}
            </select>
          </Field>
        </div>
      </FormSection>
    </>
  );
}

export function FormSection({
  title,
  hint,
  children,
}: {
  title: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <section className="form-section">
      <div>
        <h2>{title}</h2>
        {hint && <p className="muted">{hint}</p>}
      </div>
      <div>{children}</div>
    </section>
  );
}

function withCurrent(options: number[], current: number): number[] {
  return options.includes(current)
    ? options
    : [...options, current].toSorted((first, second) => first - second);
}
