// SSE hub: a single broadcaster that fans coarse-grained progress events out to
// all connected browser clients (design §5). Events are detect/update lifecycle
// markers, not fine-grained image-layer progress (the watchtower engine only
// reports a Report at the end of an update pass).
package server

import (
	"encoding/json"
	"net/http"
	"sync"
)

// Event is one SSE message. Type is the event name; Data is JSON-marshalled as
// the payload.
type Event struct {
	Type string         `json:"type"`
	Data map[string]any `json:"data,omitempty"`
}

// Event type constants (design §5).
const (
	EvtDetectStarted   = "detect.started"
	EvtContainerStale  = "container.stale"
	EvtUpdateStarted   = "update.started"
	EvtUpdateFinished  = "update.finished"
	EvtDetectFinished  = "detect.finished"
	EvtRollbackStarted = "rollback.started" // post-update health check failed; rolling back
	EvtHostsDirty      = "hosts.dirty"      // hint UI to refetch /api/hosts
	EvtContainersDirty = "containers.dirty" // hint UI to refetch /api/containers
)

// sseHub broadcasts events to all subscribers.
type sseHub struct {
	mu   sync.Mutex
	subs map[chan Event]struct{}
}

func newSSEHub() *sseHub {
	return &sseHub{subs: make(map[chan Event]struct{})}
}

// subscribe registers a new client channel.
func (h *sseHub) subscribe() chan Event {
	ch := make(chan Event, 16)
	h.mu.Lock()
	h.subs[ch] = struct{}{}
	h.mu.Unlock()
	return ch
}

// unsubscribe removes a client channel.
func (h *sseHub) unsubscribe(ch chan Event) {
	h.mu.Lock()
	if _, ok := h.subs[ch]; ok {
		delete(h.subs, ch)
		close(ch)
	}
	h.mu.Unlock()
}

// Broadcast sends an event to every subscriber. Slow clients that can't keep up
// (full buffer) drop the event rather than blocking the broadcaster.
func (h *sseHub) Broadcast(evt Event) {
	h.mu.Lock()
	defer h.mu.Unlock()
	for ch := range h.subs {
		select {
		case ch <- evt:
		default: // drop for slow consumer
		}
	}
}

// emit is a small helper to broadcast a typed event with a data map.
func (h *sseHub) emit(typ string, data map[string]any) {
	h.Broadcast(Event{Type: typ, Data: data})
}

// handleEvents is the SSE endpoint. It streams events to the client until the
// connection closes.
func (h *sseHub) handleEvents(w http.ResponseWriter, r *http.Request) {
	flusher, ok := w.(http.Flusher)
	if !ok {
		http.Error(w, "streaming unsupported", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("Connection", "keep-alive")
	w.Header().Set("X-Accel-Buffering", "no") // disable proxy buffering

	ch := h.subscribe()
	defer h.unsubscribe(ch)

	// Initial comment to open the stream.
	_, _ = w.Write([]byte(": connected\n\n"))
	flusher.Flush()

	ctx := r.Context()
	for {
		select {
		case <-ctx.Done():
			return
		case evt, ok := <-ch:
			if !ok {
				return
			}
			payload, _ := json.Marshal(evt)
			_, _ = w.Write([]byte("data: "))
			_, _ = w.Write(payload)
			_, _ = w.Write([]byte("\n\n"))
			flusher.Flush()
		}
	}
}
