import { cn } from "@/lib/utils";

export function BrandMark({ className }: { className?: string }) {
  return (
    <img
      src="/brand-icon.png"
      alt=""
      aria-hidden="true"
      width={28}
      height={28}
      decoding="async"
      className={cn(
        "h-7 w-7 shrink-0 rounded-[22.5%] object-cover shadow-[0_1px_3px_rgba(15,23,42,0.12)] ring-1 ring-black/[0.08] dark:ring-white/15",
        className,
      )}
    />
  );
}

export function BrandWordmark({ subtitle = "容器控制平面" }: { subtitle?: string }) {
  return (
    <div className="flex items-center gap-2.5">
      <BrandMark />
      <div className="leading-none">
        <div className="text-[15px] font-bold tracking-tight text-foreground">
          Refit
        </div>
        {subtitle && (
          <p className="mt-1 font-mono text-[10.5px] text-subtle-foreground">
            {subtitle}
          </p>
        )}
      </div>
    </div>
  );
}
