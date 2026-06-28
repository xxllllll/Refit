import type { TFunction } from "i18next";
import type { Approval, Container, Host } from "@/lib/api";

export type BadgeKind = "success" | "warning" | "info" | "destructive" | "muted";
export type AttentionKind = "approval" | "host" | "failed" | "update";

type StatusKey =
  | "up_to_date"
  | "update_available"
  | "updating"
  | "failed"
  | "pending_approval"
  | "unknown";

export interface HostRow {
  host: Host;
  containers: number;
  updates: number;
  failed: number;
  approvals: number;
}

export interface AttentionItem {
  key: string;
  kind: AttentionKind;
  title: string;
  detail: string;
  to: string;
}

export const resultVariant: Record<string, BadgeKind> = {
  success: "success",
  failed: "destructive",
  skipped: "muted",
  rolled_back: "warning",
};

export const actionVariant: Record<AttentionKind, BadgeKind> = {
  approval: "warning",
  host: "destructive",
  failed: "destructive",
  update: "info",
};

export const reloadEvents = new Set([
  "containers.dirty",
  "update.finished",
  "detect.finished",
  "rollback.started",
  "hosts.dirty",
]);

export function applyResult<T>(r: PromiseSettledResult<T>, apply: (value: T) => void) {
  if (r.status === "fulfilled") apply(r.value);
}

export function isRejected(r: PromiseSettledResult<unknown>) {
  return r.status === "rejected";
}

export function buildMetrics(hosts: Host[], containers: Container[], approvals: Approval[]) {
  const online = hosts.filter((h) => h.connected).length;
  const offline = hosts.filter((h) => h.kind === "agent" && !h.connected).length;
  const updates = containers.filter((c) => c.updateAvailable).length;
  const failed = containers.filter((c) => asStatus(c.status) === "failed").length;
  return {
    hosts: hosts.length,
    online,
    offline,
    containers: containers.length,
    updates,
    failed,
    approvals: approvals.length,
  };
}

export function buildHostRows(hosts: Host[], containers: Container[], approvals: Approval[]) {
  const rows = new Map<number, HostRow>();
  hosts.forEach((host) => rows.set(host.id, baseRow(host)));
  containers.forEach((container) => addContainer(rows, container));
  approvals.forEach((approval) => {
    const row = rows.get(approval.HostID);
    if (row) row.approvals += 1;
  });
  return [...rows.values()].sort((a, b) => a.host.id - b.host.id);
}

export function buildAttention(
  hosts: Host[],
  containers: Container[],
  approvals: Approval[],
  t: TFunction,
) {
  return [
    ...approvalItems(approvals, t),
    ...offlineHostItems(hosts, t),
    ...failedContainerItems(containers),
    ...availableUpdateItems(containers),
  ];
}

function baseRow(host: Host): HostRow {
  return { host, containers: 0, updates: 0, failed: 0, approvals: 0 };
}

function addContainer(rows: Map<number, HostRow>, container: Container) {
  const row = rows.get(container.hostId);
  if (!row) return;
  row.containers += 1;
  if (container.updateAvailable) row.updates += 1;
  if (asStatus(container.status) === "failed") row.failed += 1;
}

function approvalItems(approvals: Approval[], t: TFunction): AttentionItem[] {
  return approvals.map((a) => ({
    key: `approval-${a.ID}`,
    kind: "approval",
    title: a.ContainerName,
    detail: t("dashboard.attention.approval"),
    to: "/approvals",
  }));
}

function offlineHostItems(hosts: Host[], t: TFunction): AttentionItem[] {
  return hosts.filter((h) => h.kind === "agent" && !h.connected).map((h) => ({
    key: `host-${h.id}`,
    kind: "host",
    title: h.name,
    detail: t("dashboard.attention.offline"),
    to: "/hosts",
  }));
}

function failedContainerItems(containers: Container[]): AttentionItem[] {
  return containers.filter((c) => asStatus(c.status) === "failed").map((c) => ({
    key: `failed-${c.hostId}-${c.name}`,
    kind: "failed",
    title: c.name,
    detail: c.hostName,
    to: "/containers",
  }));
}

function availableUpdateItems(containers: Container[]): AttentionItem[] {
  return containers
    .filter((c) => c.updateAvailable && asStatus(c.status) !== "pending_approval")
    .map((c) => ({
      key: `update-${c.hostId}-${c.name}`,
      kind: "update",
      title: c.name,
      detail: c.hostName,
      to: "/containers",
    }));
}

function asStatus(status: string): StatusKey {
  return (status || "unknown") as StatusKey;
}
