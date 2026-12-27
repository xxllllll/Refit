import { useQuery } from "@tanstack/react-query";
import { AnimatePresence, motion } from "motion/react";
import { ChevronRight } from "lucide-react";
import { JobStepsView } from "@/components/JobStepsView";
import { JobStatusBadge, jobKindLabel } from "@/components/StatusBadge";
import { Badge } from "@/components/ui/badge";
import { EASE_SWISS, SPRING_SNAP } from "@/components/ui/motion";
import { api } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import {
  formatDateTime,
  formatDuration,
  formatRelativeTime,
  shortDigest,
} from "@/lib/utils";
import type { JobRecord } from "@/types/api";

interface JobRowProps {
  job: JobRecord;
  expanded: boolean;
  onToggle: () => void;
}

export function JobRow({ job, expanded, onToggle }: JobRowProps) {
  const detailQuery = useQuery({
    queryKey: queryKeys.job(job.id),
    queryFn: () => api.getJob(job.id),
    enabled: expanded,
    staleTime: 5_000,
  });

  const detail = detailQuery.data?.job ?? job;
  const steps = detail.steps.length >= job.steps.length ? detail.steps : job.steps;
  const isRunning = detail.status === "running" || detail.status === "pending";

  return (
    <div className="border-b border-border last:border-b-0">
      <button
        type="button"
        onClick={onToggle}
        aria-expanded={expanded}
        className="group relative grid w-full cursor-pointer grid-cols-[20px_96px_minmax(150px,1.25fr)_minmax(180px,1.6fr)_165px_76px_100px] items-center gap-3 px-4 py-2.5 text-left text-xs transition-colors duration-150 hover:bg-surface-hover max-lg:grid-cols-[20px_92px_minmax(0,1fr)_auto]"
      >
        <span
          aria-hidden="true"
          className="pointer-events-none absolute bottom-1 left-0 top-1 w-[2px] origin-center scale-y-0 rounded-r-full bg-primary opacity-0 transition-all duration-150 group-hover:scale-y-100 group-hover:opacity-100"
        />

        <motion.span
          animate={{ rotate: expanded ? 90 : 0 }}
          transition={SPRING_SNAP}
          className="inline-flex items-center justify-center text-subtle-foreground"
        >
          <ChevronRight className="h-4 w-4" aria-hidden="true" />
        </motion.span>

        <div>
          <JobStatusBadge status={job.status} />
        </div>

        <div className="min-w-0">
          <div className="flex items-center gap-1.5">
            <Badge tone="neutral" className="px-1.5 py-0 text-[11px]">
              {jobKindLabel(job.kind)}
            </Badge>
            <span className="truncate font-semibold text-foreground">
              {job.containerName || job.hostName}
            </span>
          </div>
          <div className="mt-0.5 truncate font-mono text-[11px] text-subtle-foreground">
            {job.hostName} · {job.id}
          </div>
        </div>

        <div className="min-w-0 truncate text-muted-foreground max-lg:hidden" title={job.summary}>
          {job.summary || "—"}
        </div>

        <div className="font-mono text-[11.5px] tabular-nums text-subtle-foreground max-lg:hidden">
          {job.fromDigest || job.toDigest ? (
            <span title={`${job.fromDigest ?? "无"} -> ${job.toDigest ?? "无"}`}>
              {shortDigest(job.fromDigest)} →{" "}
              <span className="font-medium text-foreground">{shortDigest(job.toDigest)}</span>
            </span>
          ) : (
            "—"
          )}
        </div>

        <div className="font-mono tabular-nums text-muted-foreground max-lg:text-right">
          {formatDuration(job.startedAt, job.finishedAt)}
        </div>

        <div
          className="text-right font-mono tabular-nums text-subtle-foreground max-lg:hidden"
          title={formatDateTime(job.startedAt)}
        >
          {formatRelativeTime(job.startedAt)}
        </div>
      </button>

      <AnimatePresence initial={false}>
        {expanded && (
          <motion.div
            key={`steps-${job.id}`}
            initial={{ opacity: 0, y: -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={{ duration: 0.18, ease: EASE_SWISS }}
            className="border-t border-border bg-surface-alt/75 px-4 py-3.5"
          >
            <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                <span>
                  任务 ID：<code className="font-mono text-foreground">{detail.id}</code>
                </span>
                <span>
                  开始：
                  <span className="font-mono tabular-nums text-foreground">
                    {formatDateTime(detail.startedAt)}
                  </span>
                </span>
                {detail.finishedAt && (
                  <span>
                    结束：
                    <span className="font-mono tabular-nums text-foreground">
                      {formatDateTime(detail.finishedAt)}
                    </span>
                  </span>
                )}
              </div>
              {(detail.fromDigest || detail.toDigest) && (
                <div className="font-mono text-[11px] lg:hidden">
                  {shortDigest(detail.fromDigest)} → {shortDigest(detail.toDigest)}
                </div>
              )}
            </div>

            {detail.summary && (
              <p className="mb-2.5 text-xs text-foreground/90 lg:hidden">{detail.summary}</p>
            )}

            <JobStepsView
              steps={steps}
              running={isRunning}
              emptyText={
                detailQuery.isPending
                  ? "正在加载步骤日志..."
                  : isRunning
                    ? "等待节点上报执行步骤..."
                    : "该任务未记录细分步骤日志"
              }
            />
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
