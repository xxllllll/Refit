import { useMemo, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { motion } from "motion/react";
import { Container, RefreshCw, Search, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { EmptyState, TableSkeleton } from "@/components/ui/empty-state";
import { Input } from "@/components/ui/input";
import { SPRING_DETENT } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import { cn, formatDateTime, formatRelativeTime } from "@/lib/utils";
import { ContainerDrawer } from "@/pages/workbench/ContainerDrawer";
import { ContainerTable } from "@/pages/workbench/ContainerTable";
import { MetricsStrip, type QuickStatusFilter } from "@/pages/workbench/MetricsStrip";
import type { ContainerSnapshot, ContainersResponse, HostSummary, UpdatePolicy } from "@/types/api";

const FILTER_TABS: { value: QuickStatusFilter; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "update_available", label: "可更新" },
  { value: "failed", label: "异常" },
  { value: "auto", label: "自动更新" },
];

export function WorkbenchPage() {
  const queryClient = useQueryClient();
  const [searchParams, setSearchParams] = useSearchParams();
  const urlHostId = searchParams.get("hostId");
  const selectedHostId = urlHostId && !Number.isNaN(Number(urlHostId)) ? Number(urlHostId) : null;

  const [statusFilter, setStatusFilter] = useState<QuickStatusFilter>("all");
  const [searchText, setSearchText] = useState("");
  const [drawerKey, setDrawerKey] = useState<{
    hostId: number;
    name: string;
    jobId?: string | null;
  } | null>(null);
  const [updatingContainerKeys, setUpdatingContainerKeys] = useState<Set<string>>(() => new Set());
  const [updatingStackKeys, setUpdatingStackKeys] = useState<Set<string>>(() => new Set());
  const [policyPendingKeys, setPolicyPendingKeys] = useState<Set<string>>(() => new Set());

  const setSelectedHostId = (nextId: number | null) => {
    if (nextId == null) {
      searchParams.delete("hostId");
    } else {
      searchParams.set("hostId", String(nextId));
    }
    setSearchParams(searchParams, { replace: true });
  };

  const overviewQuery = useQuery({
    queryKey: queryKeys.overview,
    queryFn: api.getOverview,
  });

  const containersQuery = useQuery({
    queryKey: queryKeys.containers(selectedHostId),
    queryFn: () => api.getContainers(selectedHostId),
  });

  const hosts = overviewQuery.data?.hosts ?? [];
  const onlineHostsCount = hosts.filter((h) => h.status === "online").length;

  const hostsById = useMemo(() => {
    const map = new Map<number, HostSummary>();
    for (const h of hosts) map.set(h.id, h);
    return map;
  }, [hosts]);

  const detectMutation = useMutation({
    mutationFn: (hostId?: number) => api.detectContainers(hostId),
    onSuccess: (res, targetHostId) => {
      toast.success(
        targetHostId != null ? "已触发当前节点镜像巡检" : "已触发全集群镜像巡检",
        { description: res.jobId ? `任务 ID：${res.jobId}` : undefined },
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: ["jobs"] });
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "触发巡检失败");
    },
  });

  const handleChangePolicy = async (container: ContainerSnapshot, policy: UpdatePolicy) => {
    const key = `${container.hostId}:${container.name}`;
    setPolicyPendingKeys((prev) => new Set(prev).add(key));

    const prevList = queryClient.getQueryData<ContainersResponse>(
      queryKeys.containers(selectedHostId),
    );
    queryClient.setQueryData<ContainersResponse>(queryKeys.containers(selectedHostId), (curr) => {
      if (!curr) return curr;
      return {
        containers: curr.containers.map((item) =>
          item.hostId === container.hostId && item.name === container.name
            ? { ...item, policy }
            : item,
        ),
      };
    });

    try {
      await api.setContainerPolicy(container.hostId, container.name, policy);
      void queryClient.invalidateQueries({ queryKey: ["containers"] });
    } catch (err) {
      if (prevList) {
        queryClient.setQueryData(queryKeys.containers(selectedHostId), prevList);
      }
      toast.error(err instanceof ApiError ? err.message : "更新策略失败");
    } finally {
      setPolicyPendingKeys((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const handleUpdateContainer = async (container: ContainerSnapshot) => {
    const key = `${container.hostId}:${container.name}`;
    setUpdatingContainerKeys((prev) => new Set(prev).add(key));
    try {
      const res = await api.updateContainer(container.hostId, container.name);
      toast.success(`已提交 ${container.name} 零损更新任务`, {
        description: res.jobId ? `任务 ID：${res.jobId}` : undefined,
      });
      setDrawerKey({ hostId: container.hostId, name: container.name, jobId: res.jobId });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: ["jobs"] });
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : "触发容器更新失败");
    } finally {
      setUpdatingContainerKeys((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const handleUpdateStack = async (hostId: number, project: string) => {
    const key = `${hostId}::${project}`;
    setUpdatingStackKeys((prev) => new Set(prev).add(key));
    try {
      const res = await api.updateStack(hostId, project);
      const count = res.jobIds?.length ?? 0;
      toast.success(`已触发 Stack「${project}」整组更新`, {
        description: count > 0 ? `共派发 ${count} 个更新任务` : undefined,
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: ["jobs"] });
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : "触发整组 Stack 更新失败");
    } finally {
      setUpdatingStackKeys((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const allContainers = containersQuery.data?.containers ?? [];

  const filteredContainers = useMemo(() => {
    const q = searchText.trim().toLowerCase();
    return allContainers.filter((c) => {
      if (statusFilter === "update_available") {
        if (!c.updateAvailable && c.status !== "update_available") return false;
      } else if (statusFilter === "failed") {
        if (c.status !== "failed") return false;
      } else if (statusFilter === "auto") {
        if (c.policy !== "auto") return false;
      }

      if (!q) return true;
      return (
        c.name.toLowerCase().includes(q) ||
        c.image.toLowerCase().includes(q) ||
        c.tag.toLowerCase().includes(q) ||
        (c.composeProject ?? "").toLowerCase().includes(q) ||
        (c.composeService ?? "").toLowerCase().includes(q) ||
        c.hostName.toLowerCase().includes(q)
      );
    });
  }, [allContainers, searchText, statusFilter]);

  const activeContainer = useMemo(() => {
    if (!drawerKey) return null;
    return (
      allContainers.find(
        (c) => c.hostId === drawerKey.hostId && c.name === drawerKey.name,
      ) ?? null
    );
  }, [allContainers, drawerKey]);

  const activeHostOnline = activeContainer
    ? (hostsById.get(activeContainer.hostId)?.status ?? "online") === "online"
    : true;

  return (
    <div className="space-y-5">
      {/* 极简瑞士页头 */}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-[20px] font-bold tracking-tight text-foreground">容器工作台</h1>
          <p
            className="mt-0.5 text-xs text-muted-foreground"
            title={
              overviewQuery.data?.lastDetectAt
                ? formatDateTime(overviewQuery.data.lastDetectAt)
                : undefined
            }
          >
            最近全集群巡检：
            <span className="font-mono tabular-nums text-foreground">
              {formatRelativeTime(overviewQuery.data?.lastDetectAt)}
            </span>
            {" · 仅比对 OCI 摘要，零带宽拉取"}
          </p>
        </div>

        <div className="flex items-center gap-2">
          {selectedHostId != null && (
            <Button
              variant="outline"
              size="sm"
              disabled={detectMutation.isPending}
              onClick={() => detectMutation.mutate(selectedHostId)}
            >
              仅巡检当前节点
            </Button>
          )}
          <Button
            variant="primary"
            size="sm"
            disabled={detectMutation.isPending}
            onClick={() => detectMutation.mutate(undefined)}
          >
            <motion.span
              animate={detectMutation.isPending ? { rotate: 360 } : { rotate: 0 }}
              transition={
                detectMutation.isPending
                  ? { repeat: Infinity, duration: 0.9, ease: "easeInOut" }
                  : { duration: 0.25 }
              }
              className="inline-flex"
            >
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
            </motion.span>
            <span>{detectMutation.isPending ? "巡检中..." : "立即全量巡检"}</span>
          </Button>
        </div>
      </div>

      {/* 瑞士 4 格横排发丝线 KPI 带 */}
      <MetricsStrip
        overview={overviewQuery.data}
        loading={overviewQuery.isPending}
        detectPending={detectMutation.isPending}
        statusFilter={statusFilter}
        onSelectStatusFilter={setStatusFilter}
      />

      {/* 主机磁吸胶囊 + 状态磁吸分段器 + 搜索框 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="group"
          aria-label="按节点筛选"
          className="flex flex-wrap items-center gap-1.5"
        >
          <button
            type="button"
            onClick={() => setSelectedHostId(null)}
            className={cn(
              "relative cursor-pointer rounded-full border px-3 py-1 text-xs font-medium transition-colors",
              selectedHostId === null
                ? "border-primary text-primary-foreground"
                : "border-border bg-surface text-muted-foreground hover:bg-surface-hover hover:text-foreground",
            )}
          >
            {selectedHostId === null && (
              <motion.span
                layoutId="workbench-host-pill"
                transition={SPRING_DETENT}
                className="pointer-events-none absolute inset-0 rounded-full bg-primary"
              />
            )}
            <span className="relative z-10 tabular-nums">
              全部主机 ({onlineHostsCount}/{hosts.length})
            </span>
          </button>

          {hosts.map((host) => {
            const active = selectedHostId === host.id;
            const online = host.status === "online";
            return (
              <button
                key={host.id}
                type="button"
                onClick={() => setSelectedHostId(active ? null : host.id)}
                className={cn(
                  "relative inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-3 py-1 text-xs font-medium transition-colors",
                  active
                    ? "border-primary text-primary-foreground"
                    : "border-border bg-surface text-muted-foreground hover:bg-surface-hover hover:text-foreground",
                )}
                title={`${host.name} · ${online ? "在线" : "离线"} · ${host.containerCount} 个容器`}
              >
                {active && (
                  <motion.span
                    layoutId="workbench-host-pill"
                    transition={SPRING_DETENT}
                    className="pointer-events-none absolute inset-0 rounded-full bg-primary"
                  />
                )}
                <span
                  aria-hidden="true"
                  className={cn(
                    "relative z-10 h-1.5 w-1.5 rounded-full",
                    online ? "bg-ok-dot" : "bg-bad-dot",
                  )}
                />
                <span className="relative z-10">{host.name}</span>
                {host.updateAvailableCount > 0 && (
                  <span
                    className={cn(
                      "relative z-10 font-mono text-[10.5px] font-semibold tabular-nums",
                      active ? "opacity-90" : "text-accent-foreground",
                    )}
                  >
                    +{host.updateAvailableCount}
                  </span>
                )}
              </button>
            );
          })}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div
            role="tablist"
            aria-label="按状态筛选"
            className="inline-flex items-center rounded-md border border-border bg-surface-alt p-0.5"
          >
            {FILTER_TABS.map((tab) => {
              const active = statusFilter === tab.value;
              return (
                <button
                  key={tab.value}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setStatusFilter(tab.value)}
                  className={cn(
                    "relative cursor-pointer rounded-[4px] px-2.5 py-1 text-xs font-medium transition-colors",
                    active ? "text-foreground" : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {active && (
                    <motion.span
                      layoutId="workbench-status-seg"
                      transition={SPRING_DETENT}
                      className="pointer-events-none absolute inset-0 rounded-[4px] bg-surface shadow-[0_1px_2px_rgba(0,0,0,0.06)] ring-1 ring-border/70"
                    />
                  )}
                  <span className="relative z-10">{tab.label}</span>
                </button>
              );
            })}
          </div>

          <div className="relative w-52 sm:w-56">
            <Search
              className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-subtle-foreground"
              aria-hidden="true"
            />
            <Input
              value={searchText}
              onChange={(ev) => setSearchText(ev.target.value)}
              placeholder="搜索容器、镜像或堆栈..."
              aria-label="搜索容器"
              className="h-8 pl-8 pr-7 text-xs"
            />
            {searchText && (
              <button
                type="button"
                aria-label="清空搜索"
                onClick={() => setSearchText("")}
                className="absolute right-1.5 top-1/2 inline-flex h-5 w-5 -translate-y-1/2 cursor-pointer items-center justify-center rounded text-subtle-foreground hover:bg-surface-hover hover:text-foreground"
              >
                <X className="h-3 w-3" aria-hidden="true" />
              </button>
            )}
          </div>
        </div>
      </div>

      {/* 主体分组容器列表 */}
      {containersQuery.isPending ? (
        <TableSkeleton rows={6} />
      ) : containersQuery.isError ? (
        <EmptyState
          icon={<Container className="h-5 w-5" aria-hidden="true" />}
          title="加载容器列表失败"
          description={
            containersQuery.error instanceof ApiError
              ? containersQuery.error.message
              : "请检查服务状态后重试"
          }
        />
      ) : filteredContainers.length === 0 ? (
        <EmptyState
          icon={<Container className="h-5 w-5" aria-hidden="true" />}
          title={allContainers.length === 0 ? "尚未发现任何容器" : "没有符合当前筛选条件的容器"}
          description={
            allContainers.length === 0
              ? "请确认本机 Docker 守护进程正常，或在节点管理中接入远程 Agent 后点击巡检。"
              : "可尝试清除搜索关键字或切换节点/状态筛选。"
          }
        />
      ) : (
        <ContainerTable
          containers={filteredContainers}
          hostsById={hostsById}
          updatingContainerKeys={updatingContainerKeys}
          updatingStackKeys={updatingStackKeys}
          policyPendingKeys={policyPendingKeys}
          onSelectContainer={(c) => setDrawerKey({ hostId: c.hostId, name: c.name })}
          onChangePolicy={handleChangePolicy}
          onUpdateContainer={handleUpdateContainer}
          onUpdateStack={handleUpdateStack}
        />
      )}

      <ContainerDrawer
        container={activeContainer}
        hostOnline={activeHostOnline}
        preferredJobId={drawerKey?.jobId ?? null}
        updating={
          activeContainer
            ? updatingContainerKeys.has(`${activeContainer.hostId}:${activeContainer.name}`)
            : false
        }
        policyPending={
          activeContainer
            ? policyPendingKeys.has(`${activeContainer.hostId}:${activeContainer.name}`)
            : false
        }
        onClose={() => setDrawerKey(null)}
        onChangePolicy={handleChangePolicy}
        onUpdateContainer={handleUpdateContainer}
      />
    </div>
  );
}
