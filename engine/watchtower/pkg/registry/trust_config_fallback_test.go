package registry

import (
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	configtypes "github.com/docker/cli/cli/config/types"
)

func TestEncodedConfigAuthFallsBackAcrossConfigDirs(t *testing.T) {
	first := t.TempDir()
	second := t.TempDir()
	writeDockerConfig(t, second, "ghcr.io", "bob", "ghp_token")

	got, err := encodedConfigAuthFromDirs("ghcr.io", []string{first, second})
	if err != nil {
		t.Fatal(err)
	}
	assertAuthConfig(t, got, "bob", "ghp_token")
}

func TestDockerConfigDirsIncludesLegacyRootWhenEnvUnset(t *testing.T) {
	t.Setenv("DOCKER_CONFIG", "")
	dirs := dockerConfigDirs()
	if len(dirs) < 2 {
		t.Fatalf("dockerConfigDirs() = %v, want standard dir plus legacy root", dirs)
	}
	if dirs[len(dirs)-1] != "/" {
		t.Fatalf("dockerConfigDirs() = %v, want legacy root fallback", dirs)
	}
}

func TestDockerConfigDirsAcceptsConfigFilePathEnv(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("DOCKER_CONFIG", filepath.Join(dir, "config.json"))

	dirs := dockerConfigDirs()
	if len(dirs) != 1 || dirs[0] != dir {
		t.Fatalf("dockerConfigDirs() = %v, want [%s]", dirs, dir)
	}
}

func writeDockerConfig(t *testing.T, dir, server, username, password string) {
	t.Helper()
	auth := base64.StdEncoding.EncodeToString([]byte(username + ":" + password))
	body := map[string]any{
		"auths": map[string]any{
			server: map[string]string{"auth": auth},
		},
	}
	data, err := json.Marshal(body)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "config.json"), data, 0o600); err != nil {
		t.Fatal(err)
	}
}

func assertAuthConfig(t *testing.T, encoded, username, password string) {
	t.Helper()
	decoded, err := base64.URLEncoding.DecodeString(encoded)
	if err != nil {
		t.Fatal(err)
	}
	var auth configtypes.AuthConfig
	if err := json.Unmarshal(decoded, &auth); err != nil {
		t.Fatal(err)
	}
	if auth.Username != username || auth.Password != password {
		t.Fatalf("auth = %q/%q, want %q/%q", auth.Username, auth.Password, username, password)
	}
}
