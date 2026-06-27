// The orchestrator is the single serialized entry point for detect/update work
// across ALL hosts. Both the HTTP handlers (manual actions) and the scheduler
// (timed passes) call it. It holds a single-flight mutex so the
// non-concurrency-safe watchtower engine never runs two update passes at once,
// owns the "is this container auto-update enabled?" decision, applies P4 policy
// (approval gating, post-update health-check rollback), and writes history +
// cache + SSE as work happens.
//
// Multi-host (P2): the orchestrator holds a Registry of workers keyed by host
// ID. host id 1 is always the local worker; agent hosts are registered as they
// connect. Every store call is host-scoped.
package server

import (
	"context"
	"fmt"
	"sync"
	"time"

	"github.com/xxllllll/dockerdog/internal/engine"
	"github.com/xxllllll/dockerdog/internal/notify"
	"github.com/xxllllll/dockerdog/internal/store"
)

// Registry resolves a host ID to the Worker that can act on it. The server owns
// one Registry; the local host (id 1) is always present, agents are added/removed
// dynamically.
type Registry interface {
	Worker(hostID uint) (engine.Worker, bool)
	HostIDs() []uint
}

// Orchestrator coordinates detection and updates across all hosts.
type Orchestrator struct {
	reg    Registry
	store  *store.Store
	hub    *sseHub

	mu      sync.Mutex // single-flight: serializes detect/update passes
	running bool

	nmu    sync.Mutex
	notify *notify.Notifier
}

// NewOrchestrator builds the orchestrator over a worker registry.
func NewOrchestrator(reg Registry, st *store.Store, hub *sseHub, n *notify.Notifier) *Orchestrator {
	return &Orchestrator{reg: reg, store: st, hub: hub, notify: n}
}

// SetNotifier swaps the notifier (called when Settings change).
func (o *Orchestrator) SetNotifier(n *notify.Notifier) {
	o.nmu.Lock()
	o.notify = n
	o.nmu.Unlock()
}

func (o *Orchestrator) notifier() *notify.Notifier {
	o.nmu.Lock()
	defer o.nmu.Unlock()
	return o.notify
}

// ---- Policy snapshot (read from settings each pass) ----

type policy struct {
	approvalRequired bool
	healthCheck      bool
	healthTimeout    time.Duration
	windows          []maintenanceWindow
}

func (o *Orchestrator) loadPolicy() policy {
	p := policy{}
	if v, _ := o.store.GetSetting(store.SettingApprovalRequired, "false"); v == "true" {
		p.approvalRequired = true
	}
	if v, _ := o.store.GetSetting(store.SettingHealthCheck, "false"); v == "true" {
		p.healthCheck = true
	}
	secs, _ := o.store.GetSetting(store.SettingHealthTimeout, "30")
	p.healthTimeout = parseSecondsDefault(secs, 30*time.Second)
	winJSON, _ := o.store.GetSetting(store.SettingMaintenanceWindows, "[]")
	p.windows = parseMaintenanceWindows(winJSON)
	return p
}

// ---- Listing ----

// ListContainers returns the merged live+cached view for one host.
func (o *Orchestrator) ListContainers(ctx context.Context, hostID uint) ([]ContainerDTO, error) {
	w, ok := o.reg.Worker(hostID)
	if !ok {
		return nil, fmt.Errorf("host %d not connected", hostID)
	}
	hostName := o.hostName(hostID)
	views, err := w.List(ctx)
	if err != nil {
		return nil, err
	}
	prefs, err := o.store.AutoUpdatePrefsForHost(hostID)
	if err != nil {
		return nil, err
	}
	cache, err := o.store.ListCache(hostID)
	if err != nil {
		return nil, err
	}
	cacheByName := make(map[string]store.ContainerCache, len(cache))
	for _, c := range cache {
		cacheByName[c.Name] = c
	}

	out := make([]ContainerDTO, 0, len(views))
	for _, v := range views {
		dto := ContainerDTO{
			HostID:         hostID,
			HostName:       hostName,
			Name:           v.Name,
			ImageName:      v.ImageName,
			ImageTag:       v.ImageTag,
			CurrentDigest:  v.CurrentDigest,
			Running:        v.Running,
			LabelEnabled:   v.LabelEnabled,
			AutoUpdate:     prefs[v.Name] || v.LabelEnabled,
			PrefSet:        prefs[v.Name],
			ComposeProject: v.ComposeProject,
			ComposeService: v.ComposeService,
		}
		if c, ok := cacheByName[v.Name]; ok {
			dto.UpdateAvailable = c.UpdateAvailable
			dto.Status = c.Status
			dto.LastCheckedAt = c.LastCheckedAt
			if dto.Status == "" {
				dto.Status = deriveStatus(c.UpdateAvailable)
			}
		} else {
			dto.Status = "unknown"
		}
		out = append(out, dto)
	}
	return out, nil
}

// ListAllContainers returns the merged view across every connected host. A host
// whose listing fails (e.g. an agent that just dropped) is skipped rather than
// failing the whole request, so the aggregate view stays useful when some hosts
// are flaky. Containers are ordered by (hostID, name) for a stable default.
func (o *Orchestrator) ListAllContainers(ctx context.Context) ([]ContainerDTO, error) {
	var out []ContainerDTO
	for _, hostID := range o.reg.HostIDs() {
		list, err := o.ListContainers(ctx, hostID)
		if err != nil {
			// Skip a host that can't be listed right now; the per-host view
			// will surface the error if the user scopes to it.
			continue
		}
		out = append(out, list...)
	}
	return out, nil
}

// autoUpdateEnabled reports whether a container should be auto-updated on a host.
func (o *Orchestrator) autoUpdateEnabled(hostID uint, name string, labelEnabled bool) bool {
	if labelEnabled {
		return true
	}
	auto, err := o.store.GetAutoUpdate(hostID, name)
	if err != nil {
		return false
	}
	return auto
}

// ---- Detection ----

// DetectAll runs a detection pass over every connected host. Serialized.
func (o *Orchestrator) DetectAll(ctx context.Context, autoApply bool) (DetectSummary, error) {
	if !o.tryLock() {
		return DetectSummary{}, ErrBusy
	}
	defer o.unlock()

	total := DetectSummary{StartedAt: time.Now()}
	pol := o.loadPolicy()
	o.hub.emit(EvtDetectStarted, nil)

	var allAuto []notify.UpdatedItem
	var allAvail []string
	var allApprovals []string

	for _, hostID := range o.reg.HostIDs() {
		s, auto, avail, appr := o.detectHostLocked(ctx, hostID, autoApply, pol)
		total.Checked += s.Checked
		total.Found += s.Found
		total.AutoUpdated += s.AutoUpdated
		allAuto = append(allAuto, auto...)
		allAvail = append(allAvail, avail...)
		allApprovals = append(allApprovals, appr...)
	}
	total.FinishedAt = time.Now()

	if n := o.notifier(); n != nil {
		if len(allAuto) > 0 {
			n.Updated(allAuto)
		}
		if len(allAvail) > 0 {
			n.UpdatesAvailable(allAvail)
		}
		if len(allApprovals) > 0 {
			n.ApprovalsPending(allApprovals)
		}
	}

	o.hub.emit(EvtDetectFinished, map[string]any{"checked": total.Checked, "found": total.Found})
	o.hub.emit(EvtContainersDirty, nil)
	return total, nil
}

// DetectHost runs a detection pass for a single host. Serialized.
func (o *Orchestrator) DetectHost(ctx context.Context, hostID uint, autoApply bool) (DetectSummary, error) {
	if !o.tryLock() {
		return DetectSummary{}, ErrBusy
	}
	defer o.unlock()

	pol := o.loadPolicy()
	o.hub.emit(EvtDetectStarted, map[string]any{"hostId": hostID})
	s, auto, avail, appr := o.detectHostLocked(ctx, hostID, autoApply, pol)

	if n := o.notifier(); n != nil {
		if len(auto) > 0 {
			n.Updated(auto)
		}
		if len(avail) > 0 {
			n.UpdatesAvailable(avail)
		}
		if len(appr) > 0 {
			n.ApprovalsPending(appr)
		}
	}
	o.hub.emit(EvtDetectFinished, map[string]any{"checked": s.Checked, "found": s.Found, "hostId": hostID})
	o.hub.emit(EvtContainersDirty, nil)
	return s, nil
}

// detectHostLocked detects one host. Caller holds the lock. Returns the summary
// plus the notification batches (so the caller can aggregate across hosts).
func (o *Orchestrator) detectHostLocked(ctx context.Context, hostID uint, autoApply bool, pol policy) (DetectSummary, []notify.UpdatedItem, []string, []string) {
	started := time.Now()
	summary := DetectSummary{StartedAt: started}

	w, ok := o.reg.Worker(hostID)
	if !ok {
		return summary, nil, nil, nil // host offline; skip silently
	}

	views, err := w.List(ctx)
	if err != nil {
		return summary, nil, nil, nil
	}
	labelByName := make(map[string]bool, len(views))
	imageByName := make(map[string]string, len(views))
	for _, v := range views {
		labelByName[v.Name] = v.LabelEnabled
		imageByName[v.Name] = v.ImageName + ":" + v.ImageTag
	}

	results, err := w.Detect(ctx, nil)
	if err != nil {
		return summary, nil, nil, nil
	}
	summary.Checked = len(results)

	hostName := o.hostName(hostID)
	windowOpen := maintenanceWindowOpen(pol.windows, time.Now())

	var autoUpdated []notify.UpdatedItem
	var availableNotAuto []string
	var newApprovals []string

	for _, r := range results {
		status := "up_to_date"
		if r.Error != "" {
			status = "failed"
		} else if r.UpdateAvailable {
			status = "update_available"
			summary.Found++
		}
		_ = o.store.UpsertCache(&store.ContainerCache{
			HostID:          hostID,
			Name:            r.Name,
			ImageName:       imageByName[r.Name],
			CurrentDigest:   r.CurrentDigest,
			UpdateAvailable: r.UpdateAvailable && r.Error == "",
			Status:          status,
			LabelEnabled:    labelByName[r.Name],
			LastCheckedAt:   time.Now(),
		})

		if r.Error != "" || !r.UpdateAvailable {
			continue
		}
		o.hub.emit(EvtContainerStale, map[string]any{"hostId": hostID, "name": r.Name, "image": imageByName[r.Name]})

		isAuto := autoApply && o.autoUpdateEnabled(hostID, r.Name, labelByName[r.Name])
		if !isAuto {
			availableNotAuto = append(availableNotAuto, hostName+"/"+r.Name)
			continue
		}

		// Auto-update is on for this container. Apply P4 policy gates.
		if pol.approvalRequired {
			// Create a pending approval instead of updating now.
			if o.recordApproval(hostID, r.Name, imageByName[r.Name], r.CurrentDigest) {
				o.markCacheStatus(hostID, r.Name, "pending_approval")
				newApprovals = append(newApprovals, hostName+"/"+r.Name)
			}
			continue
		}
		if !windowOpen {
			// Outside the maintenance window: leave as available, notify.
			availableNotAuto = append(availableNotAuto, hostName+"/"+r.Name)
			continue
		}

		trigger := store.TriggerAuto
		if labelByName[r.Name] {
			trigger = store.TriggerLabel
		}
		res := o.updateOneLocked(ctx, hostID, r.Name, trigger, 0, pol)
		if res.Result == engine.ResultSuccess {
			summary.AutoUpdated++
			autoUpdated = append(autoUpdated, notify.UpdatedItem{
				Host:       hostName,
				Name:       r.Name,
				Image:      imageByName[r.Name],
				FromDigest: res.FromDigest,
				ToDigest:   res.ToDigest,
			})
		}
	}

	summary.FinishedAt = time.Now()
	_ = o.store.AddDetectionRun(&store.DetectionRun{
		HostID:     hostID,
		StartedAt:  started,
		FinishedAt: summary.FinishedAt,
		Checked:    summary.Checked,
		Found:      summary.Found,
	})
	return summary, autoUpdated, availableNotAuto, newApprovals
}

// ---- Manual updates ----

// UpdateOne updates a single container on a host (manual trigger). Serialized.
func (o *Orchestrator) UpdateOne(ctx context.Context, hostID uint, name string, actorUserID uint) (engine.UpdateResult, error) {
	if !o.tryLock() {
		return engine.UpdateResult{}, ErrBusy
	}
	defer o.unlock()
	pol := o.loadPolicy()
	return o.updateOneLocked(ctx, hostID, name, store.TriggerManual, actorUserID, pol), nil
}

// UpdateAllHost updates every update_available container on a host. Serialized.
func (o *Orchestrator) UpdateAllHost(ctx context.Context, hostID uint, actorUserID uint) ([]engine.UpdateResult, error) {
	if !o.tryLock() {
		return nil, ErrBusy
	}
	defer o.unlock()
	pol := o.loadPolicy()
	cache, err := o.store.ListCache(hostID)
	if err != nil {
		return nil, err
	}
	var results []engine.UpdateResult
	for _, c := range cache {
		if c.UpdateAvailable {
			results = append(results, o.updateOneLocked(ctx, hostID, c.Name, store.TriggerManual, actorUserID, pol))
		}
	}
	return results, nil
}

// UpdateNamesHost updates the named containers on a single host (the "update
// stack" action: the UI passes the update_available members of one Compose
// project). Serialized under the single-flight lock — like UpdateAllHost but
// restricted to an explicit name set — so it never interleaves with a scheduled
// pass. Unknown names simply yield a "host reports nothing to do" result.
func (o *Orchestrator) UpdateNamesHost(ctx context.Context, hostID uint, names []string, actorUserID uint) ([]engine.UpdateResult, error) {
	if !o.tryLock() {
		return nil, ErrBusy
	}
	defer o.unlock()
	pol := o.loadPolicy()
	results := make([]engine.UpdateResult, 0, len(names))
	for _, name := range names {
		results = append(results, o.updateOneLocked(ctx, hostID, name, store.TriggerManual, actorUserID, pol))
	}
	return results, nil
}

// UpdateAllHosts updates every update_available container across all connected
// hosts (aggregate view's "update all"). Serialized: takes the lock once and
// iterates, so it won't interleave with another pass. A host whose cache can't
// be read is skipped rather than aborting the whole sweep.
func (o *Orchestrator) UpdateAllHosts(ctx context.Context, actorUserID uint) ([]engine.UpdateResult, error) {
	if !o.tryLock() {
		return nil, ErrBusy
	}
	defer o.unlock()
	pol := o.loadPolicy()
	var results []engine.UpdateResult
	for _, hostID := range o.reg.HostIDs() {
		cache, err := o.store.ListCache(hostID)
		if err != nil {
			continue
		}
		for _, c := range cache {
			if c.UpdateAvailable {
				results = append(results, o.updateOneLocked(ctx, hostID, c.Name, store.TriggerManual, actorUserID, pol))
			}
		}
	}
	return results, nil
}

// ApproveAndUpdate applies an approved pending update. Serialized.
func (o *Orchestrator) ApproveAndUpdate(ctx context.Context, approvalID, actorUserID uint) (engine.UpdateResult, error) {
	a, err := o.store.GetApproval(approvalID)
	if err != nil || a == nil {
		return engine.UpdateResult{}, fmt.Errorf("approval %d not found", approvalID)
	}
	if err := o.store.DecideApproval(approvalID, store.ApprovalApproved, actorUserID); err != nil {
		return engine.UpdateResult{}, err
	}
	if !o.tryLock() {
		return engine.UpdateResult{}, ErrBusy
	}
	defer o.unlock()
	pol := o.loadPolicy()
	res := o.updateOneLocked(ctx, a.HostID, a.ContainerName, store.TriggerApproval, actorUserID, pol)
	o.hub.emit(EvtContainersDirty, nil)
	return res, nil
}

// updateOneLocked performs the update + health check + rollback + history + SSE
// for one container on one host. Caller holds the lock.
func (o *Orchestrator) updateOneLocked(ctx context.Context, hostID uint, name, trigger string, actorUserID uint, pol policy) engine.UpdateResult {
	w, ok := o.reg.Worker(hostID)
	if !ok {
		res := engine.UpdateResult{Name: name, Result: engine.ResultFailed, Message: "host not connected"}
		o.recordEvent(hostID, name, "", res, trigger, actorUserID)
		return res
	}

	o.hub.emit(EvtUpdateStarted, map[string]any{"hostId": hostID, "name": name})
	o.markCacheStatus(hostID, name, "updating")

	res, err := w.Update(ctx, name)
	if err != nil && res.Result == "" {
		res = engine.UpdateResult{Name: name, Result: engine.ResultFailed, Message: err.Error()}
	}

	// P4: post-update health check + rollback on failure.
	rolledBack := false
	if res.Result == engine.ResultSuccess && pol.healthCheck {
		healthy := o.waitHealthy(ctx, w, name, pol.healthTimeout)
		if !healthy {
			o.hub.emit(EvtRollbackStarted, map[string]any{"hostId": hostID, "name": name})
			if rb := o.rollback(ctx, w, name, res.FromDigest); rb {
				rolledBack = true
				res.Result = engine.ResultRolledBack
				res.Message = "health check failed after update; rolled back to previous image"
			} else {
				res.Message = "health check failed after update; rollback also failed"
			}
		}
	}

	imageName := o.cacheImageName(hostID, name)
	o.recordEvent(hostID, name, imageName, res, trigger, actorUserID)
	o.updateCacheAfter(hostID, name, res.Result)

	o.hub.emit(EvtUpdateFinished, map[string]any{
		"hostId":     hostID,
		"name":       name,
		"result":     string(res.Result),
		"msg":        res.Message,
		"rolledBack": rolledBack,
	})

	// Notify on rollback immediately (not batched).
	if res.Result == engine.ResultRolledBack {
		if n := o.notifier(); n != nil {
			n.RolledBack(o.hostName(hostID), name, imageName, res.Message)
		}
	}
	return res
}

// waitHealthy polls the worker until the container reports healthy/running or
// the timeout elapses. Returns true if healthy.
func (o *Orchestrator) waitHealthy(ctx context.Context, w engine.Worker, name string, timeout time.Duration) bool {
	hc, ok := w.(engine.HealthChecker)
	if !ok {
		return true // worker can't health-check; assume ok
	}
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		st, err := hc.Health(ctx, name)
		if err == nil {
			switch st {
			case engine.HealthHealthy, engine.HealthRunningNoCheck:
				return true
			case engine.HealthUnhealthy, engine.HealthStopped:
				return false
			}
		}
		select {
		case <-ctx.Done():
			return false
		case <-time.After(2 * time.Second):
		}
	}
	return false
}

// rollback re-pins the container to its previous image digest.
func (o *Orchestrator) rollback(ctx context.Context, w engine.Worker, name, prevImage string) bool {
	rb, ok := w.(engine.Rollbacker)
	if !ok || prevImage == "" {
		return false
	}
	return rb.Rollback(ctx, name, prevImage) == nil
}

// recordApproval creates a pending approval if one isn't already pending.
func (o *Orchestrator) recordApproval(hostID uint, name, image, toDigest string) bool {
	a, err := o.store.CreateApproval(&store.PendingApproval{
		HostID:        hostID,
		ContainerName: name,
		ImageName:     image,
		ToDigest:      toDigest,
		Status:        store.ApprovalPending,
	})
	return err == nil && a != nil
}

// ---- cache / history helpers ----

func (o *Orchestrator) recordEvent(hostID uint, name, image string, res engine.UpdateResult, trigger string, actorUserID uint) {
	event := &store.UpdateEvent{
		HostID:        hostID,
		ContainerName: name,
		ImageName:     image,
		FromDigest:    res.FromDigest,
		ToDigest:      res.ToDigest,
		Trigger:       trigger,
		Message:       res.Message,
		ActorUserID:   actorUserID,
	}
	switch res.Result {
	case engine.ResultSuccess:
		event.Result = "success"
	case engine.ResultFailed:
		event.Result = "failed"
	case engine.ResultRolledBack:
		event.Result = "rolled_back"
	default:
		event.Result = "skipped"
	}
	_ = o.store.AddEvent(event)
}

func (o *Orchestrator) markCacheStatus(hostID uint, name, status string) {
	if c, _ := o.store.GetCache(hostID, name); c != nil {
		c.Status = status
		_ = o.store.UpsertCache(c)
	}
}

func (o *Orchestrator) updateCacheAfter(hostID uint, name string, result engine.Result) {
	c, _ := o.store.GetCache(hostID, name)
	if c == nil {
		return
	}
	if result == engine.ResultSuccess {
		c.UpdateAvailable = false
		c.Status = "up_to_date"
	} else if result == engine.ResultRolledBack {
		c.UpdateAvailable = true
		c.Status = "update_available"
	} else {
		c.Status = deriveStatus(c.UpdateAvailable)
	}
	_ = o.store.UpsertCache(c)
}

func (o *Orchestrator) cacheImageName(hostID uint, name string) string {
	if c, _ := o.store.GetCache(hostID, name); c != nil {
		return c.ImageName
	}
	return ""
}

func (o *Orchestrator) hostName(hostID uint) string {
	if h, _ := o.store.GetHost(hostID); h != nil {
		return h.Name
	}
	return fmt.Sprintf("host-%d", hostID)
}

// ---- single-flight ----

func (o *Orchestrator) tryLock() bool {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.running {
		return false
	}
	o.running = true
	return true
}

func (o *Orchestrator) unlock() {
	o.mu.Lock()
	o.running = false
	o.mu.Unlock()
}

func deriveStatus(updateAvailable bool) string {
	if updateAvailable {
		return "update_available"
	}
	return "up_to_date"
}

// ErrBusy is returned when a detect/update pass is already running.
var ErrBusy = fmt.Errorf("a detect/update pass is already in progress")
