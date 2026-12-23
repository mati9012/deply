import type {
  Application,
  ApplicationLog,
  ApplicationSummary,
  Backup,
  Database,
  DatabaseSummary,
  Deployment,
  DeploymentStatus,
  Domain,
  DomainList,
  LogLine,
  Sample,
  ServerUsage,
  ServiceStatus,
  Session,
  Stage,
} from "../src/api";

export const NOW = new Date("2026-12-21T10:24:30+01:00");
const MEGABYTE = 1024 ** 2;
const GIGABYTE = 1024 ** 3;
const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const SAMPLE_COUNT = 60;

const ago = (seconds: number) => new Date(NOW.getTime() - seconds * 1000).toISOString();

const session: Session = { email: "owner@example.com", has_two_factor: true, is_owner: true };

const server: ServerUsage = {
  name: "vps-1",
  address: "203.0.113.10",
  cpu_percent: 18,
  memory_used_bytes: 3.1 * GIGABYTE,
  memory_total_bytes: 8 * GIGABYTE,
  disk_used_bytes: 31 * GIGABYTE,
  disk_total_bytes: 80 * GIGABYTE,
};

interface Sketch {
  name: string;
  project: string;
  version: string;
  message: string;
  deployed: number;
  cpu: number;
  memory: number;
  database?: string;
  isCompose?: boolean;
}

const sketches: Sketch[] = [
  { name: "blog", project: "marketing", version: "v0.4.2", message: "Add the December issue", deployed: 2 * DAY, cpu: 2, memory: 118 },
  { name: "analytics", project: "marketing", version: "v0.1.6", message: "Update to 2.18", deployed: 9 * DAY, cpu: 4, memory: 231, isCompose: true },
  { name: "api", project: "shop", version: "v0.9.1", message: "Cache product prices", deployed: 3 * HOUR, cpu: 12, memory: 164, database: "shop-db" },
  { name: "web", project: "shop", version: "v0.12.0", message: "Show delivery dates in the cart", deployed: 41 * MINUTE, cpu: 7, memory: 143 },
];

function deployment(
  application: string,
  number: number,
  version: string,
  status: DeploymentStatus,
  message: string,
  created: number,
): Deployment {
  return {
    id: `${application}-${number}`,
    application_id: application,
    number,
    version,
    replaces_version: null,
    is_restore: false,
    port: 3000,
    health_path: "/health",
    status,
    commit_sha: `${(number * 7919).toString(16)}c41f9e`.padEnd(40, "0"),
    commit_message: message,
    image_id: null,
    failed_stage: null,
    failure_code: null,
    failure_message: null,
    created_at: ago(created),
    finished_at: status === "building" ? null : ago(created - 48),
  };
}

function application(sketch: Sketch): Application {
  const hostname = `${sketch.name}.example.com`;
  return {
    id: sketch.name,
    project_id: sketch.project,
    project_name: sketch.project,
    name: sketch.name,
    hostname,
    url: `https://${hostname}`,
    links: [],
    domain: hostname,
    is_public: true,
    deploys_on_push: true,
    database_id: sketch.database ?? null,
    database_name: sketch.database ?? null,
    live_deployment_id: `${sketch.name}-20`,
    is_stopped: false,
    repository: `example/${sketch.name}`,
    branch: "main",
    port: 3000,
    health_path: "/health",
    memory_mb: 512,
    cpu_millis: 1000,
    source: sketch.isCompose ? "compose" : "dockerfile",
    compose_file: null,
    main_service: null,
    addresses: [],
  };
}

const status = (sketch: Sketch) => ({
  state: "running" as const,
  started_at: ago(sketch.deployed),
  restarts: 0,
});

const live = (sketch: Sketch) =>
  deployment(sketch.name, 20, sketch.version, "live", sketch.message, sketch.deployed);

const summaries: ApplicationSummary[] = sketches.map((sketch) => ({
  ...application(sketch),
  status: status(sketch),
  usage: { at: ago(5), cpu_percent: sketch.cpu, memory_bytes: sketch.memory * MEGABYTE },
  live_version: sketch.version,
  latest_deployment: live(sketch),
}));

const databases: DatabaseSummary[] = [
  {
    id: "shop-db",
    project_id: "shop",
    project_name: "shop",
    name: "shop-db",
    state: "running",
    usage: { at: ago(5), cpu_percent: 3, memory_bytes: 96 * MEGABYTE },
    is_restore_failed: false,
    created_at: ago(64 * DAY),
  },
];

const backup = (kind: Backup["kind"], created: number, megabytes: number): Backup => ({
  id: `${kind}-${created}`,
  kind,
  created_at: ago(created),
  finished_at: ago(created - 4),
  size_bytes: megabytes * MEGABYTE,
});

const SINCE_DAILY_BACKUP = 6 * HOUR + 24 * MINUTE + 30;

const database: Database = {
  ...(databases[0] as DatabaseSummary),
  size_bytes: 412 * MEGABYTE,
  free_bytes: 49 * GIGABYTE,
  applications: [
    { id: "api", name: "api", is_connected: true },
    { id: "web", name: "web", is_connected: false },
  ],
  backups: [
    backup("manual", 52 * MINUTE, 88),
    backup("daily", SINCE_DAILY_BACKUP, 87),
    backup("daily", SINCE_DAILY_BACKUP + DAY, 86),
    backup("daily", SINCE_DAILY_BACKUP + 2 * DAY, 86),
  ],
};

const domains: DomainList = {
  server_address: "203.0.113.10",
  server_domain: {
    hostname: "example.com",
    found_addresses: ["203.0.113.10"],
    is_verified: true,
    panel_hostname: "deply.example.com",
    is_panel_public: false,
  },
  domains: sketches.map(
    (sketch): Domain => ({
      id: sketch.name,
      application_id: sketch.name,
      application_name: sketch.name,
      project_name: sketch.project,
      hostname: `${sketch.name}.example.com`,
      service: null,
      is_managed: true,
      found_addresses: ["203.0.113.10"],
      created_at: ago(64 * DAY),
      checked_at: ago(20),
      verified_at: ago(64 * DAY),
      certificate_expires_at: ago(-61 * DAY),
    }),
  ),
};

const metrics: Sample[] = Array.from({ length: SAMPLE_COUNT }, (_, index) => ({
  at: ago((SAMPLE_COUNT - index) * MINUTE),
  cpu_percent: 7 + 3 * Math.sin(index / 5) + 2 * Math.sin(index * 1.7),
  memory_bytes: (132 + index / 6 + 3 * Math.sin(index / 3)) * MEGABYTE,
}));

const web = sketches.find(({ name }) => name === "web") as Sketch;

const webDeployments: Deployment[] = [
  live(web),
  deployment("web", 19, "v0.11.4", "successful", "Fix the order total for coupons", DAY),
  deployment("web", 18, "v0.11.3", "failed", "Move the checkout to a new page", 2 * DAY),
];

export const RUNNING_DEPLOYMENT: Deployment = {
  ...deployment("web", 21, "v0.12.1", "building", "Speed up the product page", 34),
  replaces_version: "v0.12.0",
};

const stages: Stage[] = [
  { status: "preparing", started_at: ago(34) },
  { status: "building", started_at: ago(31) },
];

const buildLog: LogLine[] = [
  `Deploying example/web at ${RUNNING_DEPLOYMENT.commit_sha?.slice(0, 7)}.`,
  "#5 [1/6] FROM docker.io/library/node:24-alpine",
  "#6 [2/6] WORKDIR /app",
  "#7 [3/6] COPY package.json package-lock.json ./",
  "#8 [4/6] RUN npm ci",
  "#8 6.412 added 214 packages in 6s",
  "#9 [5/6] COPY . .",
  "#10 [6/6] RUN npm run build",
  "#10 2.118 vite v8.4.5 building for production...",
  "#10 4.903 ✓ 386 modules transformed.",
].map((message, id) => ({ id, message, created_at: ago(30 - id * 3) }));

const applicationLog: ApplicationLog[] = [
  { type: "source", version: "v0.12.0" },
  ...[
    "Server listening on port 3000",
    "Connected to https://api.example.com",
    "GET / 200 12ms",
    "GET /products/linen-shirt 200 18ms",
    "GET /cart 200 9ms",
    "POST /cart/items 201 23ms",
    "warning: image /media/scarf-3.jpg is larger than 1 MB",
    "GET /products/wool-scarf 200 16ms",
    "POST /checkout 201 148ms",
    "Payment session created with key ••••••",
    "GET /orders/10482 200 21ms",
    "error: could not send the receipt for order 10482, trying again in 30s",
    "GET /health 200 1ms",
    "Receipt for order 10482 sent",
    "GET / 200 11ms",
  ].map((message, index): ApplicationLog => ({
    type: "line",
    at: ago(180 - index * 12),
    message,
  })),
];

const services: ServiceStatus[] = [];

export const RESPONSES: Record<string, unknown> = {
  "/auth/session": session,
  "/server": server,
  "/apps": summaries,
  "/apps/web": application(web),
  "/apps/web/status": status(web),
  "/apps/web/deployments": webDeployments,
  "/apps/web/metrics": metrics,
  "/apps/web/services": services,
  "/databases": databases,
  "/databases/shop-db": database,
  "/domains": domains,
  "/deployments/web-21": RUNNING_DEPLOYMENT,
  "/deployments/web-21/stages": stages,
  "/deployments/web-21/logs": buildLog,
};

export const SOCKETS: Record<string, ApplicationLog[]> = { "/apps/web/logs": applicationLog };
