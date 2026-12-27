import { useState, type FormEvent } from "react";
import { Link } from "react-router-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowUpCircle, ExternalLink, Pencil, Plus, Server, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { HostStatusBadge } from "@/components/StatusBadge";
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
import { AnimatedNumber, StaggerContainer, StaggerItem, useRetainedValue } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import { cn, formatDateTime, formatRelativeTime } from "@/lib/utils";
import { AddHostDialog } from "@/pages/hosts/AddHostDialog";
import { SelfUpdateDialog } from "@/pages/hosts/SelfUpdateDialog";
import type { HostSummary } from "@/types/api";

export function HostsPage() {
  const queryClient = useQueryClient();
  const [addOpen, setAddOpen] = useState(false);
  const [renamingHost, setRenamingHost] = useState<HostSummary | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [deletingHost, setDeletingHost] = useState<HostSummary | null>(null);
  const displayDeletingHost = useRetainedValue(deletingHost);
  const [updatingHost, setUpdatingHost] = useState<HostSummary | null>(null);

  const hostsQuery = useQuery({
    queryKey: queryKeys.hosts,
    queryFn: api.getHosts,
  });

  const renameMutation = useMutation({
    mutationFn: ({ id, name }: { id: number; name: string }) => api.renameHost(id, name),
    onSuccess: () => {
      toast.success("节点名称已更新");
      setRenamingHost(null);
      void queryClient.invalidateQueries({ queryKey: queryKeys.hosts });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: ["containers"] });
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "修改名称失败");
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (id: number) => api.deleteHost(id),
    onSuccess: () => {
      toast.success("节点已移除");
      setDeletingHost(null);
      void queryClient.invalidateQueries({ queryKey: queryKeys.hosts });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: ["containers"] });
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "删除节点失败");
    },
  });

  const handleRenameSubmit = (ev: FormEvent) => {
    ev.preventDefault();
    if (!renamingHost) return;
    const trimmed = renameValue.trim();
    if (!trimmed) {
      toast.error("节点名称不能为空");
      return;
    }
    renameMutation.mutate({ id: renamingHost.id, name: trimmed });
  };

  const hosts = hostsQuery.data?.hosts ?? [];
  const onlineCount = hosts.filter((h) => h.status === "online").length;

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-[20px] font-bold tracking-tight text-foreground">节点管理</h1>
          <p className="mt-0.5 text-xs text-muted-foreground">
            Agent 通过出站 WebSocket 主动反连控制平面，无需开放入站端口（当前在线{" "}
            <span className="font-mono tabular-nums text-foreground">
              {onlineCount}/{hosts.length}
            </span>
            ）
          </p>
        </div>

        <Button variant="primary" size="sm" onClick={() => setAddOpen(true)}>
          <Plus className="h-3.5 w-3.5" aria-hidden="true" />
          新增远程节点
        </Button>
      </div>

      {hostsQuery.isPending ? (
        <TableSkeleton rows={4} />
      ) : hostsQuery.isError ? (
        <EmptyState
          icon={<Server className="h-5 w-5" aria-hidden="true" />}
          title="加载节点列表失败"
          description={
            hostsQuery.error instanceof ApiError ? hostsQuery.error.message : "请稍后重试"
          }
        />
      ) : hosts.length === 0 ? (
        <EmptyState
          icon={<Server className="h-5 w-5" aria-hidden="true" />}
          title="尚未配置任何节点"
          description="点击右上角新增远程节点，获取一次性接入 Token 与 Docker Compose 配置。"
          action={
            <Button variant="primary" size="sm" onClick={() => setAddOpen(true)}>
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              新增远程节点
            </Button>
          }
        />
      ) : (
        <StaggerContainer className="grid gap-3.5 sm:grid-cols-2 xl:grid-cols-3">
          {hosts.map((host) => {
            const isLocal = host.kind === "local";
            const isOnline = host.status === "online";

            return (
              <StaggerItem key={host.id}>
                <article className="flex h-full flex-col justify-between gap-4 rounded-lg border border-border bg-surface p-4 transition-colors duration-150 hover:border-border-strong">
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <h2 className="truncate text-[15px] font-bold tracking-tight text-foreground">
                          {host.name}
                        </h2>
                        <Badge tone="neutral" className="text-[11px]">
                          {isLocal ? "本机" : "Agent"}
                        </Badge>
                      </div>
                      <p
                        className="mt-1 truncate font-mono text-[11.5px] text-subtle-foreground"
                        title={formatDateTime(host.lastSeenAt)}
                      >
                        {host.agentVersion ? `v${host.agentVersion}` : "版本未知"} · 心跳{" "}
                        {formatRelativeTime(host.lastSeenAt)}
                      </p>
                    </div>
                    <HostStatusBadge status={host.status} />
                  </div>

                  {/* 3 格等宽统计指标 */}
                  <div className="grid grid-cols-3 divide-x divide-border rounded-md border border-border bg-surface-alt text-center">
                    <div className="py-2.5">
                      <div className="text-[11px] text-subtle-foreground">容器</div>
                      <div className="mt-0.5 text-base font-bold text-foreground">
                        <AnimatedNumber value={host.containerCount} />
                      </div>
                    </div>
                    <div className="py-2.5">
                      <div className="text-[11px] text-subtle-foreground">可更新</div>
                      <div
                        className={cn(
                          "mt-0.5 text-base font-bold",
                          host.updateAvailableCount > 0 ? "text-accent" : "text-foreground",
                        )}
                      >
                        <AnimatedNumber value={host.updateAvailableCount} />
                      </div>
                    </div>
                    <div className="py-2.5">
                      <div className="text-[11px] text-subtle-foreground">RTT 延迟</div>
                      <div className="mt-0.5 font-mono text-sm font-bold tabular-nums text-foreground">
                        {isLocal
                          ? "Socket"
                          : isOnline && host.latencyMs != null
                            ? `${host.latencyMs}ms`
                            : "—"}
                      </div>
                    </div>
                  </div>

                  {/* 操作底栏 */}
                  <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
                    <Button variant="outline" size="xs" asChild>
                      <Link to={`/?hostId=${host.id}`}>
                        <ExternalLink className="h-3 w-3" aria-hidden="true" />
                        查看容器
                      </Link>
                    </Button>

                    <div className="flex items-center gap-1">
                      {!isLocal && (
                        <Button
                          variant="ghost"
                          size="xs"
                          disabled={!isOnline}
                          title={
                            isOnline ? "触发远程 Agent 安全自更新" : "节点离线，无法触发自更新"
                          }
                          onClick={() => setUpdatingHost(host)}
                        >
                          <ArrowUpCircle className="h-3.5 w-3.5" aria-hidden="true" />
                          自更新
                        </Button>
                      )}

                      <Button
                        variant="ghost"
                        size="xs"
                        aria-label={`重命名节点 ${host.name}`}
                        onClick={() => {
                          setRenamingHost(host);
                          setRenameValue(host.name);
                        }}
                      >
                        <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                        改名
                      </Button>

                      {!isLocal && (
                        <Button
                          variant="ghost"
                          size="xs"
                          aria-label={`删除节点 ${host.name}`}
                          className="text-muted-foreground hover:bg-bad-soft hover:text-bad"
                          onClick={() => setDeletingHost(host)}
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        </Button>
                      )}
                    </div>
                  </div>
                </article>
              </StaggerItem>
            );
          })}
        </StaggerContainer>
      )}

      <AddHostDialog open={addOpen} onOpenChange={setAddOpen} />
      <SelfUpdateDialog host={updatingHost} onClose={() => setUpdatingHost(null)} />

      {/* 改名弹窗 */}
      <Dialog
        open={Boolean(renamingHost)}
        onOpenChange={(open) => {
          if (!open) setRenamingHost(null);
        }}
      >
        <DialogContent className="max-w-sm">
          <form onSubmit={handleRenameSubmit}>
            <DialogHeader>
              <DialogTitle>修改节点名称</DialogTitle>
              <DialogDescription>修改仅更新控制台展示名称，不会中断 Agent 连接。</DialogDescription>
            </DialogHeader>
            <div className="space-y-1.5">
              <label htmlFor="rename-host-input" className="block text-xs font-medium text-foreground">
                新名称
              </label>
              <Input
                id="rename-host-input"
                autoFocus
                value={renameValue}
                onChange={(ev) => setRenameValue(ev.target.value)}
              />
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setRenamingHost(null)}>
                取消
              </Button>
              <Button type="submit" variant="primary" loading={renameMutation.isPending}>
                保存名称
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* 删除确认弹窗 */}
      <Dialog
        open={Boolean(deletingHost)}
        onOpenChange={(open) => {
          if (!open) setDeletingHost(null);
        }}
      >
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>移除节点「{displayDeletingHost?.name}」</DialogTitle>
            <DialogDescription>
              删除后该节点的接入 Token 将立即失效，关联容器快照也会一并清理；宿主机上的实际容器不受影响。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => setDeletingHost(null)}>
              取消
            </Button>
            <Button
              type="button"
              variant="destructive"
              loading={deleteMutation.isPending}
              onClick={() => deletingHost && deleteMutation.mutate(deletingHost.id)}
            >
              确认删除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
