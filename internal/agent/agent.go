// Package agent is the DockerDog agent-mode HTTP server. The same binary runs
// as a control plane (DOCKERDOG_MODE=server, the default) or as an agent
// (DOCKERDOG_MODE=agent). In agent mode it exposes the /agent/v1 API over a
// shared bearer token and proxies every call to a local engine.Worker (the
// vendored watchtower engine over the mounted docker.sock).
//
// This is the P2 "push" transport server side: the control plane's remoteWorker
// calls these endpoints. The contract mirrors remoteWorker exactly:
//
//	GET  /agent/v1/ping     -> {"version": "..."}
//	GET  /agent/v1/list     -> []ContainerView
//	POST /agent/v1/detect   {"names":[...]} -> []DetectResult
//	POST /agent/v1/update   {"name":"..."}  -> UpdateResult
//	POST /agent/v1/health   {"name":"..."}  -> {"status":"..."}
//	POST /agent/v1/rollback {"name":"...","image":"..."} -> 200/error
//	POST /agent/v1/credentials {"credentials":{...}} -> 200/error
package agent

import (
	"crypto/subtle"
	"encoding/json"
	"net/http"
	"os"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/go-chi/chi/v5/middleware"

	"github.com/xxllllll/dockerdog/internal/engine"
)

// Version is the agent protocol/build version reported by /ping.
const Version = "1"

// Server is the agent-mode HTTP server.
type Server struct {
	worker  engine.Worker
	token   string
	updater SelfUpdater
}

// New builds an agent Server over the given worker, authenticating requests
// with the shared bearer token.
func New(worker engine.Worker, token string) *Server {
	return &Server{
		worker:  worker,
		token:   token,
		updater: newWorkerSelfUpdater(worker, os.Getenv("DOCKERDOG_AGENT_CONTAINER_NAME")),
	}
}

func NewWithUpdater(worker engine.Worker, token string, updater SelfUpdater) *Server {
	return &Server{worker: worker, token: token, updater: updater}
}

// Router builds the agent's chi router.
func (s *Server) Router() http.Handler {
	r := chi.NewRouter()
	r.Use(middleware.Recoverer)
	r.Route("/agent/v1", func(a chi.Router) {
		a.Use(s.authMiddleware)
		a.Get("/ping", s.handlePing)
		a.Get("/list", s.handleList)
		a.Post("/detect", s.handleDetect)
		a.Post("/update", s.handleUpdate)
		a.Post("/health", s.handleHealth)
		a.Post("/rollback", s.handleRollback)
		a.Post("/credentials", s.handleCredentials)
	})
	r.Route("/agent/control/v1", func(a chi.Router) {
		a.Use(s.authMiddleware)
		a.Get("/hello", s.handleControlHello)
		a.Post("/self-update", s.handleSelfUpdate)
		a.Get("/update-status", s.handleUpdateStatus)
	})
	return r
}

// authMiddleware enforces the shared bearer token using a constant-time compare.
func (s *Server) authMiddleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		const prefix = "Bearer "
		h := r.Header.Get("Authorization")
		if len(h) <= len(prefix) || subtle.ConstantTimeCompare([]byte(h[len(prefix):]), []byte(s.token)) != 1 {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		next.ServeHTTP(w, r)
	})
}

func (s *Server) handlePing(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]string{"version": Version})
}

func (s *Server) handleControlHello(w http.ResponseWriter, r *http.Request) {
	info := engine.AgentSelfUpdateInfo{}
	if s.updater != nil {
		info = s.updater.Info()
	}
	writeJSON(w, http.StatusOK, engine.AgentHello{
		AgentVersion:    Version,
		ControlProtocol: engine.AgentControlProtocol,
		WorkerProtocol:  engine.AgentWorkerProtocol,
		Capabilities: []string{
			"control.hello",
			"control.self_update",
			"worker.list",
			"worker.detect",
			"worker.update",
			"worker.health",
			"worker.rollback",
			"worker.credentials",
		},
		SelfUpdate: info,
	})
}

func (s *Server) handleSelfUpdate(w http.ResponseWriter, r *http.Request) {
	if s.updater == nil || !s.updater.Info().Supported {
		http.Error(w, "agent self-update is not configured", http.StatusNotImplemented)
		return
	}
	var req engine.AgentSelfUpdateRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid body", http.StatusBadRequest)
		return
	}
	res, err := s.updater.Start(r.Context(), req)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	writeJSON(w, http.StatusAccepted, res)
}

func (s *Server) handleUpdateStatus(w http.ResponseWriter, r *http.Request) {
	if s.updater == nil {
		writeJSON(w, http.StatusOK, engine.AgentUpdateStatus{State: "idle"})
		return
	}
	writeJSON(w, http.StatusOK, s.updater.Status())
}

func (s *Server) handleList(w http.ResponseWriter, r *http.Request) {
	views, err := s.worker.List(r.Context())
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeJSON(w, http.StatusOK, views)
}

func (s *Server) handleDetect(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Names []string `json:"names"`
	}
	_ = json.NewDecoder(r.Body).Decode(&req)
	results, err := s.worker.Detect(r.Context(), req.Names)
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeJSON(w, http.StatusOK, results)
}

func (s *Server) handleUpdate(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name string `json:"name"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || req.Name == "" {
		http.Error(w, "name required", http.StatusBadRequest)
		return
	}
	res, _ := s.worker.Update(r.Context(), req.Name)
	writeJSON(w, http.StatusOK, res)
}

func (s *Server) handleHealth(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name string `json:"name"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || req.Name == "" {
		http.Error(w, "name required", http.StatusBadRequest)
		return
	}
	hc, ok := s.worker.(engine.HealthChecker)
	if !ok {
		writeJSON(w, http.StatusOK, map[string]string{"status": string(engine.HealthUnknown)})
		return
	}
	st, err := hc.Health(r.Context(), req.Name)
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"status": string(st)})
}

func (s *Server) handleRollback(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name  string `json:"name"`
		Image string `json:"image"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || req.Name == "" {
		http.Error(w, "name required", http.StatusBadRequest)
		return
	}
	rb, ok := s.worker.(engine.Rollbacker)
	if !ok {
		http.Error(w, "rollback not supported", http.StatusNotImplemented)
		return
	}
	if err := rb.Rollback(r.Context(), req.Name, req.Image); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) handleCredentials(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Credentials map[string]string `json:"credentials"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		http.Error(w, "invalid body", http.StatusBadRequest)
		return
	}
	sink, ok := s.worker.(engine.CredentialSink)
	if !ok {
		http.Error(w, "credentials not supported", http.StatusNotImplemented)
		return
	}
	sink.SetCredentials(req.Credentials)
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

// ReadHeaderTimeout is the recommended timeout for the agent's http.Server.
const ReadHeaderTimeout = 10 * time.Second
