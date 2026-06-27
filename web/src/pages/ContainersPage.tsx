import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { RefreshCw, ArrowUpCircle, Loader2, ArrowUp, ArrowDown, ChevronsUpDown } from "lucide-react";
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
import { api, Container, Host, LOCAL_HOST_ID, ALL_HOSTS_ID } from "@/lib/api";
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

// Sortable columns. "host" is only meaningful (and shown) in the aggregate view.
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

// rowKey uniquely identifies a container across hosts. Container names are only
// unique per host, so the aggregate view must key by (hostId, name).
const rowKey = (c: Container) => `${c.hostId}/${c.name}`;

export function ContainersPage() {
  const { t } = useTranslation();
  const [hosts, setHosts] = useState<Host[]>([]);
  const [hostId, setHostId] = useState<number>(LOCAL_HOST_ID);
  const [containers, setContainers] = useState<Container[]>([]);
  const [loading, setLoading] = useState(true);
  const [detecting, setDetecting] = useState(false);
  const [filter, setFilter] = useState("");
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<{ kind: "one" | "all"; target?: Container } | null>(null);
  const [lastChecked, setLastChecked] = useState<string | null>(null);
  const [sortKey, setSortKey] = useState<SortKey>("name");
  const [sortDir, setSortDir] = useState<SortDir>("asc");

  const aggregate = hostId === ALL_HOSTS_ID;

  // Once the host list is known, default the view to "all hosts" when more than
  // one host is connected — seeing the full fleet is the natural default for a
  // multi-host setup. Single-host installs stay on the local host (no selector
  // is shown). appliedDefault guards this to first load so it never overrides a
  // host the user later picks by hand.
  const appliedDefault = useRef(false);
  useEffect(() => {
    api
      .hosts()
      .then((res) => {
        const list = res.hosts ?? [];
        setHosts(list);
        if (!appliedDefault.current && list.length > 1) {
          appliedDefault.current = true;
          setHostId(ALL_HOSTS_ID);
        }
      })
      .catch(() => setHosts([]));
  }, []);

  const load = useCallback(async () => {
    try {
      const res = await api.containers(hostId);
      setContainers(res.containers);
      setLastChecked(res.lastDetection?.FinishedAt ?? null);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "failed to load");
    } finally {
      setLoading(false);
    }
  }, [hostId]);

  useEffect(() => {
    setLoading(true);
    load();
  }, [load]);

  // Refetch when the backend signals the list is dirty (detect/update finished).
  useSSE((evt) => {
    if (evt.type === "containers.dirty" || evt.type === "update.finished") {
      load();
    }
    if (evt.type === "detect.started") setDetecting(true);
    if (evt.type === "detect.finished") setDetecting(false);
  }, true);

  async function onDetect() {
    setDetecting(true);
    try {
      const summary = await api.detect();
      toast.success(t("containers.detectDone", { checked: summary.checked, found: summary.found }));
      await load();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "detect failed");
    } finally {
      setDetecting(false);
    }
  }

  async function onToggleAuto(c: Container, value: boolean) {
    // Optimistic update, matched per (host, name) so the aggregate view doesn't
    // toggle a same-named container on another host.
    setContainers((prev) =>
      prev.map((x) => (x.hostId === c.hostId && x.name === c.name ? { ...x, autoUpdate: value } : x)),
    );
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

  function toggleSort(key: SortKey) {
    if (sortKey === key) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortKey(key);
      setSortDir("asc");
    }
  }

  const visible = useMemo(() => {
    const q = filter.toLowerCase();
    const filtered = containers.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.imageName.toLowerCase().includes(q) ||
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

  const colSpan = aggregate ? 7 : 6;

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
            <Select value={String(hostId)} onValueChange={(v) => setHostId(Number(v))}>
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
          <Select
            value={sortKey}
            onValueChange={(v) => setSortKey(v as SortKey)}
          >
            <SelectTrigger className="h-9 w-36 md:hidden">
              <SelectValue placeholder={t("containers.sortBy", { col: "" })} />
            </SelectTrigger>
            <SelectContent>
              {aggregate && (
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
          <Button
            onClick={() => setConfirm({ kind: "all" })}
            disabled={detecting || availableCount === 0}
          >
            <ArrowUpCircle className="mr-2 h-4 w-4" />
            {t("containers.updateAll")} {availableCount > 0 && `(${availableCount})`}
          </Button>
        </div>
      </div>

      <div className="hidden overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] md:block dark:shadow-black/20">
        <Table>
          <TableHeader>
            <TableRow>
              {aggregate && <SortHeader column="host" label={t("containers.col.host")} />}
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
                <TableCell colSpan={colSpan} className="h-24 text-center text-muted-foreground">
                  <Loader2 className="mx-auto h-5 w-5 animate-spin" />
                </TableCell>
              </TableRow>
            ) : visible.length === 0 ? (
              <TableRow>
                <TableCell colSpan={colSpan} className="h-24 text-center text-muted-foreground">
                  {t("containers.empty")}
                </TableCell>
              </TableRow>
            ) : (
              visible.map((c) => {
                const status = (c.status as StatusKey) || "unknown";
                const key = rowKey(c);
                return (
                  <TableRow key={key}>
                    {aggregate && (
                      <TableCell className="text-sm text-muted-foreground">
                        <Badge variant="muted">{c.hostName}</Badge>
                      </TableCell>
                    )}
                    <TableCell className="font-medium">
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
                    </TableCell>
                    <TableCell className="text-sm">
                      {c.imageName}
                      <span className="text-muted-foreground">:{c.imageTag}</span>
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
                        {busyKey === key ? (
                          <Loader2 className="h-4 w-4 animate-spin" />
                        ) : (
                          t("containers.update")
                        )}
                      </Button>
                    </TableCell>
                  </TableRow>
                );
              })
            )}
          </TableBody>
        </Table>
      </div>

      {/* Mobile card list: the wide table is unreadable on a phone, so below md
          each container renders as a stacked card with the same actions. */}
      <div className="space-y-3 md:hidden">
        {loading ? (
          <div className="flex h-24 items-center justify-center rounded-2xl border border-border/70 bg-card text-muted-foreground">
            <Loader2 className="h-5 w-5 animate-spin" />
          </div>
        ) : visible.length === 0 ? (
          <div className="flex h-24 items-center justify-center rounded-2xl border border-border/70 bg-card text-center text-muted-foreground">
            {t("containers.empty")}
          </div>
        ) : (
          visible.map((c) => {
            const status = (c.status as StatusKey) || "unknown";
            const key = rowKey(c);
            return (
              <div
                key={key}
                className="rounded-2xl border border-border/70 bg-card p-4 shadow-sm shadow-black/[0.03] dark:shadow-black/20"
              >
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

                {aggregate && (
                  <div className="mt-2">
                    <Badge variant="muted">{c.hostName}</Badge>
                  </div>
                )}

                <div className="mt-2 break-all text-sm">
                  {c.imageName}
                  <span className="text-muted-foreground">:{c.imageTag}</span>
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
                    {busyKey === key ? (
                      <Loader2 className="h-4 w-4 animate-spin" />
                    ) : (
                      t("containers.update")
                    )}
                  </Button>
                </div>
              </div>
            );
          })
        )}
      </div>

      <Dialog open={!!confirm} onOpenChange={(o) => !o && setConfirm(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {confirm?.kind === "all" ? t("containers.confirmAllTitle") : t("containers.confirmTitle")}
            </DialogTitle>
            <DialogDescription>
              {confirm?.kind === "all"
                ? t("containers.confirmAllBody", { count: availableCount })
                : t("containers.confirmBody", { name: confirm?.target?.name ?? "" })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirm(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              onClick={() => {
                const c = confirm;
                setConfirm(null);
                if (c?.kind === "all") doUpdateAll();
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
