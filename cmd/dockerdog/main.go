// Command dockerdog is the DockerDog entry point. The same binary runs in two
// modes (DOCKERDOG_MODE):
//
//   - "server" (default): the control plane — store, auth, multi-host
//     orchestrator, HTTP API + SSE + embedded SPA, scheduler.
//   - "agent": a thin host agent exposing the /agent/v1 API over a shared bearer
//     token (DOCKERDOG_AGENT_TOKEN), proxying to the local Docker worker. Deploy
//     one per remote host; register it from the control plane's Hosts page.
package main

import (
	"context"
	"errors"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/xxllllll/dockerdog/internal/agent"
	"github.com/xxllllll/dockerdog/internal/auth"
	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/secrets"
	"github.com/xxllllll/dockerdog/internal/server"
	"github.com/xxllllll/dockerdog/internal/store"
	"github.com/xxllllll/dockerdog/web"

	log "github.com/sirupsen/logrus"
)

func main() {
	log.SetLevel(log.InfoLevel)

	switch envDefault("DOCKERDOG_MODE", "server") {
	case "agent":
		runAgent()
	default:
		runServer()
	}
}

// ---- agent mode ----

func runAgent() {
	token := os.Getenv("DOCKERDOG_AGENT_TOKEN")
	if token == "" {
		log.Fatal("agent mode requires DOCKERDOG_AGENT_TOKEN (shared bearer token the control plane presents)")
	}
	addr := envDefault("DOCKERDOG_ADDR", ":8080")
	worker := engine.NewLocalWorker()
	ag := agent.New(worker, token)

	httpSrv := &http.Server{
		Addr:              addr,
		Handler:           ag.Router(),
		ReadHeaderTimeout: agent.ReadHeaderTimeout,
	}
	log.Infof("DockerDog agent listening on %s (mode=agent)", addr)
	serveUntilSignal(httpSrv)
}

// ---- server (control plane) mode ----

func runServer() {
	cfg := loadConfig()

	st, err := store.Open(cfg.dbPath)
	if err != nil {
		log.Fatalf("open store: %v", err)
	}

	authSvc := auth.NewService(st, cfg.secureCookie)
	if name, err := authSvc.EnsureAdmin(cfg.adminUser, cfg.adminPassword); err != nil {
		log.Fatalf("ensure admin: %v", err)
	} else if name != "" {
		log.Infof("created admin user %q from DOCKERDOG_ADMIN_PASSWORD", name)
	}

	// Secret for encrypting registry credentials at rest (P4). Defaults to the
	// admin password when unset so a fresh install still works; operators should
	// set DOCKERDOG_SECRET explicitly for stable encryption across restarts.
	secret := os.Getenv("DOCKERDOG_SECRET")
	if secret == "" {
		secret = cfg.adminPassword + "::dockerdog-default-secret"
	}
	box, err := secrets.New(secret)
	if err != nil {
		log.Fatalf("init secrets: %v", err)
	}

	srv := server.New(server.Config{
		Store:    st,
		Auth:     authSvc,
		Local:    engine.NewLocalWorker(),
		StaticFS: web.DistFS(),
		Secrets:  box,
	})
	srv.Start()
	defer srv.Stop()

	httpSrv := &http.Server{
		Addr:              cfg.addr,
		Handler:           srv.Router(),
		ReadHeaderTimeout: 10 * time.Second,
	}
	log.Infof("DockerDog control plane listening on %s", cfg.addr)
	serveUntilSignal(httpSrv)
}

// serveUntilSignal runs the HTTP server until SIGINT/SIGTERM, then shuts down
// gracefully.
func serveUntilSignal(httpSrv *http.Server) {
	go func() {
		if err := httpSrv.ListenAndServe(); err != nil && !errors.Is(err, http.ErrServerClosed) {
			log.Fatalf("http server: %v", err)
		}
	}()

	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)
	<-stop
	log.Info("shutting down...")
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	_ = httpSrv.Shutdown(ctx)
}

// config holds control-plane runtime configuration sourced from the environment.
type config struct {
	addr          string
	dbPath        string
	adminUser     string
	adminPassword string
	secureCookie  bool
}

func loadConfig() config {
	return config{
		addr:          envDefault("DOCKERDOG_ADDR", ":8080"),
		dbPath:        envDefault("DOCKERDOG_DB", "/data/dockerdog.db"),
		adminUser:     envDefault("DOCKERDOG_ADMIN_USER", "admin"),
		adminPassword: os.Getenv("DOCKERDOG_ADMIN_PASSWORD"),
		secureCookie:  os.Getenv("DOCKERDOG_SECURE_COOKIE") == "true",
	}
}

func envDefault(key, def string) string {
	if v := os.Getenv(key); v != "" {
		return v
	}
	return def
}
