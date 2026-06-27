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
import { api, UpdateEvent } from "@/lib/api";
import { shortDigest, formatTime } from "@/lib/utils";

const resultVariant: Record<string, "success" | "destructive" | "muted"> = {
  success: "success",
  failed: "destructive",
  skipped: "muted",
};

export function HistoryPage() {
  const { t } = useTranslation();
  const [events, setEvents] = useState<UpdateEvent[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(50);
  const [loading, setLoading] = useState(true);

  const load = useCallback(async (p: number) => {
    setLoading(true);
    try {
      const res = await api.history(p);
      setEvents(res.events ?? []);
      setTotal(res.total);
      setPageSize(res.pageSize);
      setPage(res.page);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "failed to load history");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load(1);
  }, [load]);

  const totalPages = Math.max(1, Math.ceil(total / pageSize));

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.history")}</h1>
        <p className="text-sm text-muted-foreground">{t("history.summary", { total })}</p>
      </div>

      <div className="overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] dark:shadow-black/20">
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
              <TableRow>
                <TableCell colSpan={5} className="h-24 text-center text-muted-foreground">
                  <Loader2 className="mx-auto h-5 w-5 animate-spin" />
                </TableCell>
              </TableRow>
            ) : events.length === 0 ? (
              <TableRow>
                <TableCell colSpan={5} className="h-24 text-center text-muted-foreground">
                  {t("history.empty")}
                </TableCell>
              </TableRow>
            ) : (
              events.map((e) => (
                <TableRow key={e.ID}>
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
                    <Badge variant={resultVariant[e.Result] ?? "muted"}>
                      {t(`result.${e.Result}`)}
                    </Badge>
                    {e.Result === "failed" && e.Message && (
                      <span className="ml-2 text-xs text-muted-foreground" title={e.Message}>
                        {e.Message.length > 40 ? e.Message.slice(0, 40) + "…" : e.Message}
                      </span>
                    )}
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      <div className="flex items-center justify-end gap-2">
        <span className="text-sm text-muted-foreground">
          {t("history.page", { page, totalPages })}
        </span>
        <Button
          variant="outline"
          size="icon"
          disabled={page <= 1}
          onClick={() => load(page - 1)}
        >
          <ChevronLeft className="h-4 w-4" />
        </Button>
        <Button
          variant="outline"
          size="icon"
          disabled={page >= totalPages}
          onClick={() => load(page + 1)}
        >
          <ChevronRight className="h-4 w-4" />
        </Button>
      </div>
    </div>
  );
}
