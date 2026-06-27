import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Eye, RotateCcw, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "@/components/ui/sonner";
import { api, ApiError, type NotifyTemplate } from "@/lib/api";

export function TemplatesPage() {
  const { t } = useTranslation();
  const [templates, setTemplates] = useState<NotifyTemplate[]>([]);
  const [event, setEvent] = useState<string>("");
  const [body, setBody] = useState("");
  const [enabled, setEnabled] = useState(false);
  const [preview, setPreview] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [previewing, setPreviewing] = useState(false);

  const current = templates.find((x) => x.event === event);

  // Load the editor fields whenever the selected event changes.
  const selectEvent = useCallback(
    (ev: string, list: NotifyTemplate[]) => {
      const tpl = list.find((x) => x.event === ev);
      setEvent(ev);
      setBody(tpl?.body || tpl?.default || "");
      setEnabled(tpl?.enabled ?? false);
      setPreview("");
    },
    [],
  );

  const load = useCallback(async () => {
    try {
      const res = await api.templates();
      const list = res.templates ?? [];
      setTemplates(list);
      if (list.length > 0) selectEvent(event || list[0].event, list);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setLoading(false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectEvent]);

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Debounced live preview as the body changes.
  const debounceRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => {
    if (!event) return;
    if (debounceRef.current) clearTimeout(debounceRef.current);
    debounceRef.current = setTimeout(() => {
      runPreview(event, body);
    }, 400);
    return () => {
      if (debounceRef.current) clearTimeout(debounceRef.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [event, body]);

  async function runPreview(ev: string, b: string) {
    setPreviewing(true);
    try {
      const res = await api.previewTemplate(ev, b);
      setPreview(res.preview);
    } catch (err) {
      setPreview(t("templates.invalid", { msg: err instanceof ApiError ? err.message : String(err) }));
    } finally {
      setPreviewing(false);
    }
  }

  async function save() {
    if (!event) return;
    setSaving(true);
    try {
      await api.saveTemplate(event, body, enabled);
      toast.success(t("templates.saved"));
      await load();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  async function resetToDefault() {
    if (!event) return;
    setSaving(true);
    try {
      await api.deleteTemplate(event);
      toast.success(t("templates.reset"));
      // Reload and repopulate with the default body.
      const res = await api.templates();
      const list = res.templates ?? [];
      setTemplates(list);
      const tpl = list.find((x) => x.event === event);
      setBody(tpl?.default || "");
      setEnabled(false);
      setPreview("");
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  if (loading) {
    return <div className="text-muted-foreground">{t("common.loading")}</div>;
  }

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-[1.7rem] font-extrabold tracking-tight">{t("nav.templates")}</h1>
        <p className="text-sm text-muted-foreground">{t("templates.subtitle")}</p>
      </div>

      <div className="grid gap-6 lg:grid-cols-2">
        {/* Editor */}
        <Card>
          <CardHeader>
            <div className="flex items-center justify-between">
              <CardTitle>{t("templates.body")}</CardTitle>
              {current?.hasOverride ? (
                <Badge variant="warning">{t("templates.customized")}</Badge>
              ) : (
                <Badge variant="muted">{t("templates.usingDefault")}</Badge>
              )}
            </div>
            <CardDescription>{t("templates.bodyHint")}</CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="space-y-2">
              <Label>{t("templates.selectEvent")}</Label>
              <Select value={event} onValueChange={(v) => selectEvent(v, templates)}>
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {templates.map((tpl) => (
                    <SelectItem key={tpl.event} value={tpl.event}>
                      {t(`templates.event.${tpl.event}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="space-y-2">
              <Label htmlFor="tpl-body">{t("templates.body")}</Label>
              <textarea
                id="tpl-body"
                className="flex min-h-48 w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-sm placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring font-mono"
                value={body}
                onChange={(e) => setBody(e.target.value)}
                spellCheck={false}
              />
            </div>

            <div className="flex items-center justify-between rounded-lg border p-3">
              <div className="space-y-0.5">
                <Label>{t("templates.enabled")}</Label>
                <p className="text-xs text-muted-foreground">{t("templates.enabledHint")}</p>
              </div>
              <Switch checked={enabled} onCheckedChange={setEnabled} />
            </div>

            <div className="flex justify-between gap-2">
              <Button
                variant="outline"
                onClick={resetToDefault}
                disabled={saving || !current?.hasOverride}
              >
                <RotateCcw className="mr-2 h-4 w-4" />
                {t("templates.resetDefault")}
              </Button>
              <Button onClick={save} disabled={saving}>
                {saving ? t("common.saving") : t("common.save")}
              </Button>
            </div>
          </CardContent>
        </Card>

        {/* Preview */}
        <Card>
          <CardHeader>
            <div className="flex items-center justify-between">
              <CardTitle className="flex items-center gap-2">
                <Eye className="h-4 w-4" />
                {t("templates.previewTitle")}
              </CardTitle>
              <Button
                variant="ghost"
                size="sm"
                onClick={() => runPreview(event, body)}
                disabled={previewing}
              >
                {previewing ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  t("templates.refreshPreview")
                )}
              </Button>
            </div>
          </CardHeader>
          <CardContent>
            <pre className="min-h-48 whitespace-pre-wrap rounded-md border bg-muted/40 p-4 text-sm">
              {preview || "—"}
            </pre>
          </CardContent>
        </Card>
      </div>
    </div>
  );
}
