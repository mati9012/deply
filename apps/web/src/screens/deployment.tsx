import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import {
  type Application,
  type Deployment,
  type DeploymentStatus,
  type LogLine,
  type Stage,
  get,
  post,
} from "../api";
import { ErrorNotice, Loading } from "../components/ui";
import {
  formatDuration,
  formatMoment,
  formatTime,
  secondsBetween,
  shortCommit,
} from "../format";
import { useLanguage, useMessages } from "../language";
import { type LiveEvent, useAction, useLive, useResource } from "../live";

const LOG_PAGE_SIZE = 1000;
const DETAIL_LINES = 8;
const FOLLOW_THRESHOLD_PX = 40;
const ORDER: DeploymentStatus[] = [
  "queued",
  "preparing",
  "building",
  "built",
  "starting",
  "health_checking",
  "switching_traffic",
];
const STEPS = [
  "preparing",
  "building",
  "starting",
  "health_checking",
  "switching_traffic",
] as const;

type StepState = "done" | "current" | "stopped" | "pending";

interface DeploymentView {
  application: Application;
  deployment: Deployment;
  stages: Stage[];
  log: LogLine[];
}

export function DeploymentScreen() {
  const { id = "" } = useParams();
  const isOwnChange = (event: LiveEvent) =>
    event.type === "deployment.changed" && event.deployment_id === id;
  const deployment = useResource<Deployment>(`/deployments/${id}`, { reloadOn: isOwnChange });
  const stages = useResource<Stage[]>(`/deployments/${id}/stages`, { reloadOn: isOwnChange });
  if (deployment.error) {
    return <ErrorNotice error={deployment.error} onRetry={deployment.reload} />;
  }
  if (!deployment.data || !stages.data) {
    return <Loading />;
  }
  return <DeploymentDetails key={id} deployment={deployment.data} stages={stages.data} />;
}

function DeploymentDetails({ deployment, stages }: { deployment: Deployment; stages: Stage[] }) {
  const log = useDeploymentLog(deployment.id);
  const { data: application, error, reload } = useResource<Application>(
    `/apps/${deployment.application_id}`,
  );
  if (error) {
    return <ErrorNotice error={error} onRetry={reload} />;
  }
  if (!application) {
    return <Loading />;
  }
  const view = { application, deployment, stages, log };
  return (
    <>
      <DeploymentHeader {...view} />
      {deployment.status === "failed" ? (
        <FailedDeployment {...view} />
      ) : (
        <>
          <TrafficSwitch {...view} />
          <div className="progress">
            <Steps {...view} />
            <Log {...view} />
          </div>
        </>
      )}
    </>
  );
}

function useDeploymentLog(id: string): LogLine[] {
  const [lines, setLines] = useState<LogLine[]>([]);
  const lastSaved = useRef(0);

  const append = useCallback((added: LogLine[]) => {
    setLines((current) => {
      const known = new Map([...current, ...added].map((line) => [line.id, line]));
      return [...known.values()].toSorted((first, second) => first.id - second.id);
    });
  }, []);

  const catchUp = useCallback(async () => {
    let page: LogLine[];
    do {
      page = await get<LogLine[]>(`/deployments/${id}/logs?after=${lastSaved.current}`);
      lastSaved.current = page.at(-1)?.id ?? lastSaved.current;
      append(page);
    } while (page.length === LOG_PAGE_SIZE);
  }, [id, append]);

  useEffect(() => {
    catchUp().catch(() => undefined);
  }, [catchUp]);

  useLive((event) => {
    if (event.type === "deployment.log" && event.deployment_id === id) {
      append([event.line]);
    } else if (event.type === "connected") {
      catchUp().catch(() => undefined);
    }
  });
  return lines;
}

function deploymentTitle(
  { status, version }: Deployment,
  { deployment: { title } }: ReturnType<typeof useMessages>,
): string {
  switch (status) {
    case "live":
    case "successful":
    case "failed":
      return title[status](version);
    case "cancelled":
      return title.cancelled;
    default:
      return title.progress(version);
  }
}

function DeploymentHeader({ application, deployment }: DeploymentView) {
  const { messages, language } = useLanguage();
  const [isCancelling, setCancelling] = useState(false);
  const { isBusy, error, run } = useAction();
  const texts = messages.deployment;
  const canCancel =
    deployment.finished_at === null && deployment.status !== "switching_traffic";
  return (
    <header className="stack">
      <div className="page-header">
        <div>
          <Link to={`/applications/${application.id}`} className="muted">
            {application.name}
          </Link>
          <h1>{deploymentTitle(deployment, messages)}</h1>
          <p className="muted">
            {deployment.commit_message && `${deployment.commit_message}, `}
            {deployment.commit_sha && (
              <>
                <span className="mono small">{shortCommit(deployment.commit_sha)}</span>{" "}
                {!deployment.is_restore && texts.commit(application.branch)},{" "}
              </>
            )}
            {formatMoment(deployment.created_at, language)}
          </p>
        </div>
        <div className="actions">
          {canCancel && (
            <button
              type="button"
              className="button"
              disabled={isBusy || isCancelling}
              onClick={() =>
                run(() =>
                  post(`/deployments/${deployment.id}/cancel`).then(() => setCancelling(true)),
                )
              }
            >
              {isCancelling ? texts.cancelling : texts.cancel}
            </button>
          )}
          {deployment.status === "cancelled" && (
            <DeployAgain application={application} label={texts.again} />
          )}
          {deployment.status === "live" && (
            <a
              href={application.url}
              target="_blank"
              rel="noreferrer"
              className="button button-primary"
            >
              {texts.openApplication(application.name)}
            </a>
          )}
        </div>
      </div>
      {error && <ErrorNotice error={error} />}
    </header>
  );
}

function DeployAgain({ application, label }: { application: Application; label: string }) {
  const navigate = useNavigate();
  const { isBusy, error, run } = useAction();
  const deploy = () =>
    run(async () => {
      const created = await post<Deployment>(`/apps/${application.id}/deploy`);
      await navigate(`/deployments/${created.id}`);
    });
  return (
    <>
      <button type="button" className="button" disabled={isBusy} onClick={deploy}>
        {label}
      </button>
      {error && <ErrorNotice error={error} />}
    </>
  );
}

function TrafficSwitch({ application, deployment }: DeploymentView) {
  const messages = useMessages();
  const texts = messages.deployment;
  const { status, version, replaces_version: previous } = deployment;
  const isSwitched = status === "live" || status === "successful";
  const isCancelled = status === "cancelled";
  const newState = isSwitched
    ? status === "live"
      ? texts.serving
      : texts.replaced
    : isCancelled
      ? texts.removed
      : messages.deploymentStatus[status];
  const visible = isSwitched ? version : previous;
  return (
    <section aria-label={texts.trafficSwitch} className="card traffic-switch">
      <div>
        <div className="traffic-name">{application.hostname}</div>
        <div className="small muted">
          {status === "successful"
            ? null
            : visible
              ? texts.visitorsSee(visible)
              : texts.visitorsSeeNothing}
        </div>
      </div>
      <svg aria-hidden="true" viewBox="0 0 200 180" preserveAspectRatio="none">
        <path
          d="M0 90 C 100 90 90 40 200 40"
          className={!isSwitched && previous ? "route-active" : "route-idle"}
        />
        <path
          d="M0 90 C 100 90 90 140 200 140"
          className={status === "live" ? "route-active" : isCancelled || isSwitched ? "route-idle" : "route-next"}
        />
      </svg>
      <div className="versions">
        <div data-tone={!isSwitched && previous ? "good" : undefined}>
          <div>
            <div className="traffic-name">{previous ?? texts.nothingLive}</div>
            <div className="small muted">{texts.currentVersion}</div>
          </div>
          {previous && (
            <span className={isSwitched ? "tone-muted" : "tone-good"}>
              {isSwitched ? texts.replaced : texts.serving}
            </span>
          )}
        </div>
        <div data-tone={status === "live" ? "good" : isCancelled || isSwitched ? undefined : "accent"}>
          <div>
            <div className="traffic-name">{version}</div>
            <div className="small muted">{texts.newVersion}</div>
          </div>
          <span
            className={
              status === "live" ? "tone-good" : isCancelled || isSwitched ? "tone-muted" : "tone-accent"
            }
          >
            {newState}
          </span>
        </div>
      </div>
    </section>
  );
}

function stepStates({ deployment }: DeploymentView): [(typeof STEPS)[number], StepState][] {
  const steps = STEPS.filter((step) => step !== "building" || !deployment.is_restore);
  const isDone = deployment.status === "live" || deployment.status === "successful";
  const isStopped = deployment.status === "failed" || deployment.status === "cancelled";
  const reached = ORDER.indexOf(
    isStopped ? (deployment.failed_stage ?? "queued") : deployment.status,
  );
  return steps.map((step) => {
    const position = ORDER.indexOf(step);
    if (isDone || position < reached) {
      return [step, "done"];
    }
    if (position > reached) {
      return [step, "pending"];
    }
    return [step, isStopped ? "stopped" : "current"];
  });
}

function stepDuration(step: DeploymentStatus, { stages, deployment }: DeploymentView) {
  const index = stages.findIndex(({ status }) => status === step);
  const started = stages[index]?.started_at;
  const ended = stages[index + 1]?.started_at ?? deployment.finished_at;
  return started && ended ? formatDuration(secondsBetween(started, ended)) : null;
}

const STEP_MARKS: Record<StepState, string> = {
  done: "M6.5 10.3l2.4 2.4 4.7-5",
  current: "M10 10h.01",
  stopped: "M7 7l6 6M13 7l-6 6",
  pending: "",
};

function Steps(view: DeploymentView) {
  const messages = useMessages();
  const texts = messages.deployment;
  return (
    <ol aria-label={texts.steps} className="steps">
      {stepStates(view).map(([step, state]) => (
        <li key={step} data-state={state} aria-current={state === "current" ? "step" : undefined}>
          <svg aria-hidden="true" width="20" height="20" viewBox="0 0 20 20">
            <circle cx="10" cy="10" r="8.5" />
            <path d={STEP_MARKS[state]} />
          </svg>
          <span>{texts.step[step]}</span>
          <span className="small muted">
            {state === "current" ? texts.now : state === "done" && stepDuration(step, view)}
            {state === "stopped" && texts.stopped}
          </span>
        </li>
      ))}
    </ol>
  );
}

function Log({ deployment, log }: DeploymentView) {
  const messages = useMessages();
  const texts = messages.deployment;
  const output = useRef<HTMLDivElement>(null);
  const isFollowing = useRef(true);
  useLayoutEffect(() => {
    if (isFollowing.current && output.current) {
      output.current.scrollTop = output.current.scrollHeight;
    }
  }, [log]);
  const { finished_at: finished } = deployment;
  const note =
    deployment.status === "cancelled"
      ? texts.stopped
      : finished
        ? texts.finishedIn(formatDuration(secondsBetween(deployment.created_at, finished)))
        : texts.streaming;
  return (
    <section aria-label={texts.log} className="log">
      <div className="log-head">
        <h2>{texts.log}</h2>
        <span className="small muted">{note}</span>
      </div>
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
        {log.length === 0 && <span className="muted">{texts.logEmpty}</span>}
        {log.map((line) => (
          <div key={line.id} className="log-line">
            <time dateTime={line.created_at}>{formatTime(line.created_at)}</time>
            <span>{line.message}</span>
          </div>
        ))}
      </div>
    </section>
  );
}

function FailedDeployment(view: DeploymentView) {
  const { application, deployment, log } = view;
  const messages = useMessages();
  const texts = messages.deployment;
  const explanation =
    messages.failures[deployment.failure_code ?? ""] ?? messages.unknownFailure;
  const outcome: Record<StepState, string> = {
    done: texts.done,
    current: texts.now,
    stopped: texts.failed,
    pending: texts.notReached,
  };
  const previous = deployment.replaces_version;
  return (
    <>
      <section className="card failure">
        <div>
          <h2>{explanation.title}</h2>
          <p>{explanation.hint}</p>
        </div>
        <div className="actions">
          <Link
            to={`/applications/${application.id}/settings`}
            className="button button-primary"
          >
            {texts.changeSettings}
          </Link>
          <DeployAgain application={application} label={messages.retry} />
        </div>
        <details open>
          <summary>{texts.technicalDetails}</summary>
          <pre tabIndex={0}>
            {log
              .slice(-DETAIL_LINES)
              .map((line) => `${formatTime(line.created_at)}  ${line.message}`)
              .join("\n") || deployment.failure_message}
          </pre>
        </details>
      </section>
      <div className="columns">
        <section>
          <h2>{texts.whereItStopped}</h2>
          {stepStates(view).map(([step, state]) => (
            <div key={step} className="list-row" data-state={state}>
              <span>{texts.step[step]}</span>
              <span className={state === "done" ? "tone-good" : state === "stopped" ? "tone-bad" : ""}>
                {outcome[state]}
              </span>
            </div>
          ))}
        </section>
        <section className="stack">
          <h2>{previous ? texts.notAffected : texts.nothingWasLive}</h2>
          <p className="soft">
            {previous ? texts.notAffectedText(previous) : texts.nothingWasLiveText}
          </p>
          <Link to={`/applications/${application.id}`}>{texts.back(application.name)}</Link>
        </section>
      </div>
      <Log {...view} />
    </>
  );
}
