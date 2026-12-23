import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import { ApiError, get, type LogLine } from "./api";

export type LiveEvent =
  | { type: "connected" }
  | { type: "application.changed"; application_id: string }
  | { type: "server_domain.changed" }
  | { type: "database.changed"; database_id: string }
  | { type: "deployment.changed"; application_id: string; deployment_id: string }
  | { type: "deployment.log"; deployment_id: string; line: LogLine };

type Listener = (event: LiveEvent) => void;

const RECONNECT_DELAY_MS = 2000;
const LiveContext = createContext<Set<Listener>>(new Set());

export function openSocket<T>(
  path: string,
  { onOpen, onMessage }: { onOpen: () => void; onMessage: (message: T) => void },
): () => void {
  let socket: WebSocket;
  let retry: ReturnType<typeof setTimeout>;
  let isClosed = false;
  const connect = () => {
    const scheme = location.protocol === "https:" ? "wss" : "ws";
    socket = new WebSocket(`${scheme}://${location.host}/api/v1${path}`);
    socket.onopen = onOpen;
    socket.onmessage = ({ data }) => onMessage(JSON.parse(data as string) as T);
    socket.onclose = () => {
      if (!isClosed) {
        retry = setTimeout(connect, RECONNECT_DELAY_MS);
      }
    };
  };
  connect();
  return () => {
    isClosed = true;
    clearTimeout(retry);
    socket.close();
  };
}

export function LiveProvider({ children }: { children: ReactNode }) {
  const [listeners] = useState(() => new Set<Listener>());

  useEffect(() => {
    const announce = (event: LiveEvent) => listeners.forEach((listener) => listener(event));
    return openSocket("/ws", {
      onOpen: () => announce({ type: "connected" }),
      onMessage: announce,
    });
  }, [listeners]);

  return <LiveContext value={listeners}>{children}</LiveContext>;
}

export function useLive(listener: Listener) {
  const listeners = useContext(LiveContext);
  const current = useRef(listener);
  useEffect(() => {
    current.current = listener;
  });
  useEffect(() => {
    const forward: Listener = (event) => current.current(event);
    listeners.add(forward);
    return () => {
      listeners.delete(forward);
    };
  }, [listeners]);
}

export interface Resource<T> {
  data: T | undefined;
  error: ApiError | undefined;
  reload: () => void;
}

interface ResourceOptions {
  reloadOn?: (event: LiveEvent) => boolean;
  everyMs?: number;
}

export function useResource<T>(path: string, options: ResourceOptions = {}): Resource<T> {
  const { reloadOn, everyMs } = options;
  const [state, setState] = useState<{ path: string; data?: T; error?: ApiError }>({ path });
  const latest = useRef(0);

  const reload = useCallback(() => {
    const ticket = ++latest.current;
    get<T>(path).then(
      (data) => {
        if (ticket === latest.current) {
          setState({ path, data });
        }
      },
      (error: unknown) => {
        if (ticket === latest.current && error instanceof ApiError) {
          setState((previous) =>
            previous.path === path && previous.data !== undefined ? previous : { path, error },
          );
        }
      },
    );
  }, [path]);

  useEffect(() => {
    reload();
    const timer = everyMs === undefined ? undefined : setInterval(reload, everyMs);
    return () => {
      latest.current += 1;
      clearInterval(timer);
    };
  }, [reload, everyMs]);

  useLive((event) => {
    if (event.type === "connected" || reloadOn?.(event)) {
      reload();
    }
  });

  const isCurrent = state.path === path;
  return {
    data: isCurrent ? state.data : undefined,
    error: isCurrent ? state.error : undefined,
    reload,
  };
}

export function useAction() {
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError>();
  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(undefined);
    try {
      await action();
    } catch (caught) {
      if (!(caught instanceof ApiError)) {
        throw caught;
      }
      setError(caught);
    } finally {
      setBusy(false);
    }
  };
  return { isBusy, error, run };
}
