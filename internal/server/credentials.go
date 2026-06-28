// Credential threading (P4): registry credentials are stored encrypted in the
// DB. applyCredentials decrypts them and pushes the resulting registry-auth map
// into every worker that supports private registries (engine.CredentialSink),
// so digest comparison and pulls authenticate against private registries.
package server

import (
	"encoding/base64"
	"encoding/json"

	"github.com/xxllllll/dockerdog/internal/engine"
)

// applyCredentials loads stored registry credentials, decrypts them, and
// installs the registry-auth map on every credential-aware worker.
func (s *Server) applyCredentials() {
	if s.secrets == nil {
		return
	}
	creds, err := s.store.ListCredentials()
	if err != nil {
		return
	}
	authByRegistry := make(map[string]string, len(creds))
	for _, c := range creds {
		password, err := s.secrets.Decrypt(c.PasswordEnc)
		if err != nil {
			continue
		}
		// watchtower's CompareDigest (via TransformAuth) accepts
		// base64(JSON{username,password}); build that encoding here.
		raw, _ := json.Marshal(map[string]string{"username": c.Username, "password": password})
		authByRegistry[c.Registry] = base64.StdEncoding.EncodeToString(raw)
	}

	for _, hostID := range s.reg.HostIDs() {
		if w, ok := s.reg.Worker(hostID); ok {
			if sink, ok := w.(engine.CredentialSink); ok {
				sink.SetCredentials(authByRegistry)
			}
		}
	}
}
