package notifications

import (
	t "github.com/xxllllll/dockerdog/engine/watchtower/pkg/types"
	log "github.com/sirupsen/logrus"
)

// NewNotifierFromConfig creates a shoutrrr-backed Notifier without requiring a
// cobra.Command. It is the DockerDog-facing entry point (the upstream
// NewNotifier is bound to cobra flag parsing, which the control plane does not
// use).
//
// urls      - shoutrrr notification URLs (telegram://, discord://, ...)
// title     - notification title (e.g. "DockerDog"); empty disables the title param
// host      - hostname shown in templates
// tplString - optional custom Go template; empty uses the default report template
// level     - minimum logrus level forwarded as a notification
// stdout    - when true, shoutrrr logs to stdout instead of the logrus trace writer
//
// The returned Notifier uses the report template (legacy=false), matching the
// modern watchtower notification format.
func NewNotifierFromConfig(urls []string, title, host, tplString string, level log.Level, stdout bool) t.Notifier {
	data := StaticData{
		Title: title,
		Host:  host,
	}
	return createNotifier(urls, level, tplString, false, data, stdout, 0)
}
