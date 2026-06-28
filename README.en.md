<div align="center">

# 🐕 DockerDog

**A self-hosted control plane for Docker image updates**

Gives the [watchtower](https://github.com/containrrr/watchtower) update engine a modern web UI:
see which containers have new images across one or many hosts, update them on demand or on a
schedule, gate updates behind approvals, roll back on health-check failure, and get notified —
all from one place.

[![Build image](https://github.com/xxllllll/dockerdog/actions/workflows/docker-publish.yml/badge.svg)](https://github.com/xxllllll/dockerdog/actions/workflows/docker-publish.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](./LICENSE)

[中文](./README.md) · English

</div>

---

## What it is

DockerDog is a **control plane**: it wraps watchtower's battle-tested update logic in a single
binary with a web UI. Instead of sprinkling watchtower labels across every host and editing
config blind, you see the update status of all your containers on one dashboard and decide when
and how they update.

- 🖥️ **One dashboard, many hosts** — run the same binary in agent mode on remote machines; the control plane connects over HTTP with a shared token.
- 🔍 **Detect without pulling** — compares registry digests to find new images, so it doesn't waste bandwidth or disk.
- 🔄 **Manual / scheduled / auto updates** — one-click update, cron detection, per-container auto-update toggle, compatible with existing watchtower labels.
- ✅ **Approval gating** — optionally require human approval before any update is applied; ideal for production.
- ❤️ **Health check + automatic rollback** — wait for the container to become healthy after recreate; on timeout or failure, roll back to the previous image.
- 🕐 **Maintenance windows** — restrict auto-updates to specific day/time ranges.
- 🔐 **Private-registry credentials** — registry logins stored encrypted at rest with AES-GCM.
- 👥 **Role-based access control** — admin / operator / viewer roles, enforced on both API and UI.
- 🔔 **Notifications** — [Shoutrrr](https://github.com/containrrr/shoutrrr)-backed (Telegram, Discord, Slack, …) with customizable templates.
- 🌗 **Light / dark themes and English / 中文 UI**, both switchable at runtime.
- 📦 **Single-container deploy** — the React UI is embedded into the Go binary; ship one image.

## Quick start

Create a `docker-compose.yml`, set the admin password, then start DockerDog:

```yaml
services:
  dockerdog:
    image: ghcr.io/xxllllll/dockerdog:latest
    container_name: dockerdog
    restart: unless-stopped
    ports:
      - "8080:8080"
    environment:
      DOCKERDOG_ADMIN_PASSWORD: "change-me-please"
      DOCKERDOG_SECRET: "a-long-random-string"
      # Optional: enable this when DockerDog must read host Docker login
      # credentials to detect/update private images.
      # DOCKER_CONFIG: "/"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
      - dockerdog-data:/data
      # Optional: private image credentials. See "Private image credentials" below.
      # - /opt/dockerdog/docker-config.json:/config.json:ro

volumes:
  dockerdog-data:
```

Start it:

```bash
docker compose up -d
```

Open <http://localhost:8080> and log in as `admin` with `DOCKERDOG_ADMIN_PASSWORD`.

> ⚠️ **Security:** DockerDog talks to the Docker socket, which is equivalent to root on the host.
> Authentication is always on, but do not expose it directly to the public internet; place it
> behind a reverse proxy or VPN. Set `DOCKERDOG_SECURE_COOKIE=true` when serving over HTTPS. See
> [SECURITY.md](./SECURITY.md).

## Running an agent on a remote host

On each remote machine, run the same image in agent mode:

```yaml
services:
  dockerdog-agent:
    image: ghcr.io/xxllllll/dockerdog:latest
    container_name: dockerdog-agent
    restart: unless-stopped
    ports:
      - "8091:8091"           # only needs to be reachable from the control plane
    environment:
      DOCKERDOG_MODE: agent
      DOCKERDOG_AGENT_TOKEN: "a-shared-secret-token"
      DOCKERDOG_AGENT_CONTAINER_NAME: "dockerdog-agent"
      DOCKERDOG_ADDR: ":8091"
      # Optional: enable this when DockerDog must read host Docker login
      # credentials to detect/update private images.
      # DOCKER_CONFIG: "/"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
      # Optional: private image credentials. See "Private image credentials" below.
      # - /opt/dockerdog/docker-config.json:/config.json:ro
```

Then in the control plane UI, go to **Hosts → Add host**, enter the agent URL
(for example, `http://<remote-ip>:8091`) and the same token. Full walkthrough in
[docs/multi-host.md](./docs/multi-host.md).

Agents use a push model: only the control plane connects to the agent. The agent never calls
home, never schedules, never pulls on its own, and has no database or UI.

## Private image credentials

DockerDog can detect and update private images in two ways:

1. **Recommended:** save registry credentials in the UI **Credentials** page.
   This does not depend on the host Docker login state. The control plane uses the credentials for the local host and forwards them to agents for remote hosts.

2. **Use host Docker login credentials:** mount Docker config into the matching DockerDog container.
   Use this when you want to reuse each host's existing `docker login` credentials.

DockerDog runs inside a container, so it can only read Docker config that is visible inside that container. A successful `docker pull ghcr.io/...` on the host does not mean the DockerDog container can read the same credentials.

Create a dedicated Docker config for DockerDog:

```bash
mkdir -p /opt/dockerdog
docker --config /opt/dockerdog login ghcr.io
cp /opt/dockerdog/config.json /opt/dockerdog/docker-config.json
chmod 600 /opt/dockerdog/docker-config.json
```

Then enable it on the corresponding server or agent container:

```yaml
environment:
  DOCKER_CONFIG: "/"
volumes:
  - /opt/dockerdog/docker-config.json:/config.json:ro
```

Verify that the container can read the file:

```bash
docker exec dockerdog sh -lc 'ls -l /config.json'
docker exec dockerdog-agent sh -lc 'ls -l /config.json'
```

A usable file usually contains `auths`:

```json
{
  "auths": {
    "ghcr.io": {
      "auth": "..."
    }
  }
}
```

A config containing only `credsStore` or `credHelpers` is usually not enough, because the real token lives in a host-side Docker Desktop / Keychain / pass / secretservice helper that may not exist inside the container.

## Configuration (environment variables)

### Control plane (`DOCKERDOG_MODE=server`, the default)

| Variable | Default | Description |
|---|---|---|
| `DOCKERDOG_ADDR` | `:8080` | Listen address. |
| `DOCKERDOG_DB` | `/data/dockerdog.db` | SQLite database path (put it on a volume). |
| `DOCKERDOG_ADMIN_USER` | `admin` | Admin username, seeded on first run. |
| `DOCKERDOG_ADMIN_PASSWORD` | — | Admin password, **required on first run**. Ignored once a user exists. |
| `DOCKERDOG_SECRET` | derived from admin password | Key for encrypting registry credentials at rest. **Set explicitly** in production so credentials survive an admin-password change. |
| `DOCKERDOG_SECURE_COOKIE` | `false` | Set `true` to mark the session cookie `Secure` (HTTPS). |
| `DOCKER_CONFIG` | Docker default path | Docker config directory. Set it to `/` and mount the config file at `/config.json` when using host Docker login credentials for private image detection/updates. Usually not needed when credentials are saved in the UI Credentials page. |

### Agent (`DOCKERDOG_MODE=agent`)

| Variable | Required | Description |
|---|---|---|
| `DOCKERDOG_MODE` | yes | Set to `agent` to run as a remote worker. |
| `DOCKERDOG_AGENT_TOKEN` | yes | Shared bearer token the control plane must present. The agent refuses to start without it. |
| `DOCKERDOG_AGENT_CONTAINER_NAME` | no | Enables control-plane initiated agent self-update. Set it to the Docker container name running the agent, for example `dockerdog-agent`. |
| `DOCKERDOG_ADDR` | no | Listen address, default `:8080`. Use a distinct port (e.g. `:8091`) if co-located with a server. |
| `DOCKER_CONFIG` | no | Docker config directory. Set it to `/` and mount the config file at `/config.json` when using the agent host Docker login credentials for private image detection/updates. Usually not needed when credentials are saved in the UI Credentials page. |

Detection schedule, notification URLs, templates, policies, hosts, credentials and users are all
managed from the UI at runtime.

## Documentation

- [docs/multi-host.md](./docs/multi-host.md) — remote agents & multi-host management
- [docs/notifications.md](./docs/notifications.md) — notification template editor
- [docs/policies.md](./docs/policies.md) — approval, rollback, maintenance windows, registry credentials
- [docs/rbac.md](./docs/rbac.md) — users & roles

## Architecture

DockerDog is the control plane; the vendored watchtower fork is the update engine. The same
binary runs as either the control plane or a remote agent.

```
cmd/dockerdog/        entry point — dual mode (server / agent)
internal/
  server/             chi router, handlers, SSE hub, orchestrator, worker registry, RBAC, policy, credentials
  agent/              agent-mode HTTP server (/agent/v1/*)
  auth/               bcrypt + DB-backed sessions + middleware + RBAC roles
  store/              GORM + SQLite (pure-Go driver, no cgo); host-aware
  engine/             Worker interface; localWorker + remoteWorker (HTTP)
  scheduler/          cron / poll background job
  notify/             Shoutrrr + text/template notification engine
  secrets/            AES-GCM encryption for registry credentials
engine/watchtower/    vendored watchtower fork (the update engine)
  engineapi/          facade exposing Update() across the internal/ boundary
web/                  React + TS + Vite + Tailwind + shadcn/ui (embedded via go:embed)
```

The `Worker` interface is the seam between local and remote execution: `localWorker` drives the
in-process engine, `remoteWorker` is an HTTP client to an agent. The control plane treats both
identically.

## Building from source

```bash
# backend
go build ./... && go vet ./... && go test ./...

# frontend
cd web && pnpm install && pnpm build   # output lands in web/dist (embedded)

# run locally (point at your Docker socket)
DOCKERDOG_ADMIN_PASSWORD=dev go run ./cmd/dockerdog
```

Or build the whole thing with the multi-stage Dockerfile (frontend + Go in one shot):

```bash
docker build -t dockerdog:local .
```

## License & attribution

This project is licensed under the [Apache License 2.0](./LICENSE).

DockerDog vendors and modifies a fork of watchtower, which is also licensed under Apache 2.0. See
[NOTICE](./NOTICE) and [engine/watchtower/LICENSE.md](./engine/watchtower/LICENSE.md).
