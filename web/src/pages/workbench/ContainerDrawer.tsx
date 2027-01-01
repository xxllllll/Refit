import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { motion } from "motion/react";
import { ArrowUp, Layers, Server } from "lucide-react";
import { toast } from "sonner";
import { JobStepsView } from "@/components/JobStepsView";
import { ContainerStatusBadge, JobStatusBadge, jobKindLabel } from "@/components/StatusBadge";
import { Button } from "@/components/ui/button";
import { Drawer, DrawerContent } from "@/components/ui/drawer";
import { CopyButton, SPRING_DETENT, useRetainedValue } from "@/components/ui/motion";
import { api } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import {
  cn,
  formatDateTime,
  formatDuration,
  formatRelativeTime,
  shortDigest,
} from "@/lib/utils";
import type { ContainerSnapshot, UpdatePolicy } from "@/types/api";

const POLICY_OPTIONS: { value: UpdatePolicy; label: string; desc: string }[] = [
  { value: "auto", label: "自动更新", desc: "维护窗口内自动重建" },
  { value: "monitor", label: "仅监控", desc: "仅检测并通知" },
  { value: "ignore", label: "忽略", desc: "跳过巡检与通知" },
];

interface ContainerDrawerProps {
  container: ContainerSnapshot | null;
  hostOnline: boolean;
  updating: boolean;
  policyPending: boolean;
  preferredJobId?: string | null;
  onClose: () => void;
  onChangePolicy: (container: ContainerSnapshot, policy: UpdatePolicy) => void;
  onUpdateContainer: (container: ContainerSnapshot) => void;
}

export function ContainerDrawer({
  container,
  hostOnline,
  updating,
  policyPending,
  preferredJobId,
  onClose,
  onChangePolicy,
  onUpdateContainer,
}: ContainerDrawerProps) {
  const [selectedJobId, setSelectedJobId] = useState<string | null>(null);
  const displayContainer = useRetainedValue(container);

  const jobsQuery = useQuery({
    queryKey: queryKeys.jobs({ hostId: container?.hostId, limit: 30, offset: 0 }),
    queryFn: () => api.getJobs({ hostId: container!.hostId, limit: 30, offset: 0 }),
    enabled: Boolean(container),
    staleTime: 10_000,
  });

  const relatedJobs = useMemo(() => {
    if (!container || !jobsQuery.data) return [];
    return jobsQuery.data.jobs.filter((j) => j.containerName === container.name);
  }, [container, jobsQuery.data]);

  const activeJobId = useMemo(() => {
    if (
      selectedJobId &&
      (selectedJobId === preferredJobId || relatedJobs.some((j) => j.id === selectedJobId))
    ) {
      return selectedJobId;
    }
    if (preferredJobId) return preferredJobId;
    return relatedJobs[0]?.id ?? null;
  }, [preferredJobId, relatedJobs, selectedJobId]);

  const jobDetailQuery = useQuery({
    queryKey: queryKeys.job(activeJobId ?? "__none__"),
    queryFn: () => api.getJob(activeJobId!),
    enabled: Boolean(activeJobId),
    staleTime: 5_000,
  });

  const activeJob =
    jobDetailQuery.data?.job ?? relatedJobs.find((j) => j.id === activeJobId) ?? null;

  const activeJobRunning = Boolean(
    activeJob && (activeJob.status === "running" || activeJob.status === "pending"),
  );
  const drawerBusy = Boolean(
    updating || container?.status === "updating" || activeJobRunning,
  );

  return (
    <Drawer
      open={Boolean(container)}
      onOpenChange={(open) => {
        if (!open) {
          setSelectedJobId(null);
          onClose();
        }
      }}
    >
      <DrawerContent
        busy={drawerBusy}
        title={
          displayContainer ? (
            <span className="inline-flex items-center gap-2">
              <span>{displayContainer.name}</span>
              <ContainerStatusBadge status={displayContainer.status} />
            </span>
          ) : (
            "容器详情"
          )
        }
        description={
          displayContainer
            ? displayContainer.tag
              ? `${displayContainer.image}:${displayContainer.tag}`
              : displayContainer.image
            : undefined
        }
        headerExtra={
          displayContainer ? (
            <Button
              variant="primary"
              size="sm"
              disabled={!hostOnline || updating || displayContainer.status === "updating"}
              loading={updating || displayContainer.status === "updating"}
              onClick={() => onUpdateContainer(displayContainer)}
            >
              {!(updating || displayContainer.status === "updating") && (
                <ArrowUp className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              {displayContainer.updateAvailable ? "执行更新" : "强制重建"}
            </Button>
          ) : null
        }
      >
        {displayContainer && (
          <div className="space-y-5">
            {/* 瑞士发丝线元信息卡 */}
            <div className="divide-y divide-border rounded-md border border-border bg-surface-alt/70 text-xs">
              <div className="grid grid-cols-2 divide-x divide-border">
                <div className="p-3">
                  <div className="text-subtle-foreground">所属节点</div>
                  <div className="mt-1 flex items-center gap-1.5 font-medium text-foreground">
                    <Server className="h-3.5 w-3.5 text-subtle-foreground" aria-hidden="true" />
                    <span>{displayContainer.hostName}</span>
                    <span className={hostOnline ? "text-ok" : "text-bad"}>
                      ({hostOnline ? "在线" : "离线"})
                    </span>
                  </div>
                </div>
                <div className="p-3">
                  <div className="text-subtle-foreground">运行状态</div>
                  <div className="mt-1 font-medium text-foreground">
                    {displayContainer.running ? "运行中" : "已停止"}
                  </div>
                </div>
              </div>

              <div className="grid grid-cols-2 divide-x divide-border">
                <div className="p-3">
                  <div className="text-subtle-foreground">Compose 归属</div>
                  <div className="mt-1 flex items-center gap-1.5 font-mono text-foreground">
                    {displayContainer.composeProject ? (
                      <>
                        <Layers className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
                        <span className="truncate">
                          {displayContainer.composeProject}
                          {displayContainer.composeService
                            ? ` / ${displayContainer.composeService}`
                            : ""}
                        </span>
                      </>
                    ) : (
                      <span className="font-sans text-muted-foreground">独立容器</span>
                    )}
                  </div>
                </div>
                <div className="p-3">
                  <div className="text-subtle-foreground">最近检测</div>
                  <div
                    className="mt-1 font-mono tabular-nums text-foreground"
                    title={formatDateTime(displayContainer.lastCheckedAt)}
                  >
                    {formatRelativeTime(displayContainer.lastCheckedAt)}
                  </div>
                </div>
              </div>

              <div className="p-3">
                <div className="text-subtle-foreground">本地镜像摘要 (Digest)</div>
                <div className="mt-1.5 flex items-center justify-between gap-2 rounded border border-border bg-surface px-2.5 py-1.5">
                  <code className="truncate font-mono text-[11px] text-foreground">
                    {displayContainer.currentDigest || "暂无摘要"}
                  </code>
                  {displayContainer.currentDigest && (
                    <CopyButton
                      text={displayContainer.currentDigest}
                      iconOnly
                      label="复制完整镜像摘要"
                      onCopied={() => toast.success("已复制完整摘要")}
                      onFailed={() => toast.error("复制失败")}
                    />
                  )}
                </div>
              </div>
            </div>

            {/* 磁吸更新策略选择 */}
            <div className="space-y-2">
              <h3 className="text-xs font-semibold text-foreground">自动化策略</h3>
              <div className="grid grid-cols-3 gap-2">
                {POLICY_OPTIONS.map((opt) => {
                  const active = displayContainer.policy === opt.value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      disabled={policyPending}
                      onClick={() => {
                        if (!active) onChangePolicy(displayContainer, opt.value);
                      }}
                      className={cn(
                        "relative cursor-pointer rounded-md border p-2.5 text-left transition-colors disabled:opacity-50",
                        active
                          ? "border-primary bg-surface text-foreground"
                          : "border-border bg-surface-alt/40 hover:bg-surface-hover",
                      )}
                    >
                      {active && (
                        <motion.span
                          layoutId={`drawer-policy-${displayContainer.hostId}-${displayContainer.name}`}
                          transition={SPRING_DETENT}
                          className="pointer-events-none absolute inset-0 rounded-md ring-1 ring-primary"
                        />
                      )}
                      <div className="relative z-10 text-xs font-semibold">{opt.label}</div>
                      <div className="relative z-10 mt-0.5 text-[11px] leading-snug text-muted-foreground">
                        {opt.desc}
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>

            {/* 关联任务与实时步骤日志 */}
            <div className="space-y-2.5 border-t border-border pt-4">
              <div className="flex items-center justify-between">
                <h3 className="text-xs font-semibold text-foreground">最近任务步骤流</h3>
                <span className="font-mono text-[11px] tabular-nums text-subtle-foreground">
                  {relatedJobs.length} 条记录
                </span>
              </div>

              {relatedJobs.length > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {relatedJobs.slice(0, 6).map((job) => {
                    const isSelected = job.id === activeJobId;
                    return (
                      <button
                        key={job.id}
                        type="button"
                        onClick={() => setSelectedJobId(job.id)}
                        className={cn(
                          "inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs transition-colors",
                          isSelected
                            ? "border-primary bg-primary text-primary-foreground font-medium"
                            : "border-border bg-surface text-muted-foreground hover:bg-surface-hover hover:text-foreground",
                        )}
                      >
                        <span>{jobKindLabel(job.kind)}</span>
                        <span className="font-mono text-[11px] tabular-nums opacity-80">
                          {formatRelativeTime(job.startedAt)}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}

              {activeJob ? (
                <div className="space-y-2.5 rounded-md border border-border bg-surface-alt/50 p-3">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                    <div className="flex items-center gap-2">
                      <JobStatusBadge status={activeJob.status} />
                      <span className="font-medium text-foreground">
                        {jobKindLabel(activeJob.kind)}
                      </span>
                    </div>
                    <span className="font-mono tabular-nums text-subtle-foreground">
                      耗时 {formatDuration(activeJob.startedAt, activeJob.finishedAt)}
                    </span>
                  </div>

                  {activeJob.summary && (
                    <p className="text-xs text-muted-foreground">{activeJob.summary}</p>
                  )}

                  {(activeJob.fromDigest || activeJob.toDigest) && (
                    <div className="flex flex-wrap items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
                      <span>{shortDigest(activeJob.fromDigest)}</span>
                      <span>→</span>
                      <span className="font-medium text-foreground">
                        {shortDigest(activeJob.toDigest)}
                      </span>
                    </div>
                  )}

                  <JobStepsView
                    steps={activeJob.steps}
                    running={activeJobRunning}
                    emptyText={
                      activeJobRunning
                        ? "等待节点上报执行步骤..."
                        : "该任务未记录细分步骤"
                    }
                  />
                </div>
              ) : (
                <div className="rounded-md border border-dashed border-border px-4 py-8 text-center text-xs text-muted-foreground">
                  {jobsQuery.isPending ? "正在加载任务记录..." : "该容器尚无历史更新或巡检任务"}
                </div>
              )}
            </div>
          </div>
        )}
      </DrawerContent>
    </Drawer>
  );
}
