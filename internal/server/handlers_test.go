package server

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/xxllllll/dockerdog/internal/auth"
	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/store"
)

type recordingRegistry struct {
	ids     []uint
	workers map[uint]*recordingWorker
}

func (r recordingRegistry) Worker(hostID uint) (engine.Worker, bool) {
	w, ok := r.workers[hostID]
	return w, ok
}

func (r recordingRegistry) HostIDs() []uint { return r.ids }

type recordingWorker struct {
	hostID uint
	calls  *[]uint
}

func (w *recordingWorker) List(context.Context) ([]engine.ContainerView, error) {
	return []engine.ContainerView{{Name: "web", ImageName: "nginx", ImageTag: "latest"}}, nil
}

func (w *recordingWorker) Detect(context.Context, []string) ([]engine.DetectResult, error) {
	*w.calls = append(*w.calls, w.hostID)
	return []engine.DetectResult{{Name: "web", CurrentDigest: "sha256:old"}}, nil
}

func (w *recordingWorker) Update(context.Context, string) (engine.UpdateResult, error) {
	return engine.UpdateResult{Name: "web", Result: engine.ResultSuccess}, nil
}

func TestHostIDParamReadsQueryHostID(t *testing.T) {
	r := httptest.NewRequest(http.MethodGet, "/api/containers?hostId=7", nil)

	if got := hostIDParam(r); got != 7 {
		t.Fatalf("hostIDParam(query) = %d, want 7", got)
	}
}

func TestHostIDParamKeepsLocalDefaultForMissingZeroOrInvalid(t *testing.T) {
	tests := []string{
		"/api/containers",
		"/api/containers?hostId=0",
		"/api/containers?hostId=bad",
	}
	for _, path := range tests {
		r := httptest.NewRequest(http.MethodGet, path, nil)
		if got := hostIDParam(r); got != store.LocalHostID {
			t.Fatalf("hostIDParam(%q) = %d, want %d", path, got, store.LocalHostID)
		}
	}
}

func TestHostIDParamFallsBackToRouteParam(t *testing.T) {
	r := httptest.NewRequest(http.MethodPost, "/unused", nil)
	rctx := chi.NewRouteContext()
	rctx.URLParams.Add("hostId", "9")
	r = r.WithContext(context.WithValue(r.Context(), chi.RouteCtxKey, rctx))

	if got := hostIDParam(r); got != 9 {
		t.Fatalf("hostIDParam(route param) = %d, want 9", got)
	}
}

func TestHandleDetectUsesExplicitQueryHostID(t *testing.T) {
	tests := []struct {
		name      string
		path      string
		wantCalls []uint
	}{
		{name: "remote host", path: "/api/detect?hostId=7", wantCalls: []uint{7}},
		{name: "all hosts sentinel", path: "/api/detect?hostId=0", wantCalls: []uint{store.LocalHostID, 7}},
		{name: "missing host", path: "/api/detect", wantCalls: []uint{store.LocalHostID, 7}},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			var calls []uint
			st, err := store.Open(":memory:")
			if err != nil {
				t.Fatalf("open store: %v", err)
			}
			reg := recordingRegistry{
				ids: []uint{store.LocalHostID, 7},
				workers: map[uint]*recordingWorker{
					store.LocalHostID: {hostID: store.LocalHostID, calls: &calls},
					7:                 {hostID: 7, calls: &calls},
				},
			}
			s := &Server{orch: NewOrchestrator(reg, st, newSSEHub(), nil)}

			r := httptest.NewRequest(http.MethodPost, tt.path, nil)
			w := httptest.NewRecorder()

			s.handleDetect(w, r)

			if w.Code != http.StatusOK {
				t.Fatalf("status = %d, body = %s", w.Code, w.Body.String())
			}
			if len(calls) != len(tt.wantCalls) {
				t.Fatalf("calls = %v, want %v", calls, tt.wantCalls)
			}
			for i, want := range tt.wantCalls {
				if calls[i] != want {
					t.Fatalf("calls = %v, want %v", calls, tt.wantCalls)
				}
			}
		})
	}
}

func TestHandleDetectAutoAppliesEnabledContainer(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{{Name: "auto-on", ImageName: "nginx", ImageTag: "latest"}},
		detect: map[string]engine.DetectResult{
			"auto-on": {Name: "auto-on", UpdateAvailable: true},
		},
	}
	st, err := store.Open(":memory:")
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	if err := st.SetAutoUpdate(store.LocalHostID, "auto-on", true); err != nil {
		t.Fatal(err)
	}
	s := &Server{orch: NewOrchestrator(fakeRegistry{w: w}, st, newSSEHub(), nil)}

	r := httptest.NewRequest(http.MethodPost, "/api/detect?hostId=1", nil)
	res := httptest.NewRecorder()
	s.handleDetect(res, r)

	if res.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	if len(w.updated) != 1 || w.updated[0] != "auto-on" {
		t.Fatalf("Detect Now did not auto-update enabled stale container: %v", w.updated)
	}
}

func TestHandleListContainersReturnsCachedSnapshotWithoutWaitingForWorker(t *testing.T) {
	w := &failingListWorker{}
	st, err := store.Open(":memory:")
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	if err := st.UpsertCache(&store.ContainerCache{
		HostID:          store.LocalHostID,
		Name:            "cached-web",
		ImageName:       "nginx",
		ImageTag:        "latest",
		Running:         true,
		Status:          "up_to_date",
		LastCheckedAt:   time.Now(),
		UpdateAvailable: false,
	}); err != nil {
		t.Fatal(err)
	}
	s := &Server{store: st, orch: NewOrchestrator(fakeRegistry{w: w}, st, newSSEHub(), nil)}

	req := httptest.NewRequest(http.MethodGet, "/api/containers?hostId=1", nil)
	res := httptest.NewRecorder()
	s.handleListContainers(res, req)

	if res.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	var body ContainersResponse
	if err := json.Unmarshal(res.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if len(body.Containers) != 1 || body.Containers[0].Name != "cached-web" {
		t.Fatalf("containers = %+v", body.Containers)
	}
}

func TestUpdatePlanRouteOperatorOnlyAndNoHistorySideEffect(t *testing.T) {
	w := &fakeWorker{
		views: []engine.ContainerView{{Name: "web", ImageName: "nginx", ImageTag: "latest"}},
		detect: map[string]engine.DetectResult{
			"web": {Name: "web", CurrentDigest: "sha256:old", UpdateAvailable: true},
		},
	}
	s, token, st := newHTTPTestServer(t, store.RoleOperator, w)
	body := bytes.NewBufferString(`{"names":["web"]}`)
	req := httptest.NewRequest(http.MethodPost, "/api/update-plan?hostId=1", body)
	req.AddCookie(&http.Cookie{Name: auth.CookieName, Value: token})
	res := httptest.NewRecorder()

	s.Router().ServeHTTP(res, req)

	if res.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	var plan UpdatePlanResponse
	if err := json.Unmarshal(res.Body.Bytes(), &plan); err != nil {
		t.Fatal(err)
	}
	if len(plan.Items) != 1 || plan.Items[0].ContainerName != "web" {
		t.Fatalf("plan = %+v", plan)
	}
	if _, total, _ := st.ListEvents(0, 0, 50); total != 0 {
		t.Fatalf("update plan wrote history, total = %d", total)
	}

	viewerServer, viewerToken, _ := newHTTPTestServer(t, store.RoleViewer, w)
	req = httptest.NewRequest(http.MethodPost, "/api/update-plan", bytes.NewBufferString(`{}`))
	req.AddCookie(&http.Cookie{Name: auth.CookieName, Value: viewerToken})
	res = httptest.NewRecorder()
	viewerServer.Router().ServeHTTP(res, req)
	if res.Code != http.StatusForbidden {
		t.Fatalf("viewer status = %d, want 403", res.Code)
	}
}

type failingListWorker struct{}

func (w *failingListWorker) List(context.Context) ([]engine.ContainerView, error) {
	return nil, errors.New("live docker list should not block cached response")
}

func (w *failingListWorker) Detect(context.Context, []string) ([]engine.DetectResult, error) {
	return nil, nil
}

func (w *failingListWorker) Update(context.Context, string) (engine.UpdateResult, error) {
	return engine.UpdateResult{}, nil
}

func TestAuditRouteAdminOnly(t *testing.T) {
	w := &fakeWorker{}
	adminServer, adminToken, st := newHTTPTestServer(t, store.RoleAdmin, w)
	if err := st.AddAuditEvent(&store.AuditEvent{
		ActorName: "admin",
		Action:    "settings.update",
		Resource:  "settings",
		Metadata:  "{}",
	}); err != nil {
		t.Fatal(err)
	}

	req := httptest.NewRequest(http.MethodGet, "/api/audit?page=1", nil)
	req.AddCookie(&http.Cookie{Name: auth.CookieName, Value: adminToken})
	res := httptest.NewRecorder()
	adminServer.Router().ServeHTTP(res, req)
	if res.Code != http.StatusOK {
		t.Fatalf("admin status = %d, body = %s", res.Code, res.Body.String())
	}

	operatorServer, operatorToken, _ := newHTTPTestServer(t, store.RoleOperator, w)
	req = httptest.NewRequest(http.MethodGet, "/api/audit?page=1", nil)
	req.AddCookie(&http.Cookie{Name: auth.CookieName, Value: operatorToken})
	res = httptest.NewRecorder()
	operatorServer.Router().ServeHTTP(res, req)
	if res.Code != http.StatusForbidden {
		t.Fatalf("operator status = %d, want 403", res.Code)
	}
}

func TestSafeAuditMetadataDropsSensitiveKeys(t *testing.T) {
	raw := safeAuditMetadata(map[string]any{
		"registry": "ghcr.io",
		"token":    "agent-token",
		"password": "secret",
		"session":  "cookie",
	})
	if strings.Contains(raw, "agent-token") || strings.Contains(raw, "secret") || strings.Contains(raw, "cookie") {
		t.Fatalf("sensitive value leaked into metadata: %s", raw)
	}
	if !strings.Contains(raw, "ghcr.io") {
		t.Fatalf("safe field missing from metadata: %s", raw)
	}
}

func newHTTPTestServer(t *testing.T, role string, w engine.Worker) (*Server, string, *store.Store) {
	t.Helper()
	st, err := store.Open(":memory:")
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	authSvc := auth.NewService(st, false)
	if _, err := authSvc.CreateUser("tester", "password123", role); err != nil {
		t.Fatalf("create user: %v", err)
	}
	token, err := authSvc.Login("tester", "password123")
	if err != nil {
		t.Fatalf("login: %v", err)
	}
	s := &Server{
		store: st,
		auth:  authSvc,
		orch:  NewOrchestrator(fakeRegistry{w: w}, st, newSSEHub(), nil),
		hub:   newSSEHub(),
	}
	return s, token, st
}
