import { useEffect, useState, type FormEvent } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Bell, Save, Send, ShieldCheck } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import type { SettingsPayload } from "@/types/api";

export function NotificationsTab({ settings }: { settings: SettingsPayload }) {
  const queryClient = useQueryClient();
  const [enabled, setEnabled] = useState(settings.notifications.enabled);
  const [telegramBotToken, setTelegramBotToken] = useState(
    settings.notifications.telegramBotToken ?? "",
  );
  const [telegramChatId, setTelegramChatId] = useState(
    settings.notifications.telegramChatId ?? "",
  );
  const [barkUrl, setBarkUrl] = useState(settings.notifications.barkUrl ?? "");
  const [webhookUrl, setWebhookUrl] = useState(settings.notifications.webhookUrl ?? "");
  const [webhookSecret, setWebhookSecret] = useState("");

  useEffect(() => {
    setEnabled(settings.notifications.enabled);
    setTelegramBotToken(settings.notifications.telegramBotToken ?? "");
    setTelegramChatId(settings.notifications.telegramChatId ?? "");
    setBarkUrl(settings.notifications.barkUrl ?? "");
    setWebhookUrl(settings.notifications.webhookUrl ?? "");
    setWebhookSecret("");
  }, [settings]);

  const saveMutation = useMutation({
    mutationFn: (payload: SettingsPayload) => api.saveSettings(payload),
    onSuccess: (updated) => {
      queryClient.setQueryData(queryKeys.settings, updated);
      toast.success("通知渠道配置已保存");
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "保存通知配置失败");
    },
  });

  const testMutation = useMutation({
    mutationFn: () => api.testNotifications(),
    onSuccess: (res) => {
      if (res.ok) {
        toast.success(res.message || "已发送测试通知，请检查接收端");
      } else {
        toast.error(res.message || "测试推送未成功");
      }
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "测试推送失败");
    },
  });

  const handleSubmit = (ev: FormEvent) => {
    ev.preventDefault();
    saveMutation.mutate({
      ...settings,
      notifications: {
        enabled,
        telegramBotToken: telegramBotToken.trim() || null,
        telegramChatId: telegramChatId.trim() || null,
        barkUrl: barkUrl.trim() || null,
        webhookUrl: webhookUrl.trim() || null,
        ...(webhookSecret.trim() ? { webhookSecret: webhookSecret.trim() } : {}),
        webhookSecretConfigured: settings.notifications.webhookSecretConfigured,
      },
    });
  };

  return (
    <form onSubmit={handleSubmit} className="space-y-4">
      <section className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-surface p-4">
        <div className="flex items-start gap-2.5">
          <Bell className="mt-0.5 h-4 w-4 text-primary" aria-hidden="true" />
          <div>
            <h2 className="text-sm font-semibold text-foreground">启用事件通知推送</h2>
            <p className="text-xs text-muted-foreground">
              发现可更新镜像、容器更新完成或触发故障回滚时，自动推送摘要到已配置渠道。
            </p>
          </div>
        </div>
        <Switch aria-label="启用通知推送" checked={enabled} onCheckedChange={setEnabled} />
      </section>

      <div className="grid gap-4 lg:grid-cols-2">
        {/* Telegram */}
        <section className="space-y-3 rounded-lg border border-border bg-surface p-4">
          <h3 className="text-sm font-semibold text-foreground">Telegram Bot</h3>
          <div className="space-y-1.5">
            <label htmlFor="tg-token" className="block text-xs font-medium text-foreground">
              Bot Token
            </label>
            <Input
              id="tg-token"
              type="password"
              value={telegramBotToken}
              onChange={(ev) => setTelegramBotToken(ev.target.value)}
              placeholder="123456:ABC-DEF..."
              className="font-mono text-xs"
            />
          </div>
          <div className="space-y-1.5">
            <label htmlFor="tg-chat" className="block text-xs font-medium text-foreground">
              Chat ID
            </label>
            <Input
              id="tg-chat"
              value={telegramChatId}
              onChange={(ev) => setTelegramChatId(ev.target.value)}
              placeholder="个人或群组 Chat ID（例如 -1001234567890）"
              className="font-mono text-xs"
            />
          </div>
        </section>

        {/* Bark & Webhook */}
        <section className="space-y-3 rounded-lg border border-border bg-surface p-4">
          <h3 className="text-sm font-semibold text-foreground">Bark 与自定义 Webhook</h3>
          <div className="space-y-1.5">
            <label htmlFor="bark-url" className="block text-xs font-medium text-foreground">
              Bark 推送地址
            </label>
            <Input
              id="bark-url"
              type="url"
              value={barkUrl}
              onChange={(ev) => setBarkUrl(ev.target.value)}
              placeholder="https://api.day.app/<device_key>"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <label htmlFor="webhook-url" className="block text-xs font-medium text-foreground">
                Webhook URL
              </label>
              {settings.notifications.webhookSecretConfigured && (
                <Badge tone="ok" className="text-[10px]">
                  <ShieldCheck className="h-3 w-3" aria-hidden="true" />
                  已配置签名密钥
                </Badge>
              )}
            </div>
            <Input
              id="webhook-url"
              type="url"
              value={webhookUrl}
              onChange={(ev) => setWebhookUrl(ev.target.value)}
              placeholder="https://hooks.example.com/refit"
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-1.5">
            <label htmlFor="webhook-secret" className="block text-xs font-medium text-foreground">
              Webhook 签名密钥（可选）
            </label>
            <Input
              id="webhook-secret"
              type="password"
              value={webhookSecret}
              onChange={(ev) => setWebhookSecret(ev.target.value)}
              placeholder={
                settings.notifications.webhookSecretConfigured
                  ? "已配置，留空保持不变；输入新值可覆盖"
                  : "用于生成 HMAC 请求签名（可选）"
              }
              className="font-mono text-xs"
            />
          </div>
        </section>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <Button
          type="button"
          variant="outline"
          loading={testMutation.isPending}
          onClick={() => testMutation.mutate()}
        >
          {!testMutation.isPending && <Send className="h-3.5 w-3.5" aria-hidden="true" />}
          发送测试推送
        </Button>

        <Button type="submit" variant="primary" loading={saveMutation.isPending}>
          {!saveMutation.isPending && <Save className="h-3.5 w-3.5" aria-hidden="true" />}
          保存通知配置
        </Button>
      </div>
    </form>
  );
}
