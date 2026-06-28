package store

import (
	"testing"
	"time"
)

// newTestStore opens an in-memory SQLite store (fresh schema per test). The
// local host (id 1) is seeded by Open.
func newTestStore(t *testing.T) *Store {
	t.Helper()
	s, err := Open(":memory:")
	if err != nil {
		t.Fatalf("Open(:memory:): %v", err)
	}
	return s
}

func TestSeedLocalHost(t *testing.T) {
	s := newTestStore(t)
	h, err := s.GetHost(LocalHostID)
	if err != nil || h == nil {
		t.Fatalf("local host not seeded: (%v,%v)", h, err)
	}
	if h.Kind != HostKindLocal {
		t.Fatalf("local host kind = %q, want %q", h.Kind, HostKindLocal)
	}
}

func TestUsersAndSessions(t *testing.T) {
	s := newTestStore(t)

	if n, err := s.CountUsers(); err != nil || n != 0 {
		t.Fatalf("CountUsers empty = (%d,%v), want (0,nil)", n, err)
	}

	u, err := s.CreateUser("admin", "hash1", RoleAdmin)
	if err != nil {
		t.Fatalf("CreateUser: %v", err)
	}
	if u.ID == 0 {
		t.Fatal("CreateUser: expected non-zero ID")
	}
	if u.Role != RoleAdmin {
		t.Fatalf("Role = %q, want admin", u.Role)
	}

	got, err := s.GetUserByName("admin")
	if err != nil || got == nil {
		t.Fatalf("GetUserByName(admin) = (%v,%v)", got, err)
	}
	if got.PasswordHash != "hash1" {
		t.Fatalf("PasswordHash = %q, want hash1", got.PasswordHash)
	}

	if missing, err := s.GetUserByName("nobody"); err != nil || missing != nil {
		t.Fatalf("GetUserByName(nobody) = (%v,%v), want (nil,nil)", missing, err)
	}

	if err := s.UpdatePassword(u.ID, "hash2"); err != nil {
		t.Fatalf("UpdatePassword: %v", err)
	}
	got, _ = s.GetUserByName("admin")
	if got.PasswordHash != "hash2" {
		t.Fatalf("after UpdatePassword PasswordHash = %q, want hash2", got.PasswordHash)
	}

	// Role change.
	if err := s.SetUserRole(u.ID, RoleViewer); err != nil {
		t.Fatalf("SetUserRole: %v", err)
	}
	got, _ = s.GetUser(u.ID)
	if got.Role != RoleViewer {
		t.Fatalf("Role after SetUserRole = %q, want viewer", got.Role)
	}

	// Sessions.
	exp := time.Now().Add(time.Hour)
	if err := s.CreateSession("tok-a", u.ID, exp); err != nil {
		t.Fatalf("CreateSession: %v", err)
	}
	if err := s.CreateSession("tok-old", u.ID, time.Now().Add(-time.Hour)); err != nil {
		t.Fatalf("CreateSession old: %v", err)
	}
	sess, err := s.GetSession("tok-a")
	if err != nil || sess == nil {
		t.Fatalf("GetSession(tok-a) = (%v,%v)", sess, err)
	}
	if err := s.DeleteExpiredSessions(time.Now()); err != nil {
		t.Fatalf("DeleteExpiredSessions: %v", err)
	}
	if old, _ := s.GetSession("tok-old"); old != nil {
		t.Fatal("expired session tok-old should have been purged")
	}
	if live, _ := s.GetSession("tok-a"); live == nil {
		t.Fatal("live session tok-a should survive purge")
	}
	if err := s.DeleteSession("tok-a"); err != nil {
		t.Fatalf("DeleteSession: %v", err)
	}
	if gone, _ := s.GetSession("tok-a"); gone != nil {
		t.Fatal("tok-a should be gone after DeleteSession")
	}
}

func TestSettingsUpsert(t *testing.T) {
	s := newTestStore(t)

	if v, err := s.GetSetting(SettingPollInterval, "86400"); err != nil || v != "86400" {
		t.Fatalf("GetSetting default = (%q,%v), want (86400,nil)", v, err)
	}
	if err := s.SetSetting(SettingPollInterval, "3600"); err != nil {
		t.Fatalf("SetSetting: %v", err)
	}
	if err := s.SetSetting(SettingPollInterval, "1800"); err != nil {
		t.Fatalf("SetSetting overwrite: %v", err)
	}
	if v, _ := s.GetSetting(SettingPollInterval, "x"); v != "1800" {
		t.Fatalf("GetSetting after upsert = %q, want 1800", v)
	}
}

func TestHosts(t *testing.T) {
	s := newTestStore(t)

	h := &Host{Name: "edge-1", Kind: HostKindAgent, Address: "http://10.0.0.5:8080", Token: "agent-token"}
	if err := s.CreateHost(h); err != nil {
		t.Fatalf("CreateHost: %v", err)
	}
	if h.ID == 0 {
		t.Fatal("CreateHost: expected non-zero ID")
	}

	byName, err := s.GetHostByName("edge-1")
	if err != nil || byName == nil {
		t.Fatalf("GetHostByName = (%v,%v)", byName, err)
	}

	if err := s.UpdateHostStatus(h.ID, HostStatusOnline, "1.0.0", "10.0.0.5", time.Now()); err != nil {
		t.Fatalf("UpdateHostStatus: %v", err)
	}
	got, _ := s.GetHost(h.ID)
	if got.Status != HostStatusOnline || got.AgentVersion != "1.0.0" {
		t.Fatalf("host status not updated: %+v", got)
	}

	hosts, err := s.ListHosts()
	if err != nil {
		t.Fatalf("ListHosts: %v", err)
	}
	// local (seeded) + edge-1.
	if len(hosts) != 2 {
		t.Fatalf("ListHosts len = %d, want 2", len(hosts))
	}

	if err := s.DeleteHost(h.ID); err != nil {
		t.Fatalf("DeleteHost: %v", err)
	}
	if gone, _ := s.GetHost(h.ID); gone != nil {
		t.Fatal("edge-1 should be gone after DeleteHost")
	}
}

func TestUpdateHost(t *testing.T) {
	s := newTestStore(t)

	// Rename the local host: name changes, kind stays local.
	if err := s.UpdateHost(LocalHostID, "home-server", "", ""); err != nil {
		t.Fatalf("UpdateHost(local rename): %v", err)
	}
	local, _ := s.GetHost(LocalHostID)
	if local.Name != "home-server" {
		t.Fatalf("local name = %q, want home-server", local.Name)
	}
	if local.Kind != HostKindLocal {
		t.Fatalf("local kind changed to %q", local.Kind)
	}

	// Local host ignores address/token edits (it uses the mounted docker.sock).
	if err := s.UpdateHost(LocalHostID, "home-server", "http://x:1", "tok"); err != nil {
		t.Fatalf("UpdateHost(local addr): %v", err)
	}
	local, _ = s.GetHost(LocalHostID)
	if local.Address != "" || local.Token != "" {
		t.Fatalf("local host gained address/token: %+v", local)
	}

	// Agent host: rename keeps address/token; blank fields are left unchanged.
	h := &Host{Name: "edge", Kind: HostKindAgent, Address: "http://10.0.0.5:8080", Token: "secret"}
	if err := s.CreateHost(h); err != nil {
		t.Fatalf("CreateHost: %v", err)
	}
	if err := s.UpdateHost(h.ID, "edge-renamed", "", ""); err != nil {
		t.Fatalf("UpdateHost(agent rename): %v", err)
	}
	got, _ := s.GetHost(h.ID)
	if got.Name != "edge-renamed" || got.Address != "http://10.0.0.5:8080" || got.Token != "secret" {
		t.Fatalf("agent rename clobbered fields: %+v", got)
	}

	// Agent host: address/token can be re-pointed.
	if err := s.UpdateHost(h.ID, "edge-renamed", "http://10.0.0.9:9090", "secret2"); err != nil {
		t.Fatalf("UpdateHost(agent repoint): %v", err)
	}
	got, _ = s.GetHost(h.ID)
	if got.Address != "http://10.0.0.9:9090" || got.Token != "secret2" {
		t.Fatalf("agent repoint not applied: %+v", got)
	}

	// Blank name leaves the name unchanged (same "blank = unchanged" rule as
	// address/token). Non-empty validation is enforced by the HTTP handler.
	if err := s.UpdateHost(h.ID, "", "", ""); err != nil {
		t.Fatalf("UpdateHost(blank name): %v", err)
	}
	got, _ = s.GetHost(h.ID)
	if got.Name != "edge-renamed" {
		t.Fatalf("blank name changed the name to %q", got.Name)
	}
}

func TestContainerPrefsHostScoped(t *testing.T) {
	s := newTestStore(t)

	// Same container name on two hosts is independent.
	if err := s.SetAutoUpdate(1, "web", true); err != nil {
		t.Fatalf("SetAutoUpdate h1: %v", err)
	}
	if err := s.SetAutoUpdate(2, "web", false); err != nil {
		t.Fatalf("SetAutoUpdate h2: %v", err)
	}
	if auto, _ := s.GetAutoUpdate(1, "web"); !auto {
		t.Fatal("host1 web should be true")
	}
	if auto, _ := s.GetAutoUpdate(2, "web"); auto {
		t.Fatal("host2 web should be false")
	}

	prefs, err := s.AutoUpdatePrefsForHost(1)
	if err != nil {
		t.Fatalf("AutoUpdatePrefsForHost: %v", err)
	}
	if prefs["web"] != true {
		t.Fatalf("AutoUpdatePrefsForHost(1) = %v, want web=true", prefs)
	}
}

func TestAutoUpdateUpsertWorksForAgentHost(t *testing.T) {
	s := newTestStore(t)
	if err := s.SetAutoUpdate(7, "private-app", true); err != nil {
		t.Fatalf("SetAutoUpdate true: %v", err)
	}
	auto, err := s.GetAutoUpdate(7, "private-app")
	if err != nil {
		t.Fatal(err)
	}
	if !auto {
		t.Fatal("agent auto-update pref was not saved")
	}
	if err := s.SetAutoUpdate(7, "private-app", false); err != nil {
		t.Fatalf("SetAutoUpdate false: %v", err)
	}
	auto, err = s.GetAutoUpdate(7, "private-app")
	if err != nil {
		t.Fatal(err)
	}
	if auto {
		t.Fatal("agent auto-update pref was not updated to false")
	}
}

func TestContainerCacheHostScoped(t *testing.T) {
	s := newTestStore(t)

	c := &ContainerCache{
		HostID: 1, Name: "web", ImageName: "nginx", ImageTag: "latest",
		CurrentDigest: "sha256:aaa", UpdateAvailable: true, Status: "update_available",
		LastCheckedAt: time.Now(),
	}
	if err := s.UpsertCache(c); err != nil {
		t.Fatalf("UpsertCache: %v", err)
	}
	c.Status = "up_to_date"
	c.UpdateAvailable = false
	if err := s.UpsertCache(c); err != nil {
		t.Fatalf("UpsertCache update: %v", err)
	}
	// Same name, different host = separate row.
	if err := s.UpsertCache(&ContainerCache{HostID: 2, Name: "web", Status: "failed"}); err != nil {
		t.Fatalf("UpsertCache h2: %v", err)
	}

	list, err := s.ListCache(1)
	if err != nil {
		t.Fatalf("ListCache: %v", err)
	}
	if len(list) != 1 {
		t.Fatalf("ListCache(1) len = %d, want 1", len(list))
	}
	if list[0].Status != "up_to_date" {
		t.Fatalf("cache not updated: %+v", list[0])
	}

	all, _ := s.ListAllCache()
	if len(all) != 2 {
		t.Fatalf("ListAllCache len = %d, want 2", len(all))
	}

	got, _ := s.GetCache(1, "web")
	if got == nil || got.Status != "up_to_date" {
		t.Fatalf("GetCache(1,web) = %+v", got)
	}
}

func TestUpdateEventsPagination(t *testing.T) {
	s := newTestStore(t)

	for i := 0; i < 5; i++ {
		if err := s.AddEvent(&UpdateEvent{
			HostID: 1, ContainerName: "web", ImageName: "nginx",
			Result: "success", Trigger: "manual",
		}); err != nil {
			t.Fatalf("AddEvent %d: %v", i, err)
		}
	}
	// An event on another host should not appear in host 1's list.
	_ = s.AddEvent(&UpdateEvent{HostID: 2, ContainerName: "db", Result: "success", Trigger: "auto"})

	events, total, err := s.ListEvents(1, 0, 3)
	if err != nil {
		t.Fatalf("ListEvents: %v", err)
	}
	if total != 5 {
		t.Fatalf("total = %d, want 5 (host-scoped)", total)
	}
	if len(events) != 3 {
		t.Fatalf("page len = %d, want 3", len(events))
	}

	// hostID 0 = all hosts.
	_, allTotal, _ := s.ListEvents(0, 0, 100)
	if allTotal != 6 {
		t.Fatalf("all-hosts total = %d, want 6", allTotal)
	}
}

func TestNotifyTemplates(t *testing.T) {
	s := newTestStore(t)

	if tpl, err := s.GetTemplate(NotifyEventUpdated); err != nil || tpl != nil {
		t.Fatalf("GetTemplate unset = (%v,%v), want (nil,nil)", tpl, err)
	}
	if err := s.SaveTemplate(&NotifyTemplate{Event: NotifyEventUpdated, Body: "hi {{.Count}}", Enabled: true}); err != nil {
		t.Fatalf("SaveTemplate: %v", err)
	}
	tpl, _ := s.GetTemplate(NotifyEventUpdated)
	if tpl == nil || tpl.Body != "hi {{.Count}}" {
		t.Fatalf("GetTemplate = %+v", tpl)
	}
	if err := s.DeleteTemplate(NotifyEventUpdated); err != nil {
		t.Fatalf("DeleteTemplate: %v", err)
	}
	if tpl, _ := s.GetTemplate(NotifyEventUpdated); tpl != nil {
		t.Fatal("template should be gone after delete")
	}
}

func TestRegistryCredentials(t *testing.T) {
	s := newTestStore(t)

	c := &RegistryCredential{Registry: "ghcr.io", Username: "bob", PasswordEnc: "enc1"}
	if err := s.SaveCredential(c); err != nil {
		t.Fatalf("SaveCredential: %v", err)
	}
	// Upsert by registry (unique) — same registry overwrites.
	if err := s.SaveCredential(&RegistryCredential{Registry: "ghcr.io", Username: "bob2", PasswordEnc: "enc2"}); err != nil {
		t.Fatalf("SaveCredential upsert: %v", err)
	}
	list, _ := s.ListCredentials()
	if len(list) != 1 {
		t.Fatalf("ListCredentials len = %d, want 1 (upsert by registry)", len(list))
	}
	if list[0].Username != "bob2" {
		t.Fatalf("credential not upserted: %+v", list[0])
	}
	if err := s.DeleteCredential(list[0].ID); err != nil {
		t.Fatalf("DeleteCredential: %v", err)
	}
	if l, _ := s.ListCredentials(); len(l) != 0 {
		t.Fatal("credential should be gone")
	}
}

func TestPendingApprovals(t *testing.T) {
	s := newTestStore(t)

	a, err := s.CreateApproval(&PendingApproval{
		HostID: 1, ContainerName: "web", ImageName: "nginx:latest",
		FromDigest: "sha256:old", ToDigest: "sha256:new",
	})
	if err != nil {
		t.Fatalf("CreateApproval: %v", err)
	}
	if a.Status != ApprovalPending {
		t.Fatalf("new approval status = %q, want pending", a.Status)
	}

	pending, _ := s.ListPendingApprovals(1)
	if len(pending) != 1 {
		t.Fatalf("ListPendingApprovals = %d, want 1", len(pending))
	}

	if err := s.DecideApproval(a.ID, ApprovalApproved, 7); err != nil {
		t.Fatalf("DecideApproval: %v", err)
	}
	got, _ := s.GetApproval(a.ID)
	if got.Status != ApprovalApproved || got.DecidedBy != 7 {
		t.Fatalf("approval not decided: %+v", got)
	}
	// No longer pending.
	if p, _ := s.ListPendingApprovals(1); len(p) != 0 {
		t.Fatal("approved item should not be pending")
	}
}

func TestAuditEventsPagination(t *testing.T) {
	s := newTestStore(t)

	for i := 0; i < 5; i++ {
		if err := s.AddAuditEvent(&AuditEvent{
			ActorID:   1,
			ActorName: "admin",
			Action:    "settings.update",
			Resource:  "settings",
			Summary:   "updated",
			Metadata:  "{}",
		}); err != nil {
			t.Fatalf("AddAuditEvent %d: %v", i, err)
		}
	}

	events, total, err := s.ListAuditEvents(0, 3)
	if err != nil {
		t.Fatalf("ListAuditEvents: %v", err)
	}
	if total != 5 {
		t.Fatalf("total = %d, want 5", total)
	}
	if len(events) != 3 {
		t.Fatalf("page len = %d, want 3", len(events))
	}
	if events[0].ID < events[1].ID {
		t.Fatalf("events are not newest first: %+v", events)
	}
}
