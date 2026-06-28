package agent

import (
	"bytes"
	"context"
	"encoding/json"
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

type fakeUpdater struct {
	info   engine.AgentSelfUpdateInfo
	status engine.AgentUpdateStatus
	req    engine.AgentSelfUpdateRequest
}

func (u *fakeUpdater) Info() engine.AgentSelfUpdateInfo { return u.info }

func (u *fakeUpdater) Start(_ context.Context, req engine.AgentSelfUpdateRequest) (engine.AgentSelfUpdateResponse, error) {
	u.req = req
	u.status = engine.AgentUpdateStatus{OperationID: "op-1", State: "accepted"}
	return engine.AgentSelfUpdateResponse{Accepted: true, OperationID: "op-1", State: "accepted"}, nil
}

func (u *fakeUpdater) Status() engine.AgentUpdateStatus { return u.status }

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

func TestControlHelloReportsProtocols(t *testing.T) {
	updater := &fakeUpdater{info: engine.AgentSelfUpdateInfo{Supported: true, ContainerName: "dockerdog-agent"}}
	srv := NewWithUpdater(&credentialWorker{}, "secret", updater)
	req := httptest.NewRequest(http.MethodGet, "/agent/control/v1/hello", nil)
	req.Header.Set("Authorization", "Bearer secret")
	res := httptest.NewRecorder()

	srv.Router().ServeHTTP(res, req)

	if res.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	var hello engine.AgentHello
	if err := json.NewDecoder(res.Body).Decode(&hello); err != nil {
		t.Fatalf("decode hello: %v", err)
	}
	if hello.ControlProtocol != engine.AgentControlProtocol || hello.WorkerProtocol != engine.AgentWorkerProtocol {
		t.Fatalf("protocols = %+v", hello)
	}
	if !hello.SelfUpdate.Supported || hello.SelfUpdate.ContainerName != "dockerdog-agent" {
		t.Fatalf("self update = %+v", hello.SelfUpdate)
	}
}

func TestSelfUpdateDisabledReturnsNotImplemented(t *testing.T) {
	srv := NewWithUpdater(&credentialWorker{}, "secret", nil)
	req := httptest.NewRequest(http.MethodPost, "/agent/control/v1/self-update", bytes.NewBufferString(`{}`))
	req.Header.Set("Authorization", "Bearer secret")
	res := httptest.NewRecorder()

	srv.Router().ServeHTTP(res, req)

	if res.Code != http.StatusNotImplemented {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
}

func TestSelfUpdateStartsUpdater(t *testing.T) {
	updater := &fakeUpdater{info: engine.AgentSelfUpdateInfo{Supported: true, ContainerName: "dockerdog-agent"}}
	srv := NewWithUpdater(&credentialWorker{}, "secret", updater)
	req := httptest.NewRequest(http.MethodPost, "/agent/control/v1/self-update",
		bytes.NewBufferString(`{"targetImage":"dockerdog:new","containerName":"dockerdog-agent"}`))
	req.Header.Set("Authorization", "Bearer secret")
	res := httptest.NewRecorder()

	srv.Router().ServeHTTP(res, req)

	if res.Code != http.StatusAccepted {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	if updater.req.TargetImage != "dockerdog:new" || updater.req.ContainerName != "dockerdog-agent" {
		t.Fatalf("request = %+v", updater.req)
	}
}
