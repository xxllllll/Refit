import { Languages } from "lucide-react"
import { useTranslation } from "react-i18next"
import { Button } from "@/components/ui/button"
import { setLanguage } from "@/lib/i18n"

/** Toggles UI language between English and Chinese, persisting the choice to
 *  localStorage (via setLanguage) so it survives reloads. */
export function LangToggle() {
  const { i18n } = useTranslation()
  const next = i18n.language?.startsWith("zh") ? "en" : "zh"
  return (
    <Button
      variant="ghost"
      size="sm"
      aria-label="Toggle language"
      className="gap-1.5"
      onClick={() => setLanguage(next)}
    >
      <Languages className="h-4 w-4" />
      <span className="text-xs font-medium uppercase">{next === "zh" ? "中" : "EN"}</span>
    </Button>
  )
}
