import { useEffect, useState } from "react";
import { Navigate, Route, Routes, useLocation } from "react-router";
import { ApiError, SIGNED_OUT_EVENT, type Session, get } from "./api";
import { Layout } from "./components/layout";
import { ErrorNotice, Loading } from "./components/ui";
import { LiveProvider } from "./live";
import { Account, RequiredTwoFactor } from "./screens/account";
import { Accounts } from "./screens/accounts";
import { ApplicationLayout } from "./screens/application";
import { ApplicationBackupsScreen } from "./screens/application-backups";
import { ApplicationDomains } from "./screens/application-domains";
import { ApplicationEnvironment } from "./screens/application-environment";
import { ApplicationHistory } from "./screens/application-history";
import { ApplicationLogs } from "./screens/application-logs";
import { ApplicationOverview } from "./screens/application-overview";
import { ApplicationSettings } from "./screens/application-settings";
import { Applications } from "./screens/applications";
import { CreateApplication } from "./screens/create-application";
import { CreateDatabase } from "./screens/create-database";
import { DatabaseScreen } from "./screens/database";
import { Databases } from "./screens/databases";
import { DeploymentScreen } from "./screens/deployment";
import { Deployments } from "./screens/deployments";
import { Domains } from "./screens/domains";
import { GitHub } from "./screens/github";
import { Registries } from "./screens/registries";
import { Login } from "./screens/login";
import { NotFound } from "./screens/not-found";
import { Overview } from "./screens/overview";
import { Setup } from "./screens/setup";

type SessionState = Session | "loading" | "signed-out" | ApiError;

export function App() {
  const [session, setSession] = useState<SessionState>("loading");
  const location = useLocation();

  const check = () => {
    get<Session>("/auth/session").then(setSession, (error: ApiError) =>
      setSession(error.status === 401 ? "signed-out" : error),
    );
  };

  useEffect(() => {
    const signOut = () => setSession("signed-out");
    window.addEventListener(SIGNED_OUT_EVENT, signOut);
    check();
    return () => window.removeEventListener(SIGNED_OUT_EVENT, signOut);
  }, []);

  if (session === "loading") {
    return <Loading />;
  }
  if (session instanceof ApiError) {
    return (
      <main className="page">
        <ErrorNotice error={session} onRetry={check} />
      </main>
    );
  }
  if (session === "signed-out") {
    return location.pathname === "/setup" ? (
      <Setup onSignedIn={setSession} />
    ) : (
      <Login onSignedIn={setSession} />
    );
  }
  if (!session.is_owner && !session.has_two_factor) {
    return (
      <RequiredTwoFactor
        session={session}
        onChange={setSession}
        onSignedOut={() => setSession("signed-out")}
      />
    );
  }
  return (
    <LiveProvider>
      <Routes>
        <Route element={<Layout session={session} onSignedOut={() => setSession("signed-out")} />}>
          <Route index element={<Overview />} />
          <Route path="setup" element={<Navigate to="/" replace />} />
          <Route path="applications" element={<Applications />} />
          <Route path="applications/new" element={<CreateApplication />} />
          <Route path="applications/:id" element={<ApplicationLayout />}>
            <Route index element={<ApplicationOverview />} />
            <Route path="deployments" element={<ApplicationHistory />} />
            <Route path="logs" element={<ApplicationLogs />} />
            <Route path="environment" element={<ApplicationEnvironment />} />
            <Route path="domains" element={<ApplicationDomains />} />
            <Route path="backups" element={<ApplicationBackupsScreen />} />
            <Route path="settings" element={<ApplicationSettings />} />
          </Route>
          <Route path="deployments" element={<Deployments />} />
          <Route path="deployments/:id" element={<DeploymentScreen />} />
          <Route path="databases" element={<Databases />} />
          <Route path="databases/new" element={<CreateDatabase />} />
          <Route path="databases/:id" element={<DatabaseScreen />} />
          <Route path="domains" element={<Domains isOwner={session.is_owner} />} />
          <Route path="github" element={<GitHub />} />
          <Route path="registries" element={<Registries />} />
          {session.is_owner && (
            <Route path="accounts" element={<Accounts session={session} />} />
          )}
          <Route path="account" element={<Account session={session} onChange={setSession} />} />
          <Route path="*" element={<NotFound />} />
        </Route>
      </Routes>
    </LiveProvider>
  );
}
