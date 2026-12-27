<!-- markdownlint-disable MD013 MD033 MD041 MD060 -->

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/hero-banner-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="./docs/assets/hero-banner-light.svg" />
  <img alt="Refit" src="./docs/assets/hero-banner-dark.svg" width="100%" />
</picture>

<h3>基于 Rust 的自托管 Docker 镜像更新控制平面：零损自动回滚与出站 WebSocket 节点代理</h3>

<p>
  <a href="./README.md">English</a> &nbsp;·&nbsp; <strong>简体中文</strong>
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

## ✨ 核心能力

- **⚡ 单静态二进制（`32.6 MiB` Alpine 镜像）**：基于 `Axum 0.8` + `Tokio` + `Bollard` + 内置 `SQLite WAL`，同一份 `refit` 可执行文件覆盖 `server` / `agent` / `self-update-helper` 三模式，零 watchtower 及外部运行依赖。
- **🔌 Agent 主动反连 WebSocket**：远端宿主机无需开放入站端口，经 `ws(s)://.../api/agent/ws` 主动出站建立长连接（恒定时间 Bearer 校验、30s 心跳、实时 RTT 与流式步骤日志），天然穿透 NAT 与 Tailscale。
- **🔍 无拉取 OCI v2 摘要巡检**：原生异步 OCI Distribution v2 客户端通过 `HEAD` 请求按宿主机平台解析多架构 Manifest List / OCI Index 摘要，不消耗拉取带宽；内置有界 SHA-256 缓存与标准 `HTTP_PROXY` / `NO_PROXY` 代理支持。
- **🛡️ 零损更新与亚秒级自动回滚**：停旧容器后保留为 `.refit-rollback.<ts>` 副本直至新容器通过 `HEALTHCHECK`（或稳态观测）；健康失败即强删故障新容器并原地拉起原容器，不丢失旧容器与旧镜像。
- **🔄 旁路安全自更新**：自动识别自身容器 ID 并拉起一次性 `AutoRemove` 旁路容器（`self-update-helper`）接管替换流程，完整克隆网络/环境变量并支持本地镜像回退，彻底避免更新自身失联。
- **🔐 按需单次下发 AEAD 凭据 & 瑞士极简亮色台**：私有仓库凭据经 `<data_dir>/master.key`（`0600`，`ChaCha20-Poly1305`）加密存储，仅在执行检测/更新时按镜像粒度单次下发至 Agent 内存；内置 React 19 + `motion` 瑞士极简亮色 4 视图中文台，支持 Argon2id 单主人口令与 `ForwardAuth` 免登。

## 🏗️ 架构拓扑

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/assets/architecture-zh-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="./docs/assets/architecture-zh-light.svg" />
    <img alt="Refit 系统架构图" src="./docs/assets/architecture-zh-dark.svg" width="100%" />
  </picture>
</p>

## 🚀 快速部署

前置：`linux/amd64` 或 `linux/arm64` · Docker 24+ / Compose v2。完整环境变量（`REFIT_PASSWORD`、`REFIT_MASTER_KEY`、`REFIT_PUBLIC_URL`、`REFIT_TRUST_FORWARD_AUTH`、`DOCKER_HOST` 等）见 [docker-compose.yml](./docker-compose.yml) 与 [架构设计文档](./docs/architecture.md)。

```bash
# 启动控制平面（含本机 Docker 节点）
REFIT_PASSWORD="改成强口令" docker compose up -d

# 远端节点（在控制台「节点管理 → 新增节点」一键复制一次性 Token 与 Compose 片段）
docker compose --profile agent up -d
```

## 💻 开发与验证

```bash
pnpm --dir web install && pnpm --dir web lint && pnpm --dir web build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# macOS 快速交叉编译 linux/amd64 静态二进制（需 cargo-zigbuild）
CARGO_PROFILE_RELEASE_STRIP=none cargo zigbuild --release --target x86_64-unknown-linux-musl --bin refit
```

<details>
<summary>仓库目录结构</summary>

```text
crates/protocol/   前后端 REST、/api/ws 与 Agent 双向 JSON-RPC 唯一类型真源（+ ts-rs）
crates/engine/     Bollard 运行时、OCI v2 无拉取检测、零损更新/回滚、自更新与细粒度锁
crates/server/     单二进制 `refit` 入口、Axum 路由、SQLite WAL（5 张表）与 rust-embed
web/               React 19 + Vite 6 + Tailwind v4 + TanStack Query + motion 瑞士亮色控制台
docs/              架构设计规格书与明暗双版矢量资产
Dockerfile         多阶段静态 Alpine 构建（Node 22 pnpm 12 + Rust 1.92 musl）
docker-compose.yml Server 与 Agent 部署编排示例
```

</details>

## 🗺️ 文档索引

- **架构与契约**：[架构设计规格书](./docs/architecture.md) · [SQLite 表结构](./crates/server/migrations/0001_init.sql)
- **编排与发布**：[Docker Compose](./docker-compose.yml) · [Dockerfile](./Dockerfile) · [发布工作流](./.github/workflows/docker-publish.yml)

> [!CAUTION]
> 挂载 `/var/run/docker.sock` 等价于拥有宿主机 root 权限。严禁将 Refit 端口直接暴露至公网，请始终部署于 Tailscale / VPN 内网或经认证的 TLS 反向代理之后（开启 `REFIT_SECURE_COOKIE=true`）；妥善备份 `<data_dir>/master.key`，严禁提交真实口令、Token 或未脱敏日志。

---

**许可证**：本项目采用 [Apache License 2.0](./LICENSE) 开源协议。
