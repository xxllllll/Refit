package engine

import (
	"context"
	"encoding/base64"
	"strings"
	"sync"
	"time"

	"github.com/xxllllll/dockerdog/engine/watchtower/engineapi"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/container"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/filters"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry/digest"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry/helpers"
	wt "github.com/xxllllll/dockerdog/engine/watchtower/pkg/types"

	"github.com/distribution/reference"
	mobyclient "github.com/moby/moby/client"
)

// stopTimeout is the grace period given to a container to stop before the
// engine force-removes it. Must be > 0 (see Update for why).
const stopTimeout = 10 * time.Second
const detectConcurrency = 6
const digestCheckCacheTTL = 5 * time.Minute

type digestCheckResult struct {
	updateAvailable bool
	err             string
	expiresAt       time.Time
}

var digestCheckCache sync.Map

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
	w := &localWorker{client: client}
	registry.SetAuthProvider(w.pullAuthFor)
	return w
}

// List returns every container on the host with the metadata the UI needs.
func (w *localWorker) List(_ context.Context) ([]ContainerView, error) {
	containers, err := w.client.ListContainers(filters.NoFilter)
	if err != nil {
		return nil, err
	}
	return viewsFromContainers(containers), nil
}

// Detect checks the given containers (all when names is empty) against their
// registries WITHOUT pulling, using watchtower's digest comparison.
func (w *localWorker) Detect(_ context.Context, names []string) ([]DetectResult, error) {
	containers, err := w.client.ListContainers(filterFor(names))
	if err != nil {
		return nil, err
	}
	return w.detectContainers(containers), nil
}

// ListAndDetect reuses one heavy Docker inventory read for both ContainerView
// rendering and no-pull digest detection.
func (w *localWorker) ListAndDetect(_ context.Context, names []string) ([]ContainerView, []DetectResult, error) {
	containers, err := w.client.ListContainers(filterFor(names))
	if err != nil {
		return nil, nil, err
	}
	return viewsFromContainers(containers), w.detectContainers(containers), nil
}

func viewsFromContainers(containers []wt.Container) []ContainerView {
	views := make([]ContainerView, 0, len(containers))
	for _, c := range containers {
		views = append(views, toView(c))
	}
	return views
}

func (w *localWorker) detectContainers(containers []wt.Container) []DetectResult {
	if len(containers) == 0 {
		return nil
	}
	workers := detectConcurrency
	if len(containers) < workers {
		workers = len(containers)
	}
	type job struct {
		index     int
		container wt.Container
	}
	jobs := make(chan job)
	results := make([]DetectResult, len(containers))
	var wg sync.WaitGroup
	passCache := newDigestPassCache()
	for i := 0; i < workers; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for j := range jobs {
				results[j.index] = w.detectOne(j.container, passCache)
			}
		}()
	}
	for i, c := range containers {
		jobs <- job{index: i, container: c}
	}
	close(jobs)
	wg.Wait()
	return results
}

// detectOne runs the no-pull digest comparison for a single container.
// CompareDigest returns matched=true when the local digest equals the remote,
// i.e. already up to date; so "update available" is the negation.
func (w *localWorker) detectOne(c wt.Container, passCache *digestPassCache) DetectResult {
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
	auth := w.authFor(c.ImageName())
	if auth == "" {
		// Fall back to the host's native Docker credentials. This covers both
		// server-local and agent-local installs where `docker login` already
		// works on that host, even when no DockerDog UI credential was saved.
		if nativeAuth, err := registry.EncodedAuth(c.ImageName()); err == nil {
			auth = nativeAuth
		}
	}
	key := digestCacheKey(c.ImageName(), res.CurrentDigest, auth)
	if cached, ok := passCache.Get(key); ok {
		return applyDigestResult(res, cached)
	}
	cached := passCache.Do(key, func() digestCheckResult {
		if cached, ok := getCachedDigestCheck(key); ok {
			return cached
		}
		matched, err := digest.CompareDigest(c, auth)
		if err != nil {
			return digestCheckResult{err: err.Error()}
		}
		result := digestCheckResult{updateAvailable: !matched}
		setCachedDigestCheck(key, result)
		return result
	})
	return applyDigestResult(res, cached)
}

// authFor returns the base64(JSON{username,password}) registry auth for an
// image, or "" when no credential applies. An empty result means "pull
// anonymously", which is exactly right for public images even when other
// credentials exist for the same registry host.
//
// Credential keys ("scopes") are matched by longest path-prefix so a token for
// one namespace never leaks onto unrelated images on the same host:
//
//	scope "ghcr.io"        matches every ghcr.io image (host-wide, legacy)
//	scope "ghcr.io/acme"   matches ghcr.io/acme and ghcr.io/acme/* only
//
// The most specific (longest) matching scope wins; if none match the image is
// pulled anonymously. watchtower's CompareDigest (via TransformAuth) accepts
// the returned base64(JSON{...}) encoding.
func (w *localWorker) authFor(imageName string) string {
	w.credMu.RLock()
	defer w.credMu.RUnlock()
	return selectAuth(w.creds, imageName)
}

// pullAuthFor returns the best DockerDog-managed credential in Docker API
// RegistryAuth encoding. It is registered with watchtower's registry package so
// both digest checks and image pulls can use credentials saved through the UI.
func (w *localWorker) pullAuthFor(imageName string) (string, bool) {
	auth := w.authFor(imageName)
	if auth == "" {
		return "", false
	}
	decoded, err := base64.StdEncoding.DecodeString(auth)
	if err != nil {
		return auth, true
	}
	return base64.URLEncoding.EncodeToString(decoded), true
}

// selectAuth picks the best-matching credential for imageName from creds, keyed
// by registry scope (host or host/path-prefix). It is a pure function so the
// scoping rules can be unit-tested without a Docker host. Returns "" when no
// scope matches (anonymous pull).
func selectAuth(creds map[string]string, imageName string) string {
	if len(creds) == 0 {
		return ""
	}
	scopes := make([]string, 0, len(creds))
	for scope := range creds {
		scopes = append(scopes, scope)
	}
	scope, ok := MatchingCredentialScope(scopes, imageName)
	if !ok {
		return ""
	}
	return creds[scope]
}

type digestPassCache struct {
	mu     sync.Mutex
	values map[string]digestCheckResult
	calls  map[string]*digestPassCall
}

type digestPassCall struct {
	done  chan struct{}
	value digestCheckResult
}

func newDigestPassCache() *digestPassCache {
	return &digestPassCache{
		values: map[string]digestCheckResult{},
		calls:  map[string]*digestPassCall{},
	}
}

func (c *digestPassCache) Get(key string) (digestCheckResult, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	v, ok := c.values[key]
	return v, ok
}

func (c *digestPassCache) Set(key string, value digestCheckResult) {
	c.mu.Lock()
	c.values[key] = value
	c.mu.Unlock()
}

func (c *digestPassCache) Do(key string, fn func() digestCheckResult) digestCheckResult {
	c.mu.Lock()
	if v, ok := c.values[key]; ok {
		c.mu.Unlock()
		return v
	}
	if call, ok := c.calls[key]; ok {
		c.mu.Unlock()
		<-call.done
		return call.value
	}
	call := &digestPassCall{done: make(chan struct{})}
	c.calls[key] = call
	c.mu.Unlock()

	value := fn()

	c.mu.Lock()
	call.value = value
	c.values[key] = value
	delete(c.calls, key)
	close(call.done)
	c.mu.Unlock()
	return value
}

func digestCacheKey(imageName, currentDigest, auth string) string {
	return imageName + "\x00" + currentDigest + "\x00" + auth
}

func getCachedDigestCheck(key string) (digestCheckResult, bool) {
	raw, ok := digestCheckCache.Load(key)
	if !ok {
		return digestCheckResult{}, false
	}
	v, ok := raw.(digestCheckResult)
	if !ok || time.Now().After(v.expiresAt) {
		digestCheckCache.Delete(key)
		return digestCheckResult{}, false
	}
	return v, true
}

func setCachedDigestCheck(key string, value digestCheckResult) {
	value.expiresAt = time.Now().Add(digestCheckCacheTTL)
	digestCheckCache.Store(key, value)
}

func applyDigestResult(res DetectResult, cached digestCheckResult) DetectResult {
	if cached.err != "" {
		res.Error = cached.err
		return res
	}
	res.UpdateAvailable = cached.updateAvailable
	return res
}

// MatchingCredentialScope returns the most specific stored credential scope
// that applies to imageName. Scopes can be bare hosts ("ghcr.io") or
// host/path-prefixes ("ghcr.io/acme"). The same helper is used by the control
// plane's update plan so credential-status explanations match pull auth.
func MatchingCredentialScope(scopes []string, imageName string) (string, bool) {
	domain, fullRef, err := NormalizeImageRef(imageName)
	if err != nil {
		return "", false
	}
	best := ""
	for _, scope := range scopes {
		if scopeMatches(scope, domain, fullRef) && len(scope) > len(best) {
			best = scope
		}
	}
	return best, best != ""
}

// scopeMatches reports whether a credential scope applies to an image's
// normalized domain and full "domain/path" reference. A bare-host scope matches
// the whole host; a host/path scope matches only that path and its descendants
// (boundary-aware so "ghcr.io/ab" never matches "ghcr.io/abc").
func scopeMatches(scope, domain, fullRef string) bool {
	switch {
	case scope == domain: // bare host: matches every image on the host
		return true
	case scope == fullRef: // exact repository
		return true
	case strings.HasPrefix(fullRef, scope+"/"): // namespace/repo prefix at a path boundary
		return true
	default:
		return false
	}
}

// NormalizeImageRef returns an image's registry domain and its full
// "domain/path" reference, applying the same docker.io -> index.docker.io
// normalization the engine uses (helpers.GetRegistryAddress) so stored Docker
// Hub credentials (keyed "index.docker.io") match.
func NormalizeImageRef(imageName string) (domain, fullRef string, err error) {
	n, err := reference.ParseNormalizedNamed(imageName)
	if err != nil {
		return "", "", err
	}
	domain = reference.Domain(n)
	if domain == helpers.DefaultRegistryDomain {
		domain = helpers.DefaultRegistryHost
	}
	return domain, domain + "/" + reference.Path(n), nil
}

// SetCredentials replaces the registry credential map. Keys are registry
// addresses (e.g. "index.docker.io", "ghcr.io"); values are
// base64(JSON{username,password}). Called by the server when credentials change.
func (w *localWorker) SetCredentials(creds map[string]string) {
	w.credMu.Lock()
	w.creds = copyCredentials(creds)
	w.credMu.Unlock()
	registry.SetAuthProvider(w.pullAuthFor)
}

func copyCredentials(creds map[string]string) map[string]string {
	if len(creds) == 0 {
		return nil
	}
	out := make(map[string]string, len(creds))
	for k, v := range creds {
		out[k] = v
	}
	return out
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
	project, service := composeLabels(c)
	return ContainerView{
		Name:           strings.TrimPrefix(c.Name(), "/"),
		ImageName:      imageName,
		ImageTag:       tag,
		CurrentDigest:  currentDigest(c),
		Running:        c.IsRunning(),
		LabelEnabled:   hasLabel && enabled,
		ComposeProject: project,
		ComposeService: service,
	}
}

// composeLabels extracts the Docker Compose project/service labels from a
// container's config, returning empty strings when the container was not
// started by Compose.
func composeLabels(c wt.Container) (project, service string) {
	info := c.ContainerInfo()
	if info == nil || info.Config == nil {
		return "", ""
	}
	return info.Config.Labels["com.docker.compose.project"],
		info.Config.Labels["com.docker.compose.service"]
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
