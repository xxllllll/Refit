// useSSE subscribes to the server's /api/events stream and invokes onEvent for
// each message. It auto-reconnects with a short backoff when the connection
// drops (e.g. server restart). The hook is intentionally tiny — coarse-grained
// events just tell the UI when to refetch (design §5).
import { useEffect, useRef } from "react";
import type { SSEvent } from "./api";

export function useSSE(onEvent: (evt: SSEvent) => void, enabled: boolean) {
  const cb = useRef(onEvent);
  cb.current = onEvent;

  useEffect(() => {
    if (!enabled) return;
    let es: EventSource | null = null;
    let closed = false;
    let retry: ReturnType<typeof setTimeout> | undefined;

    const connect = () => {
      es = new EventSource("/api/events", { withCredentials: true });
      es.onmessage = (e) => {
        try {
          cb.current(JSON.parse(e.data) as SSEvent);
        } catch {
          // ignore non-JSON keepalive comments
        }
      };
      es.onerror = () => {
        es?.close();
        if (!closed) retry = setTimeout(connect, 3000);
      };
    };
    connect();

    return () => {
      closed = true;
      if (retry) clearTimeout(retry);
      es?.close();
    };
  }, [enabled]);
}
