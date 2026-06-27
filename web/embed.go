// Package web embeds the built SPA (web/dist) into the DockerDog binary so the
// control plane ships as a single executable. During development before the UI
// is built, dist contains only a placeholder index.html; the real Vite build
// output replaces it at container build time (see Dockerfile).
package web

import (
	"embed"
	"io/fs"
)

//go:embed all:dist
var distEmbed embed.FS

// DistFS returns the embedded SPA filesystem rooted at the dist directory, or
// nil if no build is present (so the server can skip SPA serving in pure-API
// dev mode).
func DistFS() fs.FS {
	sub, err := fs.Sub(distEmbed, "dist")
	if err != nil {
		return nil
	}
	// Verify index.html exists; otherwise treat as no-UI.
	if _, err := fs.Stat(sub, "index.html"); err != nil {
		return nil
	}
	return sub
}
