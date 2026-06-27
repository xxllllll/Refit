import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2, UserCog } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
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
import { api, ApiError, type Role, type User } from "@/lib/api";
import { useAuth } from "@/lib/auth";

const ROLES: Role[] = ["admin", "operator", "viewer"];

const roleVariant: Record<Role, "info" | "warning" | "muted"> = {
  admin: "info",
  operator: "warning",
  viewer: "muted",
};

export function UsersPage() {
  const { t } = useTranslation();
  const { user: me } = useAuth();
  const [users, setUsers] = useState<User[]>([]);
  const [loading, setLoading] = useState(true);
  const [adding, setAdding] = useState(false);
  const [confirmDel, setConfirmDel] = useState<User | null>(null);

  // add form
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [role, setRole] = useState<Role>("operator");
  const [saving, setSaving] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await api.users();
      setUsers(res.users ?? []);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  async function create() {
    if (password.length < 8) {
      toast.error(t("settings.pwTooShort"));
      return;
    }
    setSaving(true);
    try {
      await api.createUser(username.trim(), password, role);
      toast.success(t("users.created", { name: username.trim() }));
      setAdding(false);
      setUsername("");
      setPassword("");
      setRole("operator");
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  async function changeRole(u: User, next: Role) {
    if (next === u.role) return;
    // Optimistic.
    setUsers((prev) => prev.map((x) => (x.id === u.id ? { ...x, role: next } : x)));
    try {
      await api.setUserRole(u.id, next);
      toast.success(t("users.roleChanged"));
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
      load();
    }
  }

  async function doDelete(u: User) {
    try {
      await api.deleteUser(u.id);
      toast.success(t("users.deleted"));
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    }
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.users")}</h1>
          <p className="text-sm text-muted-foreground">{t("users.subtitle")}</p>
        </div>
        <Button onClick={() => setAdding(true)}>
          <Plus className="mr-2 h-4 w-4" />
          {t("users.add")}
        </Button>
      </div>

      <div className="overflow-hidden rounded-2xl border border-border/70 bg-card shadow-sm shadow-black/[0.03] dark:shadow-black/20">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t("users.col.username")}</TableHead>
              <TableHead>{t("users.col.role")}</TableHead>
              <TableHead className="text-right">{t("users.col.actions")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {loading ? (
              <TableRow>
                <TableCell colSpan={3} className="h-24 text-center text-muted-foreground">
                  {t("common.loading")}
                </TableCell>
              </TableRow>
            ) : users.length === 0 ? (
              <TableRow>
                <TableCell colSpan={3} className="h-24 text-center text-muted-foreground">
                  {t("users.empty")}
                </TableCell>
              </TableRow>
            ) : (
              users.map((u) => {
                const isSelf = me?.id === u.id;
                return (
                  <TableRow key={u.id}>
                    <TableCell className="font-medium">
                      <div className="flex items-center gap-2">
                        <UserCog className="h-4 w-4 text-muted-foreground" />
                        {u.username}
                        {isSelf && (
                          <Badge variant="outline" className="ml-1">
                            {t("users.you")}
                          </Badge>
                        )}
                      </div>
                    </TableCell>
                    <TableCell>
                      {isSelf ? (
                        <Badge variant={roleVariant[u.role]}>{t(`role.${u.role}`)}</Badge>
                      ) : (
                        <Select value={u.role} onValueChange={(v) => changeRole(u, v as Role)}>
                          <SelectTrigger className="h-8 w-32">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            {ROLES.map((r) => (
                              <SelectItem key={r} value={r}>
                                {t(`role.${r}`)}
                              </SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                      )}
                    </TableCell>
                    <TableCell className="text-right">
                      <Button
                        size="icon"
                        variant="ghost"
                        disabled={isSelf}
                        onClick={() => setConfirmDel(u)}
                        title={isSelf ? "" : t("common.delete")}
                      >
                        <Trash2 className="h-4 w-4 text-destructive" />
                      </Button>
                    </TableCell>
                  </TableRow>
                );
              })
            )}
          </TableBody>
        </Table>
      </div>

      {/* Add dialog */}
      <Dialog open={adding} onOpenChange={(o) => !o && setAdding(false)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("users.addTitle")}</DialogTitle>
          </DialogHeader>
          <div className="space-y-4">
            <div className="space-y-2">
              <Label htmlFor="uname">{t("users.username")}</Label>
              <Input id="uname" value={username} onChange={(e) => setUsername(e.target.value)} />
            </div>
            <div className="space-y-2">
              <Label htmlFor="upass">{t("users.password")}</Label>
              <Input
                id="upass"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              <p className="text-xs text-muted-foreground">{t("users.passwordHint")}</p>
            </div>
            <div className="space-y-2">
              <Label>{t("users.role")}</Label>
              <Select value={role} onValueChange={(v) => setRole(v as Role)}>
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {ROLES.map((r) => (
                    <SelectItem key={r} value={r}>
                      {t(`role.${r}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <p className="text-xs text-muted-foreground">{t(`users.roleDesc.${role}`)}</p>
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setAdding(false)}>
              {t("common.cancel")}
            </Button>
            <Button onClick={create} disabled={saving || !username.trim() || password.length < 8}>
              {saving ? t("common.saving") : t("common.create")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Delete confirm */}
      <Dialog open={!!confirmDel} onOpenChange={(o) => !o && setConfirmDel(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("users.deleteTitle")}</DialogTitle>
            <DialogDescription>
              {t("users.deleteBody", { name: confirmDel?.username ?? "" })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirmDel(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const u = confirmDel;
                setConfirmDel(null);
                if (u) doDelete(u);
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
