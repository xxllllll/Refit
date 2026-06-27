import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { api, ApiError, type Settings, type MaintenanceWindow } from "@/lib/api";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "@/components/ui/sonner";

// ---- Maintenance window <-> text serialization ----
// Each window renders as one line: "<days> HH:MM-HH:MM", where <days> is a
// comma list or a dash range of weekday abbreviations (mon..sun, sun=0).

const DAY_NAMES = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

function daysToText(days: number[]): string {
  const sorted = [...new Set(days)].sort((a, b) => a - b);
  // Detect a contiguous range to render as mon-fri.
  if (sorted.length >= 3) {
    const isRange = sorted.every((d, i) => i === 0 || d === sorted[i - 1] + 1);
    if (isRange) return `${DAY_NAMES[sorted[0]]}-${DAY_NAMES[sorted[sorted.length - 1]]}`;
  }
  return sorted.map((d) => DAY_NAMES[d]).join(",");
}

function windowsToText(windows: MaintenanceWindow[]): string {
  return windows.map((w) => `${daysToText(w.days)} ${w.start}-${w.end}`).join("\n");
}

function parseDays(spec: string): number[] {
  const out = new Set<number>();
  for (const part of spec.split(",")) {
    const p = part.trim().toLowerCase();
    if (!p) continue;
    if (p.includes("-")) {
      const [a, b] = p.split("-").map((x) => DAY_NAMES.indexOf(x.trim()));
      if (a >= 0 && b >= 0) {
        if (a <= b) {
          // Plain range, e.g. mon-fri or sun-sat (the whole week).
          for (let d = a; d <= b; d++) out.add(d);
        } else {
          // Wraps across the week boundary, e.g. fri-mon.
          for (let d = a; d !== b; d = (d + 1) % 7) out.add(d);
          out.add(b);
        }
      }
    } else {
      const d = DAY_NAMES.indexOf(p);
      if (d >= 0) out.add(d);
    }
  }
  return [...out].sort((a, b) => a - b);
}

function textToWindows(text: string): MaintenanceWindow[] {
  const out: MaintenanceWindow[] = [];
  for (const line of text.split("\n")) {
    const l = line.trim();
    if (!l) continue;
    const sp = l.lastIndexOf(" ");
    if (sp < 0) continue;
    const daysSpec = l.slice(0, sp).trim();
    const timeSpec = l.slice(sp + 1).trim();
    const [start, end] = timeSpec.split("-").map((x) => x.trim());
    if (!start || !end) continue;
    const days = parseDays(daysSpec);
    if (days.length === 0) continue;
    out.push({ days, start, end });
  }
  return out;
}

// Maintenance-window quick presets. Each value is one window line in the same
// "<days> HH:MM-HH:MM" format the textarea parses, so picking a preset just
// appends a line — the user can still hand-edit afterward.
const WINDOW_PRESETS: { key: string; line: string }[] = [
  { key: "everyNight", line: "sun-sat 01:00-04:00" },
  { key: "weekends", line: "sat-sun 00:00-23:59" },
  { key: "weeknights", line: "mon-fri 22:00-06:00" },
  { key: "businessHours", line: "mon-fri 09:00-18:00" },
];

export function SettingsPage() {
  const { t } = useTranslation();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [urlsText, setUrlsText] = useState("");
  const [windowsText, setWindowsText] = useState("");
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);

  // password form
  const [curPw, setCurPw] = useState("");
  const [newPw, setNewPw] = useState("");
  const [confirmPw, setConfirmPw] = useState("");
  const [changingPw, setChangingPw] = useState(false);

  useEffect(() => {
    api
      .getSettings()
      .then((s) => {
        setSettings(s);
        setUrlsText((s.notificationUrls || []).join("\n"));
        setWindowsText(windowsToText(s.maintenanceWindows || []));
      })
      .catch((e) => toast.error(e instanceof ApiError ? e.message : String(e)));
  }, []);

  function update<K extends keyof Settings>(key: K, value: Settings[K]) {
    setSettings((s) => (s ? { ...s, [key]: value } : s));
  }

  function parsedUrls(): string[] {
    return urlsText
      .split("\n")
      .map((u) => u.trim())
      .filter(Boolean);
  }

  // Append a preset window line, avoiding duplicates. Picking a preset never
  // clobbers existing windows — it just adds one more line.
  function addWindowPreset(line: string) {
    setWindowsText((prev) => {
      const lines = prev.split("\n").map((l) => l.trim()).filter(Boolean);
      if (lines.includes(line)) return prev;
      lines.push(line);
      return lines.join("\n");
    });
  }

  async function save() {
    if (!settings) return;
    setSaving(true);
    try {
      await api.putSettings({
        ...settings,
        notificationUrls: parsedUrls(),
        maintenanceWindows: textToWindows(windowsText),
      });
      toast.success(t("settings.saved"));
    } catch (e) {
      toast.error(e instanceof ApiError ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }

  async function testNotify() {
    setTesting(true);
    try {
      await api.testNotification(parsedUrls());
      toast.success(t("settings.testSent"));
    } catch (e) {
      toast.error(e instanceof ApiError ? e.message : String(e));
    } finally {
      setTesting(false);
    }
  }

  async function changePassword() {
    if (newPw !== confirmPw) {
      toast.error(t("settings.pwMismatch"));
      return;
    }
    if (newPw.length < 8) {
      toast.error(t("settings.pwTooShort"));
      return;
    }
    setChangingPw(true);
    try {
      await api.changePassword(curPw, newPw);
      toast.success(t("settings.pwChanged"));
      setCurPw("");
      setNewPw("");
      setConfirmPw("");
    } catch (e) {
      toast.error(e instanceof ApiError ? e.message : String(e));
    } finally {
      setChangingPw(false);
    }
  }

  if (!settings) {
    return <div className="text-muted-foreground">{t("common.loading")}</div>;
  }

  return (
    <div className="mx-auto max-w-2xl space-y-6">
      <div>
        <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.settings")}</h1>
        <p className="text-sm text-muted-foreground">{t("settings.subtitle")}</p>
      </div>

      {/* Schedule */}
      <Card>
        <CardHeader>
          <CardTitle>{t("settings.schedule")}</CardTitle>
          <CardDescription>{t("settings.scheduleDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="poll">{t("settings.pollInterval")}</Label>
            <Input
              id="poll"
              type="number"
              min={0}
              value={settings.pollInterval}
              onChange={(e) => update("pollInterval", Number(e.target.value))}
            />
            <p className="text-xs text-muted-foreground">{t("settings.pollHint")}</p>
          </div>
          <div className="space-y-2">
            <Label htmlFor="cron">{t("settings.cron")}</Label>
            <Input
              id="cron"
              placeholder="0 0 * * *"
              value={settings.scheduleSpec}
              onChange={(e) => update("scheduleSpec", e.target.value)}
            />
            <p className="text-xs text-muted-foreground">{t("settings.cronHint")}</p>
          </div>
        </CardContent>
      </Card>

      {/* Notifications */}
      <Card>
        <CardHeader>
          <CardTitle>{t("settings.notifications")}</CardTitle>
          <CardDescription>{t("settings.notificationsDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="urls">{t("settings.notifyUrls")}</Label>
            <textarea
              id="urls"
              className="flex min-h-24 w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-sm placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring font-mono"
              placeholder="telegram://token@telegram?chats=@channel"
              value={urlsText}
              onChange={(e) => setUrlsText(e.target.value)}
            />
            <p className="text-xs text-muted-foreground">{t("settings.notifyUrlsHint")}</p>
          </div>

          <div className="flex items-center justify-between rounded-lg border p-3">
            <div className="space-y-0.5">
              <Label>{t("settings.emoji")}</Label>
              <p className="text-xs text-muted-foreground">{t("settings.emojiHint")}</p>
            </div>
            <Switch
              checked={settings.notifyEmoji}
              onCheckedChange={(v) => update("notifyEmoji", v)}
            />
          </div>

          <div className="space-y-2">
            <Label>{t("settings.notifyLang")}</Label>
            <Select
              value={settings.notifyLang}
              onValueChange={(v: string) => update("notifyLang", v)}
            >
              <SelectTrigger>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="en">English</SelectItem>
                <SelectItem value="zh">中文</SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="flex gap-2">
            <Button variant="outline" onClick={testNotify} disabled={testing}>
              {testing ? t("settings.testing") : t("settings.testNotify")}
            </Button>
          </div>
        </CardContent>
      </Card>

      {/* Update policy */}
      <Card>
        <CardHeader>
          <CardTitle>{t("settings.policy")}</CardTitle>
          <CardDescription>{t("settings.policyDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex items-center justify-between rounded-lg border p-3">
            <div className="space-y-0.5">
              <Label>{t("settings.approvalRequired")}</Label>
              <p className="text-xs text-muted-foreground">{t("settings.approvalRequiredHint")}</p>
            </div>
            <Switch
              checked={settings.approvalRequired}
              onCheckedChange={(v) => update("approvalRequired", v)}
            />
          </div>

          <div className="flex items-center justify-between rounded-lg border p-3">
            <div className="space-y-0.5">
              <Label>{t("settings.healthCheck")}</Label>
              <p className="text-xs text-muted-foreground">{t("settings.healthCheckHint")}</p>
            </div>
            <Switch
              checked={settings.healthCheck}
              onCheckedChange={(v) => update("healthCheck", v)}
            />
          </div>

          <div className="space-y-2">
            <Label htmlFor="health-timeout">{t("settings.healthTimeout")}</Label>
            <Input
              id="health-timeout"
              type="number"
              min={1}
              value={settings.healthTimeout}
              onChange={(e) => update("healthTimeout", Number(e.target.value))}
              disabled={!settings.healthCheck}
            />
            <p className="text-xs text-muted-foreground">{t("settings.healthTimeoutHint")}</p>
          </div>

          <div className="space-y-2">
            <Label htmlFor="windows">{t("settings.maintenanceWindows")}</Label>
            <div className="flex flex-wrap items-center gap-2">
              <Select value="" onValueChange={addWindowPreset}>
                <SelectTrigger className="h-9 w-56">
                  <SelectValue placeholder={t("settings.maintenancePresets")} />
                </SelectTrigger>
                <SelectContent>
                  {WINDOW_PRESETS.map((p) => (
                    <SelectItem key={p.key} value={p.line}>
                      {t(`settings.windowPreset.${p.key}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              {windowsText.trim() && (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setWindowsText("")}
                >
                  {t("settings.presetClear")}
                </Button>
              )}
            </div>
            <textarea
              id="windows"
              className="flex min-h-20 w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-sm placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring font-mono"
              placeholder="mon-fri 01:00-04:00"
              value={windowsText}
              onChange={(e) => setWindowsText(e.target.value)}
            />
            <p className="text-xs text-muted-foreground">{t("settings.maintenancePresetsHint")} {t("settings.maintenanceWindowsHint")}</p>
          </div>
        </CardContent>
      </Card>

      <div className="flex justify-end">
        <Button onClick={save} disabled={saving}>
          {saving ? t("common.saving") : t("settings.save")}
        </Button>
      </div>

      {/* Account */}
      <Card>
        <CardHeader>
          <CardTitle>{t("settings.account")}</CardTitle>
          <CardDescription>{t("settings.accountDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="curpw">{t("settings.currentPw")}</Label>
            <Input
              id="curpw"
              type="password"
              value={curPw}
              onChange={(e) => setCurPw(e.target.value)}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="newpw">{t("settings.newPw")}</Label>
            <Input
              id="newpw"
              type="password"
              value={newPw}
              onChange={(e) => setNewPw(e.target.value)}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="confirmpw">{t("settings.confirmPw")}</Label>
            <Input
              id="confirmpw"
              type="password"
              value={confirmPw}
              onChange={(e) => setConfirmPw(e.target.value)}
            />
          </div>
          <div className="flex justify-end">
            <Button variant="outline" onClick={changePassword} disabled={changingPw}>
              {changingPw ? t("common.saving") : t("settings.changePw")}
            </Button>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
