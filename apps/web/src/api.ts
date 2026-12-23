export type DeploymentStatus =
  | "queued"
  | "preparing"
  | "building"
  | "built"
  | "starting"
  | "health_checking"
  | "switching_traffic"
  | "live"
  | "successful"
  | "failed"
  | "cancelled";

export interface Session {
  email: string;
  has_two_factor: boolean;
  is_owner: boolean;
}

export interface AccountSummary {
  id: string;
  email: string;
  is_owner: boolean;
  has_two_factor: boolean;
  created_at: string;
}

export interface Project {
  id: string;
  name: string;
}

export interface Settings {
  repository: string;
  branch: string;
  port: number;
  health_path: string;
  memory_mb: number;
  cpu_millis: number;
  source: "dockerfile" | "compose";
  compose_file: string | null;
  main_service: string | null;
  addresses: ServiceAddress[];
}

export interface ServiceAddress {
  service: string;
  port: number;
}

export interface ServiceStatus {
  name: string;
  state: "starting" | "running" | "healthy" | "unhealthy" | "finished" | "crashed" | "stopped";
  is_main: boolean;
  keeps_data: boolean;
  restarts: number;
}

export interface Application extends Settings {
  id: string;
  project_id: string;
  project_name: string;
  name: string;
  hostname: string;
  url: string;
  links: { service: string; hostname: string; url: string }[];
  domain: string | null;
  is_public: boolean;
  deploys_on_push: boolean;
  database_id: string | null;
  database_name: string | null;
  live_deployment_id: string | null;
  is_stopped: boolean;
}

export interface ApplicationStatus {
  state: "not_deployed" | "running" | "stopped" | "crashed";
  started_at: string | null;
  restarts: number;
}

export interface Sample {
  at: string;
  cpu_percent: number;
  memory_bytes: number;
}

export interface Deployment {
  id: string;
  application_id: string;
  number: number;
  version: string;
  replaces_version: string | null;
  is_restore: boolean;
  port: number;
  health_path: string;
  status: DeploymentStatus;
  commit_sha: string | null;
  commit_message: string | null;
  image_id: string | null;
  failed_stage: DeploymentStatus | null;
  failure_code: string | null;
  failure_message: string | null;
  created_at: string;
  finished_at: string | null;
}

export interface DeploymentSummary extends Deployment {
  application_name: string;
  project_name: string;
}

export interface ApplicationSummary extends Application {
  status: ApplicationStatus;
  usage: Sample | null;
  live_version: string | null;
  latest_deployment: Deployment | null;
}

export interface Variable {
  name: string;
  is_secret: boolean;
  value: string | null;
  database_name: string | null;
  updated_at: string;
}

export interface Environment {
  is_restart_needed: boolean;
  addresses: { name: string; value: string }[];
  variables: Variable[];
}

export interface VariableDraft {
  name: string;
  value: string;
  is_secret: boolean;
}

export interface ServerDomain {
  hostname: string;
  found_addresses: string[];
  is_verified: boolean;
  panel_hostname: string;
  is_panel_public: boolean;
}

export interface Domain {
  id: string;
  application_id: string;
  application_name: string;
  project_name: string;
  hostname: string;
  service: string | null;
  is_managed: boolean;
  found_addresses: string[];
  created_at: string;
  checked_at: string | null;
  verified_at: string | null;
  certificate_expires_at: string | null;
}

export interface DomainList {
  server_address: string | null;
  server_domain: ServerDomain | null;
  domains: Domain[];
}

export interface DatabaseSummary {
  id: string;
  project_id: string;
  project_name: string;
  name: string;
  state: "preparing" | "running" | "restoring" | "unavailable";
  usage: Sample | null;
  is_restore_failed: boolean;
  created_at: string;
}

export interface Backup {
  id: string;
  kind: "daily" | "manual" | "before_restore";
  created_at: string;
  finished_at: string | null;
  size_bytes: number | null;
}

export interface Database extends DatabaseSummary {
  size_bytes: number | null;
  free_bytes: number;
  applications: { id: string; name: string; is_connected: boolean }[];
  backups: Backup[];
}

export interface ApplicationBackups {
  volumes: string[];
  skipped: string[];
  is_restoring: boolean;
  is_restore_failed: boolean;
  backups: Backup[];
}

export interface Stage {
  status: DeploymentStatus;
  started_at: string;
}

export interface LogLine {
  id: number;
  message: string;
  created_at: string;
}

export type ApplicationLog =
  | { type: "source"; version: string }
  | { type: "line"; at: string; message: string };

export interface ServerUsage {
  name: string | null;
  address: string | null;
  cpu_percent: number;
  memory_used_bytes: number;
  memory_total_bytes: number;
  disk_used_bytes: number;
  disk_total_bytes: number;
}

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

type Method = "GET" | "POST" | "PUT" | "DELETE";

export const SIGNED_OUT_EVENT = "deply:signed-out";

const API = "/api/v1";

export const downloadUrl = (path: string) => `${API}${path}`;

export async function request<T>(method: Method, path: string, body?: unknown): Promise<T> {
  let response: Response;
  try {
    response = await fetch(`${API}${path}`, {
      method,
      ...(body === undefined
        ? {}
        : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
    });
  } catch {
    throw new ApiError(0, "unreachable", "Deply is not responding.");
  }
  if (response.ok) {
    const body = await response.text();
    return (body ? JSON.parse(body) : undefined) as T;
  }
  const details = (await response.json().catch(() => null)) as {
    error?: { code: string; message: string };
  } | null;
  const code = details?.error?.code ?? "internal_error";
  if (code === "unauthenticated") {
    window.dispatchEvent(new Event(SIGNED_OUT_EVENT));
  }
  throw new ApiError(response.status, code, details?.error?.message ?? response.statusText);
}

export const get = <T>(path: string) => request<T>("GET", path);
export const post = <T>(path: string, body?: unknown) => request<T>("POST", path, body);
export const put = <T>(path: string, body: unknown) => request<T>("PUT", path, body);
export const remove = (path: string) => request<void>("DELETE", path);

export const saveVariable = (applicationId: string, { name, value, is_secret }: VariableDraft) =>
  put(`/apps/${applicationId}/environment/${name}`, { value, is_secret });
