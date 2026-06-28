package registry

import (
	"encoding/base64"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"sync"

	cliconfig "github.com/docker/cli/cli/config"
	"github.com/docker/cli/cli/config/configfile"
	"github.com/docker/cli/cli/config/credentials"
	"github.com/docker/cli/cli/config/types"
	log "github.com/sirupsen/logrus"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry/helpers"
)

// AuthProvider lets DockerDog's control plane inject credentials stored in its
// encrypted DB before watchtower falls back to REPO_USER/REPO_PASS or
// DOCKER_CONFIG. It returns ok=false when no injected credential applies to ref.
type AuthProvider func(ref string) (auth string, ok bool)

var (
	authProviderMu sync.RWMutex
	authProvider   AuthProvider
)

// SetAuthProvider installs a process-wide DockerDog credential provider. Passing
// nil disables injection and restores watchtower's built-in lookup behavior.
func SetAuthProvider(provider AuthProvider) {
	authProviderMu.Lock()
	authProvider = provider
	authProviderMu.Unlock()
}

func injectedAuth(ref string) (string, bool) {
	authProviderMu.RLock()
	provider := authProvider
	authProviderMu.RUnlock()
	if provider == nil {
		return "", false
	}
	return provider(ref)
}

// EncodedAuth returns an encoded auth config for the given registry
// loaded from environment variables or docker config
// as available in that order
func EncodedAuth(ref string) (string, error) {
	if auth, ok := injectedAuth(ref); ok {
		return auth, nil
	}
	auth, err := EncodedEnvAuth()
	if err != nil {
		auth, err = EncodedConfigAuth(ref)
	}
	return auth, err
}

// EncodedEnvAuth returns an encoded auth config for the given registry
// loaded from environment variables
// Returns an error if authentication environment variables have not been set
func EncodedEnvAuth() (string, error) {
	username := os.Getenv("REPO_USER")
	password := os.Getenv("REPO_PASS")
	if username != "" && password != "" {
		auth := types.AuthConfig{
			Username: username,
			Password: password,
		}

		log.Debugf("Loaded auth credentials for registry user %s from environment", auth.Username)
		// CREDENTIAL: Uncomment to log REPO_PASS environment variable
		// log.Tracef("Using auth password %s", auth.Password)

		return EncodeAuth(auth)
	}
	return "", errors.New("registry auth environment variables (REPO_USER, REPO_PASS) not set")
}

// EncodedConfigAuth returns an encoded auth config for the given registry
// loaded from the docker config
// Returns an empty string if credentials cannot be found for the referenced server
// The docker config must be mounted on the container
func EncodedConfigAuth(imageRef string) (string, error) {
	server, err := helpers.GetRegistryAddress(imageRef)
	if err != nil {
		log.Errorf("Could not get registry from image ref %s", imageRef)
		return "", err
	}

	return encodedConfigAuthFromDirs(server, dockerConfigDirs())
}

func encodedConfigAuthFromDirs(server string, configDirs []string) (string, error) {
	var firstErr error
	for _, configDir := range configDirs {
		auth, found, err := encodedConfigAuthFromDir(server, configDir)
		if err != nil {
			if firstErr == nil {
				firstErr = err
			}
			continue
		}
		if found {
			return auth, nil
		}
	}
	if firstErr != nil {
		return "", firstErr
	}
	return "", nil
}

func encodedConfigAuthFromDir(server, configDir string) (string, bool, error) {
	configFile, err := cliconfig.Load(configDir)
	if err != nil {
		log.Errorf("Unable to find default config file: %s", err)
		return "", false, err
	}
	credStore := CredentialsStore(*configFile)
	auth, err := credStore.Get(server) // returns (types.AuthConfig{}) if server not in credStore
	if err != nil {
		log.WithError(err).WithField("config_file", configFile.Filename).Debugf("Could not load credentials for %s", server)
		return "", false, nil
	}

	if auth == (types.AuthConfig{}) {
		log.WithField("config_file", configFile.Filename).Debugf("No credentials for %s found", server)
		return "", false, nil
	}
	log.Debugf("Loaded auth credentials for user %s, on registry %s, from file %s", auth.Username, server, configFile.Filename)
	// CREDENTIAL: Uncomment to log docker config password
	// log.Tracef("Using auth password %s", auth.Password)
	encoded, err := EncodeAuth(auth)
	return encoded, err == nil, err
}

func dockerConfigDirs() []string {
	if configDir := os.Getenv("DOCKER_CONFIG"); configDir != "" {
		return []string{normalizeDockerConfigDir(configDir)}
	}
	// Try Docker's standard per-user config first, then the legacy watchtower
	// mount shape where config.json is placed at container root.
	return uniqueConfigDirs(cliconfig.Dir(), "/")
}

func normalizeDockerConfigDir(configDir string) string {
	if filepath.Base(configDir) == cliconfig.ConfigFileName {
		return filepath.Dir(configDir)
	}
	return configDir
}

func uniqueConfigDirs(dirs ...string) []string {
	out := make([]string, 0, len(dirs))
	seen := map[string]bool{}
	for _, dir := range dirs {
		if dir == "" || seen[dir] {
			continue
		}
		seen[dir] = true
		out = append(out, dir)
	}
	return out
}

// CredentialsStore returns a new credentials store based
// on the settings provided in the configuration file.
func CredentialsStore(configFile configfile.ConfigFile) credentials.Store {
	if configFile.CredentialsStore != "" {
		return credentials.NewNativeStore(&configFile, configFile.CredentialsStore)
	}
	return credentials.NewFileStore(&configFile)
}

// EncodeAuth Base64 encode an AuthConfig struct for transmission over HTTP
func EncodeAuth(authConfig types.AuthConfig) (string, error) {
	buf, err := json.Marshal(authConfig)
	if err != nil {
		return "", err
	}
	return base64.URLEncoding.EncodeToString(buf), nil
}
