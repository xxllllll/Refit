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
	ComposeProject string `json:"composeProject,omitempty"`
	ComposeService string `json:"composeService,omitempty"`
}

// ContainersResponse is the JSON shape returned by GET /api/containers. The
// container rows are snapshot-first; metadata tells the UI whether a background
// refresh is in progress or whether the snapshot is stale.
type ContainersResponse struct {
	Containers    []ContainerDTO   `json:"containers"`
	HostID        uint             `json:"hostId"`
	LastDetection *DetectionRunDTO `json:"lastDetection,omitempty"`
	SnapshotAt    *time.Time       `json:"snapshotAt,omitempty"`
	Refreshing    bool             `json:"refreshing"`
	Stale         bool             `json:"stale"`
	HostErrors    map[uint]string  `json:"hostErrors,omitempty"`
}

// DetectionRunDTO mirrors store.DetectionRun without leaking store package
// types into the frontend contract.
type DetectionRunDTO struct {
	ID         uint      `json:"ID"`
	StartedAt  time.Time `json:"StartedAt"`
	FinishedAt time.Time `json:"FinishedAt"`
	Checked    int       `json:"Checked"`
	Found      int       `json:"Found"`
}

// DetectSummary is returned by a detection pass.
type DetectSummary struct {
	Checked     int       `json:"checked"`
	Found       int       `json:"found"`
	AutoUpdated int       `json:"autoUpdated"`
	StartedAt   time.Time `json:"startedAt"`
	FinishedAt  time.Time `json:"finishedAt"`
}

// Update plan decision values returned by /api/update-plan.
const (
	PlanDecisionNoUpdate        = "no_update"
	PlanDecisionManualAvailable = "manual_available"
	PlanDecisionAutoUpdateNow   = "auto_update_now"
	PlanDecisionPendingApproval = "pending_approval"
	PlanDecisionDeferredWindow  = "deferred_window"
	PlanDecisionDetectFailed    = "detect_failed"
)

// Credential status values returned by /api/update-plan.
const (
	CredentialStatusConfigured    = "configured"
	CredentialStatusNotConfigured = "not_configured"
	CredentialStatusUnknown       = "unknown"
)

// UpdatePlanResponse is the read-only preflight result for a proposed update
// scope. It explains what DockerDog would do under the current policy without
// pulling images, recreating containers, creating approvals, or writing history.
type UpdatePlanResponse struct {
	Items       []UpdatePlanItem  `json:"items"`
	Summary     UpdatePlanSummary `json:"summary"`
	GeneratedAt time.Time         `json:"generatedAt"`
}

// UpdatePlanSummary contains aggregate counts for quick UI badges.
type UpdatePlanSummary struct {
	Total           int `json:"total"`
	Updates         int `json:"updates"`
	AutoUpdateNow   int `json:"autoUpdateNow"`
	PendingApproval int `json:"pendingApproval"`
	DeferredWindow  int `json:"deferredWindow"`
	DetectFailed    int `json:"detectFailed"`
}

// UpdatePlanItem is one container's preflight explanation.
type UpdatePlanItem struct {
	HostID                  uint     `json:"hostId"`
	HostName                string   `json:"hostName"`
	ContainerName           string   `json:"containerName"`
	ComposeProject          string   `json:"composeProject,omitempty"`
	ComposeService          string   `json:"composeService,omitempty"`
	ImageName               string   `json:"imageName"`
	ImageTag                string   `json:"imageTag"`
	CurrentDigest           string   `json:"currentDigest"`
	TargetDigest            string   `json:"targetDigest,omitempty"`
	UpdateAvailable         bool     `json:"updateAvailable"`
	AutoUpdate              bool     `json:"autoUpdate"`
	LabelEnabled            bool     `json:"labelEnabled"`
	ApprovalRequired        bool     `json:"approvalRequired"`
	InsideMaintenanceWindow bool     `json:"insideMaintenanceWindow"`
	HealthCheckEnabled      bool     `json:"healthCheckEnabled"`
	HealthCheckAvailable    bool     `json:"healthCheckAvailable"`
	RollbackSupported       bool     `json:"rollbackSupported"`
	CredentialStatus        string   `json:"credentialStatus"`
	Decision                string   `json:"decision"`
	Warnings                []string `json:"warnings,omitempty"`
	Error                   string   `json:"error,omitempty"`
}

// SSE event names are defined in sse.go.
