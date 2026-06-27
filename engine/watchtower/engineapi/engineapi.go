// Package engineapi is the DockerDog-facing facade over the vendored watchtower
// engine. It lives inside the watchtower tree so it may import the engine's
// internal/* packages (Go internal-package scoping forbids importing them from
// outside this subtree). DockerDog depends only on this package plus the
// engine's pkg/* libraries, never on internal/ directly.
package engineapi

import (
	"github.com/xxllllll/dockerdog/engine/watchtower/internal/actions"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/container"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/types"
)

// Update runs one watchtower update pass against the containers selected by
// params.Filter and returns the session report. This wraps the engine's
// stop/recreate/restart orchestration (the "crown jewels") so the control
// plane reuses it verbatim instead of reimplementing it.
//
// Concurrency: the underlying engine is NOT safe to run concurrently against
// the same Docker host. Callers must serialize Update calls (DockerDog uses a
// single-flight mutex in the scheduler/server layer).
func Update(client container.Client, params types.UpdateParams) (types.Report, error) {
	return actions.Update(client, params)
}
