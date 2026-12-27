import { useState, type FormEvent } from "react";
import { Navigate, useLocation, useNavigate } from "react-router-dom";
import { AnimatePresence, motion } from "motion/react";
import { Eye, EyeOff, KeyRound, Loader2, RefreshCw, ShieldAlert } from "lucide-react";
import { BrandWordmark } from "@/components/Brand";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { EASE_SWISS, SPRING_SNAP } from "@/components/ui/motion";
import { ApiError } from "@/lib/api";
import { useAuth } from "@/lib/auth";

export function LoginPage() {
  const { loading, authenticated, authMode, login, refreshAuth } = useAuth();
  const navigate = useNavigate();
  const location = useLocation();
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [retrying, setRetrying] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const from =
    (location.state as { from?: { pathname?: string; search?: string } } | null)?.from;
  const redirectTo = from?.pathname ? `${from.pathname}${from.search ?? ""}` : "/";

  if (loading) {
    return (
      <div className="flex min-h-dvh items-center justify-center bg-background">
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
          正在校验会话状态...
        </div>
      </div>
    );
  }

  // 已通过口令或前置鉴权验证时自动进入控制台
  if (authenticated) {
    return <Navigate to={redirectTo} replace />;
  }

  const handleRetryForwardAuth = async () => {
    setRetrying(true);
    try {
      await refreshAuth();
    } finally {
      setRetrying(false);
    }
  };

  const handleSubmit = async (ev: FormEvent) => {
    ev.preventDefault();
    if (!password.trim()) {
      setError("请输入管理口令");
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await login(password);
      navigate(redirectTo, { replace: true });
    } catch (err) {
      if (err instanceof ApiError) {
        setError(err.status === 401 ? "口令不正确，请重试" : err.message);
      } else {
        setError("登录失败，请检查服务是否在线");
      }
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="swiss-grid-bg relative flex min-h-dvh items-center justify-center bg-surface-alt px-4 py-10">
      <motion.div
        initial={{ opacity: 0, y: 12, scale: 0.99 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        transition={{ duration: 0.28, ease: EASE_SWISS }}
        className="w-full max-w-[380px] overflow-hidden rounded-lg border border-border bg-surface shadow-float"
      >
        <div className="border-b border-border bg-surface-alt/70 px-6 py-5">
          <BrandWordmark subtitle="容器整修与镜像更新控制平面" />
        </div>

        <div className="p-6">
          {authMode === "forward_auth" ? (
            <div className="space-y-4">
              <div
                role="alert"
                className="flex items-start gap-2.5 rounded-md border border-warn-border bg-warn-soft p-3 text-xs text-foreground"
              >
                <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" aria-hidden="true" />
                <div className="space-y-1">
                  <p className="font-semibold text-foreground">未检测到前置鉴权身份头</p>
                  <p className="leading-relaxed text-muted-foreground">
                    当前服务运行在反向代理前置鉴权（Forward Auth）模式，无法使用本地口令登录。请通过已配置认证头的反向代理地址访问，或检查网关转发配置后重试。
                  </p>
                </div>
              </div>

              <Button
                type="button"
                variant="primary"
                className="w-full"
                loading={retrying}
                onClick={handleRetryForwardAuth}
              >
                {!retrying && <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />}
                {retrying ? "正在重新检测..." : "重新检测鉴权状态"}
              </Button>
            </div>
          ) : (
            <>
              <form onSubmit={handleSubmit} className="space-y-4">
                <div className="space-y-1.5">
                  <label htmlFor="refit-password" className="block text-xs font-semibold text-foreground">
                    管理员口令
                  </label>
                  <div className="relative">
                    <KeyRound
                      className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-subtle-foreground"
                      aria-hidden="true"
                    />
                    <Input
                      id="refit-password"
                      type={showPassword ? "text" : "password"}
                      autoComplete="current-password"
                      autoFocus
                      value={password}
                      onChange={(ev) => {
                        setPassword(ev.target.value);
                        if (error) setError(null);
                      }}
                      placeholder="输入登录口令"
                      className="pl-9 pr-10"
                    />
                    <button
                      type="button"
                      onClick={() => setShowPassword((prev) => !prev)}
                      aria-label={showPassword ? "隐藏口令" : "显示口令"}
                      className="absolute right-2 top-1/2 inline-flex h-7 w-7 -translate-y-1/2 cursor-pointer items-center justify-center rounded text-subtle-foreground transition-colors hover:bg-surface-hover hover:text-foreground"
                    >
                      {showPassword ? (
                        <EyeOff className="h-4 w-4" aria-hidden="true" />
                      ) : (
                        <Eye className="h-4 w-4" aria-hidden="true" />
                      )}
                    </button>
                  </div>

                  <AnimatePresence>
                    {error && (
                      <motion.p
                        key="login-error"
                        role="alert"
                        initial={{ opacity: 0, y: -4 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={{ opacity: 0, y: -4 }}
                        transition={SPRING_SNAP}
                        className="flex items-center gap-1.5 text-xs text-bad"
                      >
                        <ShieldAlert className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                        <span>{error}</span>
                      </motion.p>
                    )}
                  </AnimatePresence>
                </div>

                <Button type="submit" variant="primary" className="w-full" loading={submitting}>
                  {submitting ? "正在验证..." : "进入控制台"}
                </Button>
              </form>

              <p className="mt-5 border-t border-border pt-4 text-center text-[11px] text-subtle-foreground">
                若已启用反向代理前置鉴权，通过网关访问时将自动免密放行。
              </p>
            </>
          )}
        </div>
      </motion.div>
    </div>
  );
}
