import { Link } from "react-router-dom";
import {
  AnimatedNumber,
  HairlineShimmer,
  RadarPing,
  StaggerContainer,
  StaggerItem,
} from "@/components/ui/motion";
import { cn } from "@/lib/utils";
import type { OverviewResponse } from "@/types/api";

export type QuickStatusFilter = "all" | "update_available" | "failed" | "auto";

interface MetricsStripProps {
  overview?: OverviewResponse;
  loading: boolean;
  detectPending: boolean;
  statusFilter: QuickStatusFilter;
  onSelectStatusFilter: (filter: QuickStatusFilter) => void;
}

/**
 * 方案 A · 瑞士 4 格横排发丝线 KPI 带：
 * 上下 1px 发丝线 + 格间 1px 竖线，零厚重外框，JetBrains Mono 机械滚轮数字。
 */
export function MetricsStrip({
  overview,
  loading,
  detectPending,
  statusFilter,
  onSelectStatusFilter,
}: MetricsStripProps) {
  const hosts = overview?.hosts ?? [];
  const onlineCount = hosts.filter((h) => h.status === "online").length;
  const totalContainers = overview?.totalContainers ?? 0;
  const updateAvailableCount = overview?.updateAvailableCount ?? 0;
  const failedCount = overview?.failedCount ?? 0;
  const runningJobsCount = overview?.runningJobsCount ?? 0;

  return (
    <section aria-label="核心运行指标" className="relative border-y border-border bg-background">
      <HairlineShimmer active={detectPending || runningJobsCount > 0} className="absolute inset-x-0 top-0" />

      <StaggerContainer className="grid grid-cols-2 divide-y divide-border sm:grid-cols-4 sm:divide-x sm:divide-y-0">
        {/* 格 1：在线节点 */}
        <StaggerItem className="max-sm:border-r max-sm:border-border">
          <Link
            to="/hosts"
            className="block px-4 py-3.5 transition-colors hover:bg-surface-alt/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            <div className="flex items-center justify-between text-xs font-medium text-muted-foreground">
              <span>在线节点</span>
              <span className="inline-flex items-center gap-1.5 text-[11px] text-subtle-foreground">
                <RadarPing
                  tone={onlineCount > 0 ? "ok" : "bad"}
                  active={onlineCount > 0}
                  className="h-1.5 w-1.5 [&>span]:h-1.5 [&>span]:w-1.5"
                />
                WS 心跳
              </span>
            </div>
            <div className="mt-1.5 flex items-baseline gap-1 text-[26px] font-bold leading-none tracking-tight text-foreground">
              {loading ? (
                <span className="font-mono text-subtle-foreground">—</span>
              ) : (
                <>
                  <AnimatedNumber value={onlineCount} />
                  <span className="font-mono text-sm font-normal text-subtle-foreground">
                    / {hosts.length}
                  </span>
                </>
              )}
            </div>
          </Link>
        </StaggerItem>

        {/* 格 2：纳管容器 */}
        <StaggerItem>
          <button
            type="button"
            onClick={() => onSelectStatusFilter("all")}
            className={cn(
              "block w-full cursor-pointer px-4 py-3.5 text-left transition-colors hover:bg-surface-alt/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
              statusFilter === "all" && "bg-surface-alt/50",
            )}
          >
            <div className="text-xs font-medium text-muted-foreground">纳管容器</div>
            <div className="mt-1.5 text-[26px] font-bold leading-none tracking-tight text-foreground">
              {loading ? (
                <span className="font-mono text-subtle-foreground">—</span>
              ) : (
                <AnimatedNumber value={totalContainers} />
              )}
            </div>
          </button>
        </StaggerItem>

        {/* 格 3：待更新镜像（钴蓝信号强调） */}
        <StaggerItem className="max-sm:border-r max-sm:border-border">
          <button
            type="button"
            onClick={() =>
              onSelectStatusFilter(
                statusFilter === "update_available" ? "all" : "update_available",
              )
            }
            className={cn(
              "block w-full cursor-pointer px-4 py-3.5 text-left transition-colors hover:bg-accent-soft/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
              statusFilter === "update_available" && "bg-accent-soft/70",
            )}
          >
            <div className="flex items-center justify-between text-xs font-medium text-muted-foreground">
              <span>待更新镜像</span>
              {statusFilter === "update_available" && (
                <span className="text-[10.5px] font-semibold text-accent-foreground">已筛选</span>
              )}
            </div>
            <div
              className={cn(
                "mt-1.5 text-[26px] font-bold leading-none tracking-tight",
                updateAvailableCount > 0 ? "text-accent" : "text-foreground",
              )}
            >
              {loading ? (
                <span className="font-mono text-subtle-foreground">—</span>
              ) : (
                <AnimatedNumber value={updateAvailableCount} />
              )}
            </div>
          </button>
        </StaggerItem>

        {/* 格 4：检测异常 / 运行中任务 */}
        <StaggerItem>
          <div className="flex h-full flex-col justify-between px-4 py-3.5 transition-colors hover:bg-surface-alt/80">
            <div className="flex items-center justify-between gap-2 text-xs font-medium text-muted-foreground">
              <button
                type="button"
                onClick={() =>
                  onSelectStatusFilter(statusFilter === "failed" ? "all" : "failed")
                }
                className="cursor-pointer hover:text-foreground"
              >
                检测异常
              </button>
              <Link
                to="/jobs"
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-full px-1.5 py-0.5 text-[11px] font-medium transition-colors",
                  runningJobsCount > 0
                    ? "bg-running-soft text-running"
                    : "text-subtle-foreground hover:text-foreground",
                )}
              >
                {runningJobsCount > 0 && (
                  <RadarPing
                    tone="running"
                    className="h-1.5 w-1.5 [&>span]:h-1.5 [&>span]:w-1.5"
                  />
                )}
                <span className="font-mono tabular-nums">{runningJobsCount} 运行中</span>
              </Link>
            </div>

            <button
              type="button"
              onClick={() =>
                onSelectStatusFilter(statusFilter === "failed" ? "all" : "failed")
              }
              className={cn(
                "mt-1.5 w-fit cursor-pointer text-left text-[26px] font-bold leading-none tracking-tight",
                failedCount > 0 ? "text-bad" : "text-foreground",
              )}
            >
              {loading ? (
                <span className="font-mono text-subtle-foreground">—</span>
              ) : (
                <AnimatedNumber value={failedCount} />
              )}
            </button>
          </div>
        </StaggerItem>
      </StaggerContainer>
    </section>
  );
}
