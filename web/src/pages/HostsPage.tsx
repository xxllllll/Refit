import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2, Loader2, Server, HardDrive } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Badge } from "@/components/ui/badge";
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
import { api, ApiError, type Host } from "@/lib/api";
import { useSSE } from "@/lib/useSSE";
import { formatTime } from "@/lib/utils";

export function HostsPage() {
  const { t } = useTranslation();
  const [hosts, setHosts] = useState<Host[]>([]);
  const [loading, setLoading] = useState(true);
  const [addOpen, setAddOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<Host | null>(null);

  // Add-host form.
  const [name, setName] = useState("");
  const [address, setAddress] = useState("");
  const [token, setToken] = useState("");

  const load = useCallback(async () => {
    try {
      const res = await api.hosts();
      setHosts(res.hosts ?? []);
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
    if (evt.type === "containers.dirty") load();
  }, true);

  function resetForm() {
    setName("");
    setAddress("");
    setToken("");
  }

  async function addHost() {
    setSaving(true);
    try {
      await api.createHost(name.trim(), address.trim(), token);
      toast.success(t("hosts.added", { name: name.trim() }));
      setAddOpen(false);
      resetForm();
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  async function removeHost(h: Host) {
    try {
      await api.deleteHost(h.id);
      toast.success(t("hosts.deleted"));
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    }
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.hosts")}</h1>
          <p className="text-sm text-muted-foreground">{t("hosts.subtitle")}</p>
        </div>
        <Button onClick={() => setAddOpen(true)}>
          <Plus className="mr-2 h-4 w-4" />
          {t("hosts.add")}
        </Button>
      </div>

      <div className="overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] dark:shadow-black/20">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t("hosts.col.name")}</TableHead>
              <TableHead>{t("hosts.col.kind")}</TableHead>
              <TableHead>{t("hosts.col.address")}</TableHead>
              <TableHead>{t("hosts.col.version")}</TableHead>
              <TableHead>{t("hosts.col.lastSeen")}</TableHead>
              <TableHead>{t("hosts.col.status")}</TableHead>
              <TableHead className="text-right">{t("hosts.col.actions")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {loading ? (
              <TableRow>
                <TableCell colSpan={7} className="h-24 text-center text-muted-foreground">
                  <Loader2 className="mx-auto h-5 w-5 animate-spin" />
                </TableCell>
              </TableRow>
            ) : hosts.length === 0 ? (
              <TableRow>
                <TableCell colSpan={7} className="h-24 text-center text-muted-foreground">
                  {t("hosts.empty")}
                </TableCell>
              </TableRow>
            ) : (
              hosts.map((h) => {
                const isLocal = h.kind === "local";
                return (
                  <TableRow key={h.id}>
                    <TableCell className="font-medium">
                      <div className="flex items-center gap-2">
                        {isLocal ? (
                          <HardDrive className="h-4 w-4 text-muted-foreground" />
                        ) : (
                          <Server className="h-4 w-4 text-muted-foreground" />
                        )}
                        {h.name}
                      </div>
                    </TableCell>
                    <TableCell>
                      <Badge variant={isLocal ? "info" : "secondary"}>
                        {isLocal ? t("hosts.local") : t("hosts.agent")}
                      </Badge>
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {h.address || t("common.none")}
                    </TableCell>
                    <TableCell className="text-sm text-muted-foreground">
                      {h.agentVersion || t("common.none")}
                    </TableCell>
                    <TableCell className="whitespace-nowrap text-sm text-muted-foreground">
                      {isLocal ? t("common.none") : formatTime(h.lastSeenAt)}
                    </TableCell>
                    <TableCell>
                      <Badge variant={h.connected ? "success" : "destructive"}>
                        {h.connected ? t("hosts.online") : t("hosts.offline")}
                      </Badge>
                    </TableCell>
                    <TableCell className="text-right">
                      {!isLocal && (
                        <Button
                          size="icon"
                          variant="ghost"
                          onClick={() => setConfirmDelete(h)}
                          title={t("common.delete")}
                        >
                          <Trash2 className="h-4 w-4 text-destructive" />
                        </Button>
                      )}
                    </TableCell>
                  </TableRow>
                );
              })
            )}
          </TableBody>
        </Table>
      </div>

      {/* Add host dialog */}
      <Dialog
        open={addOpen}
        onOpenChange={(o) => {
          setAddOpen(o);
          if (!o) resetForm();
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("hosts.addTitle")}</DialogTitle>
            <DialogDescription>{t("hosts.addDesc")}</DialogDescription>
          </DialogHeader>
          <div className="space-y-4">
            <div className="space-y-2">
              <Label htmlFor="host-name">{t("hosts.name")}</Label>
              <Input
                id="host-name"
                placeholder={t("hosts.namePlaceholder")}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="host-addr">{t("hosts.address")}</Label>
              <Input
                id="host-addr"
                placeholder={t("hosts.addressPlaceholder")}
                value={address}
                onChange={(e) => setAddress(e.target.value)}
              />
              <p className="text-xs text-muted-foreground">{t("hosts.addressHint")}</p>
            </div>
            <div className="space-y-2">
              <Label htmlFor="host-token">{t("hosts.token")}</Label>
              <Input
                id="host-token"
                type="password"
                placeholder={t("hosts.tokenPlaceholder")}
                value={token}
                onChange={(e) => setToken(e.target.value)}
              />
              <p className="text-xs text-muted-foreground">{t("hosts.tokenHint")}</p>
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setAddOpen(false)}>
              {t("common.cancel")}
            </Button>
            <Button onClick={addHost} disabled={saving || !name.trim() || !address.trim()}>
              {saving ? <Loader2 className="mr-2 h-4 w-4 animate-spin" /> : null}
              {t("common.add")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Delete confirm */}
      <Dialog open={!!confirmDelete} onOpenChange={(o) => !o && setConfirmDelete(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("hosts.deleteTitle")}</DialogTitle>
            <DialogDescription>
              {t("hosts.deleteBody", { name: confirmDelete?.name ?? "" })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirmDelete(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const h = confirmDelete;
                setConfirmDelete(null);
                if (h) removeHost(h);
              }}
            >
              {t("common.delete")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
