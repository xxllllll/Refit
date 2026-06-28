import { NavLink, Outlet, useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  Boxes,
  Gauge,
  History,
  Settings,
  LogOut,
  Server,
  CheckSquare,
  Bell,
  KeyRound,
  Users,
} from "lucide-react";
import { ThemeToggle } from "./ThemeToggle";
import { LangToggle } from "./LangToggle";
import { Brand } from "./Brand";
import { Button } from "./ui/button";
import { useAuth } from "@/lib/auth";
import { roleAtLeast, type Role } from "@/lib/api";
import { cn } from "@/lib/utils";

/**
 * Layout is the authenticated app shell: a left sidebar with the primary
 * sections plus a top bar carrying the brand, theme toggle, language toggle and
 * logout. Page content renders in <Outlet />. Nav items are gated by the user's
 * role so viewers/operators only see what they can act on (admin-only sections
 * like Credentials/Users are hidden for everyone else).
 */
export function Layout() {
  const { t } = useTranslation();
  const { user, logout } = useAuth();
  const navigate = useNavigate();

  const role = (user?.role ?? "viewer") as Role;

  // minRole gates visibility; undefined = visible to everyone signed in.
  const nav: {
    to: string;
    icon: typeof Boxes;
    label: string;
    end?: boolean;
    minRole?: Role;
  }[] = [
    { to: "/", icon: Gauge, label: t("nav.dashboard"), end: true },
    { to: "/containers", icon: Boxes, label: t("nav.containers") },
    { to: "/hosts", icon: Server, label: t("nav.hosts") },
    { to: "/approvals", icon: CheckSquare, label: t("nav.approvals") },
    { to: "/history", icon: History, label: t("nav.history") },
    { to: "/templates", icon: Bell, label: t("nav.templates"), minRole: "admin" },
    { to: "/credentials", icon: KeyRound, label: t("nav.credentials"), minRole: "admin" },
    { to: "/users", icon: Users, label: t("nav.users"), minRole: "admin" },
    { to: "/settings", icon: Settings, label: t("nav.settings") },
  ];

  const visibleNav = nav.filter((item) => !item.minRole || roleAtLeast(role, item.minRole));

  async function handleLogout() {
    await logout();
    navigate("/login");
  }

  return (
    <div className="flex h-screen w-full overflow-hidden text-foreground">
      {/* Sidebar */}
      <aside className="hidden w-60 shrink-0 flex-col border-r border-border/70 bg-card/50 backdrop-blur-sm md:flex">
        <div className="flex h-16 items-center border-b border-border/70 px-6">
          <Brand size={26} />
        </div>
        <nav className="flex-1 space-y-1 overflow-y-auto p-3">
          {visibleNav.map((item) => (
            <NavLink
              key={item.to}
              to={item.to}
              end={item.end}
              className={({ isActive }) =>
                cn(
                  "flex items-center gap-3 rounded-xl px-3.5 py-2.5 text-sm font-semibold transition-all",
                  isActive
                    ? // Fetch: solid coral pill with glow. Sentinel: dim-green tint.
                      "bg-primary text-primary-foreground shadow-lg shadow-primary/25 dark:bg-primary-soft dark:text-primary dark:shadow-none"
                    : "text-muted-foreground hover:bg-accent hover:text-accent-foreground",
                )
              }
            >
              <item.icon className="h-4 w-4" />
              {item.label}
            </NavLink>
          ))}
        </nav>
      </aside>

      {/* Main column */}
      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-16 shrink-0 items-center justify-between border-b border-border/70 px-6">
          {/* Mobile brand */}
          <div className="md:hidden">
            <Brand size={22} />
          </div>
          <div className="hidden md:block" />
          <div className="flex items-center gap-2">
            <LangToggle />
            <ThemeToggle />
            <span className="ml-2 hidden items-center text-sm text-muted-foreground sm:inline-flex">
              {user?.username}
              {user?.role && (
                <span className="ml-1.5 rounded-md bg-primary/10 px-1.5 py-0.5 text-xs font-medium text-primary">
                  {t(`role.${user.role}`)}
                </span>
              )}
            </span>
            <Button variant="ghost" size="icon" onClick={handleLogout} title={t("nav.logout")}>
              <LogOut className="h-4 w-4" />
            </Button>
          </div>
        </header>

        {/* Mobile nav */}
        <nav className="flex gap-1 overflow-x-auto border-b border-border p-2 md:hidden">
          {visibleNav.map((item) => (
            <NavLink
              key={item.to}
              to={item.to}
              end={item.end}
              className={({ isActive }) =>
                cn(
                  "flex shrink-0 items-center justify-center gap-2 rounded-xl px-3 py-2 text-sm font-semibold",
                  isActive
                    ? "bg-primary text-primary-foreground shadow-md shadow-primary/25 dark:bg-primary-soft dark:text-primary dark:shadow-none"
                    : "text-muted-foreground hover:bg-accent",
                )
              }
            >
              <item.icon className="h-4 w-4" />
              <span className="hidden xs:inline">{item.label}</span>
            </NavLink>
          ))}
        </nav>

        <main className="flex-1 overflow-y-auto p-6">
          <Outlet />
        </main>
      </div>
    </div>
  );
}
