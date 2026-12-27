# Refit 架构与协议设计

> **定位**：面向个人与自托管集群的纯自用 Docker 容器镜像更新控制平面。以 Rust 单二进制 `refit` + React 19 纯中文控制台为核心，零 watchtower 依赖，SQLite 全新开库，彻底剔除多用户 RBAC、审批中心与模板编辑器。

---

## 1. 总体架构与 3-Crate Workspace 分层

### 1.1 运行模式（单二进制 `refit`）

单个静态二进制 `refit` 通过子命令承担全部运行时角色：

| 子命令 | 角色 | 核心职责 |
| --- | --- | --- |
| `refit server` | 控制平面 + 本机引擎 | 提供 REST API、`/api/ws`（浏览器推送）、`/api/agent/ws`（Agent 接入）、内嵌 `web/dist` 静态站点、SQLite 状态存储、全集群统一 OCI v2 无拉取巡检（跨节点共享缓存）、定时调度器、通知派发与本机 Docker 守护进程直连 |
| `refit agent` | 远端宿主机代理 | 主动出站反连 `ws(s)://<server>/api/agent/ws`，上报本机容器清单与摘要并执行更新/自更新 RPC，实时流式上报步骤日志；**零本地数据库、零凭据落盘、无需外网代理即可巡检、无需开放入站端口** |
| `refit self-update-helper` | 安全自更新临时助手 | 由 `server` 或 `agent` 按需拉起的一次性旁路容器（`AutoRemove: true`），接管宿主机上 `refit` 容器自身的零损替换与失败回滚，完成后自动退出销毁 |

### 1.2 系统拓扑

```mermaid
flowchart LR
    Browser["Web 控制台 (React 19 SPA)"]
    Server["refit server (Axum + SQLite + Scheduler)"]
    LocalDocker["本机 Docker Daemon (/var/run/docker.sock)"]
    AgentA["refit agent (远端主机 A)"]
    DockerA["远端 Docker Daemon A"]
    Registry["OCI Registry (Docker Hub / GHCR / 私有仓库)"]
    Notify["通知渠道 (Telegram / Bark / Webhook)"]

    Browser -- "REST /api/* & WS /api/ws" --> Server
    Server -- "bollard Unix Socket" --> LocalDocker
    AgentA -- "主动反连 wss:///api/agent/ws (JSON-RPC)" --> Server
    AgentA -- "bollard Unix Socket" --> DockerA
    Server -- "OCI v2 HEAD/GET (全集群统一代检 + 全局缓存)" --> Registry
    DockerA -. "镜像更新拉取 (按需临时凭据)" .-> Registry
    Server -- "事件通知" --> Notify
```

### 1.3 3-Crate Workspace 依赖与边界

```text
crates/
├── protocol/   # refit-protocol：零运行态副作用的纯契约层
│   └── src/{lib,types,api,ws,rpc}.rs
├── engine/     # refit-engine：Docker 引擎、OCI v2 检测、零损更新/回滚、自更新、维护窗口、并发锁
│   └── src/    # (docker, oci, updater, self_update, maintenance, locks)
└── server/     # refit-server（产出二进制 `refit`）：CLI 三模式入口、Axum 路由、SQLite/Crypto、Agent Hub、Scheduler、Notifier
    ├── migrations/0001_init.sql
    └── src/
```

依赖严格单向无环：`refit-protocol` ← `refit-engine` ← `refit-server`。

- **`refit-protocol`**：前后端 REST、浏览器 `/api/ws` 与 Agent JSON-RPC 的**唯一类型真源**；全部结构体字段统一 `#[serde(rename_all = "camelCase")]`、状态枚举统一 `snake_case`、全量派生 `ts_rs::TS`（`i64`/`u64` 显式映射为 TS `number`）。
- **`refit-engine`**：无 SQLite / 无 HTTP Server 依赖，暴露统一执行器抽象，同时被 `refit server`（管理本机 `local` 节点）与 `refit agent`（管理远端节点）复用。
- **`refit-server`**：组合 `refit-engine`、Axum、SQLx（bundled SQLite）、ChaCha20-Poly1305 AEAD、`rust-embed`（打包 `web/dist`）以及 Agent 客户端循环。

---

## 2. Agent 主动反连双向 JSON-RPC 协议

### 2.1 连接、认证与防双活

1. **接入端点**：`ws(s)://<server>/api/agent/ws`。
2. **握手鉴权**：Agent 在 HTTP Upgrade 请求头携带 `Authorization: Bearer <agent_token>`。Server 计算 `<agent_token>` 的 SHA-256 哈希，通过 `hosts.token_hash` 唯一索引查询对应 `kind = 'agent'` 记录并进行常量时间校验；失败直接返回 `401 Unauthorized`，不升级 WebSocket。
3. **注册首帧**：升级成功后，Agent 必须在 10 秒内发送 `AgentToServer::Hello { protocolVersion: 1, agentVersion, hostname, os, arch, dockerVersion? }`；Server 校验协议版本兼容后回复 `ServerToAgent::Welcome { hostId, hostName, serverVersion, heartbeatIntervalSecs: 30 }`，更新 `hosts.status = 'online'`、`agent_version`、`last_seen_at`，并向浏览器广播 `WsEvent::HostStateChanged`。
4. **同节点踢旧保新**：若同一 `host_id` 已有活跃连接，Server 立即关闭旧连接并原子替换为新连接，避免网络闪断引发双活冲突。
5. **断线重连**：Agent 侧使用指数退避（`1s -> 2s -> 4s -> ... -> 30s` + ±20% 随机抖动）无限重连。

### 2.2 30 秒心跳与无时钟偏移 RTT 测算

- Agent 每 `heartbeatIntervalSecs`（默认 `30s`）发送：
  ```json
  { "type": "heartbeat", "seq": 42, "sentAt": "2026-12-27T06:00:00Z", "containerCount": 14, "lastRttMs": 12 }
  ```
- Server 收到后立即回复：
  ```json
  { "type": "heartbeatAck", "seq": 42, "echoedSentAt": "2026-12-27T06:00:00Z", "serverTime": "2026-12-27T06:00:00Z" }
  ```
- Agent 通过本地单调时钟（`Instant`）记录发包到收到对应 `seq` 的 `HeartbeatAck` 的耗时作为下一次心跳的 `lastRttMs`，避免节点间系统时钟偏差污染延迟指标。
- Server 若连续 3 个周期（`90s`）未收到心跳或检测到连接关闭，将主机标记为 `offline`、中止该主机上所有未完成 RPC 并广播 `WsEvent::HostStateChanged`。

### 2.3 RPC 请求、按需单次下发凭据与流式进度

- **请求帧**（Server → Agent）：`ServerToAgent::RpcRequest { requestId, jobId?, payload: RpcMethod }`，支持 3 种方法（定义于 `crates/protocol/src/rpc.rs`）：
  1. `listContainers`：列举宿主机容器清单（同步携带每个镜像的全部 `localDigests`，供服务端直接执行多架构无拉取 OCI 摘要比对，无需第二轮 RPC）。
  2. `updateContainer { name, auth?, healthCheck, healthTimeoutSecs, cleanupOldImage }`：执行单容器零损更新与自动回滚；`auth` 仅针对目标镜像按需下发。
  3. `selfUpdate { targetImage? }`：拉起 `self-update-helper` 安全更新 Agent 自身。
- **凭据安全边界**：
  - **巡检期零下发**：所有节点的无拉取 OCI v2 摘要检测均由 `refit server` 统一代检，私有仓库凭据全程留存服务端内存，绝不下发至远端 Agent。
  - **更新期按需单次下发**：仅在触发容器更新时，Server 根据目标镜像做最长前缀 `scope` 匹配（例如 `ghcr.io/org/app` 优先于 `ghcr.io`），从 SQLite 解密对应凭据随单次 `updateContainer` 下发；Agent 仅在当次调用栈内存中持有 `RegistryAuth`，调用结束后立即释放，**绝不写入磁盘**；`RegistryAuth` 的 `Debug` 实现强制脱敏为 `[REDACTED]`。
- **流式步骤日志**（Agent → Server）：执行期间每完成一个关键阶段，Agent 发送 `AgentToServer::JobProgress { requestId, jobId, step: JobStepLog }`；Server 追加至 `jobs.steps_json` 并即时广播 `WsEvent::JobLogAppended`。
- **终态回复**（Agent → Server）：执行完毕后发送 `AgentToServer::RpcResponse { requestId, ok, result?, error? }`，唤醒 Server 侧等待的 `oneshot` 通道。

---

## 3. Docker 引擎与核心状态机

### 3.1 服务端统一无拉取 OCI Distribution v2 检测

核心目标：**全部节点（本机与所有远端 Agent）的 OCI 巡检统一由 `refit server` 代检，只读远端 Manifest Digest，不下载镜像层**，支持 Docker Hub、GHCR、Quay、ACR、Harbor 等标准 OCI v2 仓库及多架构镜像：

- **免代理与零二次 RPC**：远端 Agent 在 `Hello` 握手时上报宿主机 Docker 平台 `(os, arch)`，巡检时仅执行一次 `listContainers` 上报容器清单与全量 `localDigests`；服务端按各节点目标平台统一向仓库发起检测，Agent 容器自身无需配置 `HTTP_PROXY` / `HTTPS_PROXY`。
- **跨节点全局共享缓存**：服务端持有单一 `OciClient`（有界 5 分钟 TTL 内存缓存，按 `registry + repo + tag + platform + auth_hash` 索引），同架构多节点运行同一镜像时自动命中缓存，显著降低外部仓库请求与限流风险。

1. **镜像引用规范化**：
   - 解析 `registry` / `repository` / `tag` / `pinned_digest`。
   - 省略仓库域名时补全为 `registry-1.docker.io`；Docker Hub 单段仓库名（如 `nginx`）补全为 `library/nginx`；省略 tag 时默认为 `latest`。
   - 若容器明确以 `@sha256:...` 固定不可变 digest 运行，直接标记 `up_to_date` 跳过检测。
2. **Bearer Token 鉴权流**：
   - 先请求目标端点，遇 `401 Unauthorized` 时解析 `WWW-Authenticate: Bearer realm="...",service="...",scope="..."`。
   - 请求 `realm` 获取短期 Bearer Token（若该镜像匹配到 `RegistryAuth`，以 HTTP Basic 附带凭据换取私有仓库 Token），附带 `Authorization: Bearer <token>` 重试。
3. **多架构精准 Digest 对比（杜绝误报）**：
   - 首选发送 `HEAD /v2/<repo>/manifests/<tag>`，携带完整 `Accept` 头（OCI Image Index、Docker Manifest List v2、OCI Image Manifest、Docker Schema 2 Manifest）。
   - 取得顶层 `Docker-Content-Digest`；若与本次待检容器共同持有的本地 `RepoDigests` 命中，直接判定 `up_to_date`（仅 1 次 HEAD 请求），并在共享缓存中标记子平台 digest 尚未展开。
   - 若返回内容类型为 Manifest List / OCI Image Index 且存在待检容器未命中顶层 digest（如仅存子平台 digest），即使命中未展开的缓存条目也会穿透执行一次轻量 `GET` 解析索引 JSON，按宿主机 `(os, arch, variant)`（如 `linux/arm64/v8` 或 `linux/amd64`）取出对应平台子 Manifest Digest 回填升级共享缓存；若 `GET` 失败则显式返回检测错误且不写入缓存，仍不相等时确认 `update_available = true`。

### 3.2 “保留旧容器直到健康”零损更新与回滚状态机

```mermaid
stateDiagram-v2
    [*] --> Inspect: 读取容器完整配置与网络
    Inspect --> PullImage: bollard create_image (按需附带临时凭据)
    PullImage --> AlreadyLatest: 新旧 Image ID / Digest 一致
    AlreadyLatest --> Succeeded: 无需重建
    PullImage --> StopRenameOld: 停止旧容器并重命名为 <name>.refit-old-<rand>
    StopRenameOld --> CreateNew: 按原 Config/HostConfig/Networks 创建新容器
    CreateNew --> Rollback: 创建失败
    CreateNew --> StartNew: 启动新容器
    StartNew --> Rollback: 启动失败
    StartNew --> HealthCheck: 健康检查 / 稳态观测
    HealthCheck --> Rollback: unhealthy / 退出 / 超时
    HealthCheck --> CleanupOld: 健康通过
    CleanupOld --> Succeeded: 删除旧容器 + 可选清理旧镜像
    Rollback --> StopRemoveNew: 停止并删除故障新容器
    StopRemoveNew --> RestoreOld: 重命名旧容器回原名并启动
    RestoreOld --> RolledBack: 旧容器恢复运行
    RestoreOld --> Failed: 旧容器恢复失败(人工介入)
    Succeeded --> [*]
    RolledBack --> [*]
    Failed --> [*]
```

关键工程约束：
- **配置保真重建**：通过 `bollard::Docker::inspect_container` 完整克隆 `Config`（Env、Cmd、Entrypoint、Labels、ExposedPorts、Volumes、WorkingDir、User、StopSignal、Healthcheck）、`HostConfig`（Binds、Mounts、PortBindings、RestartPolicy、Privileged、CapAdd/Drop、Devices、NetworkMode、LogConfig、Memory/NanoCpus 等）与 `NetworkingConfig`（逐个附加自定义网络及其静态 IP 与 Aliases，避免多网络容器丢失非主网络）。创建多网络容器时先附带首个网络，其余网络通过 `connect_network` 补齐。
- **健康判据**：
  - 当 `healthCheckEnabled = true` 且容器镜像/配置定义了 Docker `HEALTHCHECK` 时，持续轮询直到 `Health.Status == healthy`；若变为 `unhealthy`、容器退出或超过 `healthTimeoutSecs` 则立即触发回滚。
  - 若容器未定义 `HEALTHCHECK`，进入短稳态观测窗（默认 5 秒，受 `healthTimeoutSecs` 上限约束），确认容器保持 `running` 且未发生崩溃重启即视为健康。
- **安全清理旧镜像**：仅在 `cleanupOldImage = true` 且新容器健康确认、旧容器已删除后执行 `remove_image(old_image_id)`；若旧镜像仍被其他容器引用，记录 `warn` 日志并跳过，不导致更新任务失败。

### 3.3 安全自更新（`self-update-helper`）

当更新目标为当前运行中的 `refit` 自身（`server` 或 `agent`）时，直接 `stop` 自身会导致进程被 SIGTERM 杀死、无法继续创建新容器。Refit 采用旁路 Helper 机制彻底规避自杀问题：

1. **自身检测**：启动时解析 `/proc/self/cgroup` 或 `HOSTNAME` 匹配本机容器 ID，标记自身容器；任何针对自身的更新请求自动路由至自更新流（也支持在「节点管理」显式触发 `POST /api/hosts/:id/self-update`）。
2. **拉起 Helper**：当前进程先拉取 `target_image`（默认为自身当前镜像的同 tag 最新版），再通过 `bollard` 以 `target_image` 创建一个临时旁路容器：
   - 名称：`refit-self-update-helper-<short_uuid>`
   - 命令：`["self-update-helper", "--target-container", "<self_name>", "--target-image", "<target_image>"]`
   - 挂载：宿主机 `/var/run/docker.sock:/var/run/docker.sock`
   - `HostConfig.AutoRemove = true`（退出即自动销毁）
3. **接管替换与回滚**：Helper 启动后，完全复用 `refit-engine` 的零损更新状态机替换目标 `refit` 容器；若新 `refit` 容器启动或健康检查失败，Helper 自动恢复旧 `refit` 容器。完成后 Helper 进程退出并由 Docker 自动移除。

---

## 4. 数据存储（5 张 SQLite 表）与加密安全设计

### 4.1 数据库配置与并发模型

- SQLite 文件路径：`<data_dir>/refit.db`（通过 `sqlx 0.8` bundled `libsqlite3-sys` 内置编译，零系统库依赖）。
- 建池初始化固定启用以下 Pragma：
  - `PRAGMA journal_mode = WAL;`（读写并发不阻塞）
  - `PRAGMA synchronous = NORMAL;`（WAL 模式下兼顾性能与掉电安全）
  - `PRAGMA foreign_keys = ON;`（强制外键级联删除）
  - `PRAGMA busy_timeout = 5000;`
- 迁移脚本位于 `crates/server/migrations/0001_init.sql`，服务端启动时自动执行 `sqlx::migrate!()`。

### 4.2 5 张核心表 Schema 摘要

| 表名 | 主键 | 关键字段 | 索引与外键 |
| --- | --- | --- | --- |
| `hosts` | `id` (`INTEGER AUTOINCREMENT`) | `name (UNIQUE)`, `kind ('local'\|'agent')`, `status`, `token_hash`, `agent_version`, `last_seen_at`, `created_at`, `updated_at` | `idx_hosts_token_hash` (partial unique) |
| `containers` | `(host_id, name)` | `image`, `tag`, `current_digest`, `remote_digest`, `running`, `status`, `update_available`, `policy`, `compose_project`, `compose_service`, `last_checked_at`, `updated_at` | `host_id -> hosts(id) ON DELETE CASCADE`；状态/Compose/待更新索引 |
| `registries` | `id` (`INTEGER AUTOINCREMENT`) | `scope (UNIQUE)`, `username`, `password_ciphertext (BLOB)`, `password_nonce (BLOB)`, `key_version`, `created_at`, `updated_at` | `scope` 唯一索引，匹配时按最长前缀规则选取 |
| `jobs` | `id` (`TEXT` UUID) | `host_id`, `host_name`, `container_name`, `kind`, `status`, `from_digest`, `to_digest`, `summary`, `steps_json`, `started_at`, `finished_at` | `host_id -> hosts(id) ON DELETE CASCADE`；按 `started_at DESC`、`(host_id, started_at DESC)` 与活跃状态索引 |
| `settings` | `key` (`TEXT`) | `value (TEXT)`, `updated_at` | 键值收敛存储鉴权哈希、调度配置、通知配置与最近巡检时间 |

`settings` 约定键空间：
- `auth.password_hash`：单主人 Argon2id 口令哈希
- `auth.session_secret`：会话 Cookie HMAC-SHA256 密钥（AEAD 加密存储）
- `scheduler.config`：调度周期、维护窗口、健康检查、旧镜像清理配置 JSON
- `notifications.config`：通知开关与渠道配置 JSON（其中 `telegramBotToken`、`webhookSecret` 字段值经 AEAD 封装存储）
- `runtime.last_detect_at`：最近一次巡检完成时间（RFC 3339）

### 4.3 密钥文件与 AEAD 静态加密

1. **主密钥管理**：位于 `<data_dir>/master.key`，包含 32 字节密码学随机密钥（Raw 32B 或 hex 64B）。首次启动时以原子创建 + Unix `0600` 权限生成；若已存在则加载并在权限宽松于 `0600` 时尝试收紧或发出警告日志。
2. **AEAD 加密算法**：使用 `ChaCha20-Poly1305`（纯 Rust，跨 `amd64`/`arm64` 性能一致且抗侧信道）：
   - `registries` 表：每次写入生成全新随机 12 字节 `password_nonce`，以 `scope.as_bytes()` 作为关联数据（AAD）加密密码并存入 `password_ciphertext`，防止密文被跨行移植。
   - `settings` 表敏感值：以 `enc:v1:<base64(nonce_12B || ciphertext)>` 格式存储，AAD 绑定 `settings.key`。
3. **单主人鉴权**：
   - `password` 模式：使用 `Argon2id` 校验口令；登录成功签发 `HttpOnly; SameSite=Lax`（`REFIT_SECURE_COOKIE=true` 时附加 `Secure`）的 HMAC-SHA256 会话 Cookie。
   - `forward_auth` 模式：校验受信反代注入的请求头（默认 `Remote-User`）非空即放行，`/api/auth/me` 返回 `{ authenticated: true, authMode: "forward_auth" }`，前端自动跳过登录页。

---

## 5. 跨午夜维护窗口算法与细粒度并发锁

### 5.1 跨午夜维护窗口判定算法

`MaintenanceWindow` 定义为 `{ days: Vec<u8>, start: "HH:MM", end: "HH:MM" }`，其中 `days` 使用 `0 = 周日 .. 6 = 周六`，时间按服务端本地时区（`TZ`，默认 `Asia/Shanghai`）评估。

令当前本地时间对应的星期为 `w ∈ 0..=6`，当日经过分钟数为 `m = hour * 60 + minute ∈ 0..1440`；窗口起止分钟数为 `s = parse_hhmm(start)`、`e = parse_hhmm(end)`（合法性校验保证 `s != e`）：

- **同日窗口（`s < e`）**：如周一 `02:00 -> 05:00`
  $$\text{in\_window}(w, m) \iff (w \in \text{days}) \land (s \le m < e)$$
- **跨午夜窗口（`s > e`）**：如周六 `23:00 -> 03:00`（实际覆盖周六 `23:00..24:00` 与周日 `00:00..03:00`）
  $$\text{prev}(w) = (w + 6) \bmod 7$$
  $$\text{in\_window}(w, m) \iff \big((w \in \text{days}) \land (m \ge s)\big) \lor \big((\text{prev}(w) \in \text{days}) \land (m < e)\big)$$
- **空窗口规则**：`maintenance_windows` 为空数组时表示**不限制维护时间**，允许随时执行定时自动更新；非空时仅当至少命中一个窗口才触发 `policy = auto` 容器的自动更新。用户手动触发的单容器 / Stack 更新不受维护窗口限制。

### 5.2 按 `(host_id, container/stack)` 细粒度并发锁

彻底消除粗粒度全局大锁导致的跨主机/跨容器阻塞，同时杜绝同一目标并发踩踏与死锁：

1. **主机级读写锁** `host_rw: HashMap<i64, Arc<tokio::sync::RwLock<()>>>`：
   - 普通容器更新 / Stack 更新先申请目标主机的**读锁**（同主机多个无关联容器可并行更新）。
   - 主机自更新（`SelfUpdate`）申请该主机的**写锁**（`try_write_owned`），与该主机所有容器更新互斥，但绝不阻塞其他主机。
2. **细粒度目标锁** `target_locks: HashMap<LockKey, Arc<tokio::sync::Mutex<()>>>`：
   - `LockKey::Container(host_id, container_name)`：单容器更新前非阻塞 `try_lock_owned()`；已被占用时 REST 立即返回 `409 Conflict`，调度器静默跳过本轮。
   - `LockKey::Stack(host_id, compose_project)`：整 Stack 更新时先获取 Stack 锁，再将 Stack 内待更新容器名**按字典序排序后逐一加锁顺序执行**，从根源消除多锁交叉死锁。
   - `LockKey::Detect(host_id)`：同一主机的巡检任务去重互斥，避免高频点击或定时重叠引发重复 OCI 请求。

---

## 6. 统一 REST API 与 `/api/ws` 实时推送契约

所有 JSON 结构体字段统一 `camelCase`，枚举值统一 `snake_case`，与 `crates/protocol` 及 `web/src/types/api.ts` 保持 1:1 严格一致。除 `/api/auth/login`、`/api/auth/me`、`/api/health` 与 `/api/agent/ws`（独立 Token 鉴权）外，所有 `/api/*` 均受单主人会话/反代鉴权保护，未认证统一返回 `401`。

### 6.1 REST API 端点清单

| 方法 | 路径 | 请求体 / 查询参数 | 响应体（`refit-protocol`） | 说明 |
| --- | --- | --- | --- | --- |
| `GET` | `/api/health` | — | `200 OK` (`{ "status": "ok" }`) | 探活端点（供反代与 `self-update-helper` 使用） |
| `POST` | `/api/auth/login` | `LoginRequest { password }` | `AuthMeResponse` + `Set-Cookie` | 单主人口令登录 |
| `POST` | `/api/auth/logout` | — | `204 No Content`（清除 Cookie） | 退出登录 |
| `GET` | `/api/auth/me` | — | `AuthMeResponse { authenticated, authMode }` | 查询登录态与鉴权模式 |
| `PUT` | `/api/auth/password` | `ChangePasswordRequest { currentPassword, newPassword }` | `204 No Content` | 修改登录口令并轮换会话 |
| `GET` | `/api/overview` | — | `OverviewResponse` | 工作台顶栏总览与各节点汇总 |
| `GET` | `/api/hosts` | — | `HostsResponse { hosts }` | 列出全部主机节点 |
| `POST` | `/api/hosts` | `CreateHostRequest { name }` | `CreateHostResponse { host, token, composeSnippet }` | 新增 Agent 节点（仅此次返回明文 Token） |
| `PATCH` | `/api/hosts/:id` | `UpdateHostRequest { name }` | `HostResponse { host }` | 重命名节点 |
| `DELETE` | `/api/hosts/:id` | — | `204 No Content` | 删除 Agent 节点（级联清理快照与任务） |
| `POST` | `/api/hosts/:id/self-update` | `SelfUpdateRequest { targetImage? }` | `JobTriggerResponse { jobId }` | 触发指定节点（含本机或远程 Agent）安全自更新 |
| `GET` | `/api/containers` | `?hostId=<i64>`（可选） | `ContainersResponse { containers }` | 获取容器快照列表 |
| `POST` | `/api/containers/detect` | `DetectRequest { hostId? }` | `JobTriggerResponse { jobId }` | 触发单主机或全集群无拉取巡检 |
| `PUT` | `/api/hosts/:hostId/containers/:name/policy` | `SetPolicyRequest { policy }` | `204 No Content` | 切换容器更新策略（`auto` / `monitor` / `ignore`） |
| `POST` | `/api/hosts/:hostId/containers/:name/update` | — | `JobTriggerResponse { jobId }` | 触发单容器零损更新 |
| `POST` | `/api/hosts/:hostId/stacks/:project/update` | — | `StackUpdateResponse { jobIds }` | 触发 Compose Stack 顺序更新 |
| `GET` | `/api/jobs` | `?hostId=&limit=&offset=` | `JobsResponse { jobs, total }` | 分页查询任务列表（按 `startedAt DESC`） |
| `GET` | `/api/jobs/:id` | — | `JobDetailResponse { job }` | 获取单个任务完整步骤日志 |
| `GET` | `/api/registries` | — | `RegistriesResponse { registries }` | 列出私有仓库凭据（不含密码） |
| `PUT` | `/api/registries` | `UpsertRegistryRequest { scope, username, password }` | `RegistryResponse { registry }` | 新增或更新凭据（AEAD 加密落库） |
| `POST` | `/api/registries/verify` | `VerifyRegistryRequest { id?, scope, username, password }` | `VerifyRegistryResponse { status, message }` | 在线向目标仓库验证凭据有效性 |
| `POST` | `/api/registries/import-docker` | — | `ImportDockerRegistriesResponse { imported }` | 从宿主机 `~/.docker/config.json` 导入凭据 |
| `DELETE` | `/api/registries/:id` | — | `204 No Content` | 删除凭据 |
| `GET` | `/api/settings` | — | `SettingsPayload` | 获取全局调度、维护窗口与通知设置 |
| `PUT` | `/api/settings` | `SettingsPayload` | `SettingsPayload` | 保存设置（支持 `webhookSecret` 写入与加密留存） |
| `POST` | `/api/settings/notifications/test` | `TestNotificationRequest { channel? }` | `TestNotificationResponse { ok, message }` | 发送测试通知 |

### 6.2 浏览器实时推送契约（`/api/ws`）

浏览器在通过会话 Cookie（或 `forward_auth`）认证后建立 `ws(s)://<server>/api/ws` 长连接，服务端通过 `tokio::sync::broadcast` 推送 `WsEvent`（JSON 文本帧，内联 `type` 判别字段）：

```json
// 1. 节点在线态、版本或心跳延迟变化
{ "type": "hostStateChanged", "hostId": 2, "status": "online", "agentVersion": "0.1.0", "latencyMs": 14 }

// 2. 指定主机容器列表或更新状态刷新（前端按 hostId 精准失效查询缓存）
{ "type": "containersUpdated", "hostId": 2 }

// 3. 任务创建、状态迁移或终态完成
{ "type": "jobUpdated", "job": { "id": "...", "hostId": 2, "hostName": "nas", "kind": "update", "status": "succeeded", "summary": "...", "steps": [], "startedAt": "..." } }

// 4. 运行中任务追加结构化步骤日志（前端增量拼入对应 job 缓存）
{ "type": "jobLogAppended", "jobId": "...", "step": { "at": "2026-12-27T06:05:12Z", "stage": "health_check", "level": "info", "message": "新容器健康检查通过" } }
```

---

## 7. 核心枚举取值速查

| 类型 | 合法序列化取值（`snake_case`） |
| --- | --- |
| `UpdatePolicy` | `auto` \| `monitor` \| `ignore` |
| `ContainerStatus` | `up_to_date` \| `update_available` \| `updating` \| `failed` \| `unknown` |
| `HostKind` | `local` \| `agent` |
| `HostStatus` | `online` \| `offline` |
| `JobKind` | `detect` \| `update` \| `rollback` \| `self_update` |
| `JobStatus` | `pending` \| `running` \| `succeeded` \| `rolled_back` \| `failed` |
| `AuthMode` | `password` \| `forward_auth` |
| `CredentialVerifyStatus` | `valid` \| `invalid` \| `unknown` |
| `LogLevel` | `debug` \| `info` \| `warn` \| `error` |
