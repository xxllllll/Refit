package server

import (
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestNormalizeRegistryHost(t *testing.T) {
	cases := map[string]string{
		"https://index.docker.io/v1/":   "index.docker.io",
		"index.docker.io":               "index.docker.io",
		"docker.io":                     "index.docker.io",
		"ghcr.io":                       "ghcr.io",
		"https://ghcr.io":               "ghcr.io",
		"registry.example.com:5000":     "registry.example.com:5000",
		"http://registry.example.com/v2": "registry.example.com",
	}
	for in, want := range cases {
		if got := normalizeRegistryHost(in); got != want {
			t.Errorf("normalizeRegistryHost(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestReadImportableCredentials(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("DOCKER_CONFIG", dir)

	cfg := map[string]any{
		"auths": map[string]any{
			// Docker Hub legacy key + inline base64 auth.
			"https://index.docker.io/v1/": map[string]any{
				"auth": base64.StdEncoding.EncodeToString([]byte("alice:dckr_pat_xyz")),
			},
			// ghcr with explicit username/password.
			"ghcr.io": map[string]any{
				"username": "bob",
				"password": "ghp_token",
			},
			// credential-helper entry: no plaintext, must be skipped.
			"registry.helper.io": map[string]any{},
		},
	}
	data, _ := json.Marshal(cfg)
	if err := os.WriteFile(filepath.Join(dir, "config.json"), data, 0o600); err != nil {
		t.Fatal(err)
	}

	creds, err := readImportableCredentials()
	if err != nil {
		t.Fatalf("readImportableCredentials: %v", err)
	}
	if len(creds) != 2 {
		t.Fatalf("got %d importable creds, want 2 (helper entry skipped): %+v", len(creds), creds)
	}

	byReg := map[string]importableCredential{}
	for _, c := range creds {
		byReg[c.Registry] = c
	}

	hub, ok := byReg["index.docker.io"]
	if !ok {
		t.Fatal("Docker Hub credential not normalized to index.docker.io")
	}
	if hub.Username != "alice" || hub.Password != "dckr_pat_xyz" {
		t.Errorf("Docker Hub decode = %q/%q, want alice/dckr_pat_xyz", hub.Username, hub.Password)
	}

	gh, ok := byReg["ghcr.io"]
	if !ok {
		t.Fatal("ghcr.io credential missing")
	}
	if gh.Username != "bob" || gh.Password != "ghp_token" {
		t.Errorf("ghcr decode = %q/%q, want bob/ghp_token", gh.Username, gh.Password)
	}
}

func TestReadImportableCredentialsMissingFile(t *testing.T) {
	t.Setenv("DOCKER_CONFIG", t.TempDir()) // empty dir, no config.json
	creds, err := readImportableCredentials()
	if err != nil {
		t.Fatalf("missing config should not error, got %v", err)
	}
	if len(creds) != 0 {
		t.Errorf("got %d creds from missing config, want 0", len(creds))
	}
}
