import type {
  AuthMeResponse,
  ContainersResponse,
  CreateHostResponse,
  HostsResponse,
  ImportDockerResponse,
  JobDetailResponse,
  JobIdResponse,
  JobIdsResponse,
  JobsResponse,
  OverviewResponse,
  RegistriesResponse,
  SettingsPayload,
  UpdatePolicy,
  UpsertRegistryPayload,
  VerifyRegistryPayload,
  VerifyRegistryResponse,
} from "@/types/api";

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
  }
}

type UnauthorizedListener = () => void;
const unauthorizedListeners = new Set<UnauthorizedListener>();

export function onUnauthorized(listener: UnauthorizedListener): () => void {
  unauthorizedListeners.add(listener);
  return () => {
    unauthorizedListeners.delete(listener);
  };
}

function notifyUnauthorized() {
  for (const fn of unauthorizedListeners) {
    fn();
  }
}

interface RequestOptions extends RequestInit {
  /** 跳过全局 401 自动退登广播（用于 /api/auth/me 或登录口令校验） */
  skipAuthEvent?: boolean;
}

async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const { skipAuthEvent, headers, body, ...rest } = options;

  const finalHeaders = new Headers(headers);
  if (body !== undefined && !finalHeaders.has("Content-Type")) {
    finalHeaders.set("Content-Type", "application/json");
  }

  let res: Response;
  try {
    res = await fetch(path, {
      credentials: "same-origin",
      headers: finalHeaders,
      body,
      ...rest,
    });
  } catch {
    throw new ApiError(0, "无法连接到 Refit 服务，请检查网络或服务状态");
  }

  if (res.status === 401 && !skipAuthEvent) {
    notifyUnauthorized();
  }

  if (!res.ok) {
    let message = `请求失败 (${res.status})`;
    const contentType = res.headers.get("content-type") ?? "";
    try {
      if (contentType.includes("application/json")) {
        const data = (await res.json()) as { error?: string; message?: string };
        message = data.error || data.message || message;
      } else {
        const text = (await res.text()).trim();
        if (text) message = text;
      }
    } catch {
      // 忽略解析异常，回退默认错误文案
    }
    throw new ApiError(res.status, message);
  }

  if (res.status === 204) {
    return undefined as T;
  }

  const text = await res.text();
  if (!text) {
    return undefined as T;
  }
  return JSON.parse(text) as T;
}

export const api = {
  // 认证
  getAuthMe: () => request<AuthMeResponse>("/api/auth/me", { skipAuthEvent: true }),

  login: (password: string) =>
    request<AuthMeResponse | void>("/api/auth/login", {
      method: "POST",
      body: JSON.stringify({ password }),
      skipAuthEvent: true,
    }),

  logout: () =>
    request<void>("/api/auth/logout", {
      method: "POST",
      skipAuthEvent: true,
    }),

  changePassword: (currentPassword: string, newPassword: string) =>
    request<void>("/api/auth/password", {
      method: "PUT",
      body: JSON.stringify({ currentPassword, newPassword }),
    }),

  // 总览
  getOverview: () => request<OverviewResponse>("/api/overview"),

  // 节点
  getHosts: () => request<HostsResponse>("/api/hosts"),

  createHost: (name: string) =>
    request<CreateHostResponse>("/api/hosts", {
      method: "POST",
      body: JSON.stringify({ name }),
    }),

  renameHost: (id: number, name: string) =>
    request<void>(`/api/hosts/${id}`, {
      method: "PATCH",
      body: JSON.stringify({ name }),
    }),

  deleteHost: (id: number) =>
    request<void>(`/api/hosts/${id}`, {
      method: "DELETE",
    }),

  selfUpdateHost: (id: number, targetImage?: string) =>
    request<JobIdResponse>(`/api/hosts/${id}/self-update`, {
      method: "POST",
      body: JSON.stringify(targetImage?.trim() ? { targetImage: targetImage.trim() } : {}),
    }),

  // 容器
  getContainers: (hostId?: number | null) => {
    const qs = hostId != null ? `?hostId=${encodeURIComponent(String(hostId))}` : "";
    return request<ContainersResponse>(`/api/containers${qs}`);
  },

  detectContainers: (hostId?: number) =>
    request<JobIdResponse>("/api/containers/detect", {
      method: "POST",
      body: JSON.stringify(hostId != null ? { hostId } : {}),
    }),

  setContainerPolicy: (hostId: number, name: string, policy: UpdatePolicy) =>
    request<void>(`/api/hosts/${hostId}/containers/${encodeURIComponent(name)}/policy`, {
      method: "PUT",
      body: JSON.stringify({ policy }),
    }),

  updateContainer: (hostId: number, name: string) =>
    request<JobIdResponse>(
      `/api/hosts/${hostId}/containers/${encodeURIComponent(name)}/update`,
      { method: "POST" },
    ),

  updateStack: (hostId: number, project: string) =>
    request<JobIdsResponse>(
      `/api/hosts/${hostId}/stacks/${encodeURIComponent(project)}/update`,
      { method: "POST" },
    ),

  // 任务
  getJobs: (params?: { hostId?: number; limit?: number; offset?: number }) => {
    const search = new URLSearchParams();
    if (params?.hostId != null) search.set("hostId", String(params.hostId));
    if (params?.limit != null) search.set("limit", String(params.limit));
    if (params?.offset != null) search.set("offset", String(params.offset));
    const qs = search.toString();
    return request<JobsResponse>(`/api/jobs${qs ? `?${qs}` : ""}`);
  },

  getJob: (id: string) => request<JobDetailResponse>(`/api/jobs/${encodeURIComponent(id)}`),

  // 私有仓库凭据
  getRegistries: () => request<RegistriesResponse>("/api/registries"),

  saveRegistry: (payload: UpsertRegistryPayload) =>
    request<void>("/api/registries", {
      method: "PUT",
      body: JSON.stringify(payload),
    }),

  verifyRegistry: (payload: VerifyRegistryPayload) =>
    request<VerifyRegistryResponse>("/api/registries/verify", {
      method: "POST",
      body: JSON.stringify(payload),
    }),

  importDockerRegistries: () =>
    request<ImportDockerResponse>("/api/registries/import-docker", {
      method: "POST",
    }),

  deleteRegistry: (id: number) =>
    request<void>(`/api/registries/${id}`, {
      method: "DELETE",
    }),

  // 设置
  getSettings: () => request<SettingsPayload>("/api/settings"),

  saveSettings: (payload: SettingsPayload) =>
    request<SettingsPayload>("/api/settings", {
      method: "PUT",
      body: JSON.stringify(payload),
    }),

  testNotifications: (channel?: string) =>
    request<{ ok: boolean; message: string }>("/api/settings/notifications/test", {
      method: "POST",
      body: JSON.stringify(channel ? { channel } : {}),
    }),
};
