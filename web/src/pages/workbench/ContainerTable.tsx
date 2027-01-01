import { useMemo } from "react";
import { motion } from "motion/react";
import { ArrowUp, ChevronRight, Layers, Package, RefreshCw } from "lucide-react";
import { ContainerStatusBadge } from "@/components/StatusBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  HairlineShimmer,
  SPRING_DETENT,
  StaggerContainer,
  StaggerItem,
} from "@/components/ui/motion";
import { cn, formatRelativeTime, shortDigest } from "@/lib/utils";
import type { ContainerSnapshot, HostSummary, UpdatePolicy } from "@/types/api";

interface ContainerGroup {
  key: string;
  hostId: number;
  hostName: string;
  hostOnline: boolean;
  project: string | null;
  items: ContainerSnapshot[];
  updatableCount: number;
  hasUpdating: boolean;
}

const POLICIES: { value: UpdatePolicy; label: string }[] = [
  { value: "auto", label: "自动" },
  { value: "monitor", label: "监控" },
  { value: "ignore", label: "忽略" },
];

interface ContainerTableProps {
  containers: ContainerSnapshot[];
  hostsById: Map<number, HostSummary>;
  updatingContainerKeys: Set<string>;
  updatingStackKeys: Set<string>;
  policyPendingKeys: Set<string>;
  onSelectContainer: (container: ContainerSnapshot) => void;
  onChangePolicy: (container: ContainerSnapshot, policy: UpdatePolicy) => void;
  onUpdateContainer: (container: ContainerSnapshot) => void;
  onUpdateStack: (hostId: number, project: string) => void;
}

export function ContainerTable({
  containers,
  hostsById,
  updatingContainerKeys,
  updatingStackKeys,
  policyPendingKeys,
  onSelectContainer,
  onChangePolicy,
  onUpdateContainer,
  onUpdateStack,
}: ContainerTableProps) {
  const groups = useMemo<ContainerGroup[]>(() => {
    const map = new Map<string, ContainerGroup>();

    for (const c of containers) {
      const project = c.composeProject?.trim() || null;
      const key = `${c.hostId}::${project ?? "__standalone__"}`;
      let group = map.get(key);
      if (!group) {
        const host = hostsById.get(c.hostId);
        group = {
          key,
          hostId: c.hostId,
          hostName: c.hostName || host?.name || `节点 #${c.hostId}`,
          hostOnline: host ? host.status === "online" : true,
          project,
          items: [],
          updatableCount: 0,
          hasUpdating: false,
        };
        map.set(key, group);
      }
      group.items.push(c);
      if (c.updateAvailable || c.status === "update_available") {
        group.updatableCount += 1;
      }
      if (
        c.status === "updating" ||
        updatingContainerKeys.has(`${c.hostId}:${c.name}`)
      ) {
        group.hasUpdating = true;
      }
    }

    return Array.from(map.values())
      .map((g) => ({
        ...g,
        items: g.items.sort((a, b) => a.name.localeCompare(b.name)),
      }))
      .sort((a, b) => {
        if (a.hostName !== b.hostName) return a.hostName.localeCompare(b.hostName);
        if (a.project && !b.project) return -1;
        if (!a.project && b.project) return 1;
        return (a.project ?? "").localeCompare(b.project ?? "");
      });
  }, [containers, hostsById, updatingContainerKeys]);

  return (
    <StaggerContainer className="space-y-3">
      {groups.map((group) => {
        const stackKey = `${group.hostId}::${group.project ?? ""}`;
        const stackBusy = updatingStackKeys.has(stackKey);

        return (
          <StaggerItem key={group.key}>
            <section className="overflow-hidden rounded-lg border border-border bg-surface">
              <HairlineShimmer active={group.hasUpdating || stackBusy} />

              {/* 分组头：Compose Stack / 主机 */}
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-surface-alt px-3.5 py-2.5">
                <div className="flex min-w-0 items-center gap-2 text-xs">
                  {group.project ? (
                    <span className="inline-flex items-center gap-1.5 font-semibold text-foreground">
                      <Layers className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
                      <span className="truncate">{group.project}</span>
                    </span>
                  ) : (
                    <span className="inline-flex items-center gap-1.5 font-semibold text-muted-foreground">
                      <Package className="h-3.5 w-3.5" aria-hidden="true" />
                      独立容器
                    </span>
                  )}

                  <Badge tone="neutral" dot={false} className="font-mono text-[11px]">
                    <span
                      aria-hidden="true"
                      className={cn(
                        "h-1.5 w-1.5 rounded-full",
                        group.hostOnline ? "bg-ok-dot" : "bg-bad-dot",
                      )}
                    />
                    {group.hostName}
                  </Badge>

                  <span className="font-mono text-[11px] tabular-nums text-subtle-foreground">
                    {group.items.length} 个容器
                  </span>
                </div>

                <div className="flex items-center gap-2">
                  {group.project ? (
                    group.updatableCount > 0 ? (
                      <Button
                        variant="outline"
                        size="xs"
                        disabled={!group.hostOnline}
                        loading={stackBusy}
                        onClick={() => onUpdateStack(group.hostId, group.project!)}
                      >
                        {!stackBusy && <ArrowUp className="h-3.5 w-3.5" aria-hidden="true" />}
                        更新整组 ({group.updatableCount})
                      </Button>
                    ) : (
                      <Button
                        variant="ghost"
                        size="xs"
                        disabled={!group.hostOnline}
                        loading={stackBusy}
                        onClick={() => onUpdateStack(group.hostId, group.project!)}
                      >
                        更新整组 Stack
                      </Button>
                    )
                  ) : group.updatableCount === 0 ? (
                    <span className="text-[11px] text-subtle-foreground">全部最新</span>
                  ) : null}
                </div>
              </div>

              {/* 高密度精密表格 */}
              <div className="overflow-x-auto">
                <table className="w-full min-w-[780px] border-collapse text-left text-[13px]">
                  <thead>
                    <tr className="border-b border-border bg-surface-alt/65 text-[11.5px] font-medium text-subtle-foreground">
                      <th className="py-2 pl-4 pr-3">容器</th>
                      <th className="px-3 py-2">镜像与标签</th>
                      <th className="px-3 py-2">当前摘要</th>
                      <th className="px-3 py-2">状态</th>
                      <th className="px-3 py-2">更新策略</th>
                      <th className="px-3 py-2">最近巡检</th>
                      <th className="py-2 pl-3 pr-4 text-right">操作</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border">
                    {group.items.map((container) => {
                      const rowKey = `${container.hostId}:${container.name}`;
                      const isUpdatable =
                        container.updateAvailable || container.status === "update_available";
                      const isBusy =
                        updatingContainerKeys.has(rowKey) || container.status === "updating";
                      const policyBusy = policyPendingKeys.has(rowKey);

                      return (
                        <tr
                          key={rowKey}
                          onClick={() => onSelectContainer(container)}
                          className="group cursor-pointer transition-colors duration-150 hover:bg-surface-hover"
                        >
                          {/* 容器名 + 左侧 2px 精密悬浮指示条 */}
                          <td className="relative py-2.5 pl-4 pr-3">
                            <span
                              aria-hidden="true"
                              className={cn(
                                "pointer-events-none absolute bottom-1 left-0 top-1 w-[2px] origin-center scale-y-0 rounded-r-full opacity-0 transition-all duration-150 group-hover:scale-y-100 group-hover:opacity-100",
                                isUpdatable ? "bg-accent" : "bg-primary",
                              )}
                            />
                            <div className="flex items-center gap-2">
                              <span
                                title={container.running ? "运行中" : "已停止"}
                                className={cn(
                                  "h-1.5 w-1.5 shrink-0 rounded-full",
                                  container.running ? "bg-ok-dot" : "bg-subtle-foreground/40",
                                )}
                              />
                              <div className="min-w-0">
                                <div className="truncate font-semibold text-foreground">
                                  {container.name}
                                </div>
                                {container.composeService &&
                                  container.composeService !== container.name && (
                                    <div className="truncate font-mono text-[11px] text-subtle-foreground">
                                      {container.composeService}
                                    </div>
                                  )}
                              </div>
                            </div>
                          </td>

                          <td className="max-w-[290px] px-3 py-2.5">
                            <div
                              className="truncate font-mono text-xs text-foreground"
                              title={
                                container.tag
                                  ? `${container.image}:${container.tag}`
                                  : container.image
                              }
                            >
                              {container.image}
                              {container.tag ? (
                                <span className="font-semibold text-accent-foreground">
                                  :{container.tag}
                                </span>
                              ) : null}
                            </div>
                          </td>

                          <td className="px-3 py-2.5">
                            <span
                              className="font-mono text-xs tabular-nums text-muted-foreground"
                              title={container.currentDigest}
                            >
                              {shortDigest(container.currentDigest)}
                            </span>
                          </td>

                          <td className="px-3 py-2.5">
                            <ContainerStatusBadge status={container.status} />
                          </td>

                          {/* 行内磁吸策略分段器（每行独立 layoutId） */}
                          <td
                            className="px-3 py-2.5"
                            onClick={(ev) => ev.stopPropagation()}
                          >
                            <div
                              role="group"
                              aria-label={`${container.name} 更新策略`}
                              className="inline-flex items-center rounded-md border border-border bg-surface-alt p-0.5"
                            >
                              {POLICIES.map((p) => {
                                const active = container.policy === p.value;
                                return (
                                  <button
                                    key={p.value}
                                    type="button"
                                    disabled={policyBusy}
                                    onClick={() => {
                                      if (!active) onChangePolicy(container, p.value);
                                    }}
                                    className={cn(
                                      "relative cursor-pointer rounded-[4px] px-2 py-0.5 text-[11.5px] font-medium transition-colors disabled:opacity-50",
                                      active
                                        ? p.value === "auto"
                                          ? "text-ok"
                                          : p.value === "monitor"
                                            ? "text-accent-foreground"
                                            : "text-foreground"
                                        : "text-muted-foreground hover:text-foreground",
                                    )}
                                  >
                                    {active && (
                                      <motion.span
                                        layoutId={`policy-${container.hostId}-${container.name}`}
                                        transition={SPRING_DETENT}
                                        className="pointer-events-none absolute inset-0 rounded-[4px] bg-surface shadow-[0_1px_2px_rgba(0,0,0,0.08)] ring-1 ring-border/70"
                                      />
                                    )}
                                    <span className="relative z-10">{p.label}</span>
                                  </button>
                                );
                              })}
                            </div>
                          </td>

                          <td className="whitespace-nowrap px-3 py-2.5 font-mono text-xs tabular-nums text-subtle-foreground">
                            {formatRelativeTime(container.lastCheckedAt)}
                          </td>

                          <td
                            className="py-2.5 pl-3 pr-4 text-right"
                            onClick={(ev) => ev.stopPropagation()}
                          >
                            <div className="inline-flex items-center justify-end gap-1.5">
                              {isUpdatable ? (
                                <Button
                                  variant="primary"
                                  size="xs"
                                  disabled={!group.hostOnline || isBusy}
                                  loading={isBusy}
                                  onClick={() => onUpdateContainer(container)}
                                >
                                  {!isBusy && <ArrowUp className="h-3 w-3" aria-hidden="true" />}
                                  立即更新
                                </Button>
                              ) : (
                                <Button
                                  variant="ghost"
                                  size="xs"
                                  disabled={!group.hostOnline || isBusy}
                                  loading={isBusy}
                                  onClick={() => onUpdateContainer(container)}
                                  className="opacity-75 transition-opacity group-hover:opacity-100"
                                >
                                  {!isBusy && <RefreshCw className="h-3 w-3" aria-hidden="true" />}
                                  重建
                                </Button>
                              )}

                              <button
                                type="button"
                                aria-label={`查看 ${container.name} 详情与实时日志`}
                                onClick={() => onSelectContainer(container)}
                                className="inline-flex h-7 w-7 cursor-pointer items-center justify-center rounded-md text-subtle-foreground transition-all duration-150 hover:bg-surface hover:text-foreground group-hover:translate-x-0.5"
                              >
                                <ChevronRight className="h-4 w-4" aria-hidden="true" />
                              </button>
                            </div>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </section>
          </StaggerItem>
        );
      })}
    </StaggerContainer>
  );
}
