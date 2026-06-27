# Multi-Host (Remote Agents)

DockerDog manages more than the host it runs on. Any other machine running the
same binary in **agent mode** can be registered as a *host* and managed from one
control plane: a single dashboard, one detection schedule, one history.

## Model: push, not poll

The control plane is the only component that initiates connections. Each agent
is a thin HTTP server that exposes the engine over `/agent/v1/*` and does
**nothing on its own** — it never calls home, never schedules, never pulls. The
control plane reaches out to it, authenticated with a shared bearer token.

```
┌─────────────────┐         HTTPS / HTTP + bearer token        ┌──────────────┐
│  control plane  │ ─────────────────────────────────────────▶ │  agent (8091) │
│  (server mode)  │   GET  /agent/v1/list                       │  Docker sock  │
│                 │   POST /agent/v1/detect                     └──────────────┘
│  local engine ◀─┤   POST /agent/v1/update
│  (host id 1)    │   POST /agent/v1/health
└─────────────────┘   POST /agent/v1/rollback
```

This means:

- **No inbound ports on the control plane** from agents. Agents are the listeners.
- The agent's port only needs to be reachable **from the control plane**, not the
  public internet.
- Adding/removing a host is instant and stateless on the agent side — the agent
  keeps no record of which control plane uses it.

## Running an agent

The agent is the *same binary* as the server. Switch modes with
`DOCKERDOG_MODE=agent`:

```bash
DOCKERDOG_MODE=agent \
  DOCKERDOG_AGENT_TOKEN="a-long-random-shared-secret" \
  DOCKERDOG_ADDR=":8091" \
  DOCKER_HOST="unix:///var/run/docker.sock" \
  dockerdog
```

| Variable | Required | Notes |
|---|---|---|
| `DOCKERDOG_MODE` | yes | Must be `agent`. |
| `DOCKERDOG_AGENT_TOKEN` | yes | Shared bearer token. The control plane must present the same value. The agent refuses to start without it. |
| `DOCKERDOG_ADDR` | no | Listen address, default `:8080`. Use a distinct port if co-located with a server. |

The agent has **no database, no auth users, no UI** — it is purely the engine
behind a token-guarded HTTP API.

### Agent as a container

```yaml
services:
  dockerdog-agent:
    image: dockerdog:latest
    command: []                       # same image, mode set via env
    environment:
      DOCKERDOG_MODE: agent
      DOCKERDOG_AGENT_TOKEN: "a-long-random-shared-secret"
      DOCKERDOG_ADDR: ":8091"
    ports:
      - "8091:8091"                    # reachable from the control plane
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
    restart: unless-stopped
```

## Registering a host

In the UI, go to **Hosts → Add host** (admin only). Provide:

- **Name** — a label, e.g. `edge-node-1`.
- **Agent address** — the agent's base URL as seen *from the control plane*,
  e.g. `http://10.0.0.5:8091`.
- **Shared token** — the agent's `DOCKERDOG_AGENT_TOKEN`.

On submit the control plane **probes the agent immediately** (`/agent/v1/ping`).
If the address is wrong or the token mismatches, registration fails fast with
`cannot reach agent` and nothing is stored. On success the host appears in the
list and its containers become visible.

## Using hosts

- **Containers page** has a host selector. Switching it scopes the list,
  detection, and updates to that host. The local engine is always host `1`.
- **Detection** runs across *all* hosts on schedule; the summary aggregates
  every host's checked/found counts.
- **History** records which host each event happened on.
- **Auto-update**, **approval**, **health-check rollback** and **maintenance
  windows** all apply per host using the same global policy.

## Removing a host

**Hosts → delete** (admin only). The remote worker is disconnected and the host
record removed. The local host (id 1) cannot be deleted. The agent process keeps
running, untouched — removal is purely a control-plane operation.

## Security notes

- The token is the only credential. Use a long random value and rotate it by
  restarting the agent with a new token and re-registering the host.
- Prefer a private network/VPN between control plane and agents. If you must
  traverse untrusted networks, terminate TLS in front of the agent (reverse
  proxy) and register the `https://` address.
- The token is stored as-is in the control plane database. Treat the
  control-plane DB as sensitive.

See also: [Advanced policies](./policies.md) · [RBAC](./rbac.md)
