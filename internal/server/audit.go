package server

import (
	"encoding/json"
	"net/http"
	"strings"

	"github.com/xxllllll/dockerdog/internal/auth"
	"github.com/xxllllll/dockerdog/internal/store"
)

// audit records a successful control-plane management action. Audit failures do
// not fail the already-successful user operation.
func (s *Server) audit(
	r *http.Request,
	action string,
	resource string,
	resourceID string,
	summary string,
	metadata map[string]any,
) {
	if s == nil || s.store == nil {
		return
	}
	u := auth.UserFromContext(r.Context())
	event := &store.AuditEvent{
		Action:     action,
		Resource:   resource,
		ResourceID: resourceID,
		Summary:    summary,
		Metadata:   safeAuditMetadata(metadata),
	}
	if u != nil {
		event.ActorID = u.ID
		event.ActorName = u.Username
	}
	_ = s.store.AddAuditEvent(event)
}

func safeAuditMetadata(metadata map[string]any) string {
	if len(metadata) == 0 {
		return "{}"
	}
	safe := make(map[string]any, len(metadata))
	for k, v := range metadata {
		if isSensitiveAuditKey(k) {
			continue
		}
		safe[k] = v
	}
	b, err := json.Marshal(safe)
	if err != nil {
		return "{}"
	}
	return string(b)
}

func isSensitiveAuditKey(key string) bool {
	k := strings.ToLower(key)
	return strings.Contains(k, "password") ||
		strings.Contains(k, "token") ||
		strings.Contains(k, "secret") ||
		strings.Contains(k, "session")
}
