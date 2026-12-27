import type { HTMLAttributes } from "react";
import { cva, type VariantProps } from "class-variance-authority";
import { RadarPing } from "@/components/ui/motion";
import { cn } from "@/lib/utils";

const badgeVariants = cva(
  "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11.5px] font-medium leading-tight whitespace-nowrap transition-colors",
  {
    variants: {
      tone: {
        neutral: "border-border bg-surface-alt text-muted-foreground",
        ok: "border-ok-border/70 bg-ok-soft text-ok",
        running: "border-running-border/80 bg-running-soft text-running",
        warn: "border-warn-border/80 bg-warn-soft text-warn",
        bad: "border-bad-border/80 bg-bad-soft text-bad",
        primary: "border-border-strong bg-primary-soft text-foreground",
      },
    },
    defaultVariants: {
      tone: "neutral",
    },
  },
);

export interface BadgeProps
  extends HTMLAttributes<HTMLSpanElement>,
    VariantProps<typeof badgeVariants> {
  dot?: boolean;
  radar?: boolean;
}

export function Badge({
  className,
  tone = "neutral",
  dot,
  radar,
  children,
  ...props
}: BadgeProps) {
  const pingTone =
    tone === "ok"
      ? "ok"
      : tone === "running"
        ? "running"
        : tone === "warn"
          ? "warn"
          : "bad";

  return (
    <span className={cn(badgeVariants({ tone }), className)} {...props}>
      {radar ? (
        <RadarPing tone={pingTone} className="h-1.5 w-1.5 [&>span]:h-1.5 [&>span]:w-1.5" />
      ) : (
        dot && (
          <span
            aria-hidden="true"
            className={cn(
              "h-1.5 w-1.5 shrink-0 rounded-full",
              tone === "ok"
                ? "bg-ok-dot"
                : tone === "running"
                  ? "bg-running-dot"
                  : tone === "warn"
                    ? "bg-warn-dot"
                    : tone === "bad"
                      ? "bg-bad-dot"
                      : "bg-current",
            )}
          />
        )
      )}
      {children}
    </span>
  );
}
