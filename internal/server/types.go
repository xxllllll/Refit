package server

import "time"

// ContainerDTO is the JSON shape the UI table consumes for one container.
type ContainerDTO struct {
	HostID          uint      `json:"hostId"`
	HostName        string    `json:"hostName"`
	Name            string    `json:"name"`
	ImageName       string    `json:"imageName"`
	ImageTag        string    `json:"imageTag"`
	CurrentDigest   string    `json:"currentDigest"`
	Running         bool      `json:"running"`
	UpdateAvailable bool      `json:"updateAvailable"`
	Status          string    `json:"status"` // up_to_date|update_available|updating|failed|unknown
	AutoUpdate      bool      `json:"autoUpdate"`
	LabelEnabled    bool      `json:"labelEnabled"`
	PrefSet         bool      `json:"prefSet"`
	LastCheckedAt   time.Time `json:"lastCheckedAt"`
	// ComposeProject / ComposeService are the Docker Compose stack the container
	// belongs to (empty for non-Compose containers). The UI groups by them.
	ComposeProject  string    `json:"composeProject,omitempty"`
	ComposeService  string    `json:"composeService,omitempty"`
}

// DetectSummary is returned by a detection pass.
type DetectSummary struct {
	Checked     int       `json:"checked"`
	Found       int       `json:"found"`
	AutoUpdated int       `json:"autoUpdated"`
	StartedAt   time.Time `json:"startedAt"`
	FinishedAt  time.Time `json:"finishedAt"`
}

// SSE event names are defined in sse.go.
