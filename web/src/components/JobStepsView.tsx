import { motion } from "motion/react";
import { EASE_SWISS, RadarPing } from "@/components/ui/motion";
import { cn, formatTimeOnly } from "@/lib/utils";
import type { JobStepLog } from "@/types/api";

function dotTone(level: string): "ok" | "warn" | "bad" | "running" {
  const norm = level.toLowerCase();
  if (norm === "error" || norm === "fatal") return "bad";
  if (norm === "warn" || norm === "warning") return "warn";
  return "ok";
}

function levelBadgeClass(level: string): string {
  const norm = level.toLowerCase();
  if (norm === "error" || norm === "fatal") {
    return "border-bad-border bg-bad-soft text-bad";
  }
  if (norm === "warn" || norm === "warning") {
    return "border-warn-border bg-warn-soft text-warn";
  }
  return "border-border bg-surface text-muted-foreground";
}

function levelText(level: string): string {
  const norm = level.toLowerCase();
  if (norm === "error" || norm === "fatal") return "错误";
  if (norm === "warn" || norm === "warning") return "警告";
  if (norm === "debug") return "调试";
  return "信息";
}

export function JobStepsView({
  steps,
  running = false,
  emptyText = "暂无步骤日志",
}: {
  steps: JobStepLog[];
  running?: boolean;
  emptyText?: string;
}) {
  if (!steps.length) {
    return (
      <div className="flex items-center justify-center gap-2 rounded-md border border-dashed border-border bg-surface-alt/60 px-3 py-5 text-xs text-muted-foreground">
        {running && <RadarPing tone="running" />}
        <span>{emptyText}</span>
      </div>
    );
  }

  return (
    <div className="overflow-hidden rounded-md border border-border bg-surface">
      <div className="divide-y divide-border/70">
        {steps.map((step, idx) => {
          const isLiveTail = running && idx === steps.length - 1;
          const tone = isLiveTail ? "running" : dotTone(step.level);

          return (
            <motion.div
              key={`${step.at}-${step.stage}-${idx}`}
              initial={{ opacity: 0, x: -6 }}
              animate={{ opacity: 1, x: 0 }}
              transition={{ duration: 0.18, ease: EASE_SWISS }}
              className={cn(
                "grid grid-cols-[16px_64px_92px_46px_minmax(0,1fr)] items-start gap-2.5 px-3 py-2 text-xs max-sm:grid-cols-[16px_60px_minmax(0,1fr)]",
                isLiveTail && "bg-accent-soft/40",
              )}
            >
              <span className="mt-1 flex items-center justify-center">
                {isLiveTail ? (
                  <RadarPing tone="running" />
                ) : (
                  <span
                    aria-hidden="true"
                    className={cn(
                      "h-2 w-2 rounded-full",
                      tone === "bad"
                        ? "bg-bad-dot"
                        : tone === "warn"
                          ? "bg-warn-dot"
                          : "bg-ok-dot",
                    )}
                  />
                )}
              </span>

              <span className="font-mono tabular-nums text-subtle-foreground">
                {formatTimeOnly(step.at)}
              </span>

              <span
                className="truncate font-mono text-[11px] font-semibold uppercase tracking-wide text-muted-foreground max-sm:hidden"
                title={step.stage}
              >
                {step.stage}
              </span>

              <span
                className={cn(
                  "inline-flex w-fit items-center justify-center rounded border px-1.5 py-0.5 text-[10px] font-medium leading-none max-sm:hidden",
                  levelBadgeClass(step.level),
                )}
              >
                {levelText(step.level)}
              </span>

              <div className="min-w-0 break-words leading-relaxed text-foreground">
                <span className="mr-1.5 font-mono text-[11px] font-semibold uppercase text-muted-foreground sm:hidden">
                  [{step.stage}]
                </span>
                {step.message}
              </div>
            </motion.div>
          );
        })}
      </div>
    </div>
  );
}
