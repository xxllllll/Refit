import { useEffect, useState, type FormEvent } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Clock, Moon, Plus, Save, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import { cn } from "@/lib/utils";
import type { MaintenanceWindow, SettingsPayload } from "@/types/api";

const WEEKDAYS = [
  { value: 1, label: "一" },
  { value: 2, label: "二" },
  { value: 3, label: "三" },
  { value: 4, label: "四" },
  { value: 5, label: "五" },
  { value: 6, label: "六" },
  { value: 0, label: "日" },
];

function formatPollHint(secs: number): string {
  if (!Number.isFinite(secs) || secs <= 0) return "请输入大于 0 的秒数";
  if (secs < 60) return `每 ${secs} 秒巡检一次`;
  if (secs < 3600) return `约每 ${Math.round((secs / 60) * 10) / 10} 分钟巡检一次`;
  return `约每 ${Math.round((secs / 3600) * 10) / 10} 小时巡检一次`;
}

function isOvernightWindow(start: string, end: string): boolean {
  return Boolean(start && end && start > end);
}

export function ScheduleTab({ settings }: { settings: SettingsPayload }) {
  const queryClient = useQueryClient();
  const [scheduleCron, setScheduleCron] = useState(settings.scheduleCron ?? "");
  const [pollIntervalSecs, setPollIntervalSecs] = useState(settings.pollIntervalSecs);
  const [healthCheckEnabled, setHealthCheckEnabled] = useState(settings.healthCheckEnabled);
  const [healthTimeoutSecs, setHealthTimeoutSecs] = useState(settings.healthTimeoutSecs);
  const [cleanupOldImages, setCleanupOldImages] = useState(settings.cleanupOldImages);
  const [windows, setWindows] = useState<MaintenanceWindow[]>(settings.maintenanceWindows);

  useEffect(() => {
    setScheduleCron(settings.scheduleCron ?? "");
    setPollIntervalSecs(settings.pollIntervalSecs);
    setHealthCheckEnabled(settings.healthCheckEnabled);
    setHealthTimeoutSecs(settings.healthTimeoutSecs);
    setCleanupOldImages(settings.cleanupOldImages);
    setWindows(settings.maintenanceWindows);
  }, [settings]);

  const saveMutation = useMutation({
    mutationFn: (payload: SettingsPayload) => api.saveSettings(payload),
    onSuccess: (updated) => {
      queryClient.setQueryData(queryKeys.settings, updated);
      toast.success("调度与维护窗口配置已保存");
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "保存设置失败");
    },
  });

  const handleAddWindow = () => {
    setWindows((prev) => [
      ...prev,
      { days: [0, 1, 2, 3, 4, 5, 6], start: "02:00", end: "05:00" },
    ]);
  };

  const handleToggleDay = (idx: number, day: number) => {
    setWindows((prev) =>
      prev.map((win, i) => {
        if (i !== idx) return win;
        const exists = win.days.includes(day);
        const days = exists
          ? win.days.filter((d) => d !== day)
          : [...win.days, day].sort((a, b) => a - b);
        return { ...win, days };
      }),
    );
  };

  const handleTimeChange = (idx: number, field: "start" | "end", value: string) => {
    setWindows((prev) =>
      prev.map((win, i) => (i === idx ? { ...win, [field]: value } : win)),
    );
  };

  const handleRemoveWindow = (idx: number) => {
    setWindows((prev) => prev.filter((_, i) => i !== idx));
  };

  const handleSubmit = (ev: FormEvent) => {
    ev.preventDefault();
    if (pollIntervalSecs < 30) {
      toast.error("轮询间隔建议不少于 30 秒");
      return;
    }
    if (healthCheckEnabled && healthTimeoutSecs < 5) {
      toast.error("健康检查超时时间需不少于 5 秒");
      return;
    }
    for (let i = 0; i < windows.length; i++) {
      if (windows[i].days.length === 0) {
        toast.error(`第 ${i + 1} 条维护窗口至少需要选择一天`);
        return;
      }
      if (!windows[i].start || !windows[i].end) {
        toast.error(`第 ${i + 1} 条维护窗口起止时间不能为空`);
        return;
      }
      if (windows[i].start === windows[i].end) {
        toast.error(`第 ${i + 1} 条维护窗口的开始与结束时间不能相同`);
        return;
      }
    }

    saveMutation.mutate({
      ...settings,
      scheduleCron: scheduleCron.trim() || null,
      pollIntervalSecs: Number(pollIntervalSecs),
      healthCheckEnabled,
      healthTimeoutSecs: Number(healthTimeoutSecs),
      cleanupOldImages,
      maintenanceWindows: windows,
    });
  };

  return (
    <form onSubmit={handleSubmit} className="space-y-5">
      {/* 巡检调度 */}
      <section className="rounded-lg border border-border bg-surface p-4">
        <h2 className="text-sm font-semibold text-foreground">定时巡检策略</h2>
        <p className="mt-0.5 text-xs text-muted-foreground">
          支持标准 Cron 表达式或固定秒级轮询；若填写了 Cron 表达式，将优先按 Cron 调度。
        </p>

        <div className="mt-4 grid gap-4 sm:grid-cols-2">
          <div className="space-y-1.5">
            <label htmlFor="schedule-cron" className="block text-xs font-medium text-foreground">
              Cron 表达式（可选）
            </label>
            <Input
              id="schedule-cron"
              value={scheduleCron}
              onChange={(ev) => setScheduleCron(ev.target.value)}
              placeholder="例如：0 */6 * * *（留空使用轮询间隔）"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1.5">
            <label htmlFor="poll-interval" className="block text-xs font-medium text-foreground">
              轮询间隔（秒）
            </label>
            <Input
              id="poll-interval"
              type="number"
              min={30}
              step={30}
              value={pollIntervalSecs}
              onChange={(ev) => setPollIntervalSecs(Number(ev.target.value))}
              className="font-mono tabular-nums"
            />
            <p className="text-[11px] text-muted-foreground">{formatPollHint(pollIntervalSecs)}</p>
          </div>
        </div>
      </section>

      {/* 更新安全与清理 */}
      <section className="rounded-lg border border-border bg-surface p-4">
        <h2 className="text-sm font-semibold text-foreground">健康检查与镜像清理</h2>
        <div className="mt-4 space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <div className="text-xs font-medium text-foreground">启用零损健康检查与自动回滚</div>
              <p className="text-[11px] text-muted-foreground">
                更新容器时保留旧容器直至新容器通过健康检查，超时或异常将自动回滚恢复旧容器。
              </p>
            </div>
            <Switch
              aria-label="启用健康检查"
              checked={healthCheckEnabled}
              onCheckedChange={setHealthCheckEnabled}
            />
          </div>

          {healthCheckEnabled && (
            <div className="max-w-xs space-y-1.5 border-l-2 border-border pl-3">
              <label htmlFor="health-timeout" className="block text-xs font-medium text-foreground">
                健康检查超时（秒）
              </label>
              <Input
                id="health-timeout"
                type="number"
                min={5}
                max={600}
                value={healthTimeoutSecs}
                onChange={(ev) => setHealthTimeoutSecs(Number(ev.target.value))}
                className="font-mono tabular-nums"
              />
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-4">
            <div>
              <div className="text-xs font-medium text-foreground">更新成功后自动清理旧镜像</div>
              <p className="text-[11px] text-muted-foreground">
                确认新容器稳定运行后移除被替换的悬空旧镜像，节省宿主机磁盘空间。
              </p>
            </div>
            <Switch
              aria-label="自动清理旧镜像"
              checked={cleanupOldImages}
              onCheckedChange={setCleanupOldImages}
            />
          </div>
        </div>
      </section>

      {/* 维护窗口（支持跨午夜） */}
      <section className="rounded-lg border border-border bg-surface p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">自动更新维护窗口</h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              仅在窗口内允许执行「自动更新」策略容器；留空表示全天候允许。支持跨午夜时段（如 23:00 → 05:00）。
            </p>
          </div>
          <Button type="button" variant="outline" size="xs" onClick={handleAddWindow}>
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            添加维护窗口
          </Button>
        </div>

        {windows.length === 0 ? (
          <div className="mt-3 rounded-md border border-dashed border-border px-4 py-5 text-center text-xs text-muted-foreground">
            未设置维护窗口，所有「自动更新」容器在巡检到新镜像后将立即执行更新。
          </div>
        ) : (
          <div className="mt-3 space-y-2.5">
            {windows.map((win, idx) => {
              const overnight = isOvernightWindow(win.start, win.end);
              return (
                <div
                  key={idx}
                  className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-border bg-surface-alt p-3"
                >
                  <div className="flex flex-wrap items-center gap-3">
                    <div className="flex items-center gap-1" role="group" aria-label="选择星期">
                      {WEEKDAYS.map((d) => {
                        const selected = win.days.includes(d.value);
                        return (
                          <button
                            key={d.value}
                            type="button"
                            onClick={() => handleToggleDay(idx, d.value)}
                            className={cn(
                              "flex h-7 w-7 cursor-pointer items-center justify-center rounded border text-xs font-medium transition-colors",
                              selected
                                ? "border-primary bg-primary text-primary-foreground"
                                : "border-border bg-surface text-muted-foreground hover:text-foreground",
                            )}
                          >
                            {d.label}
                          </button>
                        );
                      })}
                    </div>

                    <div className="flex items-center gap-1.5">
                      <Clock className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
                      <Input
                        type="time"
                        aria-label="窗口开始时间"
                        value={win.start}
                        onChange={(ev) => handleTimeChange(idx, "start", ev.target.value)}
                        className="h-8 w-28 font-mono text-xs tabular-nums"
                      />
                      <span className="text-xs text-muted-foreground">至</span>
                      <Input
                        type="time"
                        aria-label="窗口结束时间"
                        value={win.end}
                        onChange={(ev) => handleTimeChange(idx, "end", ev.target.value)}
                        className="h-8 w-28 font-mono text-xs tabular-nums"
                      />
                    </div>

                    {overnight && (
                      <Badge tone="running" className="text-[11px]">
                        <Moon className="h-3 w-3" aria-hidden="true" />
                        跨午夜至次日
                      </Badge>
                    )}
                  </div>

                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label="删除该维护窗口"
                    onClick={() => handleRemoveWindow(idx)}
                    className="h-7 w-7 text-muted-foreground hover:bg-bad-soft hover:text-bad"
                  >
                    <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                  </Button>
                </div>
              );
            })}
          </div>
        )}
      </section>

      <div className="flex justify-end">
        <Button type="submit" variant="primary" loading={saveMutation.isPending}>
          {!saveMutation.isPending && <Save className="h-3.5 w-3.5" aria-hidden="true" />}
          保存调度配置
        </Button>
      </div>
    </form>
  );
}
