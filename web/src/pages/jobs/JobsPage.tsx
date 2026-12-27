import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { AnimatePresence, motion } from "motion/react";
import { Activity, ChevronLeft, ChevronRight, RefreshCw } from "lucide-react";
import { JobStepsView } from "@/components/JobStepsView";
import { JobStatusBadge, jobKindLabel } from "@/components/StatusBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { EmptyState, TableSkeleton } from "@/components/ui/empty-state";
import { Select } from "@/components/ui/input";
import { EASE_SWISS, HairlineShimmer, RadarPing } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import { formatDuration, formatRelativeTime } from "@/lib/utils";
import { JobRow } from "@/pages/jobs/JobRow";
import type { JobKind, JobStatus } from "@/types/api";

const PAGE_SIZE = 25;

export function JobsPage() {
  const [hostId, setHostId] = useState<number | undefined>(undefined);
  const [kindFilter, setKindFilter] = useState<JobKind | "all">("all");
  const [statusFilter, setStatusFilter] = useState<JobStatus | "all">("all");
  const [page, setPage] = useState(0);
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => new Set());

  const hostsQuery = useQuery({
    queryKey: queryKeys.hosts,
    queryFn: api.getHosts,
  });

  const jobsQuery = useQuery({
    queryKey: queryKeys.jobs({ hostId, limit: PAGE_SIZE, offset: page * PAGE_SIZE }),
    queryFn: () => api.getJobs({ hostId, limit: PAGE_SIZE, offset: page * PAGE_SIZE }),
  });

  const jobs = jobsQuery.data?.jobs ?? [];
  const total = jobsQuery.data?.total ?? 0;

  const activeJobs = useMemo(
    () => jobs.filter((j) => j.status === "running" || j.status === "pending"),
    [jobs],
  );

  const filteredJobs = useMemo(
    () =>
      jobs.filter((j) => {
        if (kindFilter !== "all" && j.kind !== kindFilter) return false;
        if (statusFilter !== "all" && j.status !== statusFilter) return false;
        return true;
      }),
    [jobs, kindFilter, statusFilter],
  );

  const totalPages = Math.max(1, Math.ceil(total / PAGE_SIZE));

  const toggleExpand = (id: string) => {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-[20px] font-bold tracking-tight text-foreground">任务与历史</h1>
          <p className="mt-0.5 text-xs text-muted-foreground">
            统一追踪检测、零损更新、自动回滚与节点自更新的结构化步骤流
          </p>
        </div>
        <Button
          variant="outline"
          size="sm"
          disabled={jobsQuery.isFetching}
          onClick={() => jobsQuery.refetch()}
        >
          <motion.span
            animate={jobsQuery.isFetching ? { rotate: 360 } : { rotate: 0 }}
            transition={
              jobsQuery.isFetching
                ? { repeat: Infinity, duration: 0.9, ease: "easeInOut" }
                : { duration: 0.25 }
            }
            className="inline-flex"
          >
            <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
          </motion.span>
          刷新
        </Button>
      </div>

      {/* 正在执行的实时进度流 */}
      <AnimatePresence>
        {activeJobs.length > 0 && (
          <motion.section
            key="active-jobs-stream"
            initial={{ opacity: 0, y: -6 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -6 }}
            transition={{ duration: 0.22, ease: EASE_SWISS }}
            aria-label="运行中任务实时进度"
            className="overflow-hidden rounded-lg border border-running-border bg-surface"
          >
            <HairlineShimmer active />
            <div className="flex items-center justify-between border-b border-border bg-running-soft/50 px-4 py-2.5">
              <div className="flex items-center gap-2 text-xs font-semibold text-running">
                <RadarPing tone="running" />
                <span>正在执行 ({activeJobs.length})</span>
              </div>
              <span className="font-mono text-[11px] text-muted-foreground">
                WebSocket 实时流式推送
              </span>
            </div>

            <div className="divide-y divide-border p-3.5">
              {activeJobs.map((job) => (
                <div key={job.id} className="space-y-2.5 py-2 first:pt-0 last:pb-0">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                    <div className="flex flex-wrap items-center gap-2">
                      <JobStatusBadge status={job.status} />
                      <Badge tone="neutral">{jobKindLabel(job.kind)}</Badge>
                      <span className="font-semibold text-foreground">
                        {job.containerName
                          ? `${job.hostName} / ${job.containerName}`
                          : job.hostName}
                      </span>
                    </div>
                    <div className="flex items-center gap-3 font-mono text-[11px] tabular-nums text-subtle-foreground">
                      <span>已运行 {formatDuration(job.startedAt, job.finishedAt)}</span>
                      <span>开始于 {formatRelativeTime(job.startedAt)}</span>
                    </div>
                  </div>
                  {job.summary && <p className="text-xs text-muted-foreground">{job.summary}</p>}
                  <JobStepsView
                    steps={job.steps}
                    running
                    emptyText="已派发至节点，正在等待步骤日志回传..."
                  />
                </div>
              ))}
            </div>
          </motion.section>
        )}
      </AnimatePresence>

      {/* 筛选工具栏 */}
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <Select
            aria-label="按节点筛选任务"
            value={hostId != null ? String(hostId) : ""}
            onChange={(ev) => {
              setHostId(ev.target.value ? Number(ev.target.value) : undefined);
              setPage(0);
            }}
            className="h-8 text-xs"
          >
            <option value="">全部节点</option>
            {(hostsQuery.data?.hosts ?? []).map((h) => (
              <option key={h.id} value={h.id}>
                {h.name}
              </option>
            ))}
          </Select>

          <Select
            aria-label="按任务类型筛选"
            value={kindFilter}
            onChange={(ev) => setKindFilter(ev.target.value as JobKind | "all")}
            className="h-8 text-xs"
          >
            <option value="all">全部类型</option>
            <option value="update">容器更新</option>
            <option value="detect">镜像巡检</option>
            <option value="rollback">故障回滚</option>
            <option value="self_update">节点自更新</option>
          </Select>

          <Select
            aria-label="按任务状态筛选"
            value={statusFilter}
            onChange={(ev) => setStatusFilter(ev.target.value as JobStatus | "all")}
            className="h-8 text-xs"
          >
            <option value="all">全部状态</option>
            <option value="running">执行中</option>
            <option value="succeeded">成功</option>
            <option value="rolled_back">已回滚</option>
            <option value="failed">失败</option>
            <option value="pending">排队中</option>
          </Select>
        </div>

        <span className="font-mono text-xs tabular-nums text-subtle-foreground">
          共 {total} 条记录
        </span>
      </div>

      {/* 历史任务表 */}
      {jobsQuery.isPending ? (
        <TableSkeleton rows={6} />
      ) : jobsQuery.isError ? (
        <EmptyState
          icon={<Activity className="h-5 w-5" aria-hidden="true" />}
          title="加载任务记录失败"
          description={
            jobsQuery.error instanceof ApiError ? jobsQuery.error.message : "请稍后重试"
          }
        />
      ) : filteredJobs.length === 0 ? (
        <EmptyState
          icon={<Activity className="h-5 w-5" aria-hidden="true" />}
          title="暂无任务记录"
          description="触发镜像巡检、容器更新或节点自更新后，完整执行轨迹会记录在此处。"
        />
      ) : (
        <section className="overflow-hidden rounded-lg border border-border bg-surface">
          <div className="grid grid-cols-[20px_96px_minmax(150px,1.25fr)_minmax(180px,1.6fr)_165px_76px_100px] items-center gap-3 border-b border-border bg-surface-alt px-4 py-2 text-[11.5px] font-medium text-subtle-foreground max-lg:grid-cols-[20px_92px_minmax(0,1fr)_auto]">
            <span />
            <span>状态</span>
            <span>类型 / 目标</span>
            <span className="max-lg:hidden">结果摘要</span>
            <span className="max-lg:hidden">镜像摘要变更</span>
            <span className="max-lg:text-right">耗时</span>
            <span className="text-right max-lg:hidden">时间</span>
          </div>

          <div>
            {filteredJobs.map((job) => (
              <JobRow
                key={job.id}
                job={job}
                expanded={expandedIds.has(job.id)}
                onToggle={() => toggleExpand(job.id)}
              />
            ))}
          </div>

          {total > PAGE_SIZE && (
            <div className="flex items-center justify-between border-t border-border bg-surface-alt/60 px-4 py-2.5 text-xs">
              <span className="font-mono tabular-nums text-subtle-foreground">
                第 {page + 1} / {totalPages} 页
              </span>
              <div className="flex items-center gap-1.5">
                <Button
                  variant="outline"
                  size="xs"
                  disabled={page === 0}
                  onClick={() => setPage((p) => Math.max(0, p - 1))}
                >
                  <ChevronLeft className="h-3.5 w-3.5" aria-hidden="true" />
                  上一页
                </Button>
                <Button
                  variant="outline"
                  size="xs"
                  disabled={page + 1 >= totalPages}
                  onClick={() => setPage((p) => p + 1)}
                >
                  下一页
                  <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              </div>
            </div>
          )}
        </section>
      )}
    </div>
  );
}
