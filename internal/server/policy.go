// Policy helpers: maintenance-window parsing/evaluation and small parsing
// utilities used by the orchestrator's P4 policy snapshot.
package server

import (
	"encoding/json"
	"strconv"
	"time"
)

// maintenanceWindow is a recurring weekly time window during which automatic
// updates are allowed. Days are 0=Sunday..6=Saturday (Go's time.Weekday). Start
// and End are "HH:MM" local-time strings. An empty window list means "always
// allowed".
type maintenanceWindow struct {
	Days  []int  `json:"days"`  // weekdays the window applies to; empty = every day
	Start string `json:"start"` // "HH:MM" inclusive
	End   string `json:"end"`   // "HH:MM" exclusive
}

// MaintenanceWindowDTO is the JSON shape exchanged with the UI for one window.
// It mirrors maintenanceWindow exactly; kept as a distinct exported type so the
// settings DTO does not leak the internal name.
type MaintenanceWindowDTO struct {
	Days  []int  `json:"days"`
	Start string `json:"start"`
	End   string `json:"end"`
}

// parseMaintenanceWindows decodes the JSON array stored in settings. Invalid
// JSON yields no windows (= always allowed), matching the safe default.
func parseMaintenanceWindows(jsonStr string) []maintenanceWindow {
	if jsonStr == "" {
		return nil
	}
	var ws []maintenanceWindow
	if err := json.Unmarshal([]byte(jsonStr), &ws); err != nil {
		return nil
	}
	return ws
}

// maintenanceWindowOpen reports whether automatic updates are allowed at time t.
// With no windows configured, updates are always allowed. Otherwise t must fall
// inside at least one window. A window whose End <= Start wraps past midnight.
func maintenanceWindowOpen(windows []maintenanceWindow, t time.Time) bool {
	if len(windows) == 0 {
		return true
	}
	mins := t.Hour()*60 + t.Minute()
	wd := int(t.Weekday())
	for _, w := range windows {
		if !dayMatches(w.Days, wd) {
			continue
		}
		start, ok1 := parseHHMM(w.Start)
		end, ok2 := parseHHMM(w.End)
		if !ok1 || !ok2 {
			continue
		}
		if start == end {
			return true // zero-length spec interpreted as whole day
		}
		if start < end {
			if mins >= start && mins < end {
				return true
			}
		} else {
			// Wraps midnight: open if after start OR before end.
			if mins >= start || mins < end {
				return true
			}
		}
	}
	return false
}

func dayMatches(days []int, wd int) bool {
	if len(days) == 0 {
		return true // empty = every day
	}
	for _, d := range days {
		if d == wd {
			return true
		}
	}
	return false
}

// parseHHMM parses "HH:MM" into minutes-since-midnight.
func parseHHMM(s string) (int, bool) {
	if len(s) < 4 {
		return 0, false
	}
	t, err := time.Parse("15:04", s)
	if err != nil {
		return 0, false
	}
	return t.Hour()*60 + t.Minute(), true
}

// parseSecondsDefault parses an integer seconds string into a Duration, falling
// back to def on error or non-positive values.
func parseSecondsDefault(s string, def time.Duration) time.Duration {
	n, err := strconv.Atoi(s)
	if err != nil || n <= 0 {
		return def
	}
	return time.Duration(n) * time.Second
}
