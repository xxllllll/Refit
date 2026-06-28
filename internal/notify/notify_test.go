package notify

import (
	"strings"
	"testing"
	"time"
)

// renderUpdated is a small helper: build the default "updated" message.
func renderUpdated(n *Notifier, items []UpdatedItem) string {
	return n.render(EventUpdated, n.updatedData(items))
}

func TestBuiltinUpdatedEmojiEN(t *testing.T) {
	n := New([]string{"noop://"}, "orbstack-host", Options{Emoji: true, Lang: "en"}, nil)
	msg := renderUpdated(n, []UpdatedItem{
		{Name: "postgres", Image: "postgres:18", FromDigest: "sha256:abc123def456aa", ToDigest: "sha256:def456abc789bb"},
	})
	for _, want := range []string{"🐕 DockerDog", "✅", "Auto-updated 1", "postgres (postgres:18)", "abc123def456", "→", "host: orbstack-host", "time:"} {
		if !strings.Contains(msg, want) {
			t.Errorf("updated message missing %q in:\n%s", want, msg)
		}
	}
}

func TestBuiltinUpdatedNoEmojiZH(t *testing.T) {
	n := New([]string{"noop://"}, "h1", Options{Emoji: false, Lang: "zh"}, nil)
	msg := renderUpdated(n, []UpdatedItem{{Name: "redis", Image: "redis:7"}})
	for _, want := range []string{"DockerDog", "[OK]", "已自动更新 1", "redis (redis:7)", "主机: h1", "时间:"} {
		if !strings.Contains(msg, want) {
			t.Errorf("updated(zh) missing %q in:\n%s", want, msg)
		}
	}
	if strings.Contains(msg, "🐕") || strings.Contains(msg, "✅") {
		t.Errorf("emoji present when disabled:\n%s", msg)
	}
}

func TestBuiltinUpdatedMultiHostLabel(t *testing.T) {
	n := New([]string{"noop://"}, "control", Options{Emoji: true, Lang: "en"}, nil)
	msg := renderUpdated(n, []UpdatedItem{{Host: "edge-1", Name: "api", Image: "api:v2"}})
	if !strings.Contains(msg, "edge-1/api") {
		t.Errorf("expected host-qualified name 'edge-1/api' in:\n%s", msg)
	}
}

func TestBuiltinAvailable(t *testing.T) {
	n := New([]string{"noop://"}, "h1", Options{Emoji: true, Lang: "en"}, nil)
	msg := n.render(EventAvailable, n.availableData([]string{"nginx", "caddy"}))
	for _, want := range []string{"🔔", "2 container(s) have updates available", "nginx", "caddy"} {
		if !strings.Contains(msg, want) {
			t.Errorf("available missing %q in:\n%s", want, msg)
		}
	}
}

func TestApprovalAndRollbackBuiltins(t *testing.T) {
	n := New([]string{"noop://"}, "h1", Options{Emoji: true, Lang: "en"}, nil)
	appr := n.render(EventApproval, n.approvalData([]string{"db"}))
	if !strings.Contains(appr, "approval") && !strings.Contains(appr, "Approval") {
		t.Errorf("approval message should mention approval:\n%s", appr)
	}
	rb := RollbackData{Name: "api", Image: "api:v2", Reason: "health check failed", Time: now()}
	rb.Emoji = true
	rb.Host = "h1"
	msg := n.render(EventRollback, rb)
	for _, want := range []string{"api", "rolled back", "health check failed"} {
		if !strings.Contains(strings.ToLower(msg), want) {
			t.Errorf("rollback missing %q in:\n%s", want, msg)
		}
	}
}

// Custom template overrides the built-in and renders against the data model.
func TestCustomTemplateOverride(t *testing.T) {
	tmpls := TemplateSet{
		EventUpdated: "UPDATED {{.Count}}: {{range .Items}}{{.Name}} {{end}}",
	}
	n := New([]string{"noop://"}, "h1", Options{Emoji: true, Lang: "en"}, tmpls)
	msg := renderUpdated(n, []UpdatedItem{{Name: "web"}, {Name: "db"}})
	if msg != "UPDATED 2: web db " {
		t.Errorf("custom template not applied, got %q", msg)
	}
}

// An invalid custom template must fall back to the built-in, never crash.
func TestInvalidCustomTemplateFallsBack(t *testing.T) {
	tmpls := TemplateSet{EventUpdated: "{{.NoSuchField.Boom}}"}
	n := New([]string{"noop://"}, "h1", Options{Emoji: false, Lang: "en"}, tmpls)
	msg := renderUpdated(n, []UpdatedItem{{Name: "web", Image: "web:1"}})
	if !strings.Contains(msg, "Auto-updated 1") {
		t.Errorf("invalid template should fall back to built-in, got:\n%s", msg)
	}
}

func TestValidateTemplate(t *testing.T) {
	if _, err := ValidateTemplate(EventUpdated, "{{.Count}} updated"); err != nil {
		t.Errorf("valid template rejected: %v", err)
	}
	if _, err := ValidateTemplate(EventUpdated, "{{.Bogus.Nope}}"); err == nil {
		t.Error("invalid template should be rejected by ValidateTemplate")
	}
	if _, err := ValidateTemplate(EventUpdated, "{{ this is not valid"); err == nil {
		t.Error("unparseable template should be rejected")
	}
}

func TestNoopNotifier(t *testing.T) {
	n := New(nil, "h", Options{}, nil)
	if n.Enabled() {
		t.Fatal("expected no-op notifier to be disabled")
	}
	if err := n.Send("anything"); err != nil {
		t.Fatalf("no-op Send should return nil, got %v", err)
	}
}

func TestLangDefaultsToEN(t *testing.T) {
	n := New(nil, "h", Options{Lang: "fr"}, nil)
	if n.opts.Lang != "en" {
		t.Errorf("unknown lang should default to en, got %q", n.opts.Lang)
	}
}

func TestNotificationTimeUsesShanghaiTimezone(t *testing.T) {
	got := notificationTime(time.Date(2026, 6, 28, 13, 55, 32, 0, time.UTC))
	want := "2026-06-28 21:55:32"
	if got != want {
		t.Fatalf("notification time should use Asia/Shanghai, got %q want %q", got, want)
	}
}
