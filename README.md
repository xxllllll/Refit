<div align="center">

# 🐕 DockerDog

**自托管的 Docker 镜像更新控制平面**

为 [watchtower](https://github.com/containrrr/watchtower) 更新引擎配上现代化的 Web 界面：
在一处即可查看哪些容器有新镜像、手动或定时更新、审批后再放行、健康检查失败自动回滚，并推送通知。

[![构建镜像](https://github.com/xxllllll/dockerdog/actions/workflows/docker-publish.yml/badge.svg)](https://github.com/xxllllll/dockerdog/actions/workflows/docker-publish.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](./LICENSE)

中文 · [English](./README.en.md)

</div>

---

## 这是什么

DockerDog 是一个**控制平面**：它把久经考验的 watchtower 更新逻辑包进一个带 Web UI 的单一二进制里。你不用再为每台主机写 watchtower 标签、也不用盲改配置，而是在一个面板上看到所有容器的更新状态，决定什么时候、以什么方式更新。

- 🖥️ **一个面板管多台主机** —— 同一个二进制以 agent 模式跑在远程机器上，控制平面通过共享 token 连接它们。
- 🔍 **不拉取即可检测** —— 通过比对 registry 摘要判断是否有新镜像，不会平白占用带宽和磁盘。
- 🔄 **手动 / 定时 / 自动更新** —— 单击更新、cron 定时检测、按容器开关自动更新，兼容原有的 watchtower 标签。
- ✅ **审批门控** —— 可要求更新先经人工审批再执行,适合生产环境。
- ❤️ **健康检查 + 自动回滚** —— 重建后等待容器健康,超时或失败自动回退到上一个镜像。
- 🕐 **维护窗口** —— 把自动更新限制在指定的日期/时间段内。
- 🔐 **私有仓库凭据** —— registry 登录信息以 AES-GCM 加密存储。
- 👥 **角色权限(RBAC)** —— admin / operator / viewer 三种角色,前后端都强制校验。
- 🔔 **通知** —— 基于 [Shoutrrr](https://github.com/containrrr/shoutrrr)(Telegram、Discord、Slack 等),支持自定义模板。
- 🌗 **明暗主题 + 中英文界面**,均可运行时切换。
- 📦 **单容器部署** —— React 前端编译产物 embed 进 Go 二进制,只需部署一个镜像。

## 快速开始

准备一个 `docker-compose.yml`，修改管理员密码后启动：

```yaml
services:
  dockerdog:
    image: ghcr.io/xxllllll/dockerdog:latest
    container_name: dockerdog
    restart: unless-stopped
    ports:
      - "8080:8080"
    environment:
      DOCKERDOG_ADMIN_PASSWORD: "改成一个强密码"
      DOCKERDOG_SECRET: "一段足够长的随机字符串"
      # 可选：需要读取本机 Docker 登录凭据检测/更新私有镜像时启用
      # DOCKER_CONFIG: "/"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
      - dockerdog-data:/data
      # 可选：私有镜像凭据。见下方“私有镜像凭据”。
      # - /opt/dockerdog/docker-config.json:/config.json:ro

volumes:
  dockerdog-data:
```

启动：

```bash
docker compose up -d
```

打开 <http://localhost:8080>，使用 `admin` 和 `DOCKERDOG_ADMIN_PASSWORD` 登录。

> ⚠️ **安全提醒**：DockerDog 直接操作 Docker socket，等同于拥有宿主机 root 权限。鉴权始终开启，但不要直接暴露到公网；建议放在反向代理或 VPN 后面。通过 HTTPS 提供服务时，设置 `DOCKERDOG_SECURE_COOKIE=true`。详见 [SECURITY.md](./SECURITY.md)。

## 在远程主机上运行 agent

在每台远程机器上运行同一个镜像，并切换到 agent 模式：

```yaml
services:
  dockerdog-agent:
    image: ghcr.io/xxllllll/dockerdog:latest
    container_name: dockerdog-agent
    restart: unless-stopped
    ports:
      - "8091:8091"           # 只需控制平面能访问到，无需暴露公网
    environment:
      DOCKERDOG_MODE: agent
      DOCKERDOG_AGENT_TOKEN: "一段共享密钥 token"
      DOCKERDOG_AGENT_CONTAINER_NAME: "dockerdog-agent"
      DOCKERDOG_ADDR: ":8091"
      # 可选：需要读取本机 Docker 登录凭据检测/更新私有镜像时启用
      # DOCKER_CONFIG: "/"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock
      # 可选：私有镜像凭据。见下方“私有镜像凭据”。
      # - /opt/dockerdog/docker-config.json:/config.json:ro
```

然后在控制平面 UI 中进入 **Hosts → Add host**，填写 agent 地址（例如 `http://<远程IP>:8091`）和相同的 token。完整说明见 [docs/multi-host.md](./docs/multi-host.md)。

agent 采用推模型：只有控制平面主动连接 agent；agent 不回连、不调度、不主动拉取，也没有数据库和 UI。

## 私有镜像凭据

有两种方式让 DockerDog 检测和更新私有镜像：

1. **推荐方式**：在 UI 的 **Credentials** 页面保存 registry 凭据。
   这种方式不依赖宿主机 Docker 登录状态；控制平面会用于 local 主机，并下发给 agent 用于远程主机。

2. **使用本机 Docker 登录凭据**：把 Docker config 挂载进对应的 DockerDog 容器。
   适用于你希望复用每台主机已有的 `docker login` 凭据。

DockerDog 运行在容器中，只能读取容器内可见的 Docker config。宿主机上 `docker pull ghcr.io/...` 成功，并不代表 DockerDog 容器能读到同一份凭据。

推荐为 DockerDog 创建专用 Docker config：

```bash
mkdir -p /opt/dockerdog
docker --config /opt/dockerdog login ghcr.io
cp /opt/dockerdog/config.json /opt/dockerdog/docker-config.json
chmod 600 /opt/dockerdog/docker-config.json
```

然后在对应的 server 或 agent 容器中启用：

```yaml
environment:
  DOCKER_CONFIG: "/"
volumes:
  - /opt/dockerdog/docker-config.json:/config.json:ro
```

验证容器内能读取凭据：

```bash
docker exec dockerdog sh -lc 'ls -l /config.json'
docker exec dockerdog-agent sh -lc 'ls -l /config.json'
```

有效配置通常包含 `auths`：

```json
{
  "auths": {
    "ghcr.io": {
      "auth": "..."
    }
  }
}
```

只有 `credsStore` 或 `credHelpers` 的配置通常不够，因为真实 token 在宿主机的 Docker Desktop / Keychain / pass / secretservice helper 中，容器内未必有同样的 helper。

## 配置(环境变量)

### 控制平面(`DOCKERDOG_MODE=server`,默认)

| 变量 | 默认值 | 说明 |
|---|---|---|
| `DOCKERDOG_ADDR` | `:8080` | 监听地址。 |
| `DOCKERDOG_DB` | `/data/dockerdog.db` | SQLite 数据库路径(放到持久卷上)。 |
| `DOCKERDOG_ADMIN_USER` | `admin` | 管理员用户名,首次运行时初始化。 |
| `DOCKERDOG_ADMIN_PASSWORD` | — | 管理员密码,**首次运行必填**;一旦已有用户则忽略。 |
| `DOCKERDOG_SECRET` | 由管理员密码派生 | 加密 registry 凭据的密钥。**生产环境请显式设置**,否则改管理员密码会导致已存凭据无法解密。 |
| `DOCKERDOG_SECURE_COOKIE` | `false` | 设为 `true` 时给会话 Cookie 加 `Secure` 标记(HTTPS 下使用)。 |
| `DOCKER_CONFIG` | Docker 默认路径 | Docker config 目录。需要通过本机 Docker 登录凭据检测/更新私有镜像时，可设为 `/`，并将配置文件挂载到 `/config.json`。使用 UI Credentials 页面保存凭据时通常不需要设置。 |

### Agent(`DOCKERDOG_MODE=agent`)

| 变量 | 必填 | 说明 |
|---|---|---|
| `DOCKERDOG_MODE` | 是 | 设为 `agent` 即以远程 worker 模式运行。 |
| `DOCKERDOG_AGENT_TOKEN` | 是 | 共享 bearer token,控制平面须出示相同值;不设置则拒绝启动。 |
| `DOCKERDOG_AGENT_CONTAINER_NAME` | 否 | 启用控制平面触发的 agent 自更新。设为运行 agent 的 Docker 容器名，例如 `dockerdog-agent`。 |
| `DOCKERDOG_ADDR` | 否 | 监听地址,默认 `:8080`;与控制平面同机时请用不同端口(如 `:8091`)。 |
| `DOCKER_CONFIG` | 否 | Docker config 目录。需要通过 agent 主机本机 Docker 登录凭据检测/更新私有镜像时，可设为 `/`，并将配置文件挂载到 `/config.json`。使用 UI Credentials 页面保存凭据时通常不需要设置。 |

检测计划、通知地址、模板、策略、主机、凭据和用户都在 UI 里运行时管理。

## 文档

- [docs/multi-host.md](./docs/multi-host.md) —— 远程 agent 与多主机管理
- [docs/notifications.md](./docs/notifications.md) —— 通知模板编辑器
- [docs/policies.md](./docs/policies.md) —— 审批、回滚、维护窗口、私有仓库凭据
- [docs/rbac.md](./docs/rbac.md) —— 用户与角色权限

## 架构

DockerDog 是控制平面,vendor 进来的 watchtower fork 是更新引擎。同一个二进制既能当控制平面,也能当远程 agent。

```
cmd/dockerdog/        程序入口 —— 双模式(server / agent)
internal/
  server/             chi 路由、handler、SSE hub、编排器、worker 注册表、RBAC、策略、凭据
  agent/              agent 模式 HTTP 服务(/agent/v1/*)
  auth/               bcrypt + 基于 DB 的会话 + 中间件 + RBAC 角色
  store/              GORM + SQLite(纯 Go 驱动,无 cgo);支持多主机
  engine/             Worker 接口;localWorker + remoteWorker(HTTP)
  scheduler/          cron / 轮询后台任务
  notify/             Shoutrrr + text/template 通知引擎
  secrets/            registry 凭据的 AES-GCM 加密
engine/watchtower/    vendor 的 watchtower fork(更新引擎)
  engineapi/          跨 internal/ 边界暴露 Update() 的 facade
web/                  React + TS + Vite + Tailwind + shadcn/ui(go:embed 嵌入)
```

`Worker` 接口是本地执行与远程执行之间的接缝:`localWorker` 驱动进程内引擎,`remoteWorker` 是连到 agent 的 HTTP 客户端,控制平面对两者一视同仁。

## 从源码构建

```bash
# 后端
go build ./... && go vet ./... && go test ./...

# 前端
cd web && pnpm install && pnpm build   # 产物输出到 web/dist(被 embed)

# 本地运行(指向你的 Docker socket)
DOCKERDOG_ADMIN_PASSWORD=dev go run ./cmd/dockerdog
```

或直接用 Docker 多阶段构建(前端 + Go 一并完成):

```bash
docker build -t dockerdog:local .
```

## 许可证与致谢

本项目以 [Apache License 2.0](./LICENSE) 授权。

DockerDog vendor 并修改了 watchtower 的一个 fork,后者同样以 Apache 2.0 授权。详见 [NOTICE](./NOTICE) 和 [engine/watchtower/LICENSE.md](./engine/watchtower/LICENSE.md)。
