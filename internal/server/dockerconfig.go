// Importing registry logins from the control-plane host's Docker config
// (~/.docker/config.json) is a P4 UX convenience: if the host has already run
// `docker login`, the operator can pull those logins into DockerDog instead of
// retyping them. Only entries that carry an inline base64 "auth"
// (username:password) — or explicit username/password — can be imported;
// credsStore / credHelpers entries store no plaintext and are skipped.
//
// This only covers the control-plane host. Remote agent hosts pull with their
// own credentials, so importing here does nothing for them.
package server

import (
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
)

// dockerConfig is the subset of ~/.docker/config.json we read.
type dockerConfig struct {
	Auths map[string]dockerAuthEntry `json:"auths"`
}

type dockerAuthEntry struct {
	Auth     string `json:"auth"` // base64(username:password)
	Username string `json:"username"`
	Password string `json:"password"`
}

// importableCredential is one decoded login ready to store.
type importableCredential struct {
	Registry string
	Username string
	Password string
}

// dockerConfigPath returns the host Docker config path, honoring DOCKER_CONFIG
// when set (matching the docker CLI). Empty string means "cannot determine".
func dockerConfigPath() string {
	if dir := os.Getenv("DOCKER_CONFIG"); dir != "" {
		return filepath.Join(dir, "config.json")
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return ""
	}
	return filepath.Join(home, ".docker", "config.json")
}

// normalizeRegistryHost maps a docker config auth key to the registry host the
// engine uses for credential lookup (helpers.GetRegistryAddress). Docker Hub's
// legacy key "https://index.docker.io/v1/" must become "index.docker.io",
// otherwise the imported credential would silently never match.
func normalizeRegistryHost(key string) string {
	h := key
	h = strings.TrimPrefix(h, "https://")
	h = strings.TrimPrefix(h, "http://")
	if i := strings.IndexByte(h, '/'); i >= 0 {
		h = h[:i]
	}
	if h == "docker.io" || h == "index.docker.io" {
		return "index.docker.io"
	}
	return h
}

// readImportableCredentials parses the host Docker config and returns the logins
// that carry a usable username+password. A missing config file is not an error
// (returns nil); malformed JSON is.
func readImportableCredentials() ([]importableCredential, error) {
	path := dockerConfigPath()
	if path == "" {
		return nil, nil
	}
	data, err := os.ReadFile(path)
	if err != nil {
		if os.IsNotExist(err) {
			return nil, nil
		}
		return nil, err
	}
	var cfg dockerConfig
	if err := json.Unmarshal(data, &cfg); err != nil {
		return nil, err
	}

	out := make([]importableCredential, 0, len(cfg.Auths))
	for key, entry := range cfg.Auths {
		user, pass := entry.Username, entry.Password
		if entry.Auth != "" {
			if decoded, err := base64.StdEncoding.DecodeString(entry.Auth); err == nil {
				if i := strings.IndexByte(string(decoded), ':'); i >= 0 {
					user = string(decoded[:i])
					pass = string(decoded[i+1:])
				}
			}
		}
		if user == "" || pass == "" {
			continue // credsStore / helper entry — no plaintext to import
		}
		out = append(out, importableCredential{
			Registry: normalizeRegistryHost(key),
			Username: user,
			Password: pass,
		})
	}
	return out, nil
}
