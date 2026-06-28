// Typed client for the DockerDog control-plane API. All requests are
// same-origin and rely on the httpOnly session cookie for auth, so we always
// send credentials. A 401 surfaces as ApiError so the UI can redirect to login.

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

async function req<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(path, {
    method,
    credentials: "same-origin",
    headers: body ? { "Content-Type": "application/json" } : undefined,
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) {
    let msg = res.statusText;
    try {
      const data = await res.json();
      if (data?.error) msg = data.error;
    } catch {
      // non-JSON error body; keep statusText
    }
    throw new ApiError(res.status, msg);
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  return text ? (JSON.parse(text) as T) : (undefined as T);
}

/** withHost appends ?hostId=<id> to a path when a non-local host is selected.
 *  The local host (id 1) is the backend default, so we omit the param then to
 *  keep URLs clean. */
function withHost(path: string, hostId?: number): string {
  if (!hostId || hostId === LOCAL_HOST_ID) return path;
  return withExplicitHost(path, hostId);
}

function withExplicitHost(path: string, hostId?: number): string {
  if (hostId === undefined) return path;
  const sep = path.includes("?") ? "&" : "?";
  return `${path}${sep}hostId=${hostId}`;
}

export const LOCAL_HOST_ID = 1;

/** Sentinel host id for the "all hosts" aggregate view. The backend treats an
 *  explicit hostId=0 query param as "every connected host". */
export const ALL_HOSTS_ID = 0;

// ---- Roles (RBAC) ----

export type Role = "admin" | "operator" | "viewer";

/** Role rank for client-side gating; mirrors the backend ordering. Higher rank
 *  means more privilege. Use roleAtLeast() rather than comparing strings. */
const ROLE_RANK: Record<Role, number> = { viewer: 0, operator: 1, admin: 2 };

export function roleAtLeast(role: Role | undefined, min: Role): boolean {
  if (!role) return false;
  return ROLE_RANK[role] >= ROLE_RANK[min];
}

// ---- Types (mirror the Go DTOs) ----

export interface Container {
  hostId: number;
  hostName: string;
  name: string;
  imageName: string;
  imageTag: string;
  currentDigest: string;
  running: boolean;
  updateAvailable: boolean;
  status: "up_to_date" | "update_available" | "updating" | "failed" | "unknown";
  autoUpdate: boolean;
  labelEnabled: boolean;
  prefSet: boolean;
  lastCheckedAt: string;
  /** Docker Compose project/service the container belongs to. Empty for
   *  containers not started by Compose (plain `docker run`). Used to group rows
   *  by stack. */
  composeProject?: string;
  composeService?: string;
}

export interface DetectionRun {
  ID: number;
  StartedAt: string;
  FinishedAt: string;
  Checked: number;
  Found: number;
}

export interface ContainersResponse {
  containers: Container[];
  hostId: number;
  lastDetection?: DetectionRun;
  snapshotAt?: string;
  refreshing: boolean;
  stale: boolean;
  hostErrors?: Record<string, string>;
}

export interface DetectSummary {
  checked: number;
  found: number;
  autoUpdated: number;
  startedAt: string;
  finishedAt: string;
}

export interface UpdateResult {
  name: string;
  result: "success" | "failed" | "skipped" | "rolled_back";
  fromDigest?: string;
  toDigest?: string;
  message?: string;
}

export type UpdatePlanDecision =
  | "no_update"
  | "manual_available"
  | "auto_update_now"
  | "pending_approval"
  | "deferred_window"
  | "detect_failed";

export type CredentialStatus = "configured" | "not_configured" | "unknown";

export interface UpdatePlanItem {
  hostId: number;
  hostName: string;
  containerName: string;
  composeProject?: string;
  composeService?: string;
  imageName: string;
  imageTag: string;
  currentDigest: string;
  targetDigest?: string;
  updateAvailable: boolean;
  autoUpdate: boolean;
  labelEnabled: boolean;
  approvalRequired: boolean;
  insideMaintenanceWindow: boolean;
  healthCheckEnabled: boolean;
  healthCheckAvailable: boolean;
  rollbackSupported: boolean;
  credentialStatus: CredentialStatus;
  decision: UpdatePlanDecision;
  warnings?: string[];
  error?: string;
}

export interface UpdatePlanSummary {
  total: number;
  updates: number;
  autoUpdateNow: number;
  pendingApproval: number;
  deferredWindow: number;
  detectFailed: number;
}

export interface UpdatePlanResponse {
  items: UpdatePlanItem[];
  summary: UpdatePlanSummary;
  generatedAt: string;
}

export interface UpdateEvent {
  ID: number;
  HostID: number;
  ContainerName: string;
  ImageName: string;
  FromDigest: string;
  ToDigest: string;
  Result: string;
  Trigger: string;
  Message: string;
  CreatedAt: string;
}

export interface HistoryResponse {
  events: UpdateEvent[];
  total: number;
  page: number;
  pageSize: number;
}

export interface AuditEvent {
  ID: number;
  ActorID: number;
  ActorName: string;
  Action: string;
  Resource: string;
  ResourceID: string;
  Summary: string;
  Metadata: string;
  CreatedAt: string;
}

export interface AuditResponse {
  events: AuditEvent[];
  total: number;
  page: number;
  pageSize: number;
}

export interface MaintenanceWindow {
  days: number[]; // 0=Sun … 6=Sat
  start: string; // "HH:MM"
  end: string; // "HH:MM"
}

export interface Settings {
  scheduleSpec: string;
  pollInterval: number;
  notificationUrls: string[];
  notifyEmoji: boolean;
  notifyLang: string;
  // policy
  approvalRequired: boolean;
  healthCheck: boolean;
  healthTimeout: number;
  maintenanceWindows: MaintenanceWindow[];
}

export interface User {
  id: number;
  username: string;
  role: Role;
}

// ---- Hosts ----

export interface Host {
  id: number;
  name: string;
  kind: "local" | "agent";
  status: string;
  address: string;
  agentVersion: string;
  lastSeenAt: string;
  connected: boolean;
  compatibility?: "local" | "online_compatible" | "online_upgrade_required" | "auth_failed" | "offline" | "protocol_unsupported";
  controlProtocol?: number;
  workerProtocol?: number;
  capabilities?: string[];
  selfUpdate?: {
    supported: boolean;
    containerName?: string;
    image?: string;
  };
  probeError?: string;
}

// ---- Approvals ----

export interface Approval {
  ID: number;
  HostID: number;
  ContainerName: string;
  ImageName: string;
  FromDigest: string;
  ToDigest: string;
  Status: string;
  CreatedAt: string;
}

// ---- Notify templates ----

export interface NotifyTemplate {
  event: string;
  default: string;
  body: string;
  enabled: boolean;
  hasOverride: boolean;
}

// ---- Registry credentials ----

export interface Credential {
  id: number;
  registry: string;
  username: string;
}

/** Tri-state result of probing a registry login. "valid" = the registry
 *  accepted the credential; "invalid" = it was rejected (401/403); "unknown" =
 *  we could not reach or interpret the registry (a save is still allowed). */
export interface CredentialVerifyResult {
  status: "valid" | "invalid" | "unknown";
  message: string;
}

// ---- Endpoints ----

export const api = {
  login: (username: string, password: string) =>
    req<{ username: string; role: Role }>("POST", "/api/auth/login", { username, password }),
  logout: () => req<void>("POST", "/api/auth/logout"),
  me: () => req<User>("GET", "/api/auth/me"),

  // Containers (host-scoped). hostId === ALL_HOSTS_ID (0) aggregates across all
  // connected hosts; the backend reads the explicit hostId=0 query param.
  containers: (hostId?: number) =>
    req<ContainersResponse>(
      "GET",
      hostId === ALL_HOSTS_ID ? "/api/containers?hostId=0" : withHost("/api/containers", hostId),
    ),
  refreshContainers: (hostId?: number) =>
    req<{ hostId: number; refreshing: boolean; started: boolean }>(
      "POST",
      hostId === ALL_HOSTS_ID ? "/api/containers/refresh?hostId=0" : withHost("/api/containers/refresh", hostId),
    ),
  detect: (hostId?: number) => req<DetectSummary>("POST", withExplicitHost("/api/detect", hostId)),
  updateContainer: (name: string, hostId?: number) =>
    req<UpdateResult>(
      "POST",
      withHost(`/api/containers/${encodeURIComponent(name)}/update`, hostId),
    ),
  updateAll: (hostId?: number) =>
    req<{ results: UpdateResult[] }>(
      "POST",
      hostId === ALL_HOSTS_ID
        ? "/api/containers/update-all?hostId=0"
        : withHost("/api/containers/update-all", hostId),
    ),
  // Update a specific set of containers on one host (the "update stack" action
  // for a Compose project). Always single-host: a stack is keyed by (host,
  // project), so hostId is the concrete host, never the ALL_HOSTS sentinel.
  updateStack: (names: string[], hostId?: number) =>
    req<{ results: UpdateResult[] }>(
      "POST",
      withHost("/api/containers/update-stack", hostId),
      { names },
    ),
  setAutoUpdate: (name: string, autoUpdate: boolean, hostId?: number) =>
    req<{ name: string; autoUpdate: boolean }>(
      "PUT",
      withHost(`/api/containers/${encodeURIComponent(name)}/auto-update`, hostId),
      { autoUpdate },
    ),
  updatePlan: (hostId?: number, names?: string[]) =>
    req<UpdatePlanResponse>(
      "POST",
      hostId === ALL_HOSTS_ID
        ? "/api/update-plan?hostId=0"
        : withHost("/api/update-plan", hostId),
      { names: names ?? [] },
    ),

  history: (page: number, hostId?: number) =>
    req<HistoryResponse>("GET", withHost(`/api/history?page=${page}`, hostId)),
  audit: (page: number) => req<AuditResponse>("GET", `/api/audit?page=${page}`),

  getSettings: () => req<Settings>("GET", "/api/settings"),
  putSettings: (s: Settings) => req<{ status: string }>("PUT", "/api/settings", s),
  testNotification: (notificationUrls: string[]) =>
    req<{ status: string }>("POST", "/api/settings/notifications/test", { notificationUrls }),
  changePassword: (current: string, next: string) =>
    req<{ status: string }>("PUT", "/api/account/password", { current, new: next }),

  // Hosts.
  hosts: () => req<{ hosts: Host[] }>("GET", "/api/hosts"),
  createHost: (name: string, address: string, token: string) =>
    req<{ id: number; name: string; address: string; agentVersion: string }>(
      "POST",
      "/api/hosts",
      { name, address, token },
    ),
  // Rename (and, for agent hosts, optionally re-point) a host. Blank address/
  // token are left unchanged server-side, so a rename can send just the name.
  updateHost: (id: number, name: string, address?: string, token?: string) =>
    req<{ id: number; name: string; address?: string }>("PATCH", `/api/hosts/${id}`, {
      name,
      address: address ?? "",
      token: token ?? "",
    }),
  agentSelfUpdate: (id: number, targetImage?: string, containerName?: string) =>
    req<{ accepted: boolean; operationId?: string; state: string; message?: string }>(
      "POST",
      `/api/hosts/${id}/agent-update`,
      { targetImage: targetImage ?? "", containerName: containerName ?? "" },
    ),
  deleteHost: (id: number) => req<{ status: string }>("DELETE", `/api/hosts/${id}`),

  // Approvals.
  approvals: (hostId?: number) =>
    req<{ approvals: Approval[] }>("GET", withHost("/api/approvals", hostId)),
  approve: (id: number) => req<UpdateResult>("POST", `/api/approvals/${id}/approve`),
  reject: (id: number) => req<{ status: string }>("POST", `/api/approvals/${id}/reject`),

  // Notify templates.
  templates: () => req<{ templates: NotifyTemplate[] }>("GET", "/api/templates"),
  saveTemplate: (event: string, body: string, enabled: boolean) =>
    req<{ status: string }>("PUT", `/api/templates/${encodeURIComponent(event)}`, {
      event,
      body,
      enabled,
    }),
  deleteTemplate: (event: string) =>
    req<{ status: string }>("DELETE", `/api/templates/${encodeURIComponent(event)}`),
  previewTemplate: (event: string, body: string) =>
    req<{ preview: string }>("POST", `/api/templates/${encodeURIComponent(event)}/preview`, {
      event,
      body,
    }),

  // Registry credentials.
  credentials: () => req<{ credentials: Credential[] }>("GET", "/api/credentials"),
  saveCredential: (registry: string, username: string, password: string) =>
    req<{ status: string }>("PUT", "/api/credentials", { registry, username, password }),
  verifyCredential: (registry: string, username: string, password: string) =>
    req<CredentialVerifyResult>("POST", "/api/credentials/verify", {
      registry,
      username,
      password,
    }),
  deleteCredential: (id: number) =>
    req<{ status: string }>("DELETE", `/api/credentials/${id}`),
  importDockerCredentials: () =>
    req<{ imported: number }>("POST", "/api/credentials/import-docker"),

  // Users / RBAC.
  users: () => req<{ users: User[] }>("GET", "/api/users"),
  createUser: (username: string, password: string, role: Role) =>
    req<{ status: string }>("POST", "/api/users", { username, password, role }),
  setUserRole: (id: number, role: Role) =>
    req<{ status: string }>("PUT", `/api/users/${id}/role`, { role }),
  deleteUser: (id: number) => req<{ status: string }>("DELETE", `/api/users/${id}`),
};

// ---- SSE ----

export interface SSEvent {
  type: string;
  data?: Record<string, unknown>;
}

/** subscribeEvents opens the SSE stream and invokes onEvent for each message.
 *  Returns a cleanup function that closes the stream. */
export function subscribeEvents(onEvent: (e: SSEvent) => void): () => void {
  const es = new EventSource("/api/events", { withCredentials: true });
  es.onmessage = (m) => {
    try {
      onEvent(JSON.parse(m.data) as SSEvent);
    } catch {
      // ignore malformed event
    }
  };
  return () => es.close();
}
