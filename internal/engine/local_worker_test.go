package engine

import "testing"

// scope -> sentinel auth value, so the test asserts which credential was picked.
func creds(scopes ...string) map[string]string {
	m := make(map[string]string, len(scopes))
	for _, s := range scopes {
		m[s] = "auth:" + s
	}
	return m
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
