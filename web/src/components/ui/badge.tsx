import * as React from "react";
import { cn } from "@/lib/utils";

// Status variants map to semantic tokens (--ok/--warn/--running/--bad) so both
// themes render correct pill colors. A small leading dot is added by the
// container page where useful; here we keep a soft-bg + saturated-fg pairing.
const variants = {
  default: "border-transparent bg-primary text-primary-foreground",
  secondary: "border-transparent bg-secondary text-secondary-foreground",
  destructive: "border-transparent bg-bad-soft text-bad",
  outline: "text-foreground border-border",
  success: "border-transparent bg-ok-soft text-ok",
  warning: "border-transparent bg-warn-soft text-warn",
  info: "border-transparent bg-running-soft text-running",
  muted: "border-transparent bg-muted text-muted-foreground",
};

export interface BadgeProps extends React.HTMLAttributes<HTMLDivElement> {
  variant?: keyof typeof variants;
}

export function Badge({ className, variant = "default", ...props }: BadgeProps) {
  return (
    <div
      className={cn(
        "inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-semibold tracking-tight transition-colors",
        variants[variant],
        className,
      )}
      {...props}
    />
  );
}
