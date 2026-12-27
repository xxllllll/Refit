import { useEffect, useRef, useState, type ReactNode } from "react";
import { animate, AnimatePresence, motion, useReducedMotion, type Transition } from "motion/react";
import { Check, Copy } from "lucide-react";
import { cn, copyToClipboard } from "@/lib/utils";

/** 瑞士机械磁吸弹簧：用于导航游标、策略滑块、Tab 指示线与胶囊导轨 */
export const SPRING_DETENT: Transition = {
  type: "spring",
  stiffness: 460,
  damping: 36,
  mass: 0.72,
};

/** 浮层精密弹簧：用于右侧抽屉与弹窗进退场 */
export const SPRING_OVERLAY: Transition = {
  type: "spring",
  stiffness: 380,
  damping: 34,
  mass: 0.85,
};

/** 轻快卡扣弹簧：用于图标形变（Copy -> Check）与微小状态弹跳 */
export const SPRING_SNAP: Transition = {
  type: "spring",
  stiffness: 520,
  damping: 30,
};

/** 瑞士精密缓动曲线 */
export const EASE_SWISS = [0.22, 1, 0.36, 1] as const;

/** 路由页面入场容器（仅作用于 opacity 与 translateY，零重排） */
export function PageTransition({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <motion.div
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.22, ease: EASE_SWISS }}
      className={className}
    >
      {children}
    </motion.div>
  );
}

/** 交错入场列表容器（staggerChildren: 0.035） */
export function StaggerContainer({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <motion.div
      initial="hidden"
      animate="visible"
      variants={{
        hidden: {},
        visible: {
          transition: {
            staggerChildren: 0.035,
          },
        },
      }}
      className={className}
    >
      {children}
    </motion.div>
  );
}

/** 交错入场子项 */
export function StaggerItem({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <motion.div
      variants={{
        hidden: { opacity: 0, y: 6 },
        visible: {
          opacity: 1,
          y: 0,
          transition: { duration: 0.22, ease: EASE_SWISS },
        },
      }}
      className={className}
    >
      {children}
    </motion.div>
  );
}

/**
 * 保留最近一次非空值，供抽屉/弹窗退场动画期间渲染，避免关闭瞬间硬切或标题闪空。
 */
export function useRetainedValue<T>(value: T | null): T | null {
  const [retained, setRetained] = useState<T | null>(value);
  useEffect(() => {
    if (value !== null) {
      setRetained(value);
    }
  }, [value]);
  return value ?? retained;
}

/**
 * 机械滚轮数值组件：数值变更时以平滑缓动过渡整数跳变，严格保持 tabular-nums 零抖动。
 * 遵循 prefers-reduced-motion：开启减少动态时立即跳至终值。
 */
export function AnimatedNumber({
  value,
  className,
}: {
  value: number;
  className?: string;
}) {
  const prefersReducedMotion = useReducedMotion();
  const [display, setDisplay] = useState(value);
  const prevRef = useRef(value);

  useEffect(() => {
    const from = prevRef.current;
    prevRef.current = value;
    if (from === value) return;

    if (prefersReducedMotion) {
      setDisplay(value);
      return;
    }

    const controls = animate(from, value, {
      duration: 0.38,
      ease: EASE_SWISS,
      onUpdate: (latest) => setDisplay(Math.round(latest)),
    });

    return () => controls.stop();
  }, [value, prefersReducedMotion]);

  return <span className={cn("font-mono tabular-nums", className)}>{display}</span>;
}

/**
 * 发丝级钴蓝流光进度条（2px）：用于巡检中、更新中或执行中区块顶缘。
 */
export function HairlineShimmer({
  active,
  className,
}: {
  active: boolean;
  className?: string;
}) {
  return (
    <AnimatePresence>
      {active && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.18 }}
          aria-hidden="true"
          className={cn(
            "pointer-events-none relative h-[2px] w-full overflow-hidden bg-accent-soft",
            className,
          )}
        >
          <div className="swiss-shimmer-runner h-full w-2/5 bg-gradient-to-r from-transparent via-accent to-transparent" />
        </motion.div>
      )}
    </AnimatePresence>
  );
}

/**
 * 精密呼吸涟漪环（Radar Ping）：用于在线实时连接、进行中任务或活跃日志步骤。
 */
export function RadarPing({
  tone = "ok",
  active = true,
  className,
}: {
  tone?: "ok" | "running" | "warn" | "bad";
  active?: boolean;
  className?: string;
}) {
  const colorClass =
    tone === "ok"
      ? "bg-ok-dot"
      : tone === "running"
        ? "bg-running-dot"
        : tone === "warn"
          ? "bg-warn-dot"
          : "bg-bad-dot";

  return (
    <span className={cn("relative inline-flex h-2 w-2 shrink-0", className)} aria-hidden="true">
      {active && (
        <span
          className={cn(
            "radar-ping-ring absolute inset-0 rounded-full opacity-70",
            colorClass,
          )}
        />
      )}
      <span className={cn("relative inline-flex h-2 w-2 rounded-full", colorClass)} />
    </span>
  );
}

/**
 * 图标弹簧形变复制按钮（Copy -> Check）。
 */
export function CopyButton({
  text,
  label,
  copiedLabel = "已复制",
  iconOnly = false,
  onCopied,
  onFailed,
  className,
}: {
  text: string;
  label?: string;
  copiedLabel?: string;
  iconOnly?: boolean;
  onCopied?: () => void;
  onFailed?: () => void;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);

  const handleClick = async () => {
    const ok = await copyToClipboard(text);
    if (ok) {
      setCopied(true);
      onCopied?.();
      window.setTimeout(() => setCopied(false), 1800);
    } else {
      onFailed?.();
    }
  };

  return (
    <motion.button
      type="button"
      whileTap={{ scale: 0.96 }}
      transition={{ duration: 0.08 }}
      onClick={handleClick}
      aria-label={copied ? copiedLabel : label || "复制"}
      className={cn(
        "inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-md border border-border-strong bg-surface text-xs font-medium text-foreground transition-colors hover:bg-surface-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
        iconOnly ? "h-7 w-7 p-0 border-transparent bg-transparent hover:border-border" : "h-7 px-2.5",
        className,
      )}
    >
      <AnimatePresence mode="wait" initial={false}>
        {copied ? (
          <motion.span
            key="check"
            initial={{ scale: 0.5, opacity: 0, rotate: -15 }}
            animate={{ scale: 1, opacity: 1, rotate: 0 }}
            exit={{ scale: 0.5, opacity: 0 }}
            transition={SPRING_SNAP}
            className="inline-flex items-center text-ok"
          >
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
          </motion.span>
        ) : (
          <motion.span
            key="copy"
            initial={{ scale: 0.8, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            exit={{ scale: 0.6, opacity: 0 }}
            transition={{ duration: 0.12 }}
            className="inline-flex items-center text-muted-foreground"
          >
            <Copy className="h-3.5 w-3.5" aria-hidden="true" />
          </motion.span>
        )}
      </AnimatePresence>
      {!iconOnly && <span>{copied ? copiedLabel : label || "复制"}</span>}
    </motion.button>
  );
}
