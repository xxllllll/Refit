import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  RefreshCw,
  ArrowUpCircle,
  Loader2,
  ArrowUp,
  ArrowDown,
  ChevronsUpDown,
  ChevronRight,
  ChevronDown,
  Boxes,
  Package,
  ClipboardCheck,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { Badge } from "@/components/ui/badge";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { toast } from "@/components/ui/sonner";
import {
  api,
  Container,
  Host,
  LOCAL_HOST_ID,
  ALL_HOSTS_ID,
  roleAtLeast,
  type UpdatePlanItem,
  type UpdatePlanResponse,
} from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useSSE } from "@/lib/useSSE";
import { cn, shortDigest, formatTime } from "@/lib/utils";

type StatusKey =
  | "up_to_date"
  | "update_available"
  | "updating"
  | "failed"
  | "pending_approval"
  | "unknown";

const statusVariant: Record<StatusKey, "success" | "warning" | "info" | "destructive" | "muted"> = {
  up_to_date: "success",
  update_available: "warning",
  updating: "info",
  failed: "destructive",
  pending_approval: "info",
  unknown: "muted",
};

// Sortable columns. "host" is only meaningful (and shown) in the flat aggregate
// view; in the grouped view the host is the group dimension, not a row column.
type SortKey = "host" | "name" | "image" | "digest" | "status";
type SortDir = "asc" | "desc";

// Rank statuses so sorting groups "needs attention" together rather than
// alphabetically (e.g. update_available/failed before up_to_date).
const statusRank: Record<StatusKey, number> = {
  failed: 0,
  pending_approval: 1,
  updating: 2,
  update_available: 3,
  up_to_date: 4,
  unknown: 5,
};

const decisionVariant: Record<string, "success" | "warning" | "info" | "destructive" | "muted"> = {
  no_update: "success",
  manual_available: "warning",
  auto_update_now: "info",
  pending_approval: "warning",
  deferred_window: "muted",
  detect_failed: "destructive",
};

// rowKey uniquely identifies a container across hosts. Container names are only
// unique per host, so the aggregate view must key by (hostId, name).
const rowKey = (c: Container) => `${c.hostId}/${c.name}`;

// A Compose stack (or the per-host "independent" pseudo-stack) on one host.
// Keyed by (hostId, project) because project names can collide across hosts.
interface Group {
  key: string;
  hostId: number;
  hostName: string;
  project: string; // "" => independent (non-Compose) containers
  containers: Container[];
  availableCount: number;
  availableNames: string[];
  failedCount: number;
}

const groupKey = (hostId: number, project: string) => `${hostId}::${project}`;

type Confirm =
  | { kind: "one"; target: Container }
  | { kind: "all" }
  | { kind: "stack"; group: Group }
  | null;

const CONTAINERS_CACHE_TTL_MS = 30_000;

type ContainersSnapshot = {
  containers: Container[];
  lastChecked: string | null;
  fetchedAt: number;
};

const pageState = {
  hosts: [] as Host[],
  hostId: LOCAL_HOST_ID,
  defaultApplied: false,
  containersByHost: new Map<number, ContainersSnapshot>(),
};

function patchCachedContainer(target: Container, patch: (container: Container) => Container) {
  for (const [snapshotHostId, snapshot] of pageState.containersByHost) {
    let changed = false;
    const containers = snapshot.containers.map((container) => {
      if (container.hostId !== target.hostId || container.name !== target.name) return container;
      changed = true;
      return patch(container);
    });
    if (changed) pageState.containersByHost.set(snapshotHostId, { ...snapshot, containers });
  }
}

export function ContainersPage() {
  const { t } = useTranslation();
  const { user } = useAuth();
  const initialSnapshot = pageState.containersByHost.get(pageState.hostId);
  const [hosts, setHosts] = useState<Host[]>(() => pageState.hosts);
  const [hostId, setHostIdState] = useState<number>(() => pageState.hostId);
  const [containers, setContainers] = useState<Container[]>(() => initialSnapshot?.containers ?? []);
  const [loading, setLoading] = useState(() => !initialSnapshot);
  const [detecting, setDetecting] = useState(false);
  const [filter, setFilter] = useState("");
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [busyGroup, setBusyGroup] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Confirm>(null);
  const [lastChecked, setLastChecked] = useState<string | null>(() => initialSnapshot?.lastChecked ?? null);
  const [sortKey, setSortKey] = useState<SortKey>("name");
  const [sortDir, setSortDir] = useState<SortDir>("asc");
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [plan, setPlan] = useState<UpdatePlanResponse | null>(null);
  const [planning, setPlanning] = useState(false);
  const [confirmPlan, setConfirmPlan] = useState<UpdatePlanResponse | null>(null);
  const [confirmPlanning, setConfirmPlanning] = useState(false);

  const aggregate = hostId === ALL_HOSTS_ID;
  const canPreflight = roleAtLeast(user?.role, "operator");
  const loadSeq = useRef(0);
  const activeHostIdRef = useRef(hostId);
  const mountedRef = useRef(true);

  useEffect(() => () => {
    mountedRef.current = false;
  }, []);

  useEffect(() => {
    activeHostIdRef.current = hostId;
  }, [hostId]);

  const setSelectedHostId = useCallback((next: number) => {
    pageState.hostId = next;
    activeHostIdRef.current = next;
    loadSeq.current++;
    setPlan(null);
    setHostIdState(next);
  }, []);

  // Once the host list is known, default the view to "all hosts" when more than
  // one host is connected — seeing the full fleet is the natural default for a
  // multi-host setup. Single-host installs stay on the local host (no selector
  // is shown). appliedDefault guards this to first load so it never overrides a
  // host the user later picks by hand.
  const appliedDefault = useRef(pageState.defaultApplied);
  useEffect(() => {
    api
      .hosts()
      .then((res) => {
        const list = res.hosts ?? [];
        pageState.hosts = list;
        setHosts(list);

        const selectedStillValid =
          pageState.hostId === ALL_HOSTS_ID
            ? list.length > 1
            : list.some((h) => h.id === pageState.hostId);
        if (!selectedStillValid) {
          setSelectedHostId(LOCAL_HOST_ID);
          return;
        }

        if (!appliedDefault.current && list.length > 1) {
          appliedDefault.current = true;
          pageState.defaultApplied = true;
          setSelectedHostId(ALL_HOSTS_ID);
        }
      })
      .catch(() => {
        pageState.hosts = [];
        setHosts([]);
      });
  }, [setSelectedHostId]);

  const load = useCallback(async () => {
    const requestedHostId = hostId;
    const seq = ++loadSeq.current;
    const canApply = () =>
      mountedRef.current && seq === loadSeq.current && requestedHostId === activeHostIdRef.current;
    try {
      const res = await api.containers(requestedHostId);
      const snapshot: ContainersSnapshot = {
        containers: res.containers,
        lastChecked: res.lastDetection?.FinishedAt ?? null,
        fetchedAt: Date.now(),
      };
      pageState.containersByHost.set(requestedHostId, snapshot);
      if (!canApply()) return;
      setContainers(snapshot.containers);
      setLastChecked(snapshot.lastChecked);
    } catch (err) {
      if (!canApply()) return;
      toast.error(err instanceof Error ? err.message : "failed to load");
    } finally {
      if (canApply()) setLoading(false);
    }
  }, [hostId]);

  useEffect(() => {
    const cached = pageState.containersByHost.get(hostId);
    if (cached) {
      setContainers(cached.containers);
      setLastChecked(cached.lastChecked);
      setLoading(false);
      if (Date.now() - cached.fetchedAt < CONTAINERS_CACHE_TTL_MS) return;
    } else {
      setContainers([]);
      setLastChecked(null);
      setLoading(true);
    }
    load();
  }, [hostId, load]);

  // Refetch when the backend signals the list is dirty (detect/update finished).
  useSSE((evt) => {
    if (evt.type === "containers.dirty" || evt.type === "update.finished") {
      load();
    }
    if (evt.type === "detect.started") setDetecting(true);
    if (evt.type === "detect.finished") setDetecting(false);
  }, true);

  useEffect(() => {
    if (confirm?.kind !== "stack" || !canPreflight) {
      setConfirmPlan(null);
      setConfirmPlanning(false);
      return;
    }
    let cancelled = false;
    setConfirmPlan(null);
    setConfirmPlanning(true);
    api
      .updatePlan(confirm.group.hostId, confirm.group.availableNames)
      .then((res) => {
        if (!cancelled) setConfirmPlan(res);
      })
      .catch((err) => {
        if (!cancelled) toast.error(err instanceof Error ? err.message : "preflight failed");
      })
      .finally(() => {
        if (!cancelled) setConfirmPlanning(false);
      });
    return () => {
      cancelled = true;
    };
  }, [confirm, canPreflight]);

  async function onDetect() {
    setDetecting(true);
    try {
      const summary = await api.detect(hostId);
      toast.success(t("containers.detectDone", { checked: summary.checked, found: summary.found }));
      await load();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "detect failed");
    } finally {
      setDetecting(false);
    }
  }

  async function onPreflight() {
    setPlanning(true);
    try {
      const res = await api.updatePlan(hostId);
      setPlan(res);
      toast.success(t("preflight.done", { total: res.summary.total, updates: res.summary.updates }));
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "preflight failed");
    } finally {
      setPlanning(false);
    }
  }

  async function onToggleAuto(c: Container, value: boolean) {
    // Optimistic update, matched per (host, name) so the aggregate view doesn't
    // toggle a same-named container on another host.
    setContainers((prev) =>
      prev.map((x) => (x.hostId === c.hostId && x.name === c.name ? { ...x, autoUpdate: value } : x)),
    );
    patchCachedContainer(c, (x) => ({ ...x, autoUpdate: value }));
    try {
      await api.setAutoUpdate(c.name, value, c.hostId);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "failed");
      load();
    }
  }

  async function doUpdate(c: Container) {
    setBusyKey(rowKey(c));
    try {
      const res = await api.updateContainer(c.name, c.hostId);
      if (res.result === "success") {
        toast.success(t("containers.updateSuccess", { name: c.name }));
      } else if (res.result === "failed") {
        toast.error(t("containers.updateFailed", { name: c.name, msg: res.message ?? "" }));
      } else if (res.result === "skipped" && res.message === "approval_required") {
        toast.info(t("containers.needsApproval"));
      } else {
        toast.info(t("containers.updateSkipped", { name: c.name }));
      }
      await load();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "update failed");
    } finally {
      setBusyKey(null);
    }
  }

  async function doUpdateAll() {
    setDetecting(true);
    try {
      const res = await api.updateAll(hostId);
      toast.success(t("containers.updateAllDone", { count: res.results?.length ?? 0 }));
      await load();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "update all failed");
    } finally {
      setDetecting(false);
    }
  }

  async function doUpdateStack(g: Group) {
    if (g.availableNames.length === 0) return;
    setBusyGroup(g.key);
    const label = g.project || t("containers.independent");
    try {
      const res = await api.updateStack(g.availableNames, g.hostId);
      const results = res.results ?? [];
      const ok = results.filter((r) => r.result === "success").length;
      const fail = results.filter((r) => r.result === "failed").length;
      toast.success(t("containers.stackDone", { project: label, count: ok }));
      if (fail > 0) toast.error(t("containers.stackPartial", { ok, fail }));
      await load();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "update failed");
    } finally {
      setBusyGroup(null);
    }
  }

  function toggleSort(key: SortKey) {
    if (sortKey === key) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortKey(key);
      setSortDir("asc");
    }
  }

  function toggleCollapse(key: string) {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  // Whether any container comes from Compose. Drives the adaptive layout: with
  // no Compose containers we render the flat table exactly as before; otherwise
  // we group by stack.
  const hasCompose = useMemo(() => containers.some((c) => !!c.composeProject), [containers]);

  // Flat, filtered, sorted list — used directly in the no-Compose view and as
  // the ordered source for grouping.
  const visible = useMemo(() => {
    const q = filter.toLowerCase();
    const filtered = containers.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.imageName.toLowerCase().includes(q) ||
        (c.composeProject ?? "").toLowerCase().includes(q) ||
        (aggregate && c.hostName.toLowerCase().includes(q)),
    );
    const dir = sortDir === "asc" ? 1 : -1;
    const cmp = (a: Container, b: Container): number => {
      switch (sortKey) {
        case "host":
          return a.hostName.localeCompare(b.hostName);
        case "image":
          return (
            a.imageName.localeCompare(b.imageName) ||
            a.imageTag.localeCompare(b.imageTag)
          );
        case "digest":
          return a.currentDigest.localeCompare(b.currentDigest);
        case "status":
          return (
            (statusRank[(a.status as StatusKey) || "unknown"] ?? 9) -
            (statusRank[(b.status as StatusKey) || "unknown"] ?? 9)
          );
        case "name":
        default:
          return a.name.localeCompare(b.name);
      }
    };
    // Stable secondary ordering by (host, name) keeps rows from jumping around
    // when the primary key ties.
    return [...filtered].sort((a, b) => {
      const primary = cmp(a, b);
      if (primary !== 0) return primary * dir;
      return (a.hostName.localeCompare(b.hostName) || a.name.localeCompare(b.name)) * dir;
    });
  }, [containers, filter, sortKey, sortDir, aggregate]);

  // Grouped view: bucket the sorted `visible` list by (hostId, project), then
  // order the buckets (host asc; within a host, named stacks alpha then the
  // independent bucket last). Row order within a bucket is inherited from
  // `visible`, so the active sort still applies inside each stack.
  const groups = useMemo<Group[]>(() => {
    const byKey = new Map<string, Group>();
    for (const c of visible) {
      const project = c.composeProject ?? "";
      const key = groupKey(c.hostId, project);
      let g = byKey.get(key);
      if (!g) {
        g = {
          key,
          hostId: c.hostId,
          hostName: c.hostName,
          project,
          containers: [],
          availableCount: 0,
          availableNames: [],
          failedCount: 0,
        };
        byKey.set(key, g);
      }
      g.containers.push(c);
      if (c.updateAvailable) {
        g.availableCount++;
        g.availableNames.push(c.name);
      }
      if (c.status === "failed") g.failedCount++;
    }
    return [...byKey.values()].sort((a, b) => {
      const byHost = a.hostName.localeCompare(b.hostName);
      if (byHost !== 0) return byHost;
      // Independent (project === "") sorts last within a host.
      if (!a.project !== !b.project) return a.project ? -1 : 1;
      return a.project.localeCompare(b.project);
    });
  }, [visible]);

  const availableCount = containers.filter((c) => c.updateAvailable).length;
  const showHostSelector = hosts.length > 1;

  function SortHeader({
    column,
    label,
    className,
  }: {
    column: SortKey;
    label: string;
    className?: string;
  }) {
    const active = sortKey === column;
    const Icon = !active ? ChevronsUpDown : sortDir === "asc" ? ArrowUp : ArrowDown;
    return (
      <TableHead className={className}>
        <button
          type="button"
          onClick={() => toggleSort(column)}
          aria-sort={active ? (sortDir === "asc" ? "ascending" : "descending") : "none"}
          className={cn(
            "inline-flex items-center gap-1 select-none transition-colors hover:text-foreground",
            active ? "text-foreground" : "text-muted-foreground",
          )}
        >
          {label}
          <Icon className={cn("h-3.5 w-3.5", !active && "opacity-50")} />
        </button>
      </TableHead>
    );
  }

  // Status dot + name cell content, shared by flat and grouped rows.
  function NameCell({ c }: { c: Container }) {
    return (
      <div className="flex items-center gap-2">
        <span
          className={cn(
            "h-2 w-2 rounded-full",
            c.running ? "bg-emerald-500" : "bg-muted-foreground/40",
          )}
          title={c.running ? "running" : "stopped"}
        />
        {c.name}
      </div>
    );
  }

  // The six common cells (name, image, digest, status, auto, action) shared by
  // the flat and grouped table rows. The flat aggregate view prepends a host
  // cell separately.
  function rowCells(c: Container) {
    const status = (c.status as StatusKey) || "unknown";
    const key = rowKey(c);
    return (
      <>
        <TableCell className="font-medium">
          <NameCell c={c} />
        </TableCell>
        <TableCell className="text-sm">
          {c.imageName}
          {c.imageTag && <span className="text-muted-foreground">:{c.imageTag}</span>}
        </TableCell>
        <TableCell className="font-mono text-xs text-muted-foreground">
          {shortDigest(c.currentDigest)}
        </TableCell>
        <TableCell>
          <Badge variant={statusVariant[status]}>{t(`status.${status}`)}</Badge>
        </TableCell>
        <TableCell className="text-center">
          <Switch
            checked={c.autoUpdate}
            disabled={c.labelEnabled}
            onCheckedChange={(v) => onToggleAuto(c, v)}
            title={c.labelEnabled ? t("containers.labelManaged") : undefined}
          />
        </TableCell>
        <TableCell className="text-right">
          <Button
            size="sm"
            variant="outline"
            disabled={busyKey === key || !c.updateAvailable}
            onClick={() => setConfirm({ kind: "one", target: c })}
          >
            {busyKey === key ? <Loader2 className="h-4 w-4 animate-spin" /> : t("containers.update")}
          </Button>
        </TableCell>
      </>
    );
  }

  // Mobile card body shared by flat and grouped card lists. `showHost` adds the
  // host badge (flat aggregate view only — grouped cards carry it in the header).
  function CardBody({ c, showHost }: { c: Container; showHost: boolean }) {
    const status = (c.status as StatusKey) || "unknown";
    const key = rowKey(c);
    return (
      <>
        <div className="flex items-start justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={cn(
                "h-2 w-2 shrink-0 rounded-full",
                c.running ? "bg-emerald-500" : "bg-muted-foreground/40",
              )}
              title={c.running ? "running" : "stopped"}
            />
            <span className="truncate font-semibold">{c.name}</span>
          </div>
          <Badge variant={statusVariant[status]}>{t(`status.${status}`)}</Badge>
        </div>

        {showHost && (
          <div className="mt-2">
            <Badge variant="muted">{c.hostName}</Badge>
          </div>
        )}

        <div className="mt-2 break-all text-sm">
          {c.imageName}
          {c.imageTag && <span className="text-muted-foreground">:{c.imageTag}</span>}
        </div>
        <div className="mt-1 font-mono text-xs text-muted-foreground">
          {shortDigest(c.currentDigest)}
        </div>

        <div className="mt-3 flex items-center justify-between gap-3 border-t border-border/60 pt-3">
          <label className="flex items-center gap-2 text-sm text-muted-foreground">
            <Switch
              checked={c.autoUpdate}
              disabled={c.labelEnabled}
              onCheckedChange={(v) => onToggleAuto(c, v)}
              title={c.labelEnabled ? t("containers.labelManaged") : undefined}
            />
            {t("containers.col.auto")}
          </label>
          <Button
            size="sm"
            variant="outline"
            disabled={busyKey === key || !c.updateAvailable}
            onClick={() => setConfirm({ kind: "one", target: c })}
          >
            {busyKey === key ? <Loader2 className="h-4 w-4 animate-spin" /> : t("containers.update")}
          </Button>
        </div>
      </>
    );
  }

  // Group header content (project icon/name, host badge, service count, updates
  // indicator, collapse chevron, "update stack" button). Used by both the table
  // header row and the mobile card header.
  function GroupHeading({ g, isCollapsed }: { g: Group; isCollapsed: boolean }) {
    const Chevron = isCollapsed ? ChevronRight : ChevronDown;
    const Icon = g.project ? Boxes : Package;
    return (
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={() => toggleCollapse(g.key)}
          className="inline-flex items-center gap-2 text-left font-semibold hover:text-foreground"
          aria-expanded={!isCollapsed}
        >
          <Chevron className="h-4 w-4 text-muted-foreground" />
          <Icon className="h-4 w-4 text-muted-foreground" />
          <span>{g.project || t("containers.independent")}</span>
        </button>
        {aggregate && <Badge variant="muted">{g.hostName}</Badge>}
        <span className="text-xs text-muted-foreground">
          {t("containers.stackCount", { count: g.containers.length })}
        </span>
        {g.availableCount > 0 && (
          <Badge variant="warning" className="gap-1">
            <ArrowUpCircle className="h-3 w-3" />
            {g.availableCount}
          </Badge>
        )}
        {g.failedCount > 0 && <Badge variant="destructive">{g.failedCount}</Badge>}
        <div className="ml-auto">
          {g.availableCount > 0 && (
            <Button
              size="sm"
              variant="outline"
              disabled={busyGroup === g.key || detecting}
              onClick={() => setConfirm({ kind: "stack", group: g })}
            >
              {busyGroup === g.key ? (
                <Loader2 className="mr-2 h-4 w-4 animate-spin" />
              ) : (
                <ArrowUpCircle className="mr-2 h-4 w-4" />
              )}
              {t("containers.updateStack")}
            </Button>
          )}
        </div>
      </div>
    );
  }

  function PlanItemRow({ item }: { item: UpdatePlanItem }) {
    const decision = item.decision;
    return (
      <div className="grid gap-2 border-t border-border/60 py-3 first:border-t-0 md:grid-cols-[1.2fr_1.4fr_1fr_auto] md:items-center">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium">{item.containerName}</span>
            {aggregate && <Badge variant="muted">{item.hostName}</Badge>}
            {item.composeProject && <Badge variant="muted">{item.composeProject}</Badge>}
          </div>
          {item.error && <p className="mt-1 text-xs text-bad">{item.error}</p>}
        </div>
        <div className="break-all text-sm">
          {item.imageName}
          {item.imageTag && <span className="text-muted-foreground">:{item.imageTag}</span>}
        </div>
        <div className="font-mono text-xs text-muted-foreground">
          {shortDigest(item.currentDigest)}
          {item.targetDigest && <> → {shortDigest(item.targetDigest)}</>}
        </div>
        <div className="flex flex-wrap justify-start gap-2 md:justify-end">
          <Badge variant={decisionVariant[decision] ?? "muted"}>
            {t(`preflight.decision.${decision}`)}
          </Badge>
          <Badge variant={item.credentialStatus === "configured" ? "success" : "muted"}>
            {t(`preflight.credential.${item.credentialStatus}`)}
          </Badge>
        </div>
      </div>
    );
  }

  function PlanPanel({ data, compact = false }: { data: UpdatePlanResponse; compact?: boolean }) {
    return (
      <div className={cn("rounded-2xl border border-border/70 bg-card", compact ? "p-3" : "p-4")}>
        <div className="flex flex-wrap items-center gap-2">
          <ClipboardCheck className="h-4 w-4 text-muted-foreground" />
          <span className="font-semibold">{t("preflight.title")}</span>
          <Badge variant="muted">{t("preflight.total", { count: data.summary.total })}</Badge>
          <Badge variant="warning">{t("preflight.updates", { count: data.summary.updates })}</Badge>
          {data.summary.pendingApproval > 0 && (
            <Badge variant="warning">{t("preflight.pending", { count: data.summary.pendingApproval })}</Badge>
          )}
          {data.summary.detectFailed > 0 && (
            <Badge variant="destructive">{t("preflight.failed", { count: data.summary.detectFailed })}</Badge>
          )}
        </div>
        <div className="mt-3">
          {data.items.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("preflight.empty")}</p>
          ) : (
            data.items.map((item) => (
              <PlanItemRow key={`${item.hostId}/${item.containerName}`} item={item} />
            ))
          )}
        </div>
      </div>
    );
  }

  // Column count for full-width rows (group headers, empty/loading) in each mode.
  const flatColSpan = aggregate ? 7 : 6;

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.containers")}</h1>
          <p className="text-sm text-muted-foreground">
            {t("containers.summary", { total: containers.length, available: availableCount })}
            {lastChecked && ` · ${t("containers.lastChecked")}: ${formatTime(lastChecked)}`}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {showHostSelector && (
            <Select value={String(hostId)} onValueChange={(v) => setSelectedHostId(Number(v))}>
              <SelectTrigger className="h-9 w-40">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={String(ALL_HOSTS_ID)}>{t("common.allHosts")}</SelectItem>
                {hosts.map((h) => (
                  <SelectItem key={h.id} value={String(h.id)}>
                    {h.name}
                    {!h.connected && h.id !== LOCAL_HOST_ID ? ` (${t("hosts.offline")})` : ""}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
          <Input
            placeholder={t("containers.search")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            className="h-9 w-44"
          />
          {/* Mobile-only sort control: the card list has no clickable column
              headers, so expose sorting here. Hidden on md+ where the table
              header handles it. */}
          <Select value={sortKey} onValueChange={(v) => setSortKey(v as SortKey)}>
            <SelectTrigger className="h-9 w-36 md:hidden">
              <SelectValue placeholder={t("containers.sortBy", { col: "" })} />
            </SelectTrigger>
            <SelectContent>
              {!hasCompose && aggregate && (
                <SelectItem value="host">{t("containers.col.host")}</SelectItem>
              )}
              <SelectItem value="name">{t("containers.col.name")}</SelectItem>
              <SelectItem value="image">{t("containers.col.image")}</SelectItem>
              <SelectItem value="status">{t("containers.col.status")}</SelectItem>
            </SelectContent>
          </Select>
          <Button variant="outline" onClick={onDetect} disabled={detecting}>
            {detecting ? <Loader2 className="mr-2 h-4 w-4 animate-spin" /> : <RefreshCw className="mr-2 h-4 w-4" />}
            {t("containers.detectNow")}
          </Button>
          {canPreflight && (
            <Button variant="outline" onClick={onPreflight} disabled={planning || detecting}>
              {planning ? (
                <Loader2 className="mr-2 h-4 w-4 animate-spin" />
              ) : (
                <ClipboardCheck className="mr-2 h-4 w-4" />
              )}
              {t("preflight.run")}
            </Button>
          )}
          <Button onClick={() => setConfirm({ kind: "all" })} disabled={detecting || availableCount === 0}>
            <ArrowUpCircle className="mr-2 h-4 w-4" />
            {t("containers.updateAll")} {availableCount > 0 && `(${availableCount})`}
          </Button>
        </div>
      </div>

      {plan && <PlanPanel data={plan} />}

      {/* Desktop table */}
      <div className="hidden overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] md:block dark:shadow-black/20">
        <Table>
          <TableHeader>
            <TableRow>
              {!hasCompose && aggregate && (
                <SortHeader column="host" label={t("containers.col.host")} />
              )}
              <SortHeader column="name" label={t("containers.col.name")} />
              <SortHeader column="image" label={t("containers.col.image")} />
              <SortHeader column="digest" label={t("containers.col.digest")} />
              <SortHeader column="status" label={t("containers.col.status")} />
              <TableHead className="text-center">{t("containers.col.auto")}</TableHead>
              <TableHead className="text-right">{t("containers.col.actions")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {loading ? (
              <TableRow>
                <TableCell colSpan={flatColSpan} className="h-24 text-center text-muted-foreground">
                  <Loader2 className="mx-auto h-5 w-5 animate-spin" />
                </TableCell>
              </TableRow>
            ) : visible.length === 0 ? (
              <TableRow>
                <TableCell colSpan={flatColSpan} className="h-24 text-center text-muted-foreground">
                  {t("containers.empty")}
                </TableCell>
              </TableRow>
            ) : hasCompose ? (
              // Grouped view: a header row per stack, then its containers. Host
              // is carried in the header, so rows have a fixed 6 columns.
              groups.map((g) => {
                const isCollapsed = collapsed.has(g.key);
                return (
                  <Fragment key={g.key}>
                    <TableRow className="bg-muted/40 hover:bg-muted/40">
                      <TableCell colSpan={6} className="py-2">
                        <GroupHeading g={g} isCollapsed={isCollapsed} />
                      </TableCell>
                    </TableRow>
                    {!isCollapsed &&
                      g.containers.map((c) => <TableRow key={rowKey(c)}>{rowCells(c)}</TableRow>)}
                  </Fragment>
                );
              })
            ) : (
              // Flat view (no Compose anywhere): identical to the original table,
              // with the host column shown in the aggregate view.
              visible.map((c) => (
                <TableRow key={rowKey(c)}>
                  {aggregate && (
                    <TableCell className="text-sm text-muted-foreground">
                      <Badge variant="muted">{c.hostName}</Badge>
                    </TableCell>
                  )}
                  {rowCells(c)}
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      {/* Mobile card list: the wide table is unreadable on a phone, so below md
          each container renders as a stacked card. In grouped mode a stack
          heading card precedes each stack's containers. */}
      <div className="space-y-3 md:hidden">
        {loading ? (
          <div className="flex h-24 items-center justify-center rounded-2xl border border-border/70 bg-card text-muted-foreground">
            <Loader2 className="h-5 w-5 animate-spin" />
          </div>
        ) : visible.length === 0 ? (
          <div className="flex h-24 items-center justify-center rounded-2xl border border-border/70 bg-card text-center text-muted-foreground">
            {t("containers.empty")}
          </div>
        ) : hasCompose ? (
          groups.map((g) => {
            const isCollapsed = collapsed.has(g.key);
            return (
              <div key={g.key} className="space-y-3">
                <div className="rounded-2xl border border-border/70 bg-muted/40 p-3">
                  <GroupHeading g={g} isCollapsed={isCollapsed} />
                </div>
                {!isCollapsed &&
                  g.containers.map((c) => (
                    <div
                      key={rowKey(c)}
                      className="ml-3 rounded-2xl border border-border/70 bg-card p-4 shadow-sm shadow-black/[0.03] dark:shadow-black/20"
                    >
                      <CardBody c={c} showHost={false} />
                    </div>
                  ))}
              </div>
            );
          })
        ) : (
          visible.map((c) => (
            <div
              key={rowKey(c)}
              className="rounded-2xl border border-border/70 bg-card p-4 shadow-sm shadow-black/[0.03] dark:shadow-black/20"
            >
              <CardBody c={c} showHost={aggregate} />
            </div>
          ))
        )}
      </div>

      <Dialog open={!!confirm} onOpenChange={(o) => !o && setConfirm(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {confirm?.kind === "all"
                ? t("containers.confirmAllTitle")
                : confirm?.kind === "stack"
                  ? t("containers.confirmStackTitle")
                  : t("containers.confirmTitle")}
            </DialogTitle>
            <DialogDescription>
              {confirm?.kind === "all"
                ? t("containers.confirmAllBody", { count: availableCount })
                : confirm?.kind === "stack"
                  ? t("containers.confirmStackBody", {
                      project: confirm.group.project || t("containers.independent"),
                      count: confirm.group.availableCount,
                    })
                  : t("containers.confirmBody", { name: confirm?.target?.name ?? "" })}
            </DialogDescription>
          </DialogHeader>
          {confirm?.kind === "stack" && canPreflight && (
            <div className="max-h-80 overflow-y-auto">
              {confirmPlanning ? (
                <div className="flex h-20 items-center justify-center text-muted-foreground">
                  <Loader2 className="h-5 w-5 animate-spin" />
                </div>
              ) : confirmPlan ? (
                <PlanPanel data={confirmPlan} compact />
              ) : null}
            </div>
          )}
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirm(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              onClick={() => {
                const c = confirm;
                setConfirm(null);
                if (c?.kind === "all") doUpdateAll();
                else if (c?.kind === "stack") doUpdateStack(c.group);
                else if (c?.target) doUpdate(c.target);
              }}
            >
              {t("containers.confirmUpdate")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
