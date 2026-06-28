import { BrowserRouter, Routes, Route, Navigate } from "react-router-dom";
import { AuthProvider, useAuth } from "@/lib/auth";
import { ThemeProvider } from "@/lib/theme";
import { Layout } from "@/components/Layout";
import { LoginPage } from "@/pages/LoginPage";
import { DashboardPage } from "@/pages/DashboardPage";
import { ContainersPage } from "@/pages/ContainersPage";
import { HistoryPage } from "@/pages/HistoryPage";
import { SettingsPage } from "@/pages/SettingsPage";
import { HostsPage } from "@/pages/HostsPage";
import { ApprovalsPage } from "@/pages/ApprovalsPage";
import { TemplatesPage } from "@/pages/TemplatesPage";
import { CredentialsPage } from "@/pages/CredentialsPage";
import { UsersPage } from "@/pages/UsersPage";
import { Toaster } from "@/components/ui/sonner";
import { roleAtLeast, type Role } from "@/lib/api";

/** RequireAuth gates the app shell behind a valid session. While the initial
 *  /api/auth/me check is in flight it renders nothing to avoid a login flash. */
function RequireAuth({ children }: { children: React.ReactNode }) {
  const { user, loading } = useAuth();
  if (loading) return null;
  if (!user) return <Navigate to="/login" replace />;
  return <>{children}</>;
}

/** RequireRole gates a route behind a minimum role. Lower-privileged users are
 *  bounced to the containers page rather than seeing a forbidden screen — the
 *  nav already hides these links, so this only catches direct URL access. */
function RequireRole({ min, children }: { min: Role; children: React.ReactNode }) {
  const { user } = useAuth();
  if (!roleAtLeast(user?.role, min)) return <Navigate to="/" replace />;
  return <>{children}</>;
}

function AppRoutes() {
  const { user, loading } = useAuth();
  return (
    <Routes>
      <Route
        path="/login"
        element={loading ? null : user ? <Navigate to="/" replace /> : <LoginPage />}
      />
      <Route
        path="/"
        element={
          <RequireAuth>
            <Layout />
          </RequireAuth>
        }
      >
        <Route index element={<DashboardPage />} />
        <Route path="containers" element={<ContainersPage />} />
        <Route path="history" element={<HistoryPage />} />
        <Route path="approvals" element={<ApprovalsPage />} />
        <Route
          path="hosts"
          element={
            <RequireRole min="admin">
              <HostsPage />
            </RequireRole>
          }
        />
        <Route
          path="templates"
          element={
            <RequireRole min="admin">
              <TemplatesPage />
            </RequireRole>
          }
        />
        <Route
          path="credentials"
          element={
            <RequireRole min="admin">
              <CredentialsPage />
            </RequireRole>
          }
        />
        <Route
          path="users"
          element={
            <RequireRole min="admin">
              <UsersPage />
            </RequireRole>
          }
        />
        <Route path="settings" element={<SettingsPage />} />
      </Route>
      <Route path="*" element={<Navigate to="/" replace />} />
    </Routes>
  );
}

export default function App() {
  return (
    <ThemeProvider>
      <BrowserRouter>
        <AuthProvider>
          <AppRoutes />
          <Toaster />
        </AuthProvider>
      </BrowserRouter>
    </ThemeProvider>
  );
}
