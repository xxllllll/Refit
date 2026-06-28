package server

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/store"
)

func TestHandleListHostsReportsCompatibleAgent(t *testing.T) {
	agentSrv := agentControlTestServer(t, "secret", engine.AgentHello{
		AgentVersion:    "1",
		ControlProtocol: engine.AgentControlProtocol,
		WorkerProtocol:  engine.AgentWorkerProtocol,
		SelfUpdate:      engine.AgentSelfUpdateInfo{Supported: true, ContainerName: "dockerdog-agent"},
	})
	defer agentSrv.Close()
	srv := serverWithAgentHost(t, agentSrv.URL, "secret")

	res := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, "/api/hosts", nil)
	srv.handleListHosts(res, req)

	host := decodeHostAt(t, res, 1)
	if host["compatibility"] != agentStateOnlineCompatible || host["connected"] != true {
		t.Fatalf("host = %#v", host)
	}
	if !srv.reg.Connected(uint(host["id"].(float64))) {
		t.Fatalf("compatible worker was not registered")
	}
}

func TestHandleListHostsReportsUpgradeRequired(t *testing.T) {
	agentSrv := agentControlTestServer(t, "secret", engine.AgentHello{
		AgentVersion:    "2",
		ControlProtocol: engine.AgentControlProtocol,
		WorkerProtocol:  engine.AgentWorkerProtocol + 1,
	})
	defer agentSrv.Close()
	srv := serverWithAgentHost(t, agentSrv.URL, "secret")

	res := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, "/api/hosts", nil)
	srv.handleListHosts(res, req)

	host := decodeHostAt(t, res, 1)
	if host["compatibility"] != agentStateUpgradeRequired || host["connected"] != false {
		t.Fatalf("host = %#v", host)
	}
}

func agentControlTestServer(t *testing.T, token string, hello engine.AgentHello) *httptest.Server {
	t.Helper()
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer "+token {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		if r.URL.Path != "/agent/control/v1/hello" {
			http.NotFound(w, r)
			return
		}
		_ = json.NewEncoder(w).Encode(hello)
	}))
}

func serverWithAgentHost(t *testing.T, address, token string) *Server {
	t.Helper()
	st, err := store.Open(":memory:")
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	h := &store.Host{
		Name:       "edge",
		Kind:       store.HostKindAgent,
		Address:    address,
		Token:      token,
		Status:     store.HostStatusOnline,
		LastSeenAt: time.Now(),
	}
	if err := st.CreateHost(h); err != nil {
		t.Fatalf("create host: %v", err)
	}
	return &Server{store: st, reg: newWorkerRegistry()}
}

func decodeHostAt(t *testing.T, res *httptest.ResponseRecorder, index int) map[string]any {
	t.Helper()
	if res.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", res.Code, res.Body.String())
	}
	var body struct {
		Hosts []map[string]any `json:"hosts"`
	}
	if err := json.NewDecoder(res.Body).Decode(&body); err != nil {
		t.Fatalf("decode: %v", err)
	}
	return body.Hosts[index]
}
