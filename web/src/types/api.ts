// Refit 前后端共享 API 契约（严格对齐 Rust crates/protocol camelCase 序列化格式）

export type AuthMode = "password" | "forward_auth";

export type UpdatePolicy = "auto" | "monitor" | "ignore";

export type ContainerStatus =
  | "up_to_date"
  | "update_available"
  | "updating"
  | "failed"
  | "unknown";

export type HostKind = "local" | "agent";

export type HostStatus = "online" | "offline";

export type JobKind = "detect" | "update" | "rollback" | "self_update";

export type JobStatus =
  | "pending"
  | "running"
  | "succeeded"
  | "rolled_back"
  | "failed";

export type CredentialVerifyStatus = "valid" | "invalid" | "unknown";

export type LogLevel = "debug" | "info" | "warn" | "error";

export interface AuthMeResponse {
  authenticated: boolean;
  authMode: AuthMode;
}

export interface HostSummary {
  id: number;
  name: string;
  kind: HostKind;
  status: HostStatus;
  agentVersion?: string | null;
  latencyMs?: number | null;
  containerCount: number;
  updateAvailableCount: number;
  lastSeenAt?: string | null;
}

export interface OverviewResponse {
  hosts: HostSummary[];
  totalContainers: number;
  updateAvailableCount: number;
  failedCount: number;
  runningJobsCount: number;
  lastDetectAt?: string | null;
}

export interface ContainerSnapshot {
  hostId: number;
  hostName: string;
  name: string;
  image: string;
  tag: string;
  currentDigest: string;
  running: boolean;
  status: ContainerStatus;
  updateAvailable: boolean;
  policy: UpdatePolicy;
  composeProject?: string | null;
  composeService?: string | null;
  lastCheckedAt?: string | null;
}

export interface JobStepLog {
  at: string;
  stage: string;
  level: LogLevel;
  message: string;
}

export interface JobRecord {
  id: string;
  hostId: number;
  hostName: string;
  containerName?: string | null;
  kind: JobKind;
  status: JobStatus;
  fromDigest?: string | null;
  toDigest?: string | null;
  summary: string;
  steps: JobStepLog[];
  startedAt: string;
  finishedAt?: string | null;
}

export interface RegistryCredentialView {
  id: number;
  scope: string;
  username: string;
  updatedAt: string;
}

export interface MaintenanceWindow {
  /** 0 = 周日 .. 6 = 周六 */
  days: number[];
  /** HH:MM，支持跨午夜（例如 23:00 -> 05:00） */
  start: string;
  /** HH:MM */
  end: string;
}

export interface NotificationConfig {
  telegramBotToken?: string | null;
  telegramChatId?: string | null;
  barkUrl?: string | null;
  webhookUrl?: string | null;
  /** 仅 PUT /api/settings 写入时可选提交，留空表示保持原有密钥不变 */
  webhookSecret?: string | null;
  webhookSecretConfigured: boolean;
  enabled: boolean;
}

export interface SettingsPayload {
  scheduleCron?: string | null;
  pollIntervalSecs: number;
  healthCheckEnabled: boolean;
  healthTimeoutSecs: number;
  cleanupOldImages: boolean;
  maintenanceWindows: MaintenanceWindow[];
  notifications: NotificationConfig;
}

// ---------- REST 响应与请求体 ----------

export interface HostsResponse {
  hosts: HostSummary[];
}

export interface CreateHostResponse {
  host: HostSummary;
  token: string;
  composeSnippet: string;
}

export interface ContainersResponse {
  containers: ContainerSnapshot[];
}

export interface JobIdResponse {
  jobId: string;
}

export interface JobIdsResponse {
  jobIds: string[];
}

export interface JobsResponse {
  jobs: JobRecord[];
  total: number;
}

export interface JobDetailResponse {
  job: JobRecord;
}

export interface RegistriesResponse {
  registries: RegistryCredentialView[];
}

export interface UpsertRegistryPayload {
  scope: string;
  username: string;
  password: string;
}

export interface VerifyRegistryPayload {
  id?: number;
  scope: string;
  username: string;
  password?: string;
}

export interface VerifyRegistryResponse {
  status: CredentialVerifyStatus;
  message: string;
}

export interface ImportDockerResponse {
  imported: number;
}

// ---------- WebSocket /api/ws 推送事件 ----------

export type WsEvent =
  | {
      type: "hostStateChanged";
      hostId: number;
      status: HostStatus;
      agentVersion?: string | null;
      latencyMs?: number | null;
    }
  | {
      type: "containersUpdated";
      hostId: number;
    }
  | {
      type: "jobUpdated";
      job: JobRecord;
    }
  | {
      type: "jobLogAppended";
      jobId: string;
      step: JobStepLog;
    };
