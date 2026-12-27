use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Container update automation policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    Auto,
    #[default]
    Monitor,
    Ignore,
}

impl UpdatePolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Monitor => "monitor",
            Self::Ignore => "ignore",
        }
    }
}

impl fmt::Display for UpdatePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for UpdatePolicy {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(Self::Auto),
            "monitor" => Ok(Self::Monitor),
            "ignore" => Ok(Self::Ignore),
            other => Err(format!("invalid update policy: {other}")),
        }
    }
}

/// Effective lifecycle/update status of a managed container.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ContainerStatus {
    UpToDate,
    UpdateAvailable,
    Updating,
    Failed,
    #[default]
    Unknown,
}

impl ContainerStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UpToDate => "up_to_date",
            Self::UpdateAvailable => "update_available",
            Self::Updating => "updating",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for ContainerStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ContainerStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "up_to_date" => Ok(Self::UpToDate),
            "update_available" => Ok(Self::UpdateAvailable),
            "updating" => Ok(Self::Updating),
            "failed" => Ok(Self::Failed),
            "unknown" => Ok(Self::Unknown),
            other => Err(format!("invalid container status: {other}")),
        }
    }
}

/// Host connection kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HostKind {
    Local,
    Agent,
}

impl HostKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Agent => "agent",
        }
    }
}

impl fmt::Display for HostKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HostKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "local" => Ok(Self::Local),
            "agent" => Ok(Self::Agent),
            other => Err(format!("invalid host kind: {other}")),
        }
    }
}

/// Online connectivity status of a managed host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HostStatus {
    Online,
    #[default]
    Offline,
}

impl HostStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
        }
    }
}

impl fmt::Display for HostStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HostStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "online" => Ok(Self::Online),
            "offline" => Ok(Self::Offline),
            other => Err(format!("invalid host status: {other}")),
        }
    }
}

/// Category of background/triggered job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Detect,
    Update,
    Rollback,
    SelfUpdate,
}

impl JobKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Detect => "detect",
            Self::Update => "update",
            Self::Rollback => "rollback",
            Self::SelfUpdate => "self_update",
        }
    }
}

impl fmt::Display for JobKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "detect" => Ok(Self::Detect),
            "update" => Ok(Self::Update),
            "rollback" => Ok(Self::Rollback),
            "self_update" => Ok(Self::SelfUpdate),
            other => Err(format!("invalid job kind: {other}")),
        }
    }
}

/// Execution state of a job.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    #[default]
    Pending,
    Running,
    Succeeded,
    RolledBack,
    Failed,
}

impl JobStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::RolledBack => "rolled_back",
            Self::Failed => "failed",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::RolledBack | Self::Failed)
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "rolled_back" => Ok(Self::RolledBack),
            "failed" => Ok(Self::Failed),
            other => Err(format!("invalid job status: {other}")),
        }
    }
}

/// Server authentication mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    Password,
    ForwardAuth,
}

impl AuthMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::ForwardAuth => "forward_auth",
        }
    }
}

impl fmt::Display for AuthMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AuthMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "password" => Ok(Self::Password),
            "forward_auth" => Ok(Self::ForwardAuth),
            other => Err(format!("invalid auth mode: {other}")),
        }
    }
}

/// Online verification outcome for registry credentials.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CredentialVerifyStatus {
    Valid,
    Invalid,
    #[default]
    Unknown,
}

impl CredentialVerifyStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for CredentialVerifyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Log severity level for structured job steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    #[default]
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Host node summary shown in overview and host management views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HostSummary {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub kind: HostKind,
    pub status: HostStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub latency_ms: Option<u64>,
    #[ts(type = "number")]
    pub container_count: u64,
    #[ts(type = "number")]
    pub update_available_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_seen_at: Option<DateTime<Utc>>,
}

/// Container inventory and update state snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContainerSnapshot {
    #[ts(type = "number")]
    pub host_id: i64,
    pub host_name: String,
    pub name: String,
    pub image: String,
    pub tag: String,
    pub current_digest: String,
    pub running: bool,
    pub status: ContainerStatus,
    pub update_available: bool,
    pub policy: UpdatePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compose_project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compose_service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_checked_at: Option<DateTime<Utc>>,
}

/// Structured step log entry emitted during job execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct JobStepLog {
    pub at: DateTime<Utc>,
    pub stage: String,
    pub level: LogLevel,
    pub message: String,
}

impl JobStepLog {
    pub fn new(stage: impl Into<String>, level: LogLevel, message: impl Into<String>) -> Self {
        Self {
            at: Utc::now(),
            stage: stage.into(),
            level,
            message: message.into(),
        }
    }

    pub fn info(stage: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(stage, LogLevel::Info, message)
    }

    pub fn warn(stage: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(stage, LogLevel::Warn, message)
    }

    pub fn error(stage: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(stage, LogLevel::Error, message)
    }
}

/// Persistent execution record for detect/update/rollback/self-update jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct JobRecord {
    pub id: String,
    #[ts(type = "number")]
    pub host_id: i64,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub container_name: Option<String>,
    pub kind: JobKind,
    pub status: JobStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to_digest: Option<String>,
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<JobStepLog>,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub finished_at: Option<DateTime<Utc>>,
}

/// Public view of a stored private registry credential (never includes password).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RegistryCredentialView {
    #[ts(type = "number")]
    pub id: i64,
    pub scope: String,
    pub username: String,
    pub updated_at: DateTime<Utc>,
}

/// Weekly maintenance window in local timezone.
///
/// - `days`: weekday numbers `0 = Sun .. 6 = Sat`
/// - `start` / `end`: 24-hour `"HH:MM"` strings; when `start > end` the window
///   crosses midnight into the next day (e.g. `23:00` to `03:00`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceWindow {
    pub days: Vec<u8>,
    pub start: String,
    pub end: String,
}

impl MaintenanceWindow {
    /// Parse an `"HH:MM"` string into minutes since midnight (`0..1440`).
    pub fn parse_hhmm(value: &str) -> Result<u16, String> {
        let Some((h, m)) = value.split_once(':') else {
            return Err(format!("invalid HH:MM time: {value}"));
        };
        if h.len() != 2 || m.len() != 2 {
            return Err(format!("time must use 2-digit HH:MM format: {value}"));
        }
        let hour: u16 = h
            .parse()
            .map_err(|_| format!("invalid hour in time: {value}"))?;
        let minute: u16 = m
            .parse()
            .map_err(|_| format!("invalid minute in time: {value}"))?;
        if hour > 23 || minute > 59 {
            return Err(format!("time out of range 00:00..=23:59: {value}"));
        }
        Ok(hour * 60 + minute)
    }

    /// Validate weekday numbers and `"HH:MM"` boundaries.
    pub fn validate(&self) -> Result<(), String> {
        if self.days.is_empty() {
            return Err("maintenance window must specify at least one weekday".into());
        }
        for &day in &self.days {
            if day > 6 {
                return Err(format!("weekday out of range 0..=6: {day}"));
            }
        }
        let start_min = Self::parse_hhmm(&self.start)?;
        let end_min = Self::parse_hhmm(&self.end)?;
        if start_min == end_min {
            return Err("maintenance window start and end cannot be equal".into());
        }
        Ok(())
    }
}

/// Notification channel settings.
///
/// `webhook_secret` is write-only on `PUT /api/settings`; `GET /api/settings`
/// always leaves it `None` and sets `webhook_secret_configured` accordingly.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NotificationConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub telegram_bot_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub telegram_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bark_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub webhook_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub webhook_secret: Option<String>,
    #[serde(default)]
    pub webhook_secret_configured: bool,
    #[serde(default)]
    pub enabled: bool,
}

impl fmt::Debug for NotificationConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NotificationConfig")
            .field(
                "telegram_bot_token",
                &self.telegram_bot_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("telegram_chat_id", &self.telegram_chat_id)
            .field("bark_url", &self.bark_url.as_ref().map(|_| "[REDACTED]"))
            .field("webhook_url", &self.webhook_url)
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("webhook_secret_configured", &self.webhook_secret_configured)
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// Control plane scheduler, update, maintenance window, and notification settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub schedule_cron: Option<String>,
    #[ts(type = "number")]
    pub poll_interval_secs: u64,
    pub health_check_enabled: bool,
    #[ts(type = "number")]
    pub health_timeout_secs: u64,
    pub cleanup_old_images: bool,
    #[serde(default)]
    pub maintenance_windows: Vec<MaintenanceWindow>,
    #[serde(default)]
    pub notifications: NotificationConfig,
}

impl Default for SettingsPayload {
    fn default() -> Self {
        Self {
            schedule_cron: None,
            poll_interval_secs: 300,
            health_check_enabled: true,
            health_timeout_secs: 60,
            cleanup_old_images: true,
            maintenance_windows: Vec::new(),
            notifications: NotificationConfig::default(),
        }
    }
}

/// Top-level workbench overview summary (`GET /api/overview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OverviewResponse {
    pub hosts: Vec<HostSummary>,
    #[ts(type = "number")]
    pub total_containers: u64,
    #[ts(type = "number")]
    pub update_available_count: u64,
    #[ts(type = "number")]
    pub failed_count: u64,
    #[ts(type = "number")]
    pub running_jobs_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_detect_at: Option<DateTime<Utc>>,
}
