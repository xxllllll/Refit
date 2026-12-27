import type { ReactNode } from "react";
import { NavLink, useLocation, useNavigate } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { motion } from "motion/react";
import {
  Activity,
  LayoutGrid,
  LogOut,
  Monitor,
  Moon,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Sun,
} from "lucide-react";
import { BrandWordmark } from "@/components/Brand";
import { PageTransition, RadarPing, SPRING_DETENT } from "@/components/ui/motion";
import { api } from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { queryKeys } from "@/lib/queryKeys";
import { useTheme } from "@/lib/theme";
import type { WsConnectionState } from "@/lib/ws";
import { cn } from "@/lib/utils";

const NAV_ITEMS = [
  { to: "/", label: "工作台", shortLabel: "工作台", icon: LayoutGrid, end: true },
  { to: "/jobs", label: "任务与历史", shortLabel: "任务", icon: Activity, end: false },
  { to: "/hosts", label: "节点管理", shortLabel: "节点", icon: Server, end: false },
  { to: "/settings", label: "设置中心", shortLabel: "设置", icon: SlidersHorizontal, end: false },
] as const;

export function AppShell({
  wsState,
  children,
}: {
  wsState: WsConnectionState;
  children: ReactNode;
}) {
  const { authMode, logout } = useAuth();
  const { preference, cycleTheme } = useTheme();
  const navigate = useNavigate();
  const location = useLocation();

  // 共享 overview 缓存，用于侧栏实时计数微标（不额外触发多余请求）
  const overviewQuery = useQuery({
    queryKey: queryKeys.overview,
    queryFn: api.getOverview,
  });

  const overview = overviewQuery.data;
  const hosts = overview?.hosts ?? [];
  const onlineHosts = hosts.filter((h) => h.status === "online").length;

  const ThemeIcon = preference === "light" ? Sun : preference === "dark" ? Moon : Monitor;
  const themeLabel =
    preference === "light" ? "亮色" : preference === "dark" ? "暗色" : "跟随系统";

  const wsLabel =
    wsState === "connected"
      ? "实时已连接"
      : wsState === "reconnecting"
        ? "正在重连"
        : wsState === "connecting"
          ? "连接中"
          : "已断开";

  const handleLogout = async () => {
    await logout();
    navigate("/login", { replace: true });
  };

  return (
    <div className="flex min-h-dvh bg-background text-foreground">
      {/* 桌面端左侧 224px #FAFAFA 固定瑞士侧边栏 */}
      <aside className="sticky top-0 hidden h-dvh w-56 shrink-0 flex-col border-r border-border bg-surface-alt md:flex">
        <div className="px-4 pb-4 pt-5">
          <BrandWordmark subtitle="v1.1 · 精密控制面" />
        </div>

        <div className="mx-3 border-t border-border" />

        <nav aria-label="主导航" className="flex-1 space-y-1 px-2.5 py-3.5">
          {NAV_ITEMS.map(({ to, label, icon: Icon, end }) => {
            const isActive = end
              ? location.pathname === "/"
              : location.pathname.startsWith(to);

            let badgeText: string | null = null;
            let badgeAccent = false;
            if (to === "/" && overview && overview.updateAvailableCount > 0) {
              badgeText = String(overview.updateAvailableCount);
              badgeAccent = true;
            } else if (to === "/jobs" && overview && overview.runningJobsCount > 0) {
              badgeText = String(overview.runningJobsCount);
              badgeAccent = true;
            } else if (to === "/hosts" && hosts.length > 0) {
              badgeText = `${onlineHosts}/${hosts.length}`;
            }

            return (
              <NavLink
                key={to}
                to={to}
                end={end}
                className={cn(
                  "relative flex items-center justify-between gap-2 rounded-md px-3 py-2 text-[13.5px] font-medium transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                  isActive
                    ? "text-foreground"
                    : "text-muted-foreground hover:bg-surface-hover hover:text-foreground",
                )}
              >
                {isActive && (
                  <motion.span
                    layoutId="nav-active-indicator"
                    transition={SPRING_DETENT}
                    className="pointer-events-none absolute inset-0 rounded-md border border-border bg-surface shadow-[0_1px_2px_rgba(0,0,0,0.04)]"
                  >
                    <span className="absolute bottom-1.5 left-0 top-1.5 w-[2px] rounded-r-full bg-primary" />
                  </motion.span>
                )}

                <span className="relative z-10 flex items-center gap-2.5">
                  <Icon
                    className={cn(
                      "h-4 w-4 shrink-0 transition-colors",
                      isActive ? "text-foreground" : "text-subtle-foreground",
                    )}
                    aria-hidden="true"
                  />
                  <span>{label}</span>
                </span>

                {badgeText && (
                  <span
                    className={cn(
                      "relative z-10 font-mono text-[11px] font-semibold tabular-nums",
                      badgeAccent
                        ? "rounded-full bg-accent-soft px-1.5 py-0.5 text-accent-foreground"
                        : "text-subtle-foreground",
                    )}
                  >
                    {badgeText}
                  </span>
                )}
              </NavLink>
            );
          })}
        </nav>

        {/* 侧栏底部极简状态与主题控制 */}
        <div className="space-y-2.5 border-t border-border px-3.5 py-3.5 text-xs">
          <div className="flex items-center justify-between">
            <span className="text-muted-foreground">WebSocket</span>
            <span className="inline-flex items-center gap-1.5 font-medium">
              <RadarPing
                tone={
                  wsState === "connected"
                    ? "ok"
                    : wsState === "disconnected"
                      ? "bad"
                      : "warn"
                }
                active={wsState === "connected" || wsState === "reconnecting"}
                className="h-1.5 w-1.5 [&>span]:h-1.5 [&>span]:w-1.5"
              />
              <span
                className={cn(
                  wsState === "connected"
                    ? "text-ok"
                    : wsState === "disconnected"
                      ? "text-bad"
                      : "text-warn",
                )}
              >
                {wsLabel}
              </span>
            </span>
          </div>

          <div className="flex items-center gap-1.5 pt-0.5">
            <motion.button
              type="button"
              whileTap={{ scale: 0.97 }}
              transition={{ duration: 0.08 }}
              onClick={cycleTheme}
              aria-label={`切换主题（当前：${themeLabel}）`}
              title={`切换主题（当前：${themeLabel}）`}
              className="flex flex-1 cursor-pointer items-center justify-center gap-1.5 rounded-md border border-border bg-surface px-2.5 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-surface-hover hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <ThemeIcon className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{themeLabel}</span>
            </motion.button>

            {authMode === "forward_auth" ? (
              <span
                title="当前由反代前置鉴权托管登录态"
                className="inline-flex h-8 items-center gap-1 rounded-md border border-border bg-surface px-2 text-[11px] text-muted-foreground"
              >
                <ShieldCheck className="h-3.5 w-3.5 text-ok" aria-hidden="true" />
                前置
              </span>
            ) : (
              <motion.button
                type="button"
                whileTap={{ scale: 0.94 }}
                transition={{ duration: 0.08 }}
                onClick={handleLogout}
                aria-label="退出登录"
                title="退出登录"
                className="inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md border border-border bg-surface text-muted-foreground transition-colors hover:border-bad-border hover:bg-bad-soft hover:text-bad focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <LogOut className="h-3.5 w-3.5" aria-hidden="true" />
              </motion.button>
            )}
          </div>
        </div>
      </aside>

      {/* 右侧纯白主画布（移动端含精简顶栏与底部 4-Tab 磁吸导航） */}
      <div className="flex min-w-0 flex-1 flex-col bg-background">
        <header className="sticky top-0 z-30 flex h-12 items-center justify-between border-b border-border bg-surface/95 px-4 backdrop-blur-xs md:hidden">
          <BrandWordmark subtitle="" />
          <div className="flex items-center gap-2">
            <RadarPing
              tone={
                wsState === "connected"
                  ? "ok"
                  : wsState === "disconnected"
                    ? "bad"
                    : "warn"
              }
              active={wsState === "connected" || wsState === "reconnecting"}
            />
            <button
              type="button"
              onClick={cycleTheme}
              aria-label={`切换主题（当前：${themeLabel}）`}
              className="inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-surface-hover hover:text-foreground"
            >
              <ThemeIcon className="h-4 w-4" aria-hidden="true" />
            </button>
            {authMode !== "forward_auth" && (
              <button
                type="button"
                onClick={handleLogout}
                aria-label="退出登录"
                className="inline-flex h-8 w-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-bad-soft hover:text-bad"
              >
                <LogOut className="h-4 w-4" aria-hidden="true" />
              </button>
            )}
          </div>
        </header>

        <main className="mx-auto w-full max-w-[1440px] flex-1 px-4 py-5 pb-20 md:px-7 md:py-6 md:pb-8">
          <PageTransition key={location.pathname}>{children}</PageTransition>
        </main>

        <nav
          aria-label="移动端主导航"
          className="fixed inset-x-0 bottom-0 z-30 grid grid-cols-4 border-t border-border bg-surface/95 backdrop-blur-xs md:hidden"
        >
          {NAV_ITEMS.map(({ to, shortLabel, icon: Icon, end }) => {
            const isActive = end
              ? location.pathname === "/"
              : location.pathname.startsWith(to);
            return (
              <NavLink
                key={to}
                to={to}
                end={end}
                className={cn(
                  "relative flex flex-col items-center justify-center gap-0.5 py-2 text-[11px] font-medium transition-colors",
                  isActive ? "text-foreground" : "text-muted-foreground",
                )}
              >
                {isActive && (
                  <motion.span
                    layoutId="mobile-nav-indicator"
                    transition={SPRING_DETENT}
                    className="absolute inset-x-4 top-0 h-[2px] rounded-b-full bg-primary"
                  />
                )}
                <Icon className="h-4 w-4" aria-hidden="true" />
                <span>{shortLabel}</span>
              </NavLink>
            );
          })}
        </nav>
      </div>
    </div>
  );
}
