// Package server wires DockerDog's HTTP layer: chi router, auth middleware, the
// orchestrator (detect/update across hosts), the SSE hub, settings management,
// the scheduler, agent endpoints, and serving the embedded SPA. One Server owns
// the long-lived dependencies.
package server

import (
	"context"
	"encoding/json"
	"io/fs"
	"net/http"
	"strconv"
	"sync"
	"time"

	"github.com/go-chi/chi/v5"
	"github.com/go-chi/chi/v5/middleware"
	"github.com/xxllllll/dockerdog/internal/auth"
	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/notify"
	"github.com/xxllllll/dockerdog/internal/scheduler"
	"github.com/xxllllll/dockerdog/internal/secrets"
	"github.com/xxllllll/dockerdog/internal/store"
)

// Server holds the control plane's HTTP dependencies.
type Server struct {
	store    *store.Store
	auth     *auth.Service
	reg      *workerRegistry
	hub      *sseHub
	orch     *Orchestrator
	sched    *scheduler.Scheduler
	staticFS fs.FS        // embedded SPA (web/dist), may be nil in dev
	secrets  *secrets.Box // credential encryption (P4)

	mu       sync.Mutex
	notifier *notify.Notifier
}

// Config configures a Server.
type Config struct {
	Store    *store.Store
	Auth     *auth.Service
	Local    engine.Worker // the local Docker worker (host id 1)
	StaticFS fs.FS         // embedded SPA filesystem rooted at the dist dir; nil disables SPA
	Secrets  *secrets.Box  // credential encryption (P4)
}

// New builds the Server, loads settings, and wires the orchestrator + scheduler.
func New(cfg Config) *Server {
	hub := newSSEHub()
	reg := newWorkerRegistry()
	reg.Set(store.LocalHostID, cfg.Local) // local host is always id 1

	s := &Server{
		store:    cfg.Store,
		auth:     cfg.Auth,
		reg:      reg,
		hub:      hub,
		staticFS: cfg.StaticFS,
		secrets:  cfg.Secrets,
	}
	s.notifier = s.buildNotifier(s.notificationURLs())
	s.orch = NewOrchestrator(reg, cfg.Store, hub, s.notifier)
	s.sched = scheduler.New(func() {
		// Scheduled pass: detect all hosts with auto-apply enabled.
		_, _ = s.orch.DetectAll(context.Background(), true)
	})
	s.applySchedule()
	s.connectAgents() // register remote agent workers from the hosts table
	s.applyCredentials()
	return s
}

// connectAgents registers compatible remote workers from the hosts table.
// Incompatible agents keep their control path available through /api/hosts,
// but are not exposed to ordinary detect/update scheduling.
func (s *Server) connectAgents() {
	hosts, err := s.store.ListHosts()
	if err != nil {
		return
	}
	for _, h := range hosts {
		if h.Kind != store.HostKindAgent || h.Address == "" {
			continue
		}
		_ = s.agentCompatibilityFor(context.Background(), h)
	}
}

// Start starts the background scheduler.
func (s *Server) Start() { s.sched.Start() }

// Stop stops the background scheduler.
func (s *Server) Stop() { s.sched.Stop() }

// Router builds the chi router with all routes mounted.
func (s *Server) Router() http.Handler {
	r := chi.NewRouter()
	r.Use(middleware.Recoverer)
	r.Use(middleware.RealIP)

	r.Route("/api", func(api chi.Router) {
		// Public: login only.
		api.Post("/auth/login", s.handleLogin)

		// Protected: everything else (session cookie).
		api.Group(func(p chi.Router) {
			p.Use(s.auth.Middleware)

			p.Post("/auth/logout", s.handleLogout)
			p.Get("/auth/me", s.handleMe)

			// Hosts (P2).
			p.Get("/hosts", s.handleListHosts)
			p.With(s.requireRole(store.RoleAdmin)).Post("/hosts", s.handleCreateHost)
			p.With(s.requireRole(store.RoleAdmin)).Patch("/hosts/{id}", s.handleUpdateHost)
			p.With(s.requireRole(store.RoleAdmin)).Post("/hosts/{id}/agent-update", s.handleAgentSelfUpdate)
			p.With(s.requireRole(store.RoleAdmin)).Delete("/hosts/{id}", s.handleDeleteHost)

			// Containers (host-scoped via ?host= query, default local).
			p.Get("/containers", s.handleListContainers)
			p.Post("/containers/refresh", s.handleRefreshContainers)
			p.With(s.requireRole(store.RoleOperator)).Post("/containers/update-all", s.handleUpdateAll)
			p.With(s.requireRole(store.RoleOperator)).Post("/containers/update-stack", s.handleUpdateStack)
			p.With(s.requireRole(store.RoleOperator)).Post("/containers/{name}/update", s.handleUpdateContainer)
			p.With(s.requireRole(store.RoleOperator)).Put("/containers/{name}/auto-update", s.handleSetAutoUpdate)
			p.With(s.requireRole(store.RoleOperator)).Post("/update-plan", s.handleUpdatePlan)

			p.With(s.requireRole(store.RoleOperator)).Post("/detect", s.handleDetect)
			p.Get("/history", s.handleHistory)
			p.With(s.requireRole(store.RoleAdmin)).Get("/audit", s.handleAudit)

			// Approvals (P4).
			p.Get("/approvals", s.handleListApprovals)
			p.With(s.requireRole(store.RoleOperator)).Post("/approvals/{id}/approve", s.handleApprove)
			p.With(s.requireRole(store.RoleOperator)).Post("/approvals/{id}/reject", s.handleReject)

			// Notify templates (P3).
			p.Get("/templates", s.handleListTemplates)
			p.With(s.requireRole(store.RoleAdmin)).Put("/templates/{event}", s.handleSaveTemplate)
			p.With(s.requireRole(store.RoleAdmin)).Delete("/templates/{event}", s.handleDeleteTemplate)
			p.Post("/templates/{event}/preview", s.handlePreviewTemplate)

			// Registry credentials (P4).
			p.With(s.requireRole(store.RoleAdmin)).Get("/credentials", s.handleListCredentials)
			p.With(s.requireRole(store.RoleAdmin)).Put("/credentials", s.handleSaveCredential)
			p.With(s.requireRole(store.RoleAdmin)).Post("/credentials/verify", s.handleVerifyCredential)
			p.With(s.requireRole(store.RoleAdmin)).Post("/credentials/import-docker", s.handleImportDockerCredentials)
			p.With(s.requireRole(store.RoleAdmin)).Delete("/credentials/{id}", s.handleDeleteCredential)

			// Users / RBAC (P4, admin only).
			p.With(s.requireRole(store.RoleAdmin)).Get("/users", s.handleListUsers)
			p.With(s.requireRole(store.RoleAdmin)).Post("/users", s.handleCreateUser)
			p.With(s.requireRole(store.RoleAdmin)).Put("/users/{id}/role", s.handleSetUserRole)
			p.With(s.requireRole(store.RoleAdmin)).Delete("/users/{id}", s.handleDeleteUser)

			p.Get("/settings", s.handleGetSettings)
			p.With(s.requireRole(store.RoleAdmin)).Put("/settings", s.handlePutSettings)
			p.With(s.requireRole(store.RoleOperator)).Post("/settings/notifications/test", s.handleTestNotification)
			p.Put("/account/password", s.handleChangePassword)

			p.Get("/events", s.hub.handleEvents)
		})
	})

	// SPA: serve embedded static assets with index.html fallback for client routes.
	if s.staticFS != nil {
		r.Handle("/*", s.spaHandler())
	}
	return r
}

// spaHandler serves the embedded SPA, falling back to index.html for unknown
// paths (client-side routing).
func (s *Server) spaHandler() http.HandlerFunc {
	fileServer := http.FileServer(http.FS(s.staticFS))
	return func(w http.ResponseWriter, r *http.Request) {
		path := r.URL.Path
		if path == "/" {
			path = "/index.html"
		}
		if _, err := fs.Stat(s.staticFS, trimLeadingSlash(path)); err != nil {
			indexBytes, ierr := fs.ReadFile(s.staticFS, "index.html")
			if ierr != nil {
				http.Error(w, "UI not built", http.StatusNotFound)
				return
			}
			w.Header().Set("Content-Type", "text/html; charset=utf-8")
			_, _ = w.Write(indexBytes)
			return
		}
		fileServer.ServeHTTP(w, r)
	}
}

func trimLeadingSlash(p string) string {
	if len(p) > 0 && p[0] == '/' {
		return p[1:]
	}
	return p
}

// ---- Settings helpers ----

func (s *Server) loadSettings() (settingsDTO, error) {
	scheduleSpec, _ := s.store.GetSetting(store.SettingScheduleSpec, "")
	pollStr, _ := s.store.GetSetting(store.SettingPollInterval, "3600")
	poll, _ := strconv.Atoi(pollStr)
	emoji, _ := s.store.GetSetting(store.SettingNotifyEmoji, "true")
	lang, _ := s.store.GetSetting(store.SettingNotifyLang, "en")
	approval, _ := s.store.GetSetting(store.SettingApprovalRequired, "false")
	health, _ := s.store.GetSetting(store.SettingHealthCheck, "false")
	healthTimeout, _ := s.store.GetSetting(store.SettingHealthTimeout, "30")
	ht, _ := strconv.Atoi(healthTimeout)
	winJSON, _ := s.store.GetSetting(store.SettingMaintenanceWindows, "[]")
	var windows []MaintenanceWindowDTO
	_ = json.Unmarshal([]byte(winJSON), &windows)
	return settingsDTO{
		ScheduleSpec:       scheduleSpec,
		PollInterval:       poll,
		NotificationURLs:   s.notificationURLs(),
		NotifyEmoji:        emoji != "false",
		NotifyLang:         lang,
		ApprovalRequired:   approval == "true",
		HealthCheck:        health == "true",
		HealthTimeout:      ht,
		MaintenanceWindows: windows,
	}, nil
}

func (s *Server) notificationURLs() []string {
	raw, _ := s.store.GetSetting(store.SettingNotificationURLs, "[]")
	var urls []string
	_ = json.Unmarshal([]byte(raw), &urls)
	return urls
}

// buildNotifier constructs a notifier for the given URLs, applying the emoji/lang
// formatting options and any DB-backed custom templates (P3).
func (s *Server) buildNotifier(urls []string) *notify.Notifier {
	emoji, _ := s.store.GetSetting(store.SettingNotifyEmoji, "true")
	lang, _ := s.store.GetSetting(store.SettingNotifyLang, "en")
	tmpls := notify.TemplateSet{}
	if rows, err := s.store.ListTemplates(); err == nil {
		for _, t := range rows {
			if t.Enabled && t.Body != "" {
				tmpls[t.Event] = t.Body
			}
		}
	}
	return notify.New(urls, "", notify.Options{
		Emoji: emoji != "false",
		Lang:  lang,
	}, tmpls)
}

// currentNotifier returns the live notifier under lock.
func (s *Server) currentNotifier() *notify.Notifier {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.notifier
}

// applySettings rebuilds the notifier and reapplies the schedule after a
// settings change.
func (s *Server) applySettings() {
	s.mu.Lock()
	s.notifier = s.buildNotifier(s.notificationURLs())
	s.orch.SetNotifier(s.notifier)
	s.mu.Unlock()
	s.applySchedule()
}

// applySchedule reconfigures the scheduler from stored settings: prefer a cron
// spec, else fall back to the poll interval (seconds).
func (s *Server) applySchedule() {
	scheduleSpec, _ := s.store.GetSetting(store.SettingScheduleSpec, "")
	if scheduleSpec != "" {
		if err := s.sched.SetCron(scheduleSpec); err == nil {
			return
		}
	}
	pollStr, _ := s.store.GetSetting(store.SettingPollInterval, "3600")
	poll, _ := strconv.Atoi(pollStr)
	if poll <= 0 {
		poll = 3600
	}
	s.sched.SetInterval(time.Duration(poll) * time.Second)
}
