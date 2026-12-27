import { useState, type FormEvent } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Plus } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { CopyButton } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import type { CreateHostResponse } from "@/types/api";

interface AddHostDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function AddHostDialog({ open, onOpenChange }: AddHostDialogProps) {
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const [created, setCreated] = useState<CreateHostResponse | null>(null);

  const createMutation = useMutation({
    mutationFn: (hostName: string) => api.createHost(hostName),
    onSuccess: (res) => {
      setCreated(res);
      void queryClient.invalidateQueries({ queryKey: queryKeys.hosts });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      toast.success(`节点「${res.host.name}」已创建，请立即保存接入凭据`);
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "创建节点失败");
    },
  });

  const handleClose = (nextOpen: boolean) => {
    if (!nextOpen) {
      setName("");
      setCreated(null);
    }
    onOpenChange(nextOpen);
  };

  const handleSubmit = (ev: FormEvent) => {
    ev.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      toast.error("请输入节点名称");
      return;
    }
    createMutation.mutate(trimmed);
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent className={created ? "max-w-2xl" : "max-w-md"}>
        {!created ? (
          <form onSubmit={handleSubmit}>
            <DialogHeader>
              <DialogTitle>新增远程 Agent 节点</DialogTitle>
              <DialogDescription>
                创建后将生成一次性连接 Token 与 docker-compose.yml，远程 Agent 通过 WebSocket
                主动反连控制平面，无需开放任何入站端口。
              </DialogDescription>
            </DialogHeader>

            <div className="space-y-1.5">
              <label htmlFor="new-host-name" className="block text-xs font-medium text-foreground">
                节点名称
              </label>
              <Input
                id="new-host-name"
                autoFocus
                value={name}
                onChange={(ev) => setName(ev.target.value)}
                placeholder="例如：nas-cmcc、zh-cu"
              />
            </div>

            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => handleClose(false)}>
                取消
              </Button>
              <Button type="submit" variant="primary" loading={createMutation.isPending}>
                {!createMutation.isPending && <Plus className="h-3.5 w-3.5" aria-hidden="true" />}
                创建并生成接入凭据
              </Button>
            </DialogFooter>
          </form>
        ) : (
          <div className="space-y-4">
            <DialogHeader>
              <DialogTitle className="flex items-center gap-2">
                <KeyRound className="h-4 w-4 text-accent" aria-hidden="true" />
                节点「{created.host.name}」接入凭据
              </DialogTitle>
              <DialogDescription>
                <span className="font-medium text-warn">
                  重要提示：Token 仅在此弹窗展示一次，后端仅存 SHA-256 摘要，关闭后无法再次查看明文。
                </span>
              </DialogDescription>
            </DialogHeader>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-xs">
                <span className="font-medium text-foreground">一次性 Agent Token</span>
                <CopyButton
                  text={created.token}
                  label="复制 Token"
                  onCopied={() => toast.success("已复制节点 Token")}
                  onFailed={() => toast.error("复制失败，请手动选中复制")}
                />
              </div>
              <pre className="overflow-x-auto rounded-md border border-border bg-surface-alt px-3 py-2 font-mono text-xs text-foreground">
                {created.token}
              </pre>
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-xs">
                <span className="font-medium text-foreground">docker-compose.yml 接入片段</span>
                <CopyButton
                  text={created.composeSnippet}
                  label="复制配置"
                  onCopied={() => toast.success("已复制 docker-compose.yml")}
                  onFailed={() => toast.error("复制失败，请手动选中复制")}
                />
              </div>
              <pre className="max-h-72 overflow-auto rounded-md border border-border bg-surface-alt p-3 font-mono text-xs leading-relaxed text-foreground">
                {created.composeSnippet}
              </pre>
            </div>

            <DialogFooter>
              <Button type="button" variant="primary" onClick={() => handleClose(false)}>
                我已保存，完成
              </Button>
            </DialogFooter>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
