<!-- markdownlint-disable MD013 MD033 MD041 MD060 -->

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/hero-banner-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="./docs/assets/hero-banner-light.svg" />
  <img alt="Refit" src="./docs/assets/hero-banner-dark.svg" width="100%" />
</picture>

<h3>Self-hosted Rust Docker image update control plane with zero-loss rollback and outbound WebSocket agents</h3>

<p>
  <strong>English</strong> &nbsp;·&nbsp; <a href="./README.zh-CN.md">简体中文</a>
</p>

<p>
  <img alt="Rust 2024" src="https://img.shields.io/badge/Rust-2024-171717?style=for-the-badge&logo=rust&logoColor=white" />
  <img alt="SQLite WAL" src="https://img.shields.io/badge/SQLite-WAL-0F3D6E?style=for-the-badge&logo=sqlite&logoColor=white" />
  <img alt="React 19" src="https://img.shields.io/badge/React-19-1E293B?style=for-the-badge&logo=react&logoColor=61DAFB" />
  <img alt="OCI v2" src="https://img.shields.io/badge/OCI-Distribution_v2-2563EB?style=for-the-badge&logo=opencontainersinitiative&logoColor=white" />
  <img alt="linux/amd64 + arm64" src="https://img.shields.io/badge/OCI-amd64%20%7C%20arm64-0F172A?style=for-the-badge&logo=docker&logoColor=white" />
  <a href="./LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/License-Apache_2.0-2563EB?style=for-the-badge" /></a>
</p>

</div>

---

## ✨ Capabilities

- **⚡ Single Static Binary (`32.6 MiB` Alpine Image)**: One `refit` binary built on `Axum 0.8` + `Tokio` + `Bollard` + bundled `SQLite WAL` runs in three modes (`server` / `agent` / `self-update-helper`) with zero watchtower or external runtime dependencies.
- **🔌 Outbound WebSocket Agents**: Remote hosts initiate persistent `ws(s)://.../api/agent/ws` connections with constant-time Bearer auth, 30s heartbeats, live RTT telemetry, and zero inbound ports required (NAT / Tailscale friendly).
- **🔍 Server-Side Pull-less OCI v2 Detection**: All nodes (local and remote agents) are checked centrally by `refit server` using each host's Docker platform and reported `localDigests`—checking multi-arch Manifest Lists / OCI Indexes via `HEAD` requests without pulling layers, sharing a cross-node SHA-256-keyed digest cache so remote agent containers need no `HTTP_PROXY` for detection.
- **🛡️ Zero-Loss Update & Automatic Rollback**: Keeps the stopped old container renamed as `.refit-rollback.<ts>` until the recreated container passes Docker `HEALTHCHECK` (or stability window); unhealthy rollouts are reverted in sub-second time without losing the original container or image.
- **🔄 Safe Self-Update Helper**: Automatically detects its own container ID and spawns a transient `AutoRemove` sidecar (`self-update-helper`) to replace `refit` cleanly with full network/env cloning and local-image fallback.
- **🔐 On-Demand AEAD Credentials & Swiss Light Console**: Private registry secrets live encrypted in SQLite via `<data_dir>/master.key` (`0600`, `ChaCha20-Poly1305`), stay strictly server-side during detection, and are dispatched ephemerally in agent memory only when executing an update; paired with a crisp Swiss Light React 19 + `motion` 4-view console (`Workbench / Jobs / Hosts / Settings`) and Argon2id / `ForwardAuth` single-owner auth.

## 🏗️ Architecture

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/architecture-en-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="./docs/assets/architecture-en-light.svg" />
    <img alt="Refit Architecture" src="./docs/assets/architecture-en-dark.svg" width="100%" />
  </picture>
</p>

## 🚀 Quick Deploy

Prerequisites: `linux/amd64` or `linux/arm64` · Docker 24+ / Compose v2. See [docker-compose.yml](./docker-compose.yml) for full environment variables (`REFIT_PASSWORD`, `REFIT_MASTER_KEY`, `REFIT_PUBLIC_URL`, `REFIT_TRUST_FORWARD_AUTH`, `DOCKER_HOST`).

```bash
# Control plane (server + local Docker host)
REFIT_PASSWORD="replace-with-strong-password" docker compose up -d

# Remote host (copy one-time token & snippet from Hosts -> Add Host)
docker compose --profile agent up -d
```

## 💻 Development and Verification

```bash
pnpm --dir web install && pnpm --dir web lint && pnpm --dir web build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Fast macOS -> linux/amd64 static cross-compile (requires cargo-zigbuild)
CARGO_PROFILE_RELEASE_STRIP=none cargo zigbuild --release --target x86_64-unknown-linux-musl --bin refit
```

<details>
<summary>Repository Layout</summary>

```text
crates/protocol/   Shared camelCase REST, /api/ws & Agent JSON-RPC types (+ ts-rs)
crates/engine/     Bollard runtime, OCI v2 client, zero-loss updater/rollback, self-update & locks
crates/server/     Single `refit` CLI (server/agent/helper), Axum API, SQLite WAL (5 tables) & rust-embed
web/               React 19 + Vite 6 + Tailwind v4 + TanStack Query + motion Swiss Light console
docs/              Architecture specification & light/dark vector assets
Dockerfile         Multi-stage static Alpine build (Node 22 pnpm 12 + Rust 1.92 musl)
docker-compose.yml Server & optional agent compose profiles
```

</details>

## 🗺️ Documentation

In-depth architecture and engineering rules are maintained in Simplified Chinese:

- **Architecture & Contracts**: [Architecture Spec](./docs/architecture.md) · [SQLite Schema](./crates/server/migrations/0001_init.sql)
- **Deploy & Build**: [Docker Compose](./docker-compose.yml) · [Dockerfile](./Dockerfile) · [Publish Workflow](./.github/workflows/docker-publish.yml)

> [!CAUTION]
> Mounting `/var/run/docker.sock` grants host-equivalent privileges. Never expose Refit directly to the public internet—keep it on Tailscale/VPN or behind an authenticated TLS reverse proxy with `REFIT_SECURE_COOKIE=true`, back up `<data_dir>/master.key` separately, and never commit real tokens or registry credentials.

---

**License**: Licensed under the [Apache License 2.0](./LICENSE).
