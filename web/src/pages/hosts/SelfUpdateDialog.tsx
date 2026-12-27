import { useState, type FormEvent } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { ArrowUpCircle } from "lucide-react";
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
import { useRetainedValue } from "@/components/ui/motion";
import { api, ApiError } from "@/lib/api";
import { queryKeys } from "@/lib/queryKeys";
import type { HostSummary } from "@/types/api";

interface SelfUpdateDialogProps {
  host: HostSummary | null;
  onClose: () => void;
}

export function SelfUpdateDialog({ host, onClose }: SelfUpdateDialogProps) {
  const queryClient = useQueryClient();
  const [targetImage, setTargetImage] = useState("");
  const displayHost = useRetainedValue(host);

  const mutation = useMutation({
    mutationFn: () => api.selfUpdateHost(host!.id, targetImage),
    onSuccess: (res) => {
      toast.success(`已向节点「${host?.name}」下发安全自更新指令`, {
        description: res.jobId ? `任务 ID：${res.jobId}，可在任务页查看接力进度` : undefined,
      });
      void queryClient.invalidateQueries({ queryKey: ["jobs"] });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      setTargetImage("");
      onClose();
    },
    onError: (err) => {
      toast.error(err instanceof ApiError ? err.message : "触发自更新失败");
    },
  });

  const handleSubmit = (ev: FormEvent) => {
    ev.preventDefault();
    if (!host) return;
    mutation.mutate();
  };

  return (
    <Dialog
      open={Boolean(host)}
      onOpenChange={(open) => {
        if (!open) {
          setTargetImage("");
          onClose();
        }
      }}
    >
      <DialogContent className="max-w-md">
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>远程 Agent 安全自更新</DialogTitle>
            <DialogDescription>
              将在节点「{displayHost?.name}」上拉起临时 self-update-helper 接力替换 Agent
              容器，升级期间短暂断连并在健康就绪后自动重连。
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-1.5">
            <label htmlFor="self-update-image" className="block text-xs font-medium text-foreground">
              目标镜像（可选）
            </label>
            <Input
              id="self-update-image"
              value={targetImage}
              onChange={(ev) => setTargetImage(ev.target.value)}
              placeholder="留空则按当前 Agent 镜像标签拉取最新版本"
              className="font-mono text-xs"
            />
            <p className="text-[11px] text-muted-foreground">
              当前版本：{displayHost?.agentVersion || "未知"}
            </p>
          </div>

          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>
              取消
            </Button>
            <Button type="submit" variant="primary" loading={mutation.isPending}>
              {!mutation.isPending && <ArrowUpCircle className="h-3.5 w-3.5" aria-hidden="true" />}
              开始自更新
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
