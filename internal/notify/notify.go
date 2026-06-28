// Package notify wraps shoutrrr behind a small DockerDog-facing API for sending
// status notifications (update results, "update available" alerts, approval
// requests, rollbacks) over the shoutrrr URLs the operator configured.
//
// Message rendering (P3): each event kind has a built-in default template
// (emoji + host/container + from→to digest + footer, en/zh). Operators may
// override any event's template with a custom Go text/template via the
// TemplateSet passed to New; templates render against the documented data
// models below (UpdatedData, AvailableData, ApprovalData, RollbackData).
package notify

import (
	"bytes"
	"fmt"
	stdlog "log"
	"os"
	"strings"
	"text/template"
	"time"

	"github.com/containrrr/shoutrrr"
	log "github.com/sirupsen/logrus"
)

// Event kinds (mirror store.NotifyEvent*).
const (
	EventUpdated   = "updated"
	EventAvailable = "available"
	EventApproval  = "approval"
	EventRollback  = "rollback"
	EventTest      = "test"
)

const notificationTimeLayout = "2006-01-02 15:04:05"

var notificationLocation = time.FixedZone("Asia/Shanghai", 8*60*60)

// UpdatedItem describes one successfully updated container for a notification.
type UpdatedItem struct {
	Host       string // host name (multi-host); empty for single-host
	Name       string
	Image      string // e.g. "postgres:18"
	FromDigest string
	ToDigest   string
}

// Options tunes default-template formatting (sourced from Settings).
type Options struct {
	Emoji bool   // include emoji decorations
	Lang  string // "en" or "zh"
}

// TemplateSet maps event kind -> custom Go template body. A missing/empty entry
// means "use the built-in default". Templates are validated before use; an
// invalid template falls back to the default for that event.
type TemplateSet map[string]string

// Notifier sends notifications to the configured shoutrrr URLs. A Notifier with
// no URLs is a valid no-op (Send does nothing), so callers never need to nil-check.
type Notifier struct {
	urls      []string
	host      string
	opts      Options
	templates TemplateSet
}

// New builds a Notifier. host appears in the message body. Pass an empty urls
// slice to get a no-op notifier. tmpls may be nil (all defaults).
func New(urls []string, host string, opts Options, tmpls TemplateSet) *Notifier {
	if host == "" {
		host, _ = os.Hostname()
	}
	if opts.Lang != "zh" {
		opts.Lang = "en"
	}
	return &Notifier{urls: cleanURLs(urls), host: host, opts: opts, templates: tmpls}
}

// Enabled reports whether any notification URL is configured.
func (n *Notifier) Enabled() bool { return len(n.urls) > 0 }

// Send delivers a message to all configured services. Safe on a no-op notifier.
func (n *Notifier) Send(message string) error {
	if !n.Enabled() {
		return nil
	}
	return n.send(message)
}

// Test sends a probe message; used by the Settings "test notification" button.
func (n *Notifier) Test() error {
	if !n.Enabled() {
		return fmt.Errorf("no notification URL configured")
	}
	return n.send(n.render(EventTest, n.testData()))
}

// Updated notifies that containers were successfully auto-updated.
func (n *Notifier) Updated(items []UpdatedItem) {
	if !n.Enabled() || len(items) == 0 {
		return
	}
	if err := n.Send(n.render(EventUpdated, n.updatedData(items))); err != nil {
		log.WithError(err).Warn("failed to send 'updated' notification")
	}
}

// UpdatesAvailable notifies that the named containers have newer images that
// were NOT auto-applied, prompting a manual update.
func (n *Notifier) UpdatesAvailable(names []string) {
	if !n.Enabled() || len(names) == 0 {
		return
	}
	if err := n.Send(n.render(EventAvailable, n.availableData(names))); err != nil {
		log.WithError(err).Warn("failed to send 'updates available' notification")
	}
}

// ApprovalsPending notifies that updates are awaiting human approval.
func (n *Notifier) ApprovalsPending(names []string) {
	if !n.Enabled() || len(names) == 0 {
		return
	}
	if err := n.Send(n.render(EventApproval, n.approvalData(names))); err != nil {
		log.WithError(err).Warn("failed to send 'approval' notification")
	}
}

// RolledBack notifies that an update was rolled back after a failed health check.
func (n *Notifier) RolledBack(host, name, image, reason string) {
	if !n.Enabled() {
		return
	}
	meta := n.meta()
	if host != "" {
		meta.Host = host
	}
	d := RollbackData{Name: name, Image: image, Reason: reason, Time: now(), templateMeta: meta}
	if err := n.Send(n.render(EventRollback, d)); err != nil {
		log.WithError(err).Warn("failed to send 'rollback' notification")
	}
}

// ---- template data models (documented; available to custom templates) ----

// templateMeta is embedded in every data model so templates can reach emoji/
// host/time helpers consistently.
type templateMeta struct {
	Emoji bool
	Host  string
	Title string
}

func (n *Notifier) meta() templateMeta {
	return templateMeta{Emoji: n.opts.Emoji, Host: n.host, Title: n.title()}
}

// UpdatedData is the model for the "updated" event template.
type UpdatedData struct {
	templateMeta
	Count int
	Items []UpdatedItem
	Time  string
}

// AvailableData is the model for the "available" event template.
type AvailableData struct {
	templateMeta
	Count int
	Names []string
	Time  string
}

// ApprovalData is the model for the "approval" event template.
type ApprovalData struct {
	templateMeta
	Count int
	Names []string
	Time  string
}

// RollbackData is the model for the "rollback" event template.
type RollbackData struct {
	templateMeta
	Name   string
	Image  string
	Reason string
	Time   string
}

// TestData is the model for the "test" event template.
type TestData struct {
	templateMeta
	Time string
}

func (n *Notifier) updatedData(items []UpdatedItem) UpdatedData {
	return UpdatedData{templateMeta: n.meta(), Count: len(items), Items: items, Time: now()}
}
func (n *Notifier) availableData(names []string) AvailableData {
	return AvailableData{templateMeta: n.meta(), Count: len(names), Names: names, Time: now()}
}
func (n *Notifier) approvalData(names []string) ApprovalData {
	return ApprovalData{templateMeta: n.meta(), Count: len(names), Names: names, Time: now()}
}
func (n *Notifier) testData() TestData {
	return TestData{templateMeta: n.meta(), Time: now()}
}

// ---- rendering: custom template if present & valid, else built-in default ----

func (n *Notifier) render(event string, data any) string {
	if body, ok := n.templates[event]; ok && strings.TrimSpace(body) != "" {
		if out, err := renderTemplate(body, data); err == nil {
			return out
		}
		// invalid custom template → fall through to default
	}
	return n.renderDefault(event, data)
}

// renderTemplate executes a user template body against data. Exposed (via
// RenderPreview) so the Settings UI can preview/validate templates.
func renderTemplate(body string, data any) (string, error) {
	tpl, err := template.New("notify").Funcs(templateFuncs()).Parse(body)
	if err != nil {
		return "", err
	}
	var b bytes.Buffer
	if err := tpl.Execute(&b, data); err != nil {
		return "", err
	}
	return b.String(), nil
}

func templateFuncs() template.FuncMap {
	return template.FuncMap{
		"short": shortDigest,
		"upper": strings.ToUpper,
		// Emoji-or-fallback glyph helpers, usable from custom templates. Each
		// takes the bool .Emoji so the same template works with emoji on/off.
		"tick": func(e bool) string {
			if e {
				return "✅"
			}
			return "[OK]"
		},
		"bell": func(e bool) string {
			if e {
				return "🔔"
			}
			return "[!]"
		},
		"gate": func(e bool) string {
			if e {
				return "⏳"
			}
			return "[?]"
		},
		"warn": func(e bool) string {
			if e {
				return "⚠️"
			}
			return "[!]"
		},
		"bullet": func(e bool) string {
			if e {
				return "•"
			}
			return "-"
		},
	}
}

// AllEvents lists every notification event kind a template can target.
func AllEvents() []string {
	return []string{EventUpdated, EventAvailable, EventApproval, EventRollback, EventTest}
}

// IsValidEvent reports whether event is a known notification event kind.
func IsValidEvent(event string) bool {
	switch event {
	case EventUpdated, EventAvailable, EventApproval, EventRollback, EventTest:
		return true
	}
	return false
}

// DefaultTemplate returns a human-editable starting-point template body for the
// given event in the given language. The Settings UI seeds the editor with this
// when the user starts customizing an event. It mirrors the built-in rendering
// closely enough to be a useful base.
func DefaultTemplate(event, lang string) string {
	zh := lang == "zh"
	switch event {
	case EventUpdated:
		if zh {
			return "{{.Title}}\n{{tick .Emoji}} 已自动更新 {{.Count}} 个容器\n{{range .Items}}{{bullet $.Emoji}} {{.Name}} ({{.Image}})\n  {{short .FromDigest}} → {{short .ToDigest}}\n{{end}}主机: {{.Host}}\n时间: {{.Time}}"
		}
		return "{{.Title}}\n{{tick .Emoji}} Auto-updated {{.Count}} container(s)\n{{range .Items}}{{bullet $.Emoji}} {{.Name}} ({{.Image}})\n  {{short .FromDigest}} → {{short .ToDigest}}\n{{end}}host: {{.Host}}\ntime: {{.Time}}"
	case EventAvailable:
		if zh {
			return "{{.Title}}\n{{bell .Emoji}} 发现 {{.Count}} 个容器有可用更新\n{{range .Names}}{{bullet $.Emoji}} {{.}}\n{{end}}主机: {{.Host}}\n时间: {{.Time}}"
		}
		return "{{.Title}}\n{{bell .Emoji}} {{.Count}} container(s) have updates available\n{{range .Names}}{{bullet $.Emoji}} {{.}}\n{{end}}host: {{.Host}}\ntime: {{.Time}}"
	case EventApproval:
		if zh {
			return "{{.Title}}\n{{gate .Emoji}} {{.Count}} 个更新等待审批\n{{range .Names}}{{bullet $.Emoji}} {{.}}\n{{end}}主机: {{.Host}}\n时间: {{.Time}}"
		}
		return "{{.Title}}\n{{gate .Emoji}} {{.Count}} update(s) awaiting approval\n{{range .Names}}{{bullet $.Emoji}} {{.}}\n{{end}}host: {{.Host}}\ntime: {{.Time}}"
	case EventRollback:
		if zh {
			return "{{.Title}}\n{{warn .Emoji}} 已回滚 {{.Name}} ({{.Image}})\n原因: {{.Reason}}\n主机: {{.Host}}\n时间: {{.Time}}"
		}
		return "{{.Title}}\n{{warn .Emoji}} Rolled back {{.Name}} ({{.Image}})\nreason: {{.Reason}}\nhost: {{.Host}}\ntime: {{.Time}}"
	default:
		if zh {
			return "{{.Title}}\n{{tick .Emoji}} 测试通知 — 配置正常\n主机: {{.Host}}\n时间: {{.Time}}"
		}
		return "{{.Title}}\n{{tick .Emoji}} Test notification — your configuration works\nhost: {{.Host}}\ntime: {{.Time}}"
	}
}

// ValidateTemplate parses a template body and renders it against representative
// sample data, returning the preview text or an error. Used by the Settings UI.
func ValidateTemplate(event, body string) (string, error) {
	return renderTemplate(body, SampleData(event))
}

// SampleData returns representative data for previewing a template of the given
// event kind.
func SampleData(event string) any {
	meta := templateMeta{Emoji: true, Host: "orbstack-host"}
	switch event {
	case EventUpdated:
		return UpdatedData{templateMeta: meta, Count: 1, Time: now(),
			Items: []UpdatedItem{{Host: "orbstack-host", Name: "web", Image: "nginx:latest", FromDigest: "sha256:aaaaaaaaaaaa1111", ToDigest: "sha256:bbbbbbbbbbbb2222"}}}
	case EventAvailable:
		return AvailableData{templateMeta: meta, Count: 2, Names: []string{"orbstack-host/web", "orbstack-host/db"}, Time: now()}
	case EventApproval:
		return ApprovalData{templateMeta: meta, Count: 1, Names: []string{"prod/api"}, Time: now()}
	case EventRollback:
		return RollbackData{templateMeta: meta, Name: "api", Image: "api:v2", Reason: "health check failed", Time: now()}
	default:
		return TestData{templateMeta: meta, Time: now()}
	}
}

// ---- built-in default templates ----

func (n *Notifier) renderDefault(event string, data any) string {
	zh := n.opts.Lang == "zh"
	var b strings.Builder
	b.WriteString(n.title())
	b.WriteString("\n")
	switch d := data.(type) {
	case UpdatedData:
		if zh {
			fmt.Fprintf(&b, "%s 已自动更新 %d 个容器\n", n.tick(), d.Count)
		} else {
			fmt.Fprintf(&b, "%s Auto-updated %d container(s)\n", n.tick(), d.Count)
		}
		for _, it := range d.Items {
			fmt.Fprintf(&b, "%s %s\n", n.bullet(), itemLabel(it))
			if it.FromDigest != "" || it.ToDigest != "" {
				fmt.Fprintf(&b, "  %s → %s\n", shortDigest(it.FromDigest), shortDigest(it.ToDigest))
			}
		}
	case AvailableData:
		if zh {
			fmt.Fprintf(&b, "%s 发现 %d 个容器有可用更新\n", n.bell(), d.Count)
		} else {
			fmt.Fprintf(&b, "%s %d container(s) have updates available\n", n.bell(), d.Count)
		}
		for _, name := range d.Names {
			fmt.Fprintf(&b, "%s %s\n", n.bullet(), name)
		}
	case ApprovalData:
		if zh {
			fmt.Fprintf(&b, "%s %d 个更新等待审批\n", n.gate(), d.Count)
		} else {
			fmt.Fprintf(&b, "%s %d update(s) awaiting approval\n", n.gate(), d.Count)
		}
		for _, name := range d.Names {
			fmt.Fprintf(&b, "%s %s\n", n.bullet(), name)
		}
	case RollbackData:
		if zh {
			fmt.Fprintf(&b, "%s 已回滚 %s（%s）\n原因: %s\n", n.warn(), d.Name, d.Image, d.Reason)
		} else {
			fmt.Fprintf(&b, "%s Rolled back %s (%s)\nreason: %s\n", n.warn(), d.Name, d.Image, d.Reason)
		}
	case TestData:
		if zh {
			fmt.Fprintf(&b, "%s 测试通知 — 配置正常\n", n.tick())
		} else {
			fmt.Fprintf(&b, "%s Test notification — your configuration works\n", n.tick())
		}
	}
	n.writeFooter(&b, zh)
	return b.String()
}

func (n *Notifier) title() string {
	if n.opts.Emoji {
		return "🐕 DockerDog"
	}
	return "DockerDog"
}

func (n *Notifier) writeFooter(b *strings.Builder, zh bool) {
	if zh {
		fmt.Fprintf(b, "主机: %s\n时间: %s", n.host, now())
	} else {
		fmt.Fprintf(b, "host: %s\ntime: %s", n.host, now())
	}
}

func (n *Notifier) tick() string {
	if n.opts.Emoji {
		return "✅"
	}
	return "[OK]"
}
func (n *Notifier) bell() string {
	if n.opts.Emoji {
		return "🔔"
	}
	return "[!]"
}
func (n *Notifier) gate() string {
	if n.opts.Emoji {
		return "🛂"
	}
	return "[?]"
}
func (n *Notifier) warn() string {
	if n.opts.Emoji {
		return "⚠️"
	}
	return "[!!]"
}
func (n *Notifier) bullet() string {
	if n.opts.Emoji {
		return "•"
	}
	return "-"
}

func itemLabel(it UpdatedItem) string {
	label := it.Name
	if it.Host != "" {
		label = it.Host + "/" + it.Name
	}
	if it.Image != "" {
		return fmt.Sprintf("%s (%s)", label, it.Image)
	}
	return label
}

// send delivers a message to all configured shoutrrr services. A fresh sender
// is built per call so Settings changes take effect without a restart.
func (n *Notifier) send(message string) error {
	logger := stdlog.New(os.Stderr, "shoutrrr: ", 0)
	sender, err := shoutrrr.NewSender(logger, n.urls...)
	if err != nil {
		return fmt.Errorf("init shoutrrr: %w", err)
	}
	var firstErr error
	for _, e := range sender.Send(message, nil) {
		if e != nil && firstErr == nil {
			firstErr = e
		}
	}
	return firstErr
}

func now() string { return notificationTime(time.Now()) }

func notificationTime(t time.Time) string {
	return t.In(notificationLocation).Format(notificationTimeLayout)
}

// shortDigest trims a sha256:... digest to a readable prefix.
func shortDigest(d string) string {
	s := strings.TrimPrefix(d, "sha256:")
	if s == "" {
		return "?"
	}
	if len(s) > 12 {
		return s[:12]
	}
	return s
}

// cleanURLs drops empty/whitespace entries.
func cleanURLs(urls []string) []string {
	out := make([]string, 0, len(urls))
	for _, u := range urls {
		if t := strings.TrimSpace(u); t != "" {
			out = append(out, t)
		}
	}
	return out
}
