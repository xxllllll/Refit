package engine

import (
	"encoding/base64"
	"encoding/json"
	"testing"

	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/container"
	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry"

	dockercontainer "github.com/moby/moby/api/types/container"
)

// scope -> sentinel auth value, so the test asserts which credential was picked.
func creds(scopes ...string) map[string]string {
	m := make(map[string]string, len(scopes))
	for _, s := range scopes {
		m[s] = "auth:" + s
	}
	return m
}

func TestLocalWorkerCredentialsFeedWatchtowerPullAuth(t *testing.T) {
	w := NewLocalWorker().(*localWorker)
	defer registry.SetAuthProvider(nil)

	raw, err := json.Marshal(map[string]string{"username": "bob", "password": "ghp_token"})
	if err != nil {
		t.Fatal(err)
	}
	w.SetCredentials(map[string]string{
		"ghcr.io/acme": base64.StdEncoding.EncodeToString(raw),
	})

	got, err := registry.EncodedAuth("ghcr.io/acme/app:latest")
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := base64.URLEncoding.DecodeString(got)
	if err != nil {
		t.Fatalf("auth is not Docker URL encoding: %v", err)
	}
	var body map[string]string
	if err := json.Unmarshal(decoded, &body); err != nil {
		t.Fatal(err)
	}
	if body["username"] != "bob" || body["password"] != "ghp_token" {
		t.Fatalf("decoded auth = %#v", body)
	}
}

func TestSelectAuth(t *testing.T) {
	cases := []struct {
		name  string
		creds map[string]string
		image string
		want  string // "" means anonymous (no credential)
	}{
		{
			name:  "no credentials configured",
			creds: nil,
			image: "ghcr.io/acme/app:latest",
			want:  "",
		},
		{
			name:  "bare host scope matches whole host (legacy)",
			creds: creds("ghcr.io"),
			image: "ghcr.io/acme/app:latest",
			want:  "auth:ghcr.io",
		},
		{
			name:  "path scope matches its own namespace",
			creds: creds("ghcr.io/acme"),
			image: "ghcr.io/acme/app:latest",
			want:  "auth:ghcr.io/acme",
		},
		{
			name:  "path scope does NOT leak onto other namespaces (the ghcr regression)",
			creds: creds("ghcr.io/acme"),
			image: "ghcr.io/other/app:latest",
			want:  "", // pull anonymously — restores public-image behavior
		},
		{
			name:  "public image falls back to anonymous even when host creds exist for a different namespace",
			creds: creds("ghcr.io/acme", "index.docker.io/library"),
			image: "ghcr.io/public/tool:1.2.3",
			want:  "",
		},
		{
			name:  "longest (most specific) matching scope wins",
			creds: creds("ghcr.io", "ghcr.io/acme", "ghcr.io/acme/app"),
			image: "ghcr.io/acme/app:latest",
			want:  "auth:ghcr.io/acme/app",
		},
		{
			name:  "longest match wins regardless of map order, mid-specificity",
			creds: creds("ghcr.io", "ghcr.io/acme"),
			image: "ghcr.io/acme/sub/app:latest",
			want:  "auth:ghcr.io/acme",
		},
		{
			name:  "path boundary is respected: ghcr.io/ab must not match ghcr.io/abc",
			creds: creds("ghcr.io/ab"),
			image: "ghcr.io/abc/app:latest",
			want:  "",
		},
		{
			name:  "exact repository scope matches",
			creds: creds("ghcr.io/acme/app"),
			image: "ghcr.io/acme/app:latest",
			want:  "auth:ghcr.io/acme/app",
		},
		{
			name:  "docker hub short ref normalizes to index.docker.io",
			creds: creds("index.docker.io"),
			image: "nginx:latest",
			want:  "auth:index.docker.io",
		},
		{
			name:  "docker hub library path scope",
			creds: creds("index.docker.io/library/nginx"),
			image: "nginx:latest",
			want:  "auth:index.docker.io/library/nginx",
		},
		{
			name:  "docker hub user image, scoped credential",
			creds: creds("index.docker.io/acme"),
			image: "acme/private:v2",
			want:  "auth:index.docker.io/acme",
		},
		{
			name:  "credential for a different host never matches",
			creds: creds("ghcr.io/acme"),
			image: "registry.example.com/acme/app:latest",
			want:  "",
		},
		{
			name:  "custom registry with port, bare host scope",
			creds: creds("registry.example.com:5000"),
			image: "registry.example.com:5000/team/svc:latest",
			want:  "auth:registry.example.com:5000",
		},
		{
			name:  "invalid image reference yields anonymous",
			creds: creds("ghcr.io/acme"),
			image: "this is not::a valid ref",
			want:  "",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := selectAuth(tc.creds, tc.image); got != tc.want {
				t.Errorf("selectAuth(%q) = %q, want %q", tc.image, got, tc.want)
			}
		})
	}
}

// mkContainer builds a minimal watchtower container with the given name and
// labels, sufficient for toView to read compose labels and running state.
func mkContainer(name string, labels map[string]string) *container.Container {
	return container.NewContainer(&dockercontainer.InspectResponse{
		Name:       "/" + name,
		State:      &dockercontainer.State{Running: true},
		HostConfig: &dockercontainer.HostConfig{},
		Config: &dockercontainer.Config{
			Image:  "nginx:latest",
			Labels: labels,
		},
	}, nil)
}

func TestToViewComposeLabels(t *testing.T) {
	// A Compose-managed container exposes project/service.
	v := toView(mkContainer("web-1", map[string]string{
		"com.docker.compose.project": "myapp",
		"com.docker.compose.service": "web",
	}))
	if v.Name != "web-1" {
		t.Errorf("Name = %q, want web-1 (leading slash trimmed)", v.Name)
	}
	if v.ComposeProject != "myapp" || v.ComposeService != "web" {
		t.Errorf("compose = (%q,%q), want (myapp,web)", v.ComposeProject, v.ComposeService)
	}

	// A plain `docker run` container has no compose labels → empty strings.
	plain := toView(mkContainer("standalone", map[string]string{}))
	if plain.ComposeProject != "" || plain.ComposeService != "" {
		t.Errorf("non-compose container has compose fields: (%q,%q)",
			plain.ComposeProject, plain.ComposeService)
	}
}
