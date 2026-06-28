package engine

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

const (
	AgentControlProtocol = 1
	AgentWorkerProtocol  = 1
)

type AgentSelfUpdateInfo struct {
	Supported     bool   `json:"supported"`
	ContainerName string `json:"containerName,omitempty"`
	Image         string `json:"image,omitempty"`
}

type AgentHello struct {
	AgentVersion    string              `json:"agentVersion"`
	ControlProtocol int                 `json:"controlProtocol"`
	WorkerProtocol  int                 `json:"workerProtocol"`
	Capabilities    []string            `json:"capabilities"`
	SelfUpdate      AgentSelfUpdateInfo `json:"selfUpdate"`
}

type AgentSelfUpdateRequest struct {
	TargetImage   string `json:"targetImage,omitempty"`
	ContainerName string `json:"containerName,omitempty"`
}

type AgentUpdateStatus struct {
	OperationID   string `json:"operationId,omitempty"`
	State         string `json:"state"`
	FromVersion   string `json:"fromVersion,omitempty"`
	TargetVersion string `json:"targetVersion,omitempty"`
	Message       string `json:"message,omitempty"`
}

type AgentSelfUpdateResponse struct {
	Accepted    bool   `json:"accepted"`
	OperationID string `json:"operationId,omitempty"`
	State       string `json:"state"`
	Message     string `json:"message,omitempty"`
}

type AgentHTTPError struct {
	BaseURL    string
	StatusCode int
	Message    string
}

func (e *AgentHTTPError) Error() string {
	if e.StatusCode == http.StatusUnauthorized {
		return fmt.Sprintf("agent %s: unauthorized (bad token)", e.BaseURL)
	}
	return fmt.Sprintf("agent %s: status %d: %s", e.BaseURL, e.StatusCode, e.Message)
}

// remoteWorker is a Worker that proxies to a DockerDog agent over HTTP (the P2
// "push" model: the control plane calls the agent's /agent/v1 API). It satisfies
// the same Worker interface as localWorker, plus HealthChecker and Rollbacker,
// so the orchestrator treats local and remote hosts identically.
type remoteWorker struct {
	baseURL string // e.g. "http://10.0.0.5:8080"
	token   string // bearer token presented to the agent
	http    *http.Client
}

const (
	remoteListTimeout        = 10 * time.Second
	remoteDetectTimeout      = 60 * time.Second
	remoteShortActionTimeout = 10 * time.Second
)

// NewRemoteWorker builds a Worker that talks to the agent at baseURL using the
// given bearer token. Returns the concrete type so callers can use the optional
// Ping/HealthChecker/Rollbacker capabilities directly.
func NewRemoteWorker(baseURL, token string) *remoteWorker {
	return &remoteWorker{
		baseURL: strings.TrimRight(baseURL, "/"),
		token:   token,
		// Updates can take a while (pull + recreate); give a generous timeout.
		http: &http.Client{Timeout: 5 * time.Minute},
	}
}

// compile-time interface checks.
var (
	_ Worker         = (*remoteWorker)(nil)
	_ HealthChecker  = (*remoteWorker)(nil)
	_ Rollbacker     = (*remoteWorker)(nil)
	_ CredentialSink = (*remoteWorker)(nil)
)

func (w *remoteWorker) List(ctx context.Context) ([]ContainerView, error) {
	var out []ContainerView
	err := w.callWithTimeout(ctx, remoteListTimeout, http.MethodGet, "/agent/v1/list", nil, &out)
	return out, err
}

func (w *remoteWorker) Detect(ctx context.Context, names []string) ([]DetectResult, error) {
	var out []DetectResult
	err := w.callWithTimeout(ctx, remoteDetectTimeout, http.MethodPost, "/agent/v1/detect", map[string]any{"names": names}, &out)
	return out, err
}

func (w *remoteWorker) Update(ctx context.Context, name string) (UpdateResult, error) {
	var out UpdateResult
	err := w.call(ctx, http.MethodPost, "/agent/v1/update", map[string]any{"name": name}, &out)
	if err != nil {
		return UpdateResult{Name: name, Result: ResultFailed, Message: err.Error()}, err
	}
	return out, nil
}

func (w *remoteWorker) Health(ctx context.Context, name string) (Health, error) {
	var out struct {
		Status string `json:"status"`
	}
	if err := w.callWithTimeout(ctx, remoteShortActionTimeout, http.MethodPost, "/agent/v1/health", map[string]any{"name": name}, &out); err != nil {
		return HealthUnknown, err
	}
	return Health(out.Status), nil
}

func (w *remoteWorker) Rollback(ctx context.Context, name, prevImage string) error {
	return w.call(ctx, http.MethodPost, "/agent/v1/rollback",
		map[string]any{"name": name, "image": prevImage}, nil)
}

// SetCredentials forwards the control plane's encrypted-store credentials to
// the agent process, where its localWorker installs them for detect and pull.
func (w *remoteWorker) SetCredentials(creds map[string]string) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	_ = w.call(ctx, http.MethodPost, "/agent/v1/credentials",
		map[string]any{"credentials": copyCredentialMap(creds)}, nil)
}

func copyCredentialMap(creds map[string]string) map[string]string {
	if len(creds) == 0 {
		return map[string]string{}
	}
	out := make(map[string]string, len(creds))
	for k, v := range creds {
		out[k] = v
	}
	return out
}

// Ping verifies the agent is reachable and authenticated. Returns the agent
// version on success.
func (w *remoteWorker) Ping(ctx context.Context) (string, error) {
	var out struct {
		Version string `json:"version"`
	}
	err := w.callWithTimeout(ctx, remoteShortActionTimeout, http.MethodGet, "/agent/v1/ping", nil, &out)
	return out.Version, err
}

func (w *remoteWorker) ControlHello(ctx context.Context) (AgentHello, error) {
	var out AgentHello
	err := w.callWithTimeout(ctx, remoteShortActionTimeout, http.MethodGet, "/agent/control/v1/hello", nil, &out)
	return out, err
}

func (w *remoteWorker) SelfUpdate(ctx context.Context, req AgentSelfUpdateRequest) (AgentSelfUpdateResponse, error) {
	var out AgentSelfUpdateResponse
	err := w.callWithTimeout(ctx, remoteShortActionTimeout, http.MethodPost, "/agent/control/v1/self-update", req, &out)
	return out, err
}

func (w *remoteWorker) UpdateStatus(ctx context.Context) (AgentUpdateStatus, error) {
	var out AgentUpdateStatus
	err := w.callWithTimeout(ctx, remoteShortActionTimeout, http.MethodGet, "/agent/control/v1/update-status", nil, &out)
	return out, err
}

func (w *remoteWorker) callWithTimeout(
	ctx context.Context,
	timeout time.Duration,
	method string,
	path string,
	body any,
	out any,
) error {
	cctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	return w.call(cctx, method, path, body, out)
}

// call performs an authenticated JSON request to the agent and decodes the
// response into out (when non-nil).
func (w *remoteWorker) call(ctx context.Context, method, path string, body, out any) error {
	var reader io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return err
		}
		reader = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, w.baseURL+path, reader)
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "Bearer "+w.token)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := w.http.Do(req)
	if err != nil {
		return fmt.Errorf("agent %s: %w", w.baseURL, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode == http.StatusUnauthorized {
		return &AgentHTTPError{BaseURL: w.baseURL, StatusCode: resp.StatusCode}
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		msg, _ := io.ReadAll(io.LimitReader(resp.Body, 512))
		return &AgentHTTPError{
			BaseURL:    w.baseURL,
			StatusCode: resp.StatusCode,
			Message:    strings.TrimSpace(string(msg)),
		}
	}
	if out != nil {
		return json.NewDecoder(resp.Body).Decode(out)
	}
	return nil
}

// PingRemote is a helper for the control plane to test a candidate agent
// (address+token) before persisting it. Returns the agent version.
func PingRemote(ctx context.Context, address, token string) (string, error) {
	rw := &remoteWorker{
		baseURL: strings.TrimRight(address, "/"),
		token:   token,
		http:    &http.Client{Timeout: 10 * time.Second},
	}
	return rw.Ping(ctx)
}
