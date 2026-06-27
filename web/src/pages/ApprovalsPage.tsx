import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, X, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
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
import { api, ApiError, type Approval } from "@/lib/api";
import { useSSE } from "@/lib/useSSE";
import { shortDigest, formatTime } from "@/lib/utils";

export function ApprovalsPage() {
  const { t } = useTranslation();
  const [approvals, setApprovals] = useState<Approval[]>([]);
  const [hosts, setHosts] = useState<Record<number, string>>({});
  const [loading, setLoading] = useState(true);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [confirm, setConfirm] = useState<{ kind: "approve" | "reject"; a: Approval } | null>(null);

  const load = useCallback(async () => {
    try {
      const [res, hostRes] = await Promise.all([api.approvals(), api.hosts()]);
      setApprovals(res.approvals ?? []);
      const map: Record<number, string> = {};
      for (const h of hostRes.hosts ?? []) map[h.id] = h.name;
      setHosts(map);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  useSSE((evt) => {
    if (evt.type === "containers.dirty" || evt.type === "update.finished") load();
  }, true);

  async function approve(a: Approval) {
    setBusyId(a.ID);
    try {
      const res = await api.approve(a.ID);
      if (res.result === "success") {
        toast.success(t("approvals.approved", { name: a.ContainerName }));
      } else if (res.result === "rolled_back") {
        toast.warning(t("result.rolled_back"));
      } else if (res.result === "failed") {
        toast.error(t("containers.updateFailed", { name: a.ContainerName, msg: res.message ?? "" }));
      }
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function reject(a: Approval) {
    setBusyId(a.ID);
    try {
      await api.reject(a.ID);
      toast.success(t("approvals.rejected", { name: a.ContainerName }));
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  }

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.approvals")}</h1>
        <p className="text-sm text-muted-foreground">{t("approvals.subtitle")}</p>
      </div>

      <div className="overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] dark:shadow-black/20">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t("approvals.col.requested")}</TableHead>
              <TableHead>{t("approvals.col.host")}</TableHead>
              <TableHead>{t("approvals.col.container")}</TableHead>
              <TableHead>{t("approvals.col.change")}</TableHead>
              <TableHead className="text-right">{t("approvals.col.actions")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {loading ? (
              <TableRow>
                <TableCell colSpan={5} className="h-24 text-center text-muted-foreground">
                  <Loader2 className="mx-auto h-5 w-5 animate-spin" />
                </TableCell>
              </TableRow>
            ) : approvals.length === 0 ? (
              <TableRow>
                <TableCell colSpan={5} className="h-24 text-center text-muted-foreground">
                  {t("approvals.empty")}
                </TableCell>
              </TableRow>
            ) : (
              approvals.map((a) => (
                <TableRow key={a.ID}>
                  <TableCell className="whitespace-nowrap text-sm text-muted-foreground">
                    {formatTime(a.CreatedAt)}
                  </TableCell>
                  <TableCell className="text-sm">{hosts[a.HostID] ?? `#${a.HostID}`}</TableCell>
                  <TableCell className="font-medium">
                    {a.ContainerName}
                    <div className="text-xs text-muted-foreground">{a.ImageName}</div>
                  </TableCell>
                  <TableCell className="font-mono text-xs">
                    {shortDigest(a.FromDigest)}
                    {" → "}
                    {shortDigest(a.ToDigest)}
                  </TableCell>
                  <TableCell className="text-right">
                    <div className="flex justify-end gap-2">
                      <Button
                        size="sm"
                        disabled={busyId === a.ID}
                        onClick={() => setConfirm({ kind: "approve", a })}
                      >
                        {busyId === a.ID ? (
                          <Loader2 className="h-4 w-4 animate-spin" />
                        ) : (
                          <Check className="mr-1 h-4 w-4" />
                        )}
                        {t("approvals.approve")}
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={busyId === a.ID}
                        onClick={() => setConfirm({ kind: "reject", a })}
                      >
                        <X className="mr-1 h-4 w-4" />
                        {t("approvals.reject")}
                      </Button>
                    </div>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      <Dialog open={!!confirm} onOpenChange={(o) => !o && setConfirm(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {confirm?.kind === "approve" ? t("approvals.approveTitle") : t("approvals.rejectTitle")}
            </DialogTitle>
            <DialogDescription>
              {confirm?.kind === "approve"
                ? t("approvals.approveBody", { name: confirm?.a.ContainerName ?? "" })
                : t("approvals.rejectBody", { name: confirm?.a.ContainerName ?? "" })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirm(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant={confirm?.kind === "reject" ? "destructive" : "default"}
              onClick={() => {
                const c = confirm;
                setConfirm(null);
                if (!c) return;
                if (c.kind === "approve") approve(c.a);
                else reject(c.a);
              }}
            >
              {confirm?.kind === "approve" ? t("approvals.approve") : t("approvals.reject")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
