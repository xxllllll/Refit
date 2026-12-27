import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CheckCircle2,
  Download,
  HelpCircle,
  KeyRound,
  Plus,
  ShieldCheck,
  Trash2,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { EmptyState, TableSkeleton } from "@/components/ui/empty-state";
import { Input } from "@/components/ui/input";
import { useRetainedValue } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import { formatDateTime } from "@/lib/utils";
import type { RegistryCredentialView, VerifyRegistryResponse } from "@/types/api";

export function RegistriesTab() {
  const queryClient = useQueryClient();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [scope, setScope] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [verifyResult, setVerifyResult] = useState<VerifyRegistryResponse | null>(null);
  const [verifyingId, setVerifyingId] = useState<number | null>(null);
  const [deletingItem, setDeletingItem] = useState<RegistryCredentialView | null>(null);
  const displayDeletingItem = useRetainedValue(deletingItem);

  const registriesQuery = useQuery({
    queryKey: queryKeys.registries,
    queryFn: api.getRegistries,
  });

  const importMutation = useMutation({
    mutationFn: api.importDockerRegistries,
    onSuccess: (res) => {
      toast.success(`已从宿主机 Docker Config 导入 ${res.imported} 条仓库凭据`);
      void queryClient.invalidateQueries({ queryKey: queryKeys.registries });
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "导入 Docker Config 失败");
    },
  });

  const verifyMutation = useMutation({
    mutationFn: () =>
      api.verifyRegistry({
        scope: scope.trim(),
        username: username.trim(),
        password,
      }),
    onSuccess: (res) => {
      setVerifyResult(res);
    },
    onError: (err) => {
      setVerifyResult({
        status: "invalid",
        message: err instanceof ApiError ? err.message : "校验请求失败",
      });
    },
  });

  const saveMutation = useMutation({
    mutationFn: () =>
      api.saveRegistry({
        scope: scope.trim(),
        username: username.trim(),
        password,
      }),
    onSuccess: () => {
      toast.success("私有仓库凭据已加密保存");
      resetDialog();
      setDialogOpen(false);
      void queryClient.invalidateQueries({ queryKey: queryKeys.registries });
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "保存凭据失败");
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (id: number) => api.deleteRegistry(id),
    onSuccess: () => {
      toast.success("已删除仓库凭据");
      setDeletingItem(null);
      void queryClient.invalidateQueries({ queryKey: queryKeys.registries });
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "删除失败");
    },
  });

  const resetDialog = () => {
    setScope("");
    setUsername("");
    setPassword("");
    setVerifyResult(null);
  };

  const canSubmit = Boolean(scope.trim() && username.trim() && password);

  const handleSave = (ev: FormEvent) => {
    ev.preventDefault();
    if (!canSubmit) {
      toast.error("请完整填写仓库作用域、用户名与密码/令牌");
      return;
    }
    saveMutation.mutate();
  };

  const handleVerifyStored = async (item: RegistryCredentialView) => {
    setVerifyingId(item.id);
    try {
      const res = await api.verifyRegistry({
        id: item.id,
        scope: item.scope,
        username: item.username,
        password: "",
      });
      if (res.status === "valid") {
        toast.success(`凭据「${item.scope}」校验通过`, { description: res.message });
      } else if (res.status === "invalid") {
        toast.error(`凭据「${item.scope}」校验失败`, { description: res.message });
      } else {
        toast.warning(`凭据「${item.scope}」无法确认`, { description: res.message });
      }
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : "在线校验失败");
    } finally {
      setVerifyingId(null);
    }
  };

  const registries = registriesQuery.data?.registries ?? [];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-lg border border-border bg-surface p-3.5">
        <div>
          <h2 className="text-sm font-semibold text-foreground">私有镜像仓库凭据</h2>
          <p className="mt-0.5 text-xs text-muted-foreground">
            凭据在服务端使用主密钥 AEAD 加密落盘，仅在巡检或拉取对应仓库镜像时按需单次下发给节点。
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            loading={importMutation.isPending}
            onClick={() => importMutation.mutate()}
          >
            {!importMutation.isPending && <Download className="h-3.5 w-3.5" aria-hidden="true" />}
            从 Docker Config 导入
          </Button>
          <Button
            variant="primary"
            size="sm"
            onClick={() => {
              resetDialog();
              setDialogOpen(true);
            }}
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            新增凭据
          </Button>
        </div>
      </div>

      {registriesQuery.isPending ? (
        <TableSkeleton rows={4} />
      ) : registries.length === 0 ? (
        <EmptyState
          icon={<KeyRound className="h-5 w-5" aria-hidden="true" />}
          title="尚未配置私有仓库凭据"
          description="访问 ghcr.io、私有 Harbor 或 Docker Hub 限流账号时，可在此添加或直接从宿主机 ~/.docker/config.json 导入。"
        />
      ) : (
        <section className="overflow-hidden rounded-lg border border-border bg-surface">
          <div className="overflow-x-auto">
            <table className="w-full min-w-[600px] border-collapse text-left text-sm">
              <thead>
                <tr className="border-b border-border bg-surface-alt text-[11.5px] font-medium text-subtle-foreground">
                  <th className="py-2.5 pl-4 pr-3">仓库域名 / 作用域</th>
                  <th className="px-3 py-2.5">用户名</th>
                  <th className="px-3 py-2.5">更新时间</th>
                  <th className="py-2.5 pl-3 pr-4 text-right">操作</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border">
                {registries.map((item) => (
                  <tr key={item.id} className="transition-colors hover:bg-surface-hover">
                    <td className="py-2.5 pl-4 pr-3 font-mono text-xs font-medium text-foreground">
                      {item.scope}
                    </td>
                    <td className="px-3 py-2.5 font-mono text-xs text-foreground">
                      {item.username}
                    </td>
                    <td className="px-3 py-2.5 font-mono text-xs tabular-nums text-muted-foreground">
                      {formatDateTime(item.updatedAt)}
                    </td>
                    <td className="py-2.5 pl-3 pr-4 text-right">
                      <div className="inline-flex items-center justify-end gap-1.5">
                        <Button
                          variant="outline"
                          size="xs"
                          loading={verifyingId === item.id}
                          onClick={() => handleVerifyStored(item)}
                        >
                          {verifyingId !== item.id && (
                            <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                          )}
                          在线校验
                        </Button>
                        <Button
                          variant="destructive-outline"
                          size="xs"
                          onClick={() => setDeletingItem(item)}
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                          删除
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}

      {/* 新增 + 在线校验弹窗 */}
      <Dialog
        open={dialogOpen}
        onOpenChange={(open) => {
          setDialogOpen(open);
          if (!open) resetDialog();
        }}
      >
        <DialogContent className="max-w-md">
          <form onSubmit={handleSave} className="space-y-4">
            <DialogHeader>
              <DialogTitle>新增或更新仓库凭据</DialogTitle>
              <DialogDescription>
                支持填写仓库主机名（如 ghcr.io、registry-1.docker.io）或含命名空间前缀（如 ghcr.io/my-org）。
              </DialogDescription>
            </DialogHeader>

            <div className="space-y-3">
              <div className="space-y-1.5">
                <label htmlFor="reg-scope" className="block text-xs font-medium text-foreground">
                  仓库作用域 (Scope)
                </label>
                <Input
                  id="reg-scope"
                  value={scope}
                  onChange={(ev) => {
                    setScope(ev.target.value);
                    setVerifyResult(null);
                  }}
                  placeholder="例如：ghcr.io 或 registry.example.com"
                  className="font-mono text-xs"
                />
              </div>

              <div className="space-y-1.5">
                <label htmlFor="reg-user" className="block text-xs font-medium text-foreground">
                  用户名
                </label>
                <Input
                  id="reg-user"
                  value={username}
                  onChange={(ev) => {
                    setUsername(ev.target.value);
                    setVerifyResult(null);
                  }}
                  placeholder="仓库用户名"
                  autoComplete="username"
                />
              </div>

              <div className="space-y-1.5">
                <label htmlFor="reg-pass" className="block text-xs font-medium text-foreground">
                  密码 / 访问令牌 (PAT)
                </label>
                <Input
                  id="reg-pass"
                  type="password"
                  value={password}
                  onChange={(ev) => {
                    setPassword(ev.target.value);
                    setVerifyResult(null);
                  }}
                  placeholder="输入密码或 Personal Access Token"
                  autoComplete="new-password"
                />
              </div>
            </div>

            {verifyResult && (
              <div className="flex items-start gap-2 rounded-md border border-border bg-muted/30 p-2.5 text-xs">
                {verifyResult.status === "valid" ? (
                  <Badge tone="ok" className="shrink-0">
                    <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
                    校验通过
                  </Badge>
                ) : verifyResult.status === "invalid" ? (
                  <Badge tone="bad" className="shrink-0">
                    <XCircle className="h-3 w-3" aria-hidden="true" />
                    校验失败
                  </Badge>
                ) : (
                  <Badge tone="warn" className="shrink-0">
                    <HelpCircle className="h-3 w-3" aria-hidden="true" />
                    无法确认
                  </Badge>
                )}
                <span className="min-w-0 break-words text-foreground">{verifyResult.message}</span>
              </div>
            )}

            <DialogFooter className="justify-between">
              <Button
                type="button"
                variant="outline"
                disabled={!canSubmit}
                loading={verifyMutation.isPending}
                onClick={() => verifyMutation.mutate()}
              >
                {!verifyMutation.isPending && (
                  <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                在线校验
              </Button>
              <div className="flex items-center gap-2">
                <Button type="button" variant="ghost" onClick={() => setDialogOpen(false)}>
                  取消
                </Button>
                <Button
                  type="submit"
                  variant="primary"
                  disabled={!canSubmit}
                  loading={saveMutation.isPending}
                >
                  保存凭据
                </Button>
              </div>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* 删除确认弹窗 */}
      <Dialog
        open={Boolean(deletingItem)}
        onOpenChange={(open) => {
          if (!open) setDeletingItem(null);
        }}
      >
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>删除凭据「{displayDeletingItem?.scope}」</DialogTitle>
            <DialogDescription>
              删除后，访问该私有仓库的镜像巡检和更新将无法使用此凭据。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => setDeletingItem(null)}>
              取消
            </Button>
            <Button
              type="button"
              variant="destructive"
              loading={deleteMutation.isPending}
              onClick={() => deletingItem && deleteMutation.mutate(deletingItem.id)}
            >
              确认删除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
