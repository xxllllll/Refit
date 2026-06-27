// Registry credential verification (P4 UX): before storing a private-registry
// login we probe the registry to tell the operator whether the username/token
// actually authenticates, instead of silently saving a bad credential that only
// surfaces later as a "detection failed".
//
// The probe mirrors the engine's own auth flow (see
// engine/watchtower/pkg/registry/auth): hit the registry's /v2/ endpoint, read
// the WWW-Authenticate challenge, and exchange the basic credentials for a
// token (bearer registries) or re-request with basic auth (basic registries).
//
// Verification is best-effort and tri-state: a definitive auth rejection
// (401/403) is "invalid"; a successful token exchange is "valid"; anything else
// (network error, unexpected status, unparseable challenge) is "unknown" so a
// transient blip never blocks saving an otherwise-good credential.
package server

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// credVerifyStatus is the tri-state outcome of a credential probe.
const (
	credVerifyValid   = "valid"
	credVerifyInvalid = "invalid"
	credVerifyUnknown = "unknown"
)

// credVerifyResult is the outcome of verifyRegistryCredential.
type credVerifyResult struct {
	Status  string // valid | invalid | unknown
	Message string // human-readable detail (especially for unknown/invalid)
}

// verifyHTTPClient is the client used for verification probes. A short timeout
// keeps the save path responsive; redirects are followed by default.
var verifyHTTPClient = &http.Client{Timeout: 10 * time.Second}

// verifyRegistryCredential probes the registry named by scope (a host or
// host/path) to check whether username/password authenticate. scope is the same
// value stored as RegistryCredential.Registry; its leading segment is the host
// and any remainder is treated as a repository path used to scope the token
// request.
func verifyRegistryCredential(ctx context.Context, scope, username, password string) credVerifyResult {
	host, repoPath := splitScope(scope)
	if host == "" {
		return credVerifyResult{Status: credVerifyUnknown, Message: "empty registry host"}
	}

	probeURL := "https://" + host + "/v2/"
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, probeURL, nil)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: err.Error()}
	}
	req.Header.Set("User-Agent", "DockerDog")
	resp, err := verifyHTTPClient.Do(req)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: "could not reach registry: " + err.Error()}
	}
	defer drainClose(resp.Body)

	switch resp.StatusCode {
	case http.StatusOK:
		// Registry accepts anonymous access to /v2/; it never told us how to
		// authenticate, so we cannot confirm the credential either way.
		return credVerifyResult{Status: credVerifyUnknown, Message: "registry did not require authentication"}
	case http.StatusUnauthorized:
		// Expected: parse the challenge and try to authenticate.
		challenge := resp.Header.Get("WWW-Authenticate")
		return verifyWithChallenge(ctx, challenge, host, repoPath, username, password)
	default:
		return credVerifyResult{Status: credVerifyUnknown, Message: fmt.Sprintf("unexpected registry status %d", resp.StatusCode)}
	}
}

// verifyWithChallenge handles the WWW-Authenticate challenge returned by /v2/.
func verifyWithChallenge(ctx context.Context, challenge, host, repoPath, username, password string) credVerifyResult {
	lower := strings.ToLower(strings.TrimSpace(challenge))
	switch {
	case strings.HasPrefix(lower, "bearer"):
		return verifyBearer(ctx, challenge, repoPath, username, password)
	case strings.HasPrefix(lower, "basic"):
		return verifyBasic(ctx, host, username, password)
	case challenge == "":
		return credVerifyResult{Status: credVerifyUnknown, Message: "registry returned 401 without a challenge"}
	default:
		return credVerifyResult{Status: credVerifyUnknown, Message: "unsupported registry challenge"}
	}
}

// verifyBearer exchanges basic credentials for a bearer token at the realm named
// in the challenge. A 200 with a token means the credential authenticated; a
// 401/403 means it was rejected.
func verifyBearer(ctx context.Context, challenge, repoPath, username, password string) credVerifyResult {
	params := parseChallengeParams(challenge)
	realm := params["realm"]
	if realm == "" {
		return credVerifyResult{Status: credVerifyUnknown, Message: "challenge missing realm"}
	}
	authURL, err := url.Parse(realm)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: "bad realm URL"}
	}
	q := authURL.Query()
	if svc := params["service"]; svc != "" {
		q.Set("service", svc)
	}
	// Scope the token to the repository when the credential names a path; this
	// matches what the engine requests at detect time. Without a path we still
	// request a tokenless login, which validates the credentials on most
	// registries (Docker Hub, ghcr).
	if repoPath != "" {
		q.Set("scope", fmt.Sprintf("repository:%s:pull", repoPath))
	}
	authURL.RawQuery = q.Encode()

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, authURL.String(), nil)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: err.Error()}
	}
	req.SetBasicAuth(username, password)
	resp, err := verifyHTTPClient.Do(req)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: "could not reach token endpoint: " + err.Error()}
	}
	defer drainClose(resp.Body)

	if resp.StatusCode == http.StatusUnauthorized || resp.StatusCode == http.StatusForbidden {
		return credVerifyResult{Status: credVerifyInvalid, Message: "registry rejected the username or token"}
	}
	if resp.StatusCode != http.StatusOK {
		return credVerifyResult{Status: credVerifyUnknown, Message: fmt.Sprintf("token endpoint returned %d", resp.StatusCode)}
	}
	// Some registries return 200 with an empty/error token body even for bad
	// credentials; require a non-empty token to call it valid.
	var body struct {
		Token       string `json:"token"`
		AccessToken string `json:"access_token"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&body); err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: "could not parse token response"}
	}
	if body.Token == "" && body.AccessToken == "" {
		return credVerifyResult{Status: credVerifyUnknown, Message: "token endpoint returned no token"}
	}
	return credVerifyResult{Status: credVerifyValid}
}

// verifyBasic re-requests /v2/ with basic auth for registries that use the basic
// scheme directly.
func verifyBasic(ctx context.Context, host, username, password string) credVerifyResult {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "https://"+host+"/v2/", nil)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: err.Error()}
	}
	req.SetBasicAuth(username, password)
	resp, err := verifyHTTPClient.Do(req)
	if err != nil {
		return credVerifyResult{Status: credVerifyUnknown, Message: "could not reach registry: " + err.Error()}
	}
	defer drainClose(resp.Body)

	switch resp.StatusCode {
	case http.StatusOK:
		return credVerifyResult{Status: credVerifyValid}
	case http.StatusUnauthorized, http.StatusForbidden:
		return credVerifyResult{Status: credVerifyInvalid, Message: "registry rejected the username or password"}
	default:
		return credVerifyResult{Status: credVerifyUnknown, Message: fmt.Sprintf("registry returned %d", resp.StatusCode)}
	}
}

// splitScope splits a credential scope into its registry host and optional
// repository path (e.g. "ghcr.io/acme" -> "ghcr.io", "acme"; "ghcr.io" ->
// "ghcr.io", "").
func splitScope(scope string) (host, repoPath string) {
	scope = strings.TrimSpace(scope)
	if i := strings.IndexByte(scope, '/'); i >= 0 {
		return scope[:i], scope[i+1:]
	}
	return scope, ""
}

// parseChallengeParams parses the key="value" pairs of a Bearer WWW-Authenticate
// challenge into a map.
func parseChallengeParams(challenge string) map[string]string {
	raw := strings.TrimSpace(challenge)
	// Strip the leading scheme word ("Bearer"/"Basic") case-insensitively.
	if sp := strings.IndexByte(raw, ' '); sp >= 0 {
		raw = raw[sp+1:]
	}
	out := make(map[string]string)
	for _, pair := range strings.Split(raw, ",") {
		pair = strings.TrimSpace(pair)
		if k, v, ok := strings.Cut(pair, "="); ok {
			out[strings.ToLower(strings.TrimSpace(k))] = strings.Trim(strings.TrimSpace(v), `"`)
		}
	}
	return out
}

// drainClose drains and closes a response body so the connection can be reused.
func drainClose(rc io.ReadCloser) {
	_, _ = io.Copy(io.Discard, io.LimitReader(rc, 4<<10))
	_ = rc.Close()
}
