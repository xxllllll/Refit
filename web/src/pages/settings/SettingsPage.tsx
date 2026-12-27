import { useQuery } from "@tanstack/react-query";
import { useSearchParams } from "react-router-dom";
import { motion } from "motion/react";
import { Bell, CalendarClock, KeyRound, Lock } from "lucide-react";
import { EmptyState, TableSkeleton } from "@/components/ui/empty-state";
import { EASE_SWISS, SPRING_DETENT } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import { cn } from "@/lib/utils";
import { NotificationsTab } from "@/pages/settings/NotificationsTab";
import { RegistriesTab } from "@/pages/settings/RegistriesTab";
import { ScheduleTab } from "@/pages/settings/ScheduleTab";
import { SecurityTab } from "@/pages/settings/SecurityTab";

type SettingsTabKey = "schedule" | "registries" | "notifications" | "security";

const TABS: { key: SettingsTabKey; label: string; icon: typeof CalendarClock }[] = [
  { key: "schedule", label: "调度与维护窗口", icon: CalendarClock },
  { key: "registries", label: "私有仓库凭据", icon: KeyRound },
  { key: "notifications", label: "通知渠道", icon: Bell },
  { key: "security", label: "安全与口令", icon: Lock },
];

function isValidTab(raw: string | null): raw is SettingsTabKey {
  return (
    raw === "schedule" ||
    raw === "registries" ||
    raw === "notifications" ||
    raw === "security"
  );
}

export function SettingsPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const rawTab = searchParams.get("tab");
  const activeTab: SettingsTabKey = isValidTab(rawTab) ? rawTab : "schedule";

  const settingsQuery = useQuery({
    queryKey: queryKeys.settings,
    queryFn: api.getSettings,
  });

  const handleSelectTab = (tab: SettingsTabKey) => {
    setSearchParams({ tab }, { replace: true });
  };

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-[20px] font-bold tracking-tight text-foreground">设置中心</h1>
        <p className="mt-0.5 text-xs text-muted-foreground">
          极简自用配置：巡检调度、跨午夜维护窗口、私有仓库加密凭据、通知渠道与访问口令
        </p>
      </div>

      {/* 4 个清晰 Tab + 底部 2px 炭黑磁吸滑线 */}
      <div
        role="tablist"
        aria-label="设置分类"
        className="flex flex-wrap gap-1 border-b border-border"
      >
        {TABS.map(({ key, label, icon: Icon }) => {
          const active = activeTab === key;
          return (
            <button
              key={key}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => handleSelectTab(key)}
              className={cn(
                "relative inline-flex cursor-pointer items-center gap-1.5 px-3.5 py-2.5 text-xs font-semibold transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                active ? "text-foreground" : "text-muted-foreground hover:text-foreground",
              )}
            >
              <Icon className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{label}</span>
              {active && (
                <motion.span
                  layoutId="settings-tab-indicator"
                  transition={SPRING_DETENT}
                  className="pointer-events-none absolute inset-x-0 -bottom-px h-[2px] bg-primary"
                />
              )}
            </button>
          );
        })}
      </div>

      {/* Tab 内容带轻快入场过渡 */}
      <motion.div
        key={activeTab}
        initial={{ opacity: 0, y: 5 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.18, ease: EASE_SWISS }}
      >
        {activeTab === "registries" ? (
          <RegistriesTab />
        ) : activeTab === "security" ? (
          <SecurityTab />
        ) : settingsQuery.isPending ? (
          <TableSkeleton rows={4} />
        ) : settingsQuery.isError || !settingsQuery.data ? (
          <EmptyState
            title="加载系统配置失败"
            description={
              settingsQuery.error instanceof ApiError
                ? settingsQuery.error.message
                : "请检查后端连接后刷新页面"
            }
          />
        ) : activeTab === "schedule" ? (
          <ScheduleTab settings={settingsQuery.data} />
        ) : (
          <NotificationsTab settings={settingsQuery.data} />
        )}
      </motion.div>
    </div>
  );
}
