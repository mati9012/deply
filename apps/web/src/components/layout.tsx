import { type ReactNode, useState } from "react";
import { Link, NavLink, Outlet } from "react-router";
import { type ServerUsage, type Session, post } from "../api";
import { formatGigabytes, formatPercent } from "../format";
import { useMessages } from "../language";
import { useAction, useResource } from "../live";
import { LanguageSwitch } from "./language-switch";
import { ErrorNotice, Logo } from "./ui";

const SERVER_REFRESH_MS = 10_000;

const ICONS = {
  accounts:
    "M7 2.5a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM1.5 15.5c0-3 2.500-4.500 5.500-4.500s5.500 1.500 5.500 4.500M12 3a3 3 0 0 1 0 5.500M14 11.500c1.500.500 2.500 2 2.500 4",
  registries: "M2.5 5h13v10.5h-13zM2.5 5l2-2.5h9l2 2.5M7 8.5h4",
  overview: "M2.5 2.5h5v6h-5zM10.5 2.5h5v3h-5zM10.5 8.5h5v7h-5zM2.5 11.5h5v4h-5z",
  applications: "M9 2l6 3.5v7L9 16l-6-3.5v-7zM3 5.5L9 9l6-3.5M9 9v7",
  deployments: "M9 15V3M4.5 7.5L9 3l4.5 4.5",
  databases:
    "M3 4.5C3 3 5.7 2 9 2s6 1 6 2.5S12.3 7 9 7 3 6 3 4.5zM3 4.5v9C3 15 5.7 16 9 16s6-1 6-2.5v-9M3 9c0 1.5 2.7 2.5 6 2.5s6-1 6-2.5",
  domains:
    "M9 2a7 7 0 1 0 0 14A7 7 0 0 0 9 2zM2 9h14M9 2c2 2 3 4.300 3 7s-1 5-3 7c-2-2-3-4.300-3-7s1-5 3-7z",
  github:
    "M5 6.5v5M13 6.5v1c0 2-1.500 2.500-4 2.500s-4 .5-4 1.500M5 2.500a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM5 11.500a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM13 2.500a2 2 0 1 0 0 4 2 2 0 0 0 0-4z",
};

export function Layout({ session, onSignedOut }: { session: Session; onSignedOut: () => void }) {
  const messages = useMessages();
  const [isOpen, setOpen] = useState(false);
  const signOut = useAction();
  const close = () => setOpen(false);

  return (
    <div className="shell">
      <div className="sidebar" data-open={isOpen}>
        <div className="sidebar-head">
          <Link to="/" className="brand" onClick={close}>
            <Logo size={26} />
            Deply
          </Link>
          <button
            type="button"
            className="menu-button"
            aria-label={isOpen ? messages.closeMenu : messages.menu}
            aria-expanded={isOpen}
            onClick={() => setOpen(!isOpen)}
          >
            <svg aria-hidden="true" width="18" height="18" viewBox="0 0 18 18">
              <path d={isOpen ? "M4 4l10 10M14 4L4 14" : "M2 5h14M2 13h14"} />
            </svg>
          </button>
        </div>
        <div className="sidebar-body">
          <nav aria-label={messages.mainNavigation} className="main-nav" onClick={close}>
            <NavigationItem to="/" icon={ICONS.overview}>
              {messages.nav.overview}
            </NavigationItem>
            <NavigationItem to="/applications" icon={ICONS.applications}>
              {messages.nav.applications}
            </NavigationItem>
            <NavigationItem to="/deployments" icon={ICONS.deployments}>
              {messages.nav.deployments}
            </NavigationItem>
            <NavigationItem to="/databases" icon={ICONS.databases}>
              {messages.nav.databases}
            </NavigationItem>
            <NavigationItem to="/domains" icon={ICONS.domains}>
              {messages.nav.domains}
            </NavigationItem>
            <NavigationItem to="/github" icon={ICONS.github}>
              GitHub
            </NavigationItem>
            <NavigationItem to="/registries" icon={ICONS.registries}>
              {messages.nav.registries}
            </NavigationItem>
            {session.is_owner && (
              <NavigationItem to="/accounts" icon={ICONS.accounts}>
                {messages.nav.accounts}
              </NavigationItem>
            )}
          </nav>
          <ServerCard />
          <div className="account">
            <NavLink to="/account" className="account-email" onClick={close}>
              {session.email}
            </NavLink>
            <LanguageSwitch />
            <button
              type="button"
              className="button"
              disabled={signOut.isBusy}
              onClick={() => signOut.run(() => post("/auth/logout").then(onSignedOut))}
            >
              {messages.signOut}
            </button>
            {signOut.error && <ErrorNotice error={signOut.error} />}
          </div>
        </div>
      </div>
      <main className="page">
        <Outlet />
      </main>
    </div>
  );
}

function NavigationItem({
  to,
  icon,
  children,
}: {
  to: string;
  icon: string;
  children: ReactNode;
}) {
  return (
    <NavLink to={to} end={to === "/"}>
      <svg aria-hidden="true" width="18" height="18" viewBox="0 0 18 18">
        <path d={icon} />
      </svg>
      {children}
    </NavLink>
  );
}

function ServerCard() {
  const messages = useMessages();
  const { data: server } = useResource<ServerUsage>("/server", { everyMs: SERVER_REFRESH_MS });
  if (!server) {
    return null;
  }
  return (
    <div className="server-card">
      <div>
        <div className="strong">{server.name}</div>
        <div className="mono small muted">{server.address}</div>
      </div>
      <Meter
        label={messages.server.cpu}
        value={formatPercent(server.cpu_percent)}
        percent={server.cpu_percent}
      />
      <UsageMeter
        label={messages.server.memory}
        used={server.memory_used_bytes}
        total={server.memory_total_bytes}
      />
      <UsageMeter
        label={messages.server.disk}
        used={server.disk_used_bytes}
        total={server.disk_total_bytes}
      />
    </div>
  );
}

function UsageMeter({ label, used, total }: { label: string; used: number; total: number }) {
  const messages = useMessages();
  if (total === 0) {
    return null;
  }
  return (
    <Meter
      label={label}
      value={messages.server.gigabytes(formatGigabytes(used), formatGigabytes(total))}
      percent={(used / total) * 100}
    />
  );
}

function Meter({ label, value, percent }: { label: string; value: string; percent: number }) {
  return (
    <div className="meter">
      <div>
        <span>{label}</span>
        <span className="meter-value">{value}</span>
      </div>
      <div className="meter-track">
        <div style={{ width: `${Math.min(100, percent)}%` }} />
      </div>
    </div>
  );
}
