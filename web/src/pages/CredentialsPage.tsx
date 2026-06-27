import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2, KeyRound, Download } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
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
import { api, ApiError, type Credential } from "@/lib/api";

// Provider presets. The registry host MUST match what the watchtower engine
// looks up at pull/detect time: it normalizes "docker.io" -> "index.docker.io"
// (GetRegistryAddress), so the Docker Hub preset stores "index.docker.io" or
// the credential silently won't match.
type Provider = "dockerhub" | "github" | "custom";

const PROVIDER_REGISTRY: Record<Exclude<Provider, "custom">, string> = {
  dockerhub: "index.docker.io",
  github: "ghcr.io",
};

export function CredentialsPage() {
  const { t } = useTranslation();
  const [creds, setCreds] = useState<Credential[]>([]);
  const [loading, setLoading] = useState(true);
  const [adding, setAdding] = useState(false);
  const [confirmDel, setConfirmDel] = useState<Credential | null>(null);

  // add form
  const [provider, setProvider] = useState<Provider>("dockerhub");
  const [registry, setRegistry] = useState(PROVIDER_REGISTRY.dockerhub);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [saving, setSaving] = useState(false);
  const [importing, setImporting] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await api.credentials();
      setCreds(res.credentials ?? []);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  // Selecting a provider fills the registry host; Custom lets the user type it.
  function onProviderChange(p: Provider) {
    setProvider(p);
    if (p !== "custom") setRegistry(PROVIDER_REGISTRY[p]);
  }

  function openAdd() {
    setProvider("dockerhub");
    setRegistry(PROVIDER_REGISTRY.dockerhub);
    setUsername("");
    setPassword("");
    setAdding(true);
  }

  async function save() {
    setSaving(true);
    try {
      await api.saveCredential(registry.trim(), username, password);
      toast.success(t("credentials.saved"));
      setAdding(false);
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  async function doImport() {
    setImporting(true);
    try {
      const res = await api.importDockerCredentials();
      if (res.imported === 0) {
        toast.info(t("credentials.importNone"));
      } else {
        toast.success(t("credentials.importDone", { count: res.imported }));
        await load();
      }
    } catch (err) {
      toast.error(
        t("credentials.importFailed", {
          msg: err instanceof ApiError ? err.message : String(err),
        }),
      );
    } finally {
      setImporting(false);
    }
  }

  async function doDelete(c: Credential) {
    try {
      await api.deleteCredential(c.id);
      toast.success(t("credentials.deleted"));
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    }
  }

  // Provider-specific guidance for the username + token fields.
  const usernameHint =
    provider === "dockerhub"
      ? t("credentials.usernameHintDockerHub")
      : provider === "github"
        ? t("credentials.usernameHintGitHub")
        : undefined;
  const passwordHint =
    provider === "dockerhub"
      ? t("credentials.passwordHintDockerHub")
      : provider === "github"
        ? t("credentials.passwordHintGitHub")
        : t("credentials.passwordHint");

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.credentials")}</h1>
          <p className="text-sm text-muted-foreground">{t("credentials.subtitle")}</p>
        </div>
        <div className="flex gap-2">
          <Button variant="outline" onClick={doImport} disabled={importing}>
            <Download className="mr-2 h-4 w-4" />
            {importing ? t("common.loading") : t("credentials.importDocker")}
          </Button>
          <Button onClick={openAdd}>
            <Plus className="mr-2 h-4 w-4" />
            {t("credentials.add")}
          </Button>
        </div>
      </div>

      <p className="text-xs text-muted-foreground">{t("credentials.importHint")}</p>

      <div className="overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] dark:shadow-black/20">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t("credentials.col.registry")}</TableHead>
              <TableHead>{t("credentials.col.username")}</TableHead>
              <TableHead className="text-right">{t("credentials.col.actions")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {loading ? (
              <TableRow>
                <TableCell colSpan={3} className="h-24 text-center text-muted-foreground">
                  {t("common.loading")}
                </TableCell>
              </TableRow>
            ) : creds.length === 0 ? (
              <TableRow>
                <TableCell colSpan={3} className="h-24 text-center text-muted-foreground">
                  {t("credentials.empty")}
                </TableCell>
              </TableRow>
            ) : (
              creds.map((c) => (
                <TableRow key={c.id}>
                  <TableCell className="font-medium">
                    <div className="flex items-center gap-2">
                      <KeyRound className="h-4 w-4 text-muted-foreground" />
                      {c.registry}
                    </div>
                  </TableCell>
                  <TableCell className="text-sm">{c.username}</TableCell>
                  <TableCell className="text-right">
                    <Button
                      size="icon"
                      variant="ghost"
                      onClick={() => setConfirmDel(c)}
                      title={t("common.delete")}
                    >
                      <Trash2 className="h-4 w-4 text-destructive" />
                    </Button>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      {/* Add dialog */}
      <Dialog open={adding} onOpenChange={(o) => !o && setAdding(false)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("credentials.addTitle")}</DialogTitle>
          </DialogHeader>
          <div className="space-y-4">
            <div className="space-y-2">
              <Label>{t("credentials.provider")}</Label>
              <Select value={provider} onValueChange={(v) => onProviderChange(v as Provider)}>
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="dockerhub">{t("credentials.providerDockerHub")}</SelectItem>
                  <SelectItem value="github">{t("credentials.providerGitHub")}</SelectItem>
                  <SelectItem value="custom">{t("credentials.providerCustom")}</SelectItem>
                </SelectContent>
              </Select>
              <p className="text-xs text-muted-foreground">{t("credentials.providerHint")}</p>
            </div>
            <div className="space-y-2">
              <Label htmlFor="reg">{t("credentials.registry")}</Label>
              <Input
                id="reg"
                placeholder={t("credentials.registryPlaceholder")}
                value={registry}
                onChange={(e) => setRegistry(e.target.value)}
                disabled={provider !== "custom"}
              />
              <p className="text-xs text-muted-foreground">{t("credentials.registryHint")}</p>
            </div>
            <div className="space-y-2">
              <Label htmlFor="cuser">{t("credentials.username")}</Label>
              <Input id="cuser" value={username} onChange={(e) => setUsername(e.target.value)} />
              {usernameHint && <p className="text-xs text-muted-foreground">{usernameHint}</p>}
            </div>
            <div className="space-y-2">
              <Label htmlFor="cpass">{t("credentials.password")}</Label>
              <Input
                id="cpass"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              <p className="text-xs text-muted-foreground">{passwordHint}</p>
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setAdding(false)}>
              {t("common.cancel")}
            </Button>
            <Button onClick={save} disabled={saving || !registry.trim() || !username || !password}>
              {saving ? t("common.saving") : t("common.save")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Delete confirm */}
      <Dialog open={!!confirmDel} onOpenChange={(o) => !o && setConfirmDel(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("credentials.deleteTitle")}</DialogTitle>
            <DialogDescription>
              {t("credentials.deleteBody", { registry: confirmDel?.registry ?? "" })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirmDel(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const c = confirmDel;
                setConfirmDel(null);
                if (c) doDelete(c);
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
