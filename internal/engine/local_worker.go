package engine

import (
	"context"
	"strings"
	"sync"
	"time"

	"github.com/xxllllll/dockerdog/engine/watchtower/engineapi"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/container"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/filters"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry/digest"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry/helpers"
	wt "github.com/xxllllll/dockerdog/engine/watchtower/pkg/types"

	mobyclient "github.com/moby/moby/client"
)

// stopTimeout is the grace period given to a container to stop before the
// engine force-removes it. Must be > 0 (see Update for why).
const stopTimeout = 10 * time.Second

// localWorker is the Worker bound to the Docker host the control plane (or an
// agent) runs on (via the mounted docker.sock). It also implements the optional
// HealthChecker/Rollbacker capabilities (P4) — see local_health.go.
type localWorker struct {
	client container.Client
	moby   *mobyclient.Client // lazily built; used for health inspect + rollback retag

	credMu sync.RWMutex
	creds  map[string]string // registry host -> base64(JSON{username,password}); P4 private registries
}

// NewLocalWorker builds a Worker over the local Docker socket. It reads the
// standard Docker env (DOCKER_HOST etc.) like watchtower does. IncludeStopped
// is true so the UI can show stopped containers too.
func NewLocalWorker() Worker {
	client := container.NewClient(container.ClientOptions{
		IncludeStopped:    true,
		IncludeRestarting: true,
	})
	return &localWorker{client: client}
}

// List returns every container on the host with the metadata the UI needs.
func (w *localWorker) List(_ context.Context) ([]ContainerView, error) {
	containers, err := w.client.ListContainers(filters.NoFilter)
	if err != nil {
		return nil, err
	}
	views := make([]ContainerView, 0, len(containers))
	for _, c := range containers {
		views = append(views, toView(c))
	}
	return views, nil
}

// Detect checks the given containers (all when names is empty) against their
// registries WITHOUT pulling, using watchtower's digest comparison.
func (w *localWorker) Detect(_ context.Context, names []string) ([]DetectResult, error) {
	containers, err := w.client.ListContainers(filterFor(names))
	if err != nil {
		return nil, err
	}
	results := make([]DetectResult, 0, len(containers))
	for _, c := range containers {
		results = append(results, w.detectOne(c))
	}
	return results, nil
}

// detectOne runs the no-pull digest comparison for a single container.
// CompareDigest returns matched=true when the local digest equals the remote,
// i.e. already up to date; so "update available" is the negation.
func (w *localWorker) detectOne(c wt.Container) DetectResult {
	res := DetectResult{
		Name:          strings.TrimPrefix(c.Name(), "/"),
		ImageName:     c.ImageName(),
		CurrentDigest: currentDigest(c),
	}
	if !c.HasImageInfo() {
		res.Error = "image info missing (cannot compare digest)"
		return res
	}
	// auth comes from the credential store (P4) keyed by registry host; empty
	// means anonymous (covers public registries). A failure here surfaces as
	// "detection failed", never as "up to date" (design §9).
	matched, err := digest.CompareDigest(c, w.authFor(c.ImageName()))
	if err != nil {
		res.Error = err.Error()
		return res
	}
	res.UpdateAvailable = !matched
	return res
}

// authFor returns the base64(JSON{username,password}) registry auth for an
// image's registry, or "" when no credential is configured. watchtower's
// CompareDigest (via TransformAuth) accepts this encoding.
func (w *localWorker) authFor(imageName string) string {
	w.credMu.RLock()
	defer w.credMu.RUnlock()
	if len(w.creds) == 0 {
		return ""
	}
	addr, err := helpers.GetRegistryAddress(imageName)
	if err != nil {
		return ""
	}
	if a, ok := w.creds[addr]; ok {
		return a
	}
	return ""
}

// SetCredentials replaces the registry credential map. Keys are registry
// addresses (e.g. "index.docker.io", "ghcr.io"); values are
// base64(JSON{username,password}). Called by the server when credentials change.
func (w *localWorker) SetCredentials(creds map[string]string) {
	w.credMu.Lock()
	w.creds = creds
	w.credMu.Unlock()
}

// Update pulls the latest image for one container and recreates it, reusing
// watchtower's stop/recreate/restart orchestration via the engineapi facade.
func (w *localWorker) Update(_ context.Context, name string) (UpdateResult, error) {
	report, err := engineapi.Update(w.client, wt.UpdateParams{
		Filter: filters.FilterByNames([]string{name}, filters.NoFilter),
		// Timeout is the per-container stop grace period. It MUST be non-zero:
		// the engine's waitForStopOrTimeout uses time.After(Timeout), and a zero
		// value fires immediately, making the post-removal existence check
		// misreport a successfully-removed container as "could not be removed".
		// watchtower's CLI defaults this to 10s; we match that.
		Timeout: stopTimeout,
		Cleanup: true,
	})
	if err != nil {
		return UpdateResult{Name: name, Result: ResultFailed, Message: err.Error()}, err
	}
	return reportToResult(name, report), nil
}

// updateNoPull recreates a container WITHOUT pulling from the registry, using
// whatever image the container's reference currently resolves to locally. Used
// by Rollback after re-tagging the previous image to the container reference.
func (w *localWorker) updateNoPull(name string) (UpdateResult, error) {
	report, err := engineapi.Update(w.client, wt.UpdateParams{
		Filter:  filters.FilterByNames([]string{name}, filters.NoFilter),
		Timeout: stopTimeout,
		NoPull:  true,
		Cleanup: false,
	})
	if err != nil {
		return UpdateResult{Name: name, Result: ResultFailed, Message: err.Error()}, err
	}
	return reportToResult(name, report), nil
}

// filterFor builds a watchtower filter: all containers when names is empty,
// otherwise restricted to the named containers.
func filterFor(names []string) wt.Filter {
	if len(names) == 0 {
		return filters.NoFilter
	}
	return filters.FilterByNames(names, filters.NoFilter)
}

// toView maps a watchtower Container to the control plane's ContainerView.
func toView(c wt.Container) ContainerView {
	imageName, tag := splitImageTag(c.ImageName())
	enabled, hasLabel := c.Enabled()
	return ContainerView{
		Name:          strings.TrimPrefix(c.Name(), "/"),
		ImageName:     imageName,
		ImageTag:      tag,
		CurrentDigest: currentDigest(c),
		Running:       c.IsRunning(),
		LabelEnabled:  hasLabel && enabled,
	}
}

// currentDigest extracts the repo digest of the running image, if known.
func currentDigest(c wt.Container) string {
	if !c.HasImageInfo() {
		return ""
	}
	repoDigests := c.ImageInfo().RepoDigests
	if len(repoDigests) == 0 {
		return ""
	}
	// RepoDigests entries look like "repo@sha256:..."; keep the digest part.
	if at := strings.LastIndex(repoDigests[0], "@"); at >= 0 {
		return repoDigests[0][at+1:]
	}
	return repoDigests[0]
}

// splitImageTag splits "repo:tag" into (repo, tag), defaulting tag to "latest".
// It is digest/registry-port aware: only the final ":tag" segment is split.
func splitImageTag(image string) (repo, tag string) {
	// A digest reference ("repo@sha256:...") has no tag in the usual sense.
	if at := strings.Index(image, "@"); at >= 0 {
		return image[:at], ""
	}
	lastColon := strings.LastIndex(image, ":")
	lastSlash := strings.LastIndex(image, "/")
	if lastColon < 0 || lastColon < lastSlash {
		return image, "latest"
	}
	return image[:lastColon], image[lastColon+1:]
}

// reportToResult maps a watchtower session Report to an UpdateResult for the
// single container we asked to update.
func reportToResult(name string, report wt.Report) UpdateResult {
	res := UpdateResult{Name: name, Result: ResultSkipped}
	if report == nil {
		return res
	}
	for _, r := range report.Updated() {
		if matchName(r.Name(), name) {
			return UpdateResult{
				Name:       name,
				Result:     ResultSuccess,
				FromDigest: string(r.CurrentImageID()),
				ToDigest:   string(r.LatestImageID()),
			}
		}
	}
	for _, r := range report.Failed() {
		if matchName(r.Name(), name) {
			return UpdateResult{Name: name, Result: ResultFailed, Message: r.Error()}
		}
	}
	// Scanned but not updated → already fresh / nothing to do.
	return res
}

// matchName compares container names tolerating the leading "/" docker prefix.
func matchName(a, b string) bool {
	return strings.TrimPrefix(a, "/") == strings.TrimPrefix(b, "/")
}
