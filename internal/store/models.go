// Package store is DockerDog's persistence layer: GORM models over SQLite plus
// the repository methods the rest of the control plane uses.
//
// Schema evolution:
//   - P1 (MVP): users, sessions, settings, container_prefs, containers_cache,
//     update_events, detection_runs — single (implicit) host.
//   - P2 (multi-host): a hosts table is introduced; container-scoped tables gain
//     a HostID dimension. The local Docker host is seeded as host id 1.
//   - P3 (notify templates): notify_templates table.
//   - P4 (advanced policies): users gain a Role; pending_approvals,
//     registry_credentials tables; maintenance/approval/health settings live in
//     the settings KV.
//
// Cache tables (containers_cache, detection_runs) are derivable/recomputable;
// the rest is durable state.
package store

import "time"

// ---- Users / sessions ----

// Role values for User.Role (P4 RBAC).
const (
	RoleAdmin    = "admin"    // full control: hosts, updates, settings, users
	RoleOperator = "operator" // can trigger updates/approvals, not manage users/hosts
	RoleViewer   = "viewer"   // read-only
)

// User is the control-plane operator. P4 adds Role for RBAC; existing single
// users migrate to admin (handled in migration).
type User struct {
	ID           uint   `gorm:"primaryKey"`
	Username     string `gorm:"uniqueIndex;not null"`
	PasswordHash string `gorm:"not null"`               // bcrypt
	Role         string `gorm:"not null;default:admin"` // admin|operator|viewer
	CreatedAt    time.Time
	UpdatedAt    time.Time
}

// Session is a server-side login session keyed by an opaque token stored in an
// httpOnly cookie. Persisting to DB keeps login state across control-plane
// restarts.
type Session struct {
	Token     string `gorm:"primaryKey"`
	UserID    uint   `gorm:"index;not null"`
	ExpiresAt time.Time
	CreatedAt time.Time
}

// ---- Settings ----

// Setting is a single-row-ish KV store for global config. Using KV (not fixed
// columns) keeps adding a setting from being a migration.
type Setting struct {
	Key       string `gorm:"primaryKey"`
	Value     string `gorm:"not null"`
	UpdatedAt time.Time
}

// Setting keys.
const (
	SettingScheduleSpec     = "schedule_spec"
	SettingPollInterval     = "poll_interval"
	SettingNotificationURLs = "notification_urls"
	SettingNotificationTpl  = "notification_template" // legacy; superseded by notify_templates (P3)
	SettingNotifyEmoji      = "notify_emoji"
	SettingNotifyLang       = "notify_lang"

	// P4 policy settings.
	SettingApprovalRequired   = "approval_required"   // "true"/"false": updates need manual approval
	SettingHealthCheck        = "health_check"        // "true"/"false": post-update health check + rollback
	SettingHealthTimeout      = "health_timeout"      // seconds to wait for health after update
	SettingMaintenanceWindows = "maintenance_windows" // JSON array of windows; empty = always allowed
)

// ---- Hosts (P2) ----

// Host kinds.
const (
	HostKindLocal = "local" // the Docker host the control plane runs on (id 1)
	HostKindAgent = "agent" // a remote host reached via a DockerDog agent
)

// Host status values.
const (
	HostStatusOnline  = "online"
	HostStatusOffline = "offline"
	HostStatusUnknown = "unknown"
)

// Host is one Docker host managed by the control plane. The local host is
// seeded as id 1 (kind=local). For agent hosts (push model) the control plane
// stores the agent's base URL (Address) and the bearer Token it presents when
// calling the agent's /agent/v1 API.
type Host struct {
	ID           uint   `gorm:"primaryKey"`
	Name         string `gorm:"uniqueIndex;not null"`
	Kind         string `gorm:"not null;default:agent"` // local|agent
	Address      string // agent base URL, e.g. "http://10.0.0.5:8080" (agents only)
	Token        string // bearer token the control plane sends to the agent (agents only)
	Status       string `gorm:"not null;default:unknown"`
	AgentVersion string
	LastSeenAt   time.Time
	CreatedAt    time.Time
	UpdatedAt    time.Time
}

// ---- Container-scoped tables (host-aware in P2) ----

// Update event trigger values.
const (
	TriggerManual   = "manual"
	TriggerAuto     = "auto"
	TriggerLabel    = "label"
	TriggerApproval = "approval" // applied after a human approved a pending update
	TriggerRollback = "rollback" // automatic rollback after failed health check
)

// ContainerPref is the per-(host,container) user toggle. Keyed by container NAME
// (stable across recreate) scoped to a host.
type ContainerPref struct {
	HostID     uint   `gorm:"primaryKey"`
	Name       string `gorm:"primaryKey"`
	AutoUpdate bool   `gorm:"not null;default:false"`
	UpdatedAt  time.Time
}

// ContainerCache is the last-known view of a container for fast UI rendering and
// detection bookkeeping. Scoped to a host. Fully recomputable.
type ContainerCache struct {
	HostID          uint   `gorm:"primaryKey"`
	Name            string `gorm:"primaryKey"`
	ImageName       string
	ImageTag        string
	CurrentDigest   string
	Running         bool
	UpdateAvailable bool
	Status          string // up_to_date|update_available|updating|failed|pending_approval
	LabelEnabled    bool
	ComposeProject  string
	ComposeService  string
	LastCheckedAt   time.Time
	UpdatedAt       time.Time
}

// UpdateEvent is the immutable history/audit log of update attempts (host-aware).
type UpdateEvent struct {
	ID            uint   `gorm:"primaryKey"`
	HostID        uint   `gorm:"index"`
	ContainerName string `gorm:"index"`
	ImageName     string
	FromDigest    string
	ToDigest      string
	Result        string // success|failed|skipped|rolled_back
	Trigger       string // manual|auto|label|approval|rollback
	Message       string
	ActorUserID   uint      // who triggered (0 = system/scheduler)
	CreatedAt     time.Time `gorm:"index"`
}

// DetectionRun records each detection pass (host-aware; HostID 0 = all-hosts pass).
type DetectionRun struct {
	ID         uint `gorm:"primaryKey"`
	HostID     uint `gorm:"index"`
	StartedAt  time.Time
	FinishedAt time.Time
	Checked    int
	Found      int
}

// ---- Notify templates (P3) ----

// Notify event kinds a template can target.
const (
	NotifyEventUpdated   = "updated"   // containers were auto-updated
	NotifyEventAvailable = "available" // updates found but not auto-applied
	NotifyEventApproval  = "approval"  // an update is awaiting approval
	NotifyEventRollback  = "rollback"  // an update was rolled back
	NotifyEventTest      = "test"      // test notification
)

// NotifyTemplate is a user-editable Go text/template for one event kind. When no
// row exists for an event, the built-in default template is used. Body is
// rendered against a documented data model (see notify package).
type NotifyTemplate struct {
	Event     string `gorm:"primaryKey"` // one of NotifyEvent*
	Body      string `gorm:"not null"`
	Enabled   bool   `gorm:"not null;default:true"`
	UpdatedAt time.Time
}

// ---- Registry credentials (P4) ----

// RegistryCredential holds a private-registry login. Password is stored
// encrypted at rest (AES-GCM with a key derived from DOCKERDOG_SECRET). Used to
// build the registry auth passed to digest comparison / pulls.
type RegistryCredential struct {
	ID          uint   `gorm:"primaryKey"`
	Registry    string `gorm:"uniqueIndex;not null"` // e.g. "ghcr.io", "docker.io", "registry.example.com"
	Username    string `gorm:"not null"`
	PasswordEnc string `gorm:"not null"` // base64(nonce|ciphertext)
	CreatedAt   time.Time
	UpdatedAt   time.Time
}

// ---- Pending approvals (P4) ----

// Approval status values.
const (
	ApprovalPending  = "pending"
	ApprovalApproved = "approved"
	ApprovalRejected = "rejected"
)

// PendingApproval is an update that detection found but that requires a human
// decision before it is applied (approval policy on). Once approved the
// orchestrator performs the update and records an UpdateEvent.
type PendingApproval struct {
	ID            uint   `gorm:"primaryKey"`
	HostID        uint   `gorm:"index;not null"`
	ContainerName string `gorm:"index;not null"`
	ImageName     string
	FromDigest    string
	ToDigest      string
	Status        string    `gorm:"not null;default:pending"` // pending|approved|rejected
	CreatedAt     time.Time `gorm:"index"`
	DecidedAt     time.Time
	DecidedBy     uint // user id
}

// AuditEvent records successful management actions performed through the
// control plane. It is separate from UpdateEvent: UpdateEvent is container
// runtime history, while AuditEvent is admin/operator control-plane history.
type AuditEvent struct {
	ID         uint `gorm:"primaryKey"`
	ActorID    uint `gorm:"index"`
	ActorName  string
	Action     string `gorm:"index;not null"`
	Resource   string `gorm:"index;not null"`
	ResourceID string
	Summary    string
	Metadata   string
	CreatedAt  time.Time `gorm:"index"`
}

// AllModels is the migration set passed to AutoMigrate.
func AllModels() []any {
	return []any{
		&User{},
		&Session{},
		&Setting{},
		&Host{},
		&ContainerPref{},
		&ContainerCache{},
		&UpdateEvent{},
		&DetectionRun{},
		&NotifyTemplate{},
		&RegistryCredential{},
		&PendingApproval{},
		&AuditEvent{},
	}
}

// LocalHostID is the fixed ID of the local Docker host (seeded on first open).
const LocalHostID uint = 1

// IsValidRole reports whether role is a known RBAC role.
func IsValidRole(role string) bool {
	switch role {
	case RoleAdmin, RoleOperator, RoleViewer:
		return true
	}
	return false
}
