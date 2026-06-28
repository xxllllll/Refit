package engine

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestRemoteWorkerControlHello(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/agent/control/v1/hello" {
			t.Fatalf("path = %s", r.URL.Path)
		}
		if r.Header.Get("Authorization") != "Bearer secret" {
			t.Fatalf("authorization = %q", r.Header.Get("Authorization"))
		}
		_ = json.NewEncoder(w).Encode(AgentHello{
			AgentVersion:    "1",
			ControlProtocol: AgentControlProtocol,
			WorkerProtocol:  AgentWorkerProtocol,
		})
	}))
	defer srv.Close()

	hello, err := NewRemoteWorker(srv.URL, "secret").ControlHello(context.Background())
	if err != nil {
		t.Fatalf("ControlHello: %v", err)
	}
	if hello.AgentVersion != "1" || hello.WorkerProtocol != AgentWorkerProtocol {
		t.Fatalf("hello = %+v", hello)
	}
}

func TestRemoteWorkerControlNotFoundIsTyped(t *testing.T) {
	srv := httptest.NewServer(http.NotFoundHandler())
	defer srv.Close()

	_, err := NewRemoteWorker(srv.URL, "secret").ControlHello(context.Background())
	var httpErr *AgentHTTPError
	if !errors.As(err, &httpErr) {
		t.Fatalf("err = %T %v, want AgentHTTPError", err, err)
	}
	if httpErr.StatusCode != http.StatusNotFound {
		t.Fatalf("status = %d", httpErr.StatusCode)
	}
}
