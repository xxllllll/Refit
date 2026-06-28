import { useCallback, useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  Boxes,
  CheckCircle2,
  Clock3,
  Server,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { toast } from "@/components/ui/sonner";
import {
  ALL_HOSTS_ID,
  api,
  roleAtLeast,
  type Approval,
  type AuditEvent,
  type Container,
  type DetectionRun,
  type Host,
  type Settings,
  type UpdateEvent,
} from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useSSE } from "@/lib/useSSE";
import { formatTime, shortDigest } from "@/lib/utils";
import {
  actionVariant,
  applyResult,
  buildAttention,
  buildHostRows,
  buildMetrics,
  isRejected,
  reloadEvents,
  resultVariant,
  type AttentionItem,
  type BadgeKind,
  type HostRow,
} from "@/pages/dashboardModel";

export function DashboardPage() {
  const { t } = useTranslation();
  const { user } = useAuth();
  const canViewAudit = roleAtLeast(user?.role, "admin");
  const [hosts, setHosts] = useState<Host[]>([]);
  const [containers, setContainers] = useState<Container[]>([]);
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const [events, setEvents] = useState<UpdateEvent[]>([]);
  const [auditEvents, setAuditEvents] = useState<AuditEvent[]>([]);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [lastDetection, setLastDetection] = useState<DetectionRun | undefined>();
  const [loading, setLoading] = useState(true);

  const load = useCallback(async (showLoading = false) => {
    if (showLoading) setLoading(true);
    const [hostRes, containerRes, approvalRes, historyRes, settingsRes, auditRes] =
      await Promise.allSettled([
        api.hosts(),
        api.containers(ALL_HOSTS_ID),
        api.approvals(),
        api.history(1),
        api.getSettings(),
        canViewAudit ? api.audit(1) : Promise.resolve(null),
      ]);
    applyResult(hostRes, (v) => setHosts(v.hosts ?? []));
    applyResult(containerRes, (v) => {
      setContainers(v.containers ?? []);
      setLastDetection(v.lastDetection);
    });
    applyResult(approvalRes, (v) => setApprovals(v.approvals ?? []));
    applyResult(historyRes, (v) => setEvents(v.events ?? []));
    applyResult(settingsRes, setSettings);
    applyResult(auditRes, (v) => setAuditEvents(v?.events ?? []));
    if ([hostRes, containerRes, approvalRes, historyRes, settingsRes, auditRes].some(isRejected)) {
      toast.error(t("dashboard.loadFailed"));
    }
    setLoading(false);
  }, [canViewAudit, t]);

  useEffect(() => { void load(true); }, [load]);
  useSSE((evt) => { if (reloadEvents.has(evt.type)) void load(false); }, true);

  const metrics = useMemo(
    () => buildMetrics(hosts, containers, approvals),
    [hosts, containers, approvals],
  );
  const hostRows = useMemo(
    () => buildHostRows(hosts, containers, approvals),
    [hosts, containers, approvals],
  );
  const attention = useMemo(
    () => buildAttention(hosts, containers, approvals, t),
    [hosts, containers, approvals, t],
  );

  return (
    <div className="space-y-6">
      <PageHeader loading={loading} lastDetection={lastDetection} />
      <SummaryGrid metrics={metrics} lastDetection={lastDetection} />
      <div className="grid gap-6 xl:grid-cols-[minmax(0,1.3fr)_minmax(320px,0.7fr)]">
        <AttentionCard items={attention} loading={loading} />
        <PolicyCard settings={settings} loading={loading} />
      </div>
      <HostOverview rows={hostRows} loading={loading} />
      <div className="grid gap-6 xl:grid-cols-2">
        <ActivityCard events={events.slice(0, 6)} loading={loading} />
        {canViewAudit && <AuditCard events={auditEvents.slice(0, 6)} loading={loading} />}
      </div>
    </div>
  );
}

function PageHeader({ loading, lastDetection }: { loading: boolean; lastDetection?: DetectionRun }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3 lg:flex-row lg:items-end lg:justify-between">
      <div>
        <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.dashboard")}</h1>
        <p className="text-sm text-muted-foreground">{t("dashboard.subtitle")}</p>
      </div>
      <Badge variant={loading ? "muted" : "info"} className="w-fit gap-1.5">
        <Clock3 className="h-3.5 w-3.5" />
        {t("dashboard.lastDetection", { time: formatTime(lastDetection?.FinishedAt ?? "") })}
      </Badge>
    </div>
  );
}

function SummaryGrid({ metrics, lastDetection }: { metrics: ReturnType<typeof buildMetrics>; lastDetection?: DetectionRun }) {
  const { t } = useTranslation();
  const cards = [
    [Server, "dashboard.metric.hosts", metrics.hosts, t("dashboard.metric.hostState", { online: metrics.online, offline: metrics.offline }), "info"],
    [Boxes, "dashboard.metric.containers", metrics.containers, t("dashboard.metric.updates", { count: metrics.updates }), "warning"],
    [AlertTriangle, "dashboard.metric.failed", metrics.failed, t("dashboard.metric.approvals", { count: metrics.approvals }), "destructive"],
    [Activity, "dashboard.metric.checked", lastDetection?.Checked ?? 0, t("dashboard.metric.found", { count: lastDetection?.Found ?? 0 }), "success"],
  ] as const;
  return <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">{cards.map(([Icon, key, value, hint, variant]) => <MetricCard key={key} icon={Icon} title={t(key)} value={value} hint={hint} variant={variant} />)}</div>;
}

function MetricCard({ icon: Icon, title, value, hint, variant }: { icon: typeof Server; title: string; value: number; hint: string; variant: BadgeKind }) {
  return <Card><CardHeader className="flex-row items-center justify-between space-y-0 pb-2"><CardTitle className="text-sm text-muted-foreground">{title}</CardTitle><Badge variant={variant}><Icon className="h-3.5 w-3.5" /></Badge></CardHeader><CardContent><div className="text-3xl font-extrabold">{value}</div><p className="text-xs text-muted-foreground">{hint}</p></CardContent></Card>;
}

function AttentionCard({ items, loading }: { items: AttentionItem[]; loading: boolean }) {
  const { t } = useTranslation();
  const shown = items.slice(0, 8);
  return <Card><CardHeader><CardTitle>{t("dashboard.attention.title")}</CardTitle></CardHeader><CardContent className="space-y-3">{loading ? <MutedText text={t("common.loading")} /> : shown.length === 0 ? <EmptyState icon={CheckCircle2} text={t("dashboard.attention.empty")} /> : shown.map((item) => <AttentionRow key={item.key} item={item} />)}{items.length > shown.length && <MutedText text={t("dashboard.attention.more", { count: items.length - shown.length })} />}</CardContent></Card>;
}

function AttentionRow({ item }: { item: AttentionItem }) {
  const { t } = useTranslation();
  return <Link to={item.to} className="flex items-center justify-between rounded-xl border border-border/60 p-3 transition-colors hover:bg-accent/40"><div className="min-w-0"><div className="truncate font-semibold">{item.title}</div><div className="text-xs text-muted-foreground">{item.detail}</div></div><Badge variant={actionVariant[item.kind]}>{t(`dashboard.attention.kind.${item.kind}`)}</Badge></Link>;
}

function PolicyCard({ settings, loading }: { settings: Settings | null; loading: boolean }) {
  const { t } = useTranslation();
  const rows = settings ? [
    ["approval", settings.approvalRequired], ["health", settings.healthCheck],
    ["windows", settings.maintenanceWindows.length], ["notify", settings.notificationUrls.length],
  ] as const : [];
  return <Card><CardHeader><CardTitle>{t("dashboard.policy.title")}</CardTitle></CardHeader><CardContent className="space-y-3">{loading || !settings ? <MutedText text={t("common.loading")} /> : rows.map(([key, value]) => <div key={key} className="flex items-center justify-between"><span className="text-sm text-muted-foreground">{t(`dashboard.policy.${key}`)}</span><PolicyValue value={value} /></div>)}<LinkButton to="/settings" label={t("dashboard.viewSettings")} /></CardContent></Card>;
}

function PolicyValue({ value }: { value: boolean | number }) {
  const { t } = useTranslation();
  if (typeof value === "number") return <Badge variant={value > 0 ? "info" : "muted"}>{value}</Badge>;
  return <Badge variant={value ? "success" : "muted"}>{t(value ? "dashboard.enabled" : "dashboard.disabled")}</Badge>;
}

function HostOverview({ rows, loading }: { rows: HostRow[]; loading: boolean }) {
  const { t } = useTranslation();
  return <Card><CardHeader className="flex-row items-center justify-between"><CardTitle>{t("dashboard.hosts.title")}</CardTitle><LinkButton to="/hosts" label={t("dashboard.viewHosts")} /></CardHeader><CardContent className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">{loading ? <MutedText text={t("common.loading")} /> : rows.map((r) => <HostTile key={r.host.id} row={r} />)}</CardContent></Card>;
}

function HostTile({ row }: { row: HostRow }) {
  const { t } = useTranslation();
  return <div className="rounded-xl border border-border/70 p-4"><div className="flex items-start justify-between gap-3"><div><div className="font-semibold">{row.host.name}</div><div className="text-xs text-muted-foreground">{t(`hosts.${row.host.kind}`)}</div></div><Badge variant={row.host.connected ? "success" : "destructive"}>{t(row.host.connected ? "hosts.online" : "hosts.offline")}</Badge></div><div className="mt-4 grid grid-cols-4 gap-2 text-center text-xs"><MiniStat label={t("dashboard.hosts.containers")} value={row.containers} /><MiniStat label={t("dashboard.hosts.updates")} value={row.updates} /><MiniStat label={t("dashboard.hosts.failed")} value={row.failed} /><MiniStat label={t("dashboard.hosts.approvals")} value={row.approvals} /></div></div>;
}

function MiniStat({ label, value }: { label: string; value: number }) {
  return <div><div className="text-lg font-bold">{value}</div><div className="text-muted-foreground">{label}</div></div>;
}

function ActivityCard({ events, loading }: { events: UpdateEvent[]; loading: boolean }) {
  const { t } = useTranslation();
  return <ListCard title={t("dashboard.activity.title")} to="/history" link={t("dashboard.viewHistory")} loading={loading} empty={t("history.empty")}>{events.map((e) => <EventRow key={e.ID} event={e} />)}</ListCard>;
}

function EventRow({ event: e }: { event: UpdateEvent }) {
  const { t } = useTranslation();
  const change = e.FromDigest || e.ToDigest ? `${shortDigest(e.FromDigest)} → ${shortDigest(e.ToDigest)}` : "—";
  return <div className="flex items-center justify-between gap-3 rounded-xl border border-border/60 p-3"><div className="min-w-0"><div className="truncate font-semibold">{e.ContainerName}</div><div className="text-xs text-muted-foreground">{formatTime(e.CreatedAt)} · {change}</div></div><Badge variant={resultVariant[e.Result] ?? "muted"}>{t(`result.${e.Result}`)}</Badge></div>;
}

function AuditCard({ events, loading }: { events: AuditEvent[]; loading: boolean }) {
  const { t } = useTranslation();
  return <ListCard title={t("dashboard.audit.title")} to="/history" link={t("dashboard.viewHistory")} loading={loading} empty={t("audit.empty")}>{events.map((e) => <div key={e.ID} className="rounded-xl border border-border/60 p-3"><div className="font-semibold">{t(`audit.action.${e.Action}`, { defaultValue: e.Action })}</div><div className="text-xs text-muted-foreground">{formatTime(e.CreatedAt)} · {e.ActorName || t("common.none")}</div></div>)}</ListCard>;
}

function ListCard({ title, to, link, loading, empty, children }: { title: string; to: string; link: string; loading: boolean; empty: string; children: React.ReactNode }) {
  const hasItems = Array.isArray(children) ? children.length > 0 : !!children;
  return <Card><CardHeader className="flex-row items-center justify-between"><CardTitle>{title}</CardTitle><LinkButton to={to} label={link} /></CardHeader><CardContent className="space-y-3">{loading ? <MutedText text="…" /> : hasItems ? children : <MutedText text={empty} />}</CardContent></Card>;
}

function EmptyState({ icon: Icon, text }: { icon: typeof CheckCircle2; text: string }) {
  return <div className="flex items-center gap-3 rounded-xl border border-border/60 p-4 text-sm text-muted-foreground"><Icon className="h-5 w-5 text-ok" />{text}</div>;
}

function MutedText({ text }: { text: string }) { return <p className="text-sm text-muted-foreground">{text}</p>; }

function LinkButton({ to, label }: { to: string; label: string }) {
  return <Link to={to} className="inline-flex items-center gap-1 text-sm font-semibold text-primary hover:underline"><span>{label}</span><ArrowRight className="h-4 w-4" /></Link>;
}
