import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft, ChevronRight, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { toast } from "@/components/ui/sonner";
import { api, roleAtLeast, type AuditEvent, type UpdateEvent } from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { shortDigest, formatTime } from "@/lib/utils";

const resultVariant: Record<string, "success" | "destructive" | "muted"> = {
  success: "success",
  failed: "destructive",
  skipped: "muted",
};

export function HistoryPage() {
  const { t } = useTranslation();
  const { user } = useAuth();
  const [events, setEvents] = useState<UpdateEvent[]>([]);
  const [auditEvents, setAuditEvents] = useState<AuditEvent[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(50);
  const [loading, setLoading] = useState(true);
  const [view, setView] = useState<"updates" | "audit">("updates");

  const canViewAudit = roleAtLeast(user?.role, "admin");

  const load = useCallback(async (p: number, activeView = view) => {
    setLoading(true);
    try {
      const res = activeView === "audit" ? await api.audit(p) : await api.history(p);
      if (activeView === "audit") {
        setAuditEvents((res.events as AuditEvent[]) ?? []);
      } else {
        setEvents((res.events as UpdateEvent[]) ?? []);
      }
      setTotal(res.total);
      setPageSize(res.pageSize);
      setPage(res.page);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "failed to load history");
    } finally {
      setLoading(false);
    }
  }, [view]);

  useEffect(() => {
    if (view === "audit" && !canViewAudit) {
      setView("updates");
      return;
    }
    load(1, view);
  }, [load, view, canViewAudit]);

  const totalPages = Math.max(1, Math.ceil(total / pageSize));

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.history")}</h1>
        <p className="text-sm text-muted-foreground">{t("history.summary", { total })}</p>
      </div>

      <div className="flex gap-2">
        <Button
          variant={view === "updates" ? "default" : "outline"}
          onClick={() => setView("updates")}
        >
          {t("history.updates")}
        </Button>
        {canViewAudit && (
          <Button
            variant={view === "audit" ? "default" : "outline"}
            onClick={() => setView("audit")}
          >
            {t("audit.title")}
          </Button>
        )}
      </div>

      <div className="overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] dark:shadow-black/20">
        {view === "audit" ? (
          <AuditTable events={auditEvents} loading={loading} />
        ) : (
          <UpdateTable events={events} loading={loading} />
        )}
      </div>

      <div className="flex items-center justify-end gap-2">
        <span className="text-sm text-muted-foreground">
          {t("history.page", { page, totalPages })}
        </span>
        <Button
          variant="outline"
          size="icon"
          disabled={page <= 1}
          onClick={() => load(page - 1, view)}
        >
          <ChevronLeft className="h-4 w-4" />
        </Button>
        <Button
          variant="outline"
          size="icon"
          disabled={page >= totalPages}
          onClick={() => load(page + 1, view)}
        >
          <ChevronRight className="h-4 w-4" />
        </Button>
      </div>
    </div>
  );
}

function UpdateTable({ events, loading }: { events: UpdateEvent[]; loading: boolean }) {
  const { t } = useTranslation();
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>{t("history.col.time")}</TableHead>
          <TableHead>{t("history.col.container")}</TableHead>
          <TableHead>{t("history.col.change")}</TableHead>
          <TableHead>{t("history.col.trigger")}</TableHead>
          <TableHead>{t("history.col.result")}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {loading ? (
          <LoadingRow colSpan={5} />
        ) : events.length === 0 ? (
          <EmptyRow colSpan={5} label={t("history.empty")} />
        ) : (
          events.map((e) => <UpdateEventRow key={e.ID} event={e} />)
        )}
      </TableBody>
    </Table>
  );
}

function UpdateEventRow({ event: e }: { event: UpdateEvent }) {
  const { t } = useTranslation();
  return (
    <TableRow>
      <TableCell className="whitespace-nowrap text-sm text-muted-foreground">
        {formatTime(e.CreatedAt)}
      </TableCell>
      <TableCell className="font-medium">{e.ContainerName}</TableCell>
      <TableCell className="font-mono text-xs">
        {e.FromDigest || e.ToDigest ? (
          <span>
            {shortDigest(e.FromDigest)}{" → "}{shortDigest(e.ToDigest)}
          </span>
        ) : (
          <span className="text-muted-foreground">—</span>
        )}
      </TableCell>
      <TableCell>
        <span className="text-sm text-muted-foreground">{t(`trigger.${e.Trigger}`)}</span>
      </TableCell>
      <TableCell>
        <Badge variant={resultVariant[e.Result] ?? "muted"}>{t(`result.${e.Result}`)}</Badge>
        {e.Result === "failed" && e.Message && (
          <span className="ml-2 text-xs text-muted-foreground" title={e.Message}>
            {e.Message.length > 40 ? e.Message.slice(0, 40) + "…" : e.Message}
          </span>
        )}
      </TableCell>
    </TableRow>
  );
}

function AuditTable({ events, loading }: { events: AuditEvent[]; loading: boolean }) {
  const { t } = useTranslation();
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>{t("history.col.time")}</TableHead>
          <TableHead>{t("audit.col.actor")}</TableHead>
          <TableHead>{t("audit.col.action")}</TableHead>
          <TableHead>{t("audit.col.resource")}</TableHead>
          <TableHead>{t("audit.col.summary")}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {loading ? (
          <LoadingRow colSpan={5} />
        ) : events.length === 0 ? (
          <EmptyRow colSpan={5} label={t("audit.empty")} />
        ) : (
          events.map((e) => (
            <TableRow key={e.ID}>
              <TableCell className="whitespace-nowrap text-sm text-muted-foreground">
                {formatTime(e.CreatedAt)}
              </TableCell>
              <TableCell>{e.ActorName || t("common.none")}</TableCell>
              <TableCell>
                <Badge variant="info">
                  {t(`audit.action.${e.Action}`, { defaultValue: e.Action })}
                </Badge>
              </TableCell>
              <TableCell className="text-sm text-muted-foreground">
                {e.Resource}
                {e.ResourceID && <span className="ml-1 font-mono text-xs">#{e.ResourceID}</span>}
              </TableCell>
              <TableCell>{e.Summary || t("common.none")}</TableCell>
            </TableRow>
          ))
        )}
      </TableBody>
    </Table>
  );
}

function LoadingRow({ colSpan }: { colSpan: number }) {
  return (
    <TableRow>
      <TableCell colSpan={colSpan} className="h-24 text-center text-muted-foreground">
        <Loader2 className="mx-auto h-5 w-5 animate-spin" />
      </TableCell>
    </TableRow>
  );
}

function EmptyRow({ colSpan, label }: { colSpan: number; label: string }) {
  return (
    <TableRow>
      <TableCell colSpan={colSpan} className="h-24 text-center text-muted-foreground">
        {label}
      </TableCell>
    </TableRow>
  );
}
