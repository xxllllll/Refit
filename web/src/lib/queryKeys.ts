export const queryKeys = {
  authMe: ["auth", "me"] as const,
  overview: ["overview"] as const,
  hosts: ["hosts"] as const,
  containers: (hostId?: number | null) =>
    hostId != null ? (["containers", { hostId }] as const) : (["containers"] as const),
  jobs: (params?: { hostId?: number; limit?: number; offset?: number }) =>
    params ? (["jobs", params] as const) : (["jobs"] as const),
  job: (id: string) => ["job", id] as const,
  registries: ["registries"] as const,
  settings: ["settings"] as const,
};
