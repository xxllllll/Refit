// Package engine is DockerDog's abstraction over "a thing that can inspect and
// update containers on one Docker host". The MVP ships a single localWorker that
// talks to the local Docker socket via the vendored watchtower engine. P2's
// remote agent will implement this same Worker interface, satisfying the parent
// task's cross-subtask criterion that the local worker contract == the future
// agent contract.
package engine

import "context"

// Result is the outcome classification of an update attempt. It mirrors the
// values persisted in store.UpdateEvent.Result.
type Result string

const (
	ResultSuccess    Result = "success"     // image pulled and container recreated
	ResultFailed     Result = "failed"      // pull or recreate errored
	ResultSkipped    Result = "skipped"     // nothing to do (already fresh / monitor-only)
	ResultRolledBack Result = "rolled_back" // updated then rolled back after failed health check (P4)
)

// Health is a container health classification used for post-update health
// checks (P4).
type Health string

const (
	HealthHealthy        Health = "healthy"          // healthcheck reports healthy
	HealthUnhealthy      Health = "unhealthy"        // healthcheck reports unhealthy
	HealthRunningNoCheck Health = "running_no_check" // running, but no healthcheck defined
	HealthStopped        Health = "stopped"          // not running
	HealthUnknown        Health = "unknown"
)

// HealthChecker is an optional Worker capability: report a container's health.
// Workers that implement it enable post-update health-check + rollback (P4).
type HealthChecker interface {
	Health(ctx context.Context, name string) (Health, error)
}

// Rollbacker is an optional Worker capability: re-pin a container to a previous
// image (by image id/digest) and recreate it. Enables automatic rollback (P4).
type Rollbacker interface {
	Rollback(ctx context.Context, name, prevImageRef string) error
}

// ContainerView is a flattened, transport-friendly snapshot of one container.
// It deliberately avoids leaking watchtower's types.Container interface so the
// store/server/UI layers (and a future JSON agent protocol) depend only on plain
// data.
type ContainerView struct {
	Name          string `json:"name"`
	ImageName     string `json:"imageName"` // e.g. "nginx"
	ImageTag      string `json:"imageTag"`  // e.g. "latest"
	CurrentDigest string `json:"currentDigest"`
	Running       bool   `json:"running"`
	// LabelEnabled is true when the container carries
	// com.centurylinklabs.watchtower.enable=true (watchtower's opt-in label),
	// which DockerDog treats as "auto-update on" for migration compatibility.
	LabelEnabled bool `json:"labelEnabled"`
	// ComposeProject / ComposeService are read from the standard Docker Compose
	// labels (com.docker.compose.project / .service). They are empty for
	// containers not started by Compose (plain `docker run`). The UI uses them to
	// group containers belonging to the same stack. Carried over the agent
	// protocol too; an older agent that omits them simply yields empty strings.
	ComposeProject string `json:"composeProject,omitempty"`
	ComposeService string `json:"composeService,omitempty"`
}

// DetectResult is the outcome of checking one container for a newer image
// WITHOUT pulling (registry HEAD digest comparison).
type DetectResult struct {
	Name            string `json:"name"`
	ImageName       string `json:"imageName"`
	CurrentDigest   string `json:"currentDigest"`
	UpdateAvailable bool   `json:"updateAvailable"`
	// Error is non-empty when detection failed (e.g. private registry without
	// credentials). Per design §9 a failed check is surfaced as "failed", never
	// silently treated as "up to date".
	Error string `json:"error,omitempty"`
}

// UpdateResult is the outcome of updating one container (pull + recreate).
type UpdateResult struct {
	Name       string `json:"name"`
	Result     Result `json:"result"`
	FromDigest string `json:"fromDigest,omitempty"`
	ToDigest   string `json:"toDigest,omitempty"`
	Message    string `json:"message,omitempty"`
}

// Worker inspects and updates containers on a single Docker host.
//
// Concurrency: implementations are NOT required to be safe for concurrent
// Update calls against the same host (the watchtower engine recreates
// containers and is not concurrency-safe). Callers serialize via the
// scheduler/server single-flight mutex.
type Worker interface {
	// List returns every container the worker can see on its host.
	List(ctx context.Context) ([]ContainerView, error)
	// Detect checks the named containers (or all, when names is empty) for a
	// newer image without pulling.
	Detect(ctx context.Context, names []string) ([]DetectResult, error)
	// Update pulls the latest image for the named container and recreates it.
	Update(ctx context.Context, name string) (UpdateResult, error)
}

// InventoryDetector is an optional Worker capability for local workers that can
// reuse one heavy Docker inventory read for both UI views and digest detection.
type InventoryDetector interface {
	ListAndDetect(ctx context.Context, names []string) ([]ContainerView, []DetectResult, error)
}

// CredentialSink is an optional Worker capability: accept a registry-auth map
// (registry host -> base64(JSON{username,password})) for private-registry
// digest comparison and pulls (P4). Workers without private-registry support
// can omit it.
type CredentialSink interface {
	SetCredentials(creds map[string]string)
}
