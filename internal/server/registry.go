// The worker registry maps host IDs to live Workers. The local host (id 1) is
// registered at startup; agent hosts register when their connection is
// established and are removed when it drops. The orchestrator reads workers
// through the Registry interface (defined in orchestrator.go).
package server

import (
	"sort"
	"sync"

	"github.com/xxllllll/dockerdog/internal/engine"
)

// LocalHostID is the fixed ID of the control plane's own Docker host.
const LocalHostID uint = 1

// workerRegistry is the concrete Registry: a mutex-guarded map of host ID to
// Worker. Safe for concurrent register/unregister/read.
type workerRegistry struct {
	mu      sync.RWMutex
	workers map[uint]engine.Worker
}

func newWorkerRegistry() *workerRegistry {
	return &workerRegistry{workers: make(map[uint]engine.Worker)}
}

// Register adds or replaces the worker for a host.
func (r *workerRegistry) Register(hostID uint, w engine.Worker) {
	r.mu.Lock()
	r.workers[hostID] = w
	r.mu.Unlock()
}

// Unregister removes a host's worker (e.g. agent disconnected).
func (r *workerRegistry) Unregister(hostID uint) {
	r.mu.Lock()
	delete(r.workers, hostID)
	r.mu.Unlock()
}

// Worker resolves a host ID to its worker.
func (r *workerRegistry) Worker(hostID uint) (engine.Worker, bool) {
	r.mu.RLock()
	w, ok := r.workers[hostID]
	r.mu.RUnlock()
	return w, ok
}

// HostIDs returns the connected host IDs in ascending order (deterministic
// iteration for detection passes).
func (r *workerRegistry) HostIDs() []uint {
	r.mu.RLock()
	ids := make([]uint, 0, len(r.workers))
	for id := range r.workers {
		ids = append(ids, id)
	}
	r.mu.RUnlock()
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })
	return ids
}

// Connected reports whether a host currently has a live worker.
func (r *workerRegistry) Connected(hostID uint) bool {
	r.mu.RLock()
	_, ok := r.workers[hostID]
	r.mu.RUnlock()
	return ok
}

// Remove is an alias for Unregister (used when a host is deleted).
func (r *workerRegistry) Remove(hostID uint) { r.Unregister(hostID) }

// connectedSet returns the set of currently-connected host IDs for quick
// membership tests when rendering host status.
func (r *workerRegistry) connectedSet() map[uint]bool {
	r.mu.RLock()
	defer r.mu.RUnlock()
	set := make(map[uint]bool, len(r.workers))
	for id := range r.workers {
		set[id] = true
	}
	return set
}

// Set registers a worker for a host (alias of Register, reads better at call
// sites that install the local worker once).
func (r *workerRegistry) Set(hostID uint, w engine.Worker) { r.Register(hostID, w) }
