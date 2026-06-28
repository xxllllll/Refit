package agent

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/xxllllll/dockerdog/internal/engine"
)

type credentialWorker struct {
	creds map[string]string
}

func (w *credentialWorker) List(context.Context) ([]engine.ContainerView, error) { return nil, nil }
func (w *credentialWorker) Detect(context.Context, []string) ([]engine.DetectResult, error) {
	return nil, nil
}
func (w *credentialWorker) Update(context.Context, string) (engine.UpdateResult, error) {
	return engine.UpdateResult{}, nil
}
func (w *credentialWorker) SetCredentials(creds map[string]string) { w.creds = creds }

func TestCredentialsEndpointInstallsCredentials(t *testing.T) {
	worker := &credentialWorker{}
	srv := New(worker, "secret")
	req := httptest.NewRequest(http.MethodPost, "/agent/v1/credentials", bytes.NewBufferString(`{"credentials":{"ghcr.io":"auth"}}`))
	req.Header.Set("Authorization", "Bearer secret")
	req.Header.Set("Content-Type", "application/json")
	res := httptest.NewRecorder()

	srv.Router().ServeHTTP(res, req)

	if res.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	if worker.creds["ghcr.io"] != "auth" {
		t.Fatalf("creds = %#v", worker.creds)
	}
}
