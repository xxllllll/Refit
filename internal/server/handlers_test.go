package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/go-chi/chi/v5"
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
