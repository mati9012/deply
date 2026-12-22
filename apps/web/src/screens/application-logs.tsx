import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ApplicationLog } from "../api";
import { formatTime } from "../format";
import { useMessages } from "../language";
import { openSocket } from "../live";
import { useApplication } from "./application";

const MAX_LINES = 1000;
const FOLLOW_THRESHOLD_PX = 40;
const LEVELS = ["all", "warning", "error"] as const;

type Level = (typeof LEVELS)[number];

interface Line {
  id: number;
  at: string;
  level: "info" | "warning" | "error";
  message: string;
}

interface Output {
  version: string | undefined;
  lines: Line[];
}

const NO_OUTPUT: Output = { version: undefined, lines: [] };

function levelOf(message: string): Line["level"] {
  if (/\b(error|fatal|panic(ked)?|exception|critical)\b/i.test(message)) {
    return "error";
  }
  return /\bwarn(ing)?\b/i.test(message) ? "warning" : "info";
}

function useApplicationLogs(id: string): Output {
  const [output, setOutput] = useState(NO_OUTPUT);
  const nextId = useRef(0);
  useEffect(
    () =>
      openSocket<ApplicationLog[]>(`/apps/${id}/logs`, {
        onOpen: () => setOutput(NO_OUTPUT),
        onMessage: (batch) => {
          const source = batch.findLast((entry) => entry.type === "source");
          const added = batch
            .slice(source ? batch.lastIndexOf(source) + 1 : 0)
            .flatMap((entry): Line[] =>
              entry.type === "line"
                ? [
                    {
                      id: nextId.current++,
                      at: entry.at,
                      level: levelOf(entry.message),
                      message: entry.message,
                    },
                  ]
                : [],
            );
          setOutput((current) => ({
            version: source?.version ?? current.version,
            lines: [...(source ? [] : current.lines), ...added].slice(-MAX_LINES),
          }));
        },
      }),
    [id],
  );
  return output;
}

export function ApplicationLogs() {
  const { logs: texts } = useMessages();
  const { application } = useApplication();
  const live = useApplicationLogs(application.id);
  const [frozen, setFrozen] = useState<Output>();
  const [search, setSearch] = useState("");
  const [level, setLevel] = useState<Level>("all");
  const { version, lines } = frozen ?? live;
  const wanted = search.toLowerCase();
  const visible = lines.filter(
    (line) =>
      (level === "all" || line.level === level) && line.message.toLowerCase().includes(wanted),
  );
  const pausedAt = frozen?.lines.at(-1)?.at;
  return (
    <>
      <div className="log-filters">
        <input
          type="search"
          aria-label={texts.search}
          placeholder={texts.search}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
        <div role="group" aria-label={texts.level} className="segments">
          {LEVELS.map((option) => (
            <button
              key={option}
              type="button"
              aria-pressed={level === option}
              onClick={() => setLevel(option)}
            >
              {texts.levels[option]}
            </button>
          ))}
        </div>
        <button
          type="button"
          className="button"
          onClick={() => setFrozen(frozen ? undefined : live)}
        >
          {frozen ? texts.resume : texts.pause}
        </button>
      </div>
      <section aria-label={texts.title} className="log application-log">
        <LogLines lines={visible} emptyText={lines.length === 0 ? texts.waiting : texts.noMatch} />
        <div className="log-foot small muted">
          <span>
            {frozen
              ? texts.paused(pausedAt && formatTime(pausedAt))
              : version
                ? texts.following(version)
                : texts.notDeployed}
          </span>
          <span>{texts.secretsHidden}</span>
        </div>
      </section>
    </>
  );
}

function LogLines({ lines, emptyText }: { lines: Line[]; emptyText: string }) {
  const { logs: texts } = useMessages();
  const output = useRef<HTMLDivElement>(null);
  const isFollowing = useRef(true);
  useLayoutEffect(() => {
    if (isFollowing.current && output.current) {
      output.current.scrollTop = output.current.scrollHeight;
    }
  }, [lines]);
  return (
    <div
      ref={output}
      className="log-output"
      tabIndex={0}
      role="log"
      aria-live="off"
      onScroll={({ currentTarget }) => {
        const { scrollHeight, scrollTop, clientHeight } = currentTarget;
        isFollowing.current = scrollHeight - scrollTop - clientHeight < FOLLOW_THRESHOLD_PX;
      }}
    >
      {lines.length === 0 && <p className="muted log-empty">{emptyText}</p>}
      {lines.map((line) => (
        <div key={line.id} className="log-line" data-level={line.level}>
          <time dateTime={line.at}>{formatTime(line.at)}</time>
          <span className="log-level">{texts.short[line.level]}</span>
          <span>{line.message}</span>
        </div>
      ))}
    </div>
  );
}
