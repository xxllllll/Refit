import { useState, type FormEvent } from "react";
import { useMutation } from "@tanstack/react-query";
import { KeyRound, ShieldCheck } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { api, ApiError } from "@/lib/api";
import { useAuth } from "@/lib/auth";

export function SecurityTab() {
  const { authMode } = useAuth();
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");

  const mutation = useMutation({
    mutationFn: () => api.changePassword(currentPassword, newPassword),
    onSuccess: () => {
      toast.success("管理员口令已修改");
      setCurrentPassword("");
      setNewPassword("");
      setConfirmPassword("");
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "修改口令失败");
    },
  });

  const handleSubmit = (ev: FormEvent) => {
    ev.preventDefault();
    if (!currentPassword) {
      toast.error("请输入当前口令");
      return;
    }
    if (newPassword.length < 8) {
      toast.error("新口令长度至少需要 8 位");
      return;
    }
    if (newPassword !== confirmPassword) {
      toast.error("两次输入的新口令不一致");
      return;
    }
    mutation.mutate();
  };

  return (
    <div className="space-y-4">
      <section className="rounded-lg border border-border bg-surface p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-foreground">当前认证模式</h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {authMode === "forward_auth"
                ? "当前已启用反向代理前置鉴权（Forward Auth），控制台免密放行由外部网关保障访问控制。"
                : "当前采用单管理员口令认证，口令通过 Argon2 哈希存储，会话使用 HttpOnly Cookie。"}
            </p>
          </div>
          <Badge tone={authMode === "forward_auth" ? "ok" : "primary"}>
            <ShieldCheck className="h-3 w-3" aria-hidden="true" />
            {authMode === "forward_auth" ? "前置鉴权模式" : "单口令认证模式"}
          </Badge>
        </div>
      </section>

      {authMode !== "forward_auth" && (
        <form
          onSubmit={handleSubmit}
          className="max-w-md space-y-4 rounded-lg border border-border bg-surface p-4"
        >
          <div>
            <h3 className="text-sm font-semibold text-foreground">修改管理员口令</h3>
            <p className="mt-0.5 text-xs text-muted-foreground">
              建议使用 12 位以上字母、数字与符号组合的强口令。
            </p>
          </div>

          <div className="space-y-3">
            <div className="space-y-1.5">
              <label htmlFor="cur-pwd" className="block text-xs font-medium text-foreground">
                当前口令
              </label>
              <Input
                id="cur-pwd"
                type="password"
                autoComplete="current-password"
                value={currentPassword}
                onChange={(ev) => setCurrentPassword(ev.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <label htmlFor="new-pwd" className="block text-xs font-medium text-foreground">
                新口令
              </label>
              <Input
                id="new-pwd"
                type="password"
                autoComplete="new-password"
                value={newPassword}
                onChange={(ev) => setNewPassword(ev.target.value)}
                placeholder="至少 8 位字符"
              />
            </div>

            <div className="space-y-1.5">
              <label htmlFor="confirm-pwd" className="block text-xs font-medium text-foreground">
                确认新口令
              </label>
              <Input
                id="confirm-pwd"
                type="password"
                autoComplete="new-password"
                value={confirmPassword}
                onChange={(ev) => setConfirmPassword(ev.target.value)}
              />
            </div>
          </div>

          <Button type="submit" variant="primary" loading={mutation.isPending}>
            {!mutation.isPending && <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />}
            更新口令
          </Button>
        </form>
      )}
    </div>
  );
}
