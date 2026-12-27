import { useEffect, useState } from "react";
import type { QueryClient } from "@tanstack/react-query";
import { queryKeys } from "@/lib/queryKeys";
import type {
  HostsResponse,
  JobDetailResponse,
  JobRecord,
  JobsResponse,
  JobStepLog,
  OverviewResponse,
  WsEvent,
} from "@/types/api";

export type WsConnectionState = "connecting" | "connected" | "reconnecting" | "disconnected";

interface JobsQueryKeyParams {
  hostId?: number;
  limit?: number;
  offset?: number;
}

function buildWsUrl(): string {
  const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${protocol}//${window.location.host}/api/ws`;
}

function appendStepUnique(steps: JobStepLog[], step: JobStepLog): JobStepLog[] {
  const tail = steps[steps.length - 1];
  if (tail && tail.at === step.at && tail.stage === step.stage && tail.message === step.message) {
    return steps;
  }
  return [...steps, step];
}

function extractJobsParams(queryKey: readonly unknown[]): JobsQueryKeyParams | undefined {
  const candidate = queryKey[1];
  if (candidate && typeof candidate === "object") {
    return candidate as JobsQueryKeyParams;
  }
  return undefined;
}

function applyWsEvent(queryClient: QueryClient, event: WsEvent) {
  switch (event.type) {
    case "hostStateChanged": {
      let hostMatched = false;

      queryClient.setQueryData<HostsResponse>(queryKeys.hosts, (prev) => {
        if (!prev) return prev;
        const hosts = prev.hosts.map((host) => {
          if (host.id !== event.hostId) return host;
          hostMatched = true;
          return {
            ...host,
            status: event.status,
            agentVersion: event.agentVersion !== undefined ? event.agentVersion : host.agentVersion,
            latencyMs: event.latencyMs !== undefined ? event.latencyMs : host.latencyMs,
            lastSeenAt: event.status === "online" ? new Date().toISOString() : host.lastSeenAt,
          };
        });
        return { ...prev, hosts };
      });

      queryClient.setQueryData<OverviewResponse>(queryKeys.overview, (prev) => {
        if (!prev) return prev;
        const hosts = prev.hosts.map((host) => {
          if (host.id !== event.hostId) return host;
          hostMatched = true;
          return {
            ...host,
            status: event.status,
            agentVersion: event.agentVersion !== undefined ? event.agentVersion : host.agentVersion,
            latencyMs: event.latencyMs !== undefined ? event.latencyMs : host.latencyMs,
            lastSeenAt: event.status === "online" ? new Date().toISOString() : host.lastSeenAt,
          };
        });
        return { ...prev, hosts };
      });

      if (!hostMatched) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.hosts });
        void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      }
      break;
    }

    case "containersUpdated": {
      void queryClient.invalidateQueries({ queryKey: ["containers"] });
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      void queryClient.invalidateQueries({ queryKey: queryKeys.hosts });
      break;
    }

    case "jobUpdated": {
      const updated: JobRecord = event.job;

      // 更新单任务详情缓存
      queryClient.setQueryData<JobDetailResponse>(queryKeys.job(updated.id), (prev) => ({
        job:
          prev?.job && prev.job.steps.length > updated.steps.length
            ? { ...updated, steps: prev.job.steps }
            : updated,
      }));

      // 按每个缓存条目的 queryKey 参数（hostId / offset / limit）精准更新或前插
      const entries = queryClient.getQueriesData<JobsResponse>({ queryKey: ["jobs"] });
      for (const [key, prev] of entries) {
        if (!prev) continue;
        const params = extractJobsParams(key);
        const hostMatches = params?.hostId == null || params.hostId === updated.hostId;
        const idx = prev.jobs.findIndex((j) => j.id === updated.id);

        if (idx >= 0) {
          const nextJobs = prev.jobs.slice();
          const mergedSteps =
            nextJobs[idx].steps.length > updated.steps.length
              ? nextJobs[idx].steps
              : updated.steps;
          nextJobs[idx] = { ...updated, steps: mergedSteps };
          queryClient.setQueryData<JobsResponse>(key, { ...prev, jobs: nextJobs });
        } else if (hostMatches && (params?.offset ?? 0) === 0) {
          const limit = params?.limit;
          const nextJobs =
            limit && limit > 0
              ? [updated, ...prev.jobs].slice(0, limit)
              : [updated, ...prev.jobs];
          queryClient.setQueryData<JobsResponse>(key, {
            ...prev,
            jobs: nextJobs,
            total: prev.total + 1,
          });
        } else if (hostMatches) {
          // 非首页存在新任务入队时，温和标记失效待翻页同步，避免跨页错位前插
          void queryClient.invalidateQueries({ queryKey: key, exact: true });
        }
      }

      // 任务完成或状态流转时刷新总览与容器/节点状态
      void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
      if (updated.status !== "pending") {
        void queryClient.invalidateQueries({ queryKey: ["containers"] });
      }
      if (updated.kind === "self_update" && updated.status !== "running") {
        void queryClient.invalidateQueries({ queryKey: queryKeys.hosts });
      }
      break;
    }

    case "jobLogAppended": {
      // 增量追加单任务详情日志
      queryClient.setQueryData<JobDetailResponse>(queryKeys.job(event.jobId), (prev) => {
        if (!prev) return prev;
        return {
          job: {
            ...prev.job,
            steps: appendStepUnique(prev.job.steps, event.step),
          },
        };
      });

      // 同步增量追加到已命中的任务列表缓存
      queryClient.setQueriesData<JobsResponse>({ queryKey: ["jobs"] }, (prev) => {
        if (!prev) return prev;
        let touched = false;
        const jobs = prev.jobs.map((job) => {
          if (job.id !== event.jobId) return job;
          touched = true;
          return {
            ...job,
            steps: appendStepUnique(job.steps, event.step),
          };
        });
        return touched ? { ...prev, jobs } : prev;
      });
      break;
    }
  }
}

/**
 * 订阅 /api/ws 实时推送，自动指数退避重连，并在重连成功后补偿同步关键状态。
 */
export function useRealtimeWs(queryClient: QueryClient, enabled: boolean): WsConnectionState {
  const [state, setState] = useState<WsConnectionState>(enabled ? "connecting" : "disconnected");

  useEffect(() => {
    if (!enabled) {
      setState("disconnected");
      return;
    }

    let disposed = false;
    let socket: WebSocket | null = null;
    let retryTimer: number | null = null;
    let attempt = 0;
    let hasConnectedOnce = false;

    const clearTimer = () => {
      if (retryTimer !== null) {
        window.clearTimeout(retryTimer);
        retryTimer = null;
      }
    };

    const connect = () => {
      if (disposed) return;
      clearTimer();
      setState(attempt === 0 ? "connecting" : "reconnecting");

      try {
        socket = new WebSocket(buildWsUrl());
      } catch {
        scheduleReconnect();
        return;
      }

      socket.onopen = () => {
        if (disposed) return;
        const wasReconnect = hasConnectedOnce;
        hasConnectedOnce = true;
        attempt = 0;
        setState("connected");
        if (wasReconnect) {
          void queryClient.invalidateQueries({ queryKey: queryKeys.overview });
          void queryClient.invalidateQueries({ queryKey: ["containers"] });
          void queryClient.invalidateQueries({ queryKey: ["jobs"] });
        }
      };

      socket.onmessage = (ev) => {
        if (disposed || typeof ev.data !== "string") return;
        try {
          const parsed = JSON.parse(ev.data) as WsEvent;
          if (parsed && typeof parsed.type === "string") {
            applyWsEvent(queryClient, parsed);
          }
        } catch {
          // 忽略非预期心跳帧或格式错误消息
        }
      };

      socket.onerror = () => {
        socket?.close();
      };

      socket.onclose = () => {
        if (disposed) return;
        scheduleReconnect();
      };
    };

    const scheduleReconnect = () => {
      if (disposed) return;
      attempt += 1;
      setState("reconnecting");
      const delay = Math.min(15_000, 1000 * Math.pow(1.6, Math.min(attempt - 1, 6)));
      retryTimer = window.setTimeout(connect, delay);
    };

    const handleOnline = () => {
      if (!disposed && socket?.readyState !== WebSocket.OPEN) {
        attempt = 0;
        connect();
      }
    };

    window.addEventListener("online", handleOnline);
    connect();

    return () => {
      disposed = true;
      window.removeEventListener("online", handleOnline);
      clearTimer();
      if (socket) {
        socket.onclose = null;
        socket.onerror = null;
        socket.onmessage = null;
        socket.close();
      }
    };
  }, [enabled, queryClient]);

  return state;
}
