import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  HelpCircle,
  RotateCcw,
  XCircle,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import type {
  ContainerStatus,
  HostStatus,
  JobKind,
  JobStatus,
  UpdatePolicy,
} from "@/types/api";

export function ContainerStatusBadge({ status }: { status: ContainerStatus }) {
  switch (status) {
    case "up_to_date":
      return (
        <Badge tone="ok" dot>
          已是最新
        </Badge>
      );
    case "update_available":
      return (
        <Badge tone="running" dot>
          有新镜像
        </Badge>
      );
    case "updating":
      return (
        <Badge tone="running" radar>
          更新中
        </Badge>
      );
    case "failed":
      return (
        <Badge tone="bad" dot>
          检测失败
        </Badge>
      );
    default:
      return (
        <Badge tone="neutral">
          <HelpCircle className="h-3 w-3" aria-hidden="true" />
          未检测
        </Badge>
      );
  }
}

export function JobStatusBadge({ status }: { status: JobStatus }) {
  switch (status) {
    case "pending":
      return (
        <Badge tone="neutral">
          <Clock className="h-3 w-3" aria-hidden="true" />
          排队中
        </Badge>
      );
    case "running":
      return (
        <Badge tone="running" radar>
          执行中
        </Badge>
      );
    case "succeeded":
      return (
        <Badge tone="ok">
          <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
          成功
        </Badge>
      );
    case "rolled_back":
      return (
        <Badge tone="warn">
          <RotateCcw className="h-3 w-3" aria-hidden="true" />
          已回滚
        </Badge>
      );
    case "failed":
      return (
        <Badge tone="bad">
          <AlertTriangle className="h-3 w-3" aria-hidden="true" />
          失败
        </Badge>
      );
  }
}

export function HostStatusBadge({ status }: { status: HostStatus }) {
  return status === "online" ? (
    <Badge tone="ok" radar>
      在线
    </Badge>
  ) : (
    <Badge tone="bad" dot>
      <XCircle className="hidden" aria-hidden="true" />
      离线
    </Badge>
  );
}

export function jobKindLabel(kind: JobKind): string {
  switch (kind) {
    case "detect":
      return "镜像巡检";
    case "update":
      return "容器更新";
    case "rollback":
      return "故障回滚";
    case "self_update":
      return "节点自更新";
  }
}

export function policyLabel(policy: UpdatePolicy): string {
  switch (policy) {
    case "auto":
      return "自动更新";
    case "monitor":
      return "仅监控";
    case "ignore":
      return "忽略";
  }
}
