# Xboard Rust

使用 **Rust + PostgreSQL + React 19**（可选 Redis 缓存）完整重写的下一代代理面板与节点管理后端，默认只需 **PostgreSQL** 即可启动全部能力，节点与用户规模增长后可在后台一键热启用 Redis 缓存（无需重启、断开自动回退）。保持对 **V2bX / XrayR / Xboard-Node**（UniProxy HTTP + WebSocket）及主流客户端订阅格式的全面兼容。

---

## 核心特性

- **高性能单二进制、默认仅需 PostgreSQL**：基于 Rust Cargo Workspace（`Axum` + `Tokio` + `SQLx` + `utoipa`），内嵌定时任务调度器（PostgreSQL 分布式锁）、持久化异步队列、节点 WebSocket 长连接、进程内热点缓存与双端静态站点托管（SPA Fallback）。
- **可选 Redis 读缓存热切换与自动回退**：小规模部署零 Redis 运维；规模扩大后按需接入 Redis 并在后台打开「启用 Redis 缓存」开关，面板先校验 `REDIS_URL` 连通性再无重启生效；Redis 临时断开时自动熔断回退 PostgreSQL，恢复后自动重连。
- **零浮点精确账务与流量**：金额（余额、订单、佣金、手续费）统一使用 `i64`（单位：分），流量统一使用 `i64`（单位：字节），倍率与费率采用整数基点（`bps`），杜绝浮点精度漂移。
- **100% 节点协议兼容**：完整实现 UniProxy V1/V2 HTTP（`config` / `user` / `push` / `alive` / `alivelist` / `status` + SHA-1 ETag `304 Not Modified`）与原生 Axum WebSocket 实时同步，覆盖 Shadowsocks（含 2022）、VMess、VLESS（Reality/WS/gRPC）、Trojan、Hysteria/Hysteria2、TUIC、AnyTLS、Socks、HTTP、Naive、Mieru。
- **11 种客户端订阅引擎**：`crates/protocols` 无 IO 纯函数引擎，支持 Clash、ClashMeta (Mihomo)、Sing-Box、Surge、QuantumultX、Shadowrocket、Loon、Stash、Surfboard、Shadowsocks (SIP008) 与 General Base64，自动输出 `subscription-userinfo` 响应头及到期/流量提示节点。
- **内置 7 种支付网关与 Telegram Bot**：EPay、AlipayF2F（强制 RSA2）、Stripe、BTCPay、Coinbase Commerce、CoinPayments、MGate；内置 Telegram Webhook 绑定/查流量/工单回复与管理员告警。
- **现代化 React 19 双端前端**：用户端（`web-user`）与管理后台（`web-admin`）基于 `openapi.json` 自动生成 100% 类型安全 SDK（`openapi-typescript` + `openapi-fetch`），支持亮/暗色主题与中/英/繁/俄多语言。
- **生产级安全加固**：`unsafe_code = "forbid"`、强熵 `JWT_SECRET` 校验与可吊销会话、双层 `governor` IP 限流、白名单 CORS 与安全响应头、可信代理 `X-Forwarded-For` 解析、全网关实付金额与终态核验、出站 SSRF 防护、Argon2id 并发隔离、CSV/LIKE/订阅模板注入防护。

---

## 项目结构

```text
rust-xboard/
├── crates/
│   ├── core/            # 领域模型、SQLx/Redis 存储、认证、安全、支付网关与全部业务服务
│   ├── protocols/       # 11 种客户端订阅纯函数渲染引擎
│   ├── jobs/            # 10 项周期定时任务（PostgreSQL 分布式锁）与持久化异步工作池
│   └── api/             # Axum HTTP/WS 路由、中间件、OpenAPI 导出、静态托管与 CLI 二进制
├── migrations/          # PostgreSQL SQLx 迁移脚本（JSONB / TIMESTAMPTZ / 约束与复合索引）
├── rules/               # 内置客户端默认分流规则模板
├── web-user/            # React 19 + Vite + Tailwind v4 + TanStack 用户端前端
├── web-admin/           # React 19 + Vite + Tailwind v4 + TanStack + Recharts 管理后台
├── docs/
│   ├── REWRITE_SPEC.md  # 架构规范与核心约束
│   └── PROGRESS.md      # 模块迁移与安全修复进度清单
├── openapi.json         # 自动导出的 OpenAPI 3.0.3 接口契约
├── Dockerfile           # 多阶段生产构建镜像（前端 + Rust Release + debian-slim）
├── docker-compose.yml   # 一键编排（默认仅 postgres + xboard-rust；可选 --profile redis）
└── .env.example         # 环境变量配置模板
```

---

## 快速开始（Docker Compose）

### 1. 配置环境变量

```bash
cp .env.example .env
```

编辑 `.env`，**必须**为以下敏感变量填入高熵随机值（启动时会拒绝空值、弱口令或示例占位符）：

```bash
# 生成数据库密码与 JWT 密钥示例
openssl rand -hex 24   # -> POSTGRES_PASSWORD
openssl rand -hex 32   # -> JWT_SECRET
```

如部署在 Nginx / Caddy / Cloudflare 等反向代理后，建议按需配置：

- `TRUSTED_PROXIES`：可信反代 CIDR（逗号分隔，例如 `127.0.0.1/32,172.16.0.0/12`），未配置时将忽略 `X-Forwarded-For` 防止 IP 伪造。
- `CORS_ALLOWED_ORIGINS`：允许跨域的前端源列表（逗号分隔，补充系统配置中的 `app_url`）。

### 2. 启动服务

默认模式（仅 PostgreSQL + 面板，无需 Redis，直接拉取 GHCR 预构建多架构镜像 `linux/amd64` / `linux/arm64`）：

```bash
docker compose pull
docker compose up -d
```

如需从本地源码自行构建镜像：

```bash
docker compose up -d --build
```

当节点与用户规模增长需要启用可选 Redis 缓存时：在 `.env` 中设置 `REDIS_URL=redis://redis:6379/0`，然后执行：

```bash
docker compose --profile redis up -d
```

最后登录管理后台 →「系统设置」打开 **「启用 Redis 缓存」** 开关即可（自动检测连通性并跨实例热生效，无需重启）。

默认监听端口为 `7001`（可通过 `.env` 中 `APP_PORT` 修改），健康检查接口为 `GET /api/v1/health`。

### 3. 初始化管理员与站点密钥

首次启动后执行安装命令（自动执行数据库迁移、创建管理员账号并生成随机 `server_token` 与后台安全路径 `secure_path`）：

```bash
docker compose exec xboard-rust xboard-cli install --email admin@example.com --password 'YourStrongPassword123!'
```

---

## CI/CD、Releases 与 Docker Packages（GitHub Actions）

仓库内置三套 GitHub Actions 工作流（位于 `.github/workflows/`）：

| 工作流 | 文件 | 触发方式 | 产物 |
|---|---|---|---|
| **CI** | `.github/workflows/ci.yml` | Push / PR (`main`)、手动触发 | Rust `clippy`（零警告）+ 全工作区测试 + `web-user` / `web-admin` 类型检查与构建 |
| **Docker Package (GHCR)** | `.github/workflows/docker.yml` | Push (`main` / `v*` tag)、PR、手动触发 | 原生并行构建 `linux/amd64` + `linux/arm64` 多架构镜像并推送至 `ghcr.io/huangming774/rust-xboard` |
| **Release** | `.github/workflows/release.yml` | Push `v*` tag、手动触发（指定版本号） | 发布 GitHub Release，附带 `linux-amd64` / `linux-arm64` 完整预编译压缩包与 `SHA256SUMS.txt` |

发版示例（推送 `v*` 标签将同时自动发布 GitHub Release 与对应版本的 GHCR 多架构镜像）：

```bash
git tag v0.1.0
git push origin v0.1.0
```

---

## 本地开发与构建

### 环境要求

- **Rust**：1.88+（Workspace 使用 Rust Edition 2024）
- **Node.js**：22+ 与 **pnpm**
- **PostgreSQL**：16+ / 17
- **Redis**：7+（可选，用于多实例或高并发读缓存扩展）

### 后端开发与测试

```bash
# 静态检查（零警告）
cargo clippy --workspace --all-targets -- -D warnings

# 运行全部单元与集成/端到端测试
cargo test --workspace

# 导出最新 OpenAPI 3.0.3 契约
cargo run -p xboard-api --bin export-openapi > openapi.json

# 编译生产 Release 二进制
cargo build --release
```

### 前端开发与构建

```bash
# 用户端
cd web-user
pnpm install
pnpm run gen:api     # 基于 ../openapi.json 生成 src/api/schema.d.ts
pnpm run typecheck   # tsc --noEmit
pnpm run build

# 管理后台
cd ../web-admin
pnpm install
pnpm run gen:api
pnpm run typecheck
pnpm run build
```

---

## 运维 CLI 命令（`xboard-cli`）

| 命令 | 说明 |
|---|---|
| `xboard-cli install` | 执行迁移、初始化管理员、生成随机节点密钥与后台安全路径 |
| `xboard-cli reset-password` | 命令行应急重置指定管理员/用户密码 |
| `xboard-cli reset-user` | 批量轮换用户订阅 `token` 与 `uuid` |
| `xboard-cli clear-user` | 清理长期无套餐、无流量、未登录的无效账户 |
| `xboard-cli check-server` | 执行一次节点离线巡检并发送告警 |
| `xboard-cli migrate-from-v2b` | 从旧版 V2Board / Xboard 数据库清洗迁移至 PostgreSQL |

---

## 相关文档

- 架构设计规范：[docs/REWRITE_SPEC.md](docs/REWRITE_SPEC.md)
- 迁移与加固进度：[docs/PROGRESS.md](docs/PROGRESS.md)
- 安全与性能审计记录：[AUDIT_REPORT.md](AUDIT_REPORT.md)
