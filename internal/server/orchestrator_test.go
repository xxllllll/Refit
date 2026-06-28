package server

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/store"
)

// fakeWorker is a deterministic in-memory Worker for testing the orchestrator's
// detect/auto-update gating logic without real Docker or registries.
type fakeWorker struct {
	views        []engine.ContainerView
	detect       map[string]engine.DetectResult // by name
	updated      []string                       // names Update was called on, in order
	updateResult map[string]engine.UpdateResult
}

func (f *fakeWorker) List(context.Context) ([]engine.ContainerView, error) {
	return f.views, nil
}

func (f *fakeWorker) Detect(_ context.Context, names []string) ([]engine.DetectResult, error) {
	allowed := nameSet(names)
	out := make([]engine.DetectResult, 0, len(f.views))
	for _, v := range f.views {
		if allowed != nil && !allowed[v.Name] {
			continue
		}
		if r, ok := f.detect[v.Name]; ok {
			out = append(out, r)
		}
	}
	return out, nil
}

func (f *fakeWorker) Update(_ context.Context, name string) (engine.UpdateResult, error) {
	f.updated = append(f.updated, name)
	if r, ok := f.updateResult[name]; ok {
		return r, nil
	}
	return engine.UpdateResult{Name: name, Result: engine.ResultSuccess, ToDigest: "sha256:new"}, nil
}

// fakeRegistry is a single-host Registry over one fakeWorker (host id 1).
type fakeRegistry struct {
	w engine.Worker
}

func (r fakeRegistry) Worker(hostID uint) (engine.Worker, bool) {
	if hostID == store.LocalHostID {
		return r.w, true
	}
	return nil, false
}

func (r fakeRegistry) HostIDs() []uint { return []uint{store.LocalHostID} }

func nameSet(names []string) map[string]bool {
	if len(names) == 0 {
		return nil
	}
	out := make(map[string]bool, len(names))
	for _, name := range names {
		out[name] = true
	}
	return out
}

func newTestOrch(t *testing.T, w engine.Worker) (*Orchestrator, *store.Store) {
	t.Helper()
	st, err := store.Open(":memory:")
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	return NewOrchestrator(fakeRegistry{w: w}, st, newSSEHub(), nil), st
}

// Auto-apply must update only stale containers whose auto-update is enabled
// (explicit pref OR watchtower label), and leave others as "available".
func TestDetectAutoApplyGating(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{
			{Name: "auto-on", ImageName: "img-a", ImageTag: "latest"},
			{Name: "auto-off", ImageName: "img-b", ImageTag: "latest"},
			{Name: "labelled", ImageName: "img-c", ImageTag: "latest", LabelEnabled: true},
			{Name: "fresh", ImageName: "img-d", ImageTag: "latest"},
			{Name: "broken", ImageName: "img-e", ImageTag: "latest"},
		},
		detect: map[string]engine.DetectResult{
			"auto-on":  {Name: "auto-on", UpdateAvailable: true},
			"auto-off": {Name: "auto-off", UpdateAvailable: true},
			"labelled": {Name: "labelled", UpdateAvailable: true},
			"fresh":    {Name: "fresh", UpdateAvailable: false},
			"broken":   {Name: "broken", Error: "401 unauthorized"},
		},
	}
	o, st := newTestOrch(t, w)

	// Enable auto-update only on "auto-on" (labelled relies on its label).
	if err := st.SetAutoUpdate(store.LocalHostID, "auto-on", true); err != nil {
		t.Fatal(err)
	}

	summary, err := o.DetectAll(context.Background(), true)
	if err != nil {
		t.Fatalf("detect: %v", err)
	}

	if summary.Found != 3 {
		t.Errorf("Found = %d, want 3", summary.Found)
	}
	// auto-on + labelled should be auto-updated; auto-off should not.
	if summary.AutoUpdated != 2 {
		t.Errorf("AutoUpdated = %d, want 2", summary.AutoUpdated)
	}
	updated := map[string]bool{}
	for _, n := range w.updated {
		updated[n] = true
	}
	if !updated["auto-on"] || !updated["labelled"] {
		t.Errorf("expected auto-on and labelled updated, got %v", w.updated)
	}
	if updated["auto-off"] || updated["fresh"] || updated["broken"] {
		t.Errorf("unexpected update of a non-eligible container: %v", w.updated)
	}

	// History should record exactly the two auto updates with trigger auto/label.
	events, total, err := st.ListEvents(0, 0, 50)
	if err != nil {
		t.Fatal(err)
	}
	if total != 2 {
		t.Fatalf("history total = %d, want 2", total)
	}
	byName := map[string]store.UpdateEvent{}
	for _, e := range events {
		byName[e.ContainerName] = e
	}
	if byName["auto-on"].Trigger != store.TriggerAuto {
		t.Errorf("auto-on trigger = %q, want %q", byName["auto-on"].Trigger, store.TriggerAuto)
	}
	if byName["labelled"].Trigger != store.TriggerLabel {
		t.Errorf("labelled trigger = %q, want %q", byName["labelled"].Trigger, store.TriggerLabel)
	}
	if byName["auto-on"].Result != "success" {
		t.Errorf("auto-on result = %q, want success", byName["auto-on"].Result)
	}
}

// Manual detect (autoApply=false) must never update anything, even eligible ones.
func TestDetectManualNeverUpdates(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{{Name: "auto-on", ImageName: "img", ImageTag: "latest"}},
		detect: map[string]engine.DetectResult{
			"auto-on": {Name: "auto-on", UpdateAvailable: true},
		},
	}
	o, st := newTestOrch(t, w)
	if err := st.SetAutoUpdate(store.LocalHostID, "auto-on", true); err != nil {
		t.Fatal(err)
	}

	summary, err := o.DetectAll(context.Background(), false)
	if err != nil {
		t.Fatal(err)
	}
	if summary.Found != 1 {
		t.Errorf("Found = %d, want 1", summary.Found)
	}
	if summary.AutoUpdated != 0 {
		t.Errorf("AutoUpdated = %d, want 0 (manual)", summary.AutoUpdated)
	}
	if len(w.updated) != 0 {
		t.Errorf("manual detect updated containers: %v", w.updated)
	}
}

// UpdateOne (manual button) updates regardless of auto-update setting and
// records a manual-trigger history row.
func TestUpdateOneManual(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{{Name: "c1", ImageName: "img", ImageTag: "latest"}},
	}
	o, st := newTestOrch(t, w)

	res, err := o.UpdateOne(context.Background(), store.LocalHostID, "c1", 0)
	if err != nil {
		t.Fatal(err)
	}
	if res.Result != engine.ResultSuccess {
		t.Errorf("result = %q, want success", res.Result)
	}
	if len(w.updated) != 1 || w.updated[0] != "c1" {
		t.Errorf("updated = %v, want [c1]", w.updated)
	}
	events, total, _ := st.ListEvents(0, 0, 50)
	if total != 1 || events[0].Trigger != store.TriggerManual {
		t.Errorf("want 1 manual event, got total=%d events=%+v", total, events)
	}
}

// UpdateNamesHost (the "update stack" action) updates exactly the named
// containers under the single-flight lock and records one manual event each.
func TestUpdateNamesHost(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{
			{Name: "web", ImageName: "img", ImageTag: "latest", ComposeProject: "blog", ComposeService: "web"},
			{Name: "db", ImageName: "img", ImageTag: "latest", ComposeProject: "blog", ComposeService: "db"},
			{Name: "other", ImageName: "img", ImageTag: "latest", ComposeProject: "unrelated"},
		},
	}
	o, st := newTestOrch(t, w)

	res, err := o.UpdateNamesHost(context.Background(), store.LocalHostID, []string{"web", "db"}, 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(res) != 2 {
		t.Fatalf("results = %d, want 2", len(res))
	}
	// Only the named members were updated, not the unrelated container.
	if len(w.updated) != 2 || w.updated[0] != "web" || w.updated[1] != "db" {
		t.Errorf("updated = %v, want [web db]", w.updated)
	}
	_, total, _ := st.ListEvents(0, 0, 50)
	if total != 2 {
		t.Errorf("want 2 events, got %d", total)
	}
}

// Approval policy: auto-eligible stale containers create a pending approval
// instead of updating immediately.
func TestApprovalGating(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{{Name: "auto-on", ImageName: "img", ImageTag: "latest"}},
		detect: map[string]engine.DetectResult{
			"auto-on": {Name: "auto-on", UpdateAvailable: true},
		},
	}
	o, st := newTestOrch(t, w)
	if err := st.SetAutoUpdate(store.LocalHostID, "auto-on", true); err != nil {
		t.Fatal(err)
	}
	if err := st.SetSetting(store.SettingApprovalRequired, "true"); err != nil {
		t.Fatal(err)
	}

	if _, err := o.DetectAll(context.Background(), true); err != nil {
		t.Fatal(err)
	}
	// Should NOT have updated; should have created a pending approval.
	if len(w.updated) != 0 {
		t.Errorf("approval-gated detect updated immediately: %v", w.updated)
	}
	pending, err := st.ListPendingApprovals(0)
	if err != nil {
		t.Fatal(err)
	}
	if len(pending) != 1 || pending[0].ContainerName != "auto-on" {
		t.Fatalf("want 1 pending approval for auto-on, got %+v", pending)
	}

	// Approving it triggers the update.
	res, err := o.ApproveAndUpdate(context.Background(), pending[0].ID, 7)
	if err != nil {
		t.Fatal(err)
	}
	if res.Result != engine.ResultSuccess {
		t.Errorf("approved update result = %q, want success", res.Result)
	}
	if len(w.updated) != 1 || w.updated[0] != "auto-on" {
		t.Errorf("approved update did not run: %v", w.updated)
	}
	events, _, _ := st.ListEvents(0, 0, 50)
	if len(events) == 0 || events[0].Trigger != store.TriggerApproval {
		t.Errorf("want approval-trigger event, got %+v", events)
	}
}

// The single-flight lock must reject a concurrent pass with ErrBusy.
func TestSingleFlight(t *testing.T) {
	w := &fakeWorker{}
	o, _ := newTestOrch(t, w)

	if !o.tryLock() {
		t.Fatal("first lock should succeed")
	}
	if _, err := o.DetectAll(context.Background(), false); err != ErrBusy {
		t.Errorf("expected ErrBusy while locked, got %v", err)
	}
	o.unlock()
	if _, err := o.DetectAll(context.Background(), false); err != nil {
		t.Errorf("after unlock detect should run, got %v", err)
	}
}

func TestPlanUpdatesDecisionMappingHasNoSideEffects(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{
			{Name: "auto-on", ImageName: "nginx", ImageTag: "latest"},
			{Name: "auto-off", ImageName: "redis", ImageTag: "7"},
			{Name: "labelled", ImageName: "busybox", ImageTag: "latest", LabelEnabled: true},
			{Name: "fresh", ImageName: "alpine", ImageTag: "3"},
			{Name: "broken", ImageName: "ghcr.io/acme/app", ImageTag: "latest"},
		},
		detect: map[string]engine.DetectResult{
			"auto-on":  {Name: "auto-on", CurrentDigest: "sha256:old", UpdateAvailable: true},
			"auto-off": {Name: "auto-off", CurrentDigest: "sha256:old", UpdateAvailable: true},
			"labelled": {Name: "labelled", CurrentDigest: "sha256:old", UpdateAvailable: true},
			"fresh":    {Name: "fresh", CurrentDigest: "sha256:same", UpdateAvailable: false},
			"broken":   {Name: "broken", Error: "401 unauthorized"},
		},
	}
	o, st := newTestOrch(t, w)
	if err := st.SetAutoUpdate(store.LocalHostID, "auto-on", true); err != nil {
		t.Fatal(err)
	}
	if err := st.SaveCredential(&store.RegistryCredential{Registry: "ghcr.io/acme", Username: "u", PasswordEnc: "enc"}); err != nil {
		t.Fatal(err)
	}

	plan, err := o.PlanUpdates(context.Background(), store.LocalHostID, nil)
	if err != nil {
		t.Fatal(err)
	}

	byName := map[string]UpdatePlanItem{}
	for _, item := range plan.Items {
		byName[item.ContainerName] = item
	}
	assertDecision(t, byName, "auto-on", PlanDecisionAutoUpdateNow)
	assertDecision(t, byName, "auto-off", PlanDecisionManualAvailable)
	assertDecision(t, byName, "labelled", PlanDecisionAutoUpdateNow)
	assertDecision(t, byName, "fresh", PlanDecisionNoUpdate)
	assertDecision(t, byName, "broken", PlanDecisionDetectFailed)
	if byName["broken"].CredentialStatus != CredentialStatusConfigured {
		t.Fatalf("broken credential status = %q, want configured", byName["broken"].CredentialStatus)
	}
	if len(w.updated) != 0 {
		t.Fatalf("plan updated containers: %v", w.updated)
	}
	if _, total, _ := st.ListEvents(0, 0, 50); total != 0 {
		t.Fatalf("plan wrote update history, total = %d", total)
	}
	if pending, _ := st.ListPendingApprovals(0); len(pending) != 0 {
		t.Fatalf("plan created approvals: %+v", pending)
	}
	if plan.Summary.Updates != 3 || plan.Summary.DetectFailed != 1 {
		t.Fatalf("summary = %+v", plan.Summary)
	}
}

func TestPlanUpdatesApprovalAndWindowDecisions(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{{Name: "auto-on", ImageName: "nginx", ImageTag: "latest"}},
		detect: map[string]engine.DetectResult{
			"auto-on": {Name: "auto-on", UpdateAvailable: true},
		},
	}
	o, st := newTestOrch(t, w)
	if err := st.SetAutoUpdate(store.LocalHostID, "auto-on", true); err != nil {
		t.Fatal(err)
	}
	if err := st.SetSetting(store.SettingApprovalRequired, "true"); err != nil {
		t.Fatal(err)
	}
	plan, err := o.PlanUpdates(context.Background(), store.LocalHostID, nil)
	if err != nil {
		t.Fatal(err)
	}
	assertDecision(t, onlyPlanItems(plan), "auto-on", PlanDecisionPendingApproval)

	if err := st.SetSetting(store.SettingApprovalRequired, "false"); err != nil {
		t.Fatal(err)
	}
	closedDay := (int(time.Now().Weekday()) + 1) % 7
	raw, _ := json.Marshal([]maintenanceWindow{{Days: []int{closedDay}, Start: "00:00", End: "23:59"}})
	if err := st.SetSetting(store.SettingMaintenanceWindows, string(raw)); err != nil {
		t.Fatal(err)
	}
	plan, err = o.PlanUpdates(context.Background(), store.LocalHostID, nil)
	if err != nil {
		t.Fatal(err)
	}
	assertDecision(t, onlyPlanItems(plan), "auto-on", PlanDecisionDeferredWindow)
}

func TestPlanUpdatesExplicitNames(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{
			{Name: "web", ImageName: "nginx", ImageTag: "latest"},
			{Name: "db", ImageName: "postgres", ImageTag: "16"},
		},
		detect: map[string]engine.DetectResult{
			"web": {Name: "web", UpdateAvailable: true},
			"db":  {Name: "db", UpdateAvailable: true},
		},
	}
	o, _ := newTestOrch(t, w)
	plan, err := o.PlanUpdates(context.Background(), store.LocalHostID, []string{"web"})
	if err != nil {
		t.Fatal(err)
	}
	if len(plan.Items) != 1 || plan.Items[0].ContainerName != "web" {
		t.Fatalf("plan items = %+v, want only web", plan.Items)
	}
}

func onlyPlanItems(plan UpdatePlanResponse) map[string]UpdatePlanItem {
	out := make(map[string]UpdatePlanItem, len(plan.Items))
	for _, item := range plan.Items {
		out[item.ContainerName] = item
	}
	return out
}

func assertDecision(t *testing.T, items map[string]UpdatePlanItem, name, want string) {
	t.Helper()
	got, ok := items[name]
	if !ok {
		t.Fatalf("missing plan item %q in %+v", name, items)
	}
	if got.Decision != want {
		t.Fatalf("%s decision = %q, want %q", name, got.Decision, want)
	}
}
