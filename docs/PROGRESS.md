# Xboard -> Rust + PostgreSQL + React 19 全量迁移清单 (`PROGRESS.md`)

> **使用说明**：本清单完整盘点原 PHP 仓库的所有迁移表、路由文件、控制器、业务服务、订阅协议、核心插件、队列任务与运维命令。每完成并通过测试验收一项，将其状态从 `[ ]` 更新为 `[x]`。

## 总体阶段看板

- [x] **Step 0**：项目架构宪法 (`REWRITE_SPEC.md`) 与全量迁移清单 (`PROGRESS.md`) 制定
- [x] **Step 1**：Cargo Workspace 骨架 + PostgreSQL 合并 Schema + 配置/鉴权底座 (`crates/core` 起步)
- [x] **Step 2**：认证通行证与公共访客接口 (`Passport` + `Guest`)
- [x] **Step 3**：节点通信核心协议 (`UniProxy` V1/V2 + 机器管理上报 + Axum WebSocket 实时同步)
- [x] **Step 4**：11 种客户端订阅协议纯函数引擎与规则合并 (`crates/protocols`)
- [x] **Step 5**：用户端核心交易闭环（订单状态机、优惠券、礼品卡、6+1 支付网关、工单、邀请返佣）
- [x] **Step 6**：管理后台全量接口 (`V2/Admin`) + 定时调度与异步队列 (`crates/jobs`) + OpenAPI 导出
- [x] **Step 7**：React 19 用户面板前端 (`web-user`)
- [x] **Step 8**：React 19 管理后台前端 (`web-admin`) + Docker 一体化多阶段构建交付

---

## 一、 数据库 Schema 与领域模型（合并原 44 个 Migrations / 31 个 Models）

> 原迁移目录：`database/migrations/*` | 原模型目录：`app/Models/*`

### 1.1 用户、权限与安全审计
- [x] `v2_user` (`User.php` — 含余额/佣金 `BIGINT` 分、流量 `BIGINT` 字节、历史密码哈希字段、流量重置周期字段、规范化邮箱唯一索引)
- [x] `personal_access_tokens` / 会话管理（对应 `getActiveSession` / `removeActiveSession`）
- [x] `v2_invite_code` (`InviteCode.php`)
- [x] `v2_commission_log` (`CommissionLog.php`)
- [x] `v2_admin_audit_log` (`AdminAuditLog.php` — 替代已废弃的旧 `v2_log`)

### 1.2 节点、路由与整机托管
- [x] `v2_server` (`Server.php` — 统一多协议节点表：`protocol_settings`, `group_ids`, `route_ids`, `tags`, `rate_time_ranges`, `custom_outbounds`, `custom_routes`, `cert_config` 全部升级原生 `JSONB`)
- [x] `v2_server_group` (`ServerGroup.php`)
- [x] `v2_server_route` (`ServerRoute.php`)
- [x] `v2_server_machine` (`ServerMachine.php` — 整机托管节点机器表)
- [x] `v2_server_machine_load_history` (`ServerMachineLoadHistory.php` — 含 CPU/内存/磁盘/网络历史负载)

### 1.3 商业套餐、订单、优惠券、礼品卡与支付
- [x] `v2_plan` (`Plan.php` — 含各周期价格 `BIGINT` 分、流量配额、限速、设备数限制、流量重置策略、`tags` `JSONB`)
- [x] `v2_order` (`Order.php` — 含新购/续费/升级折算 `surplus_credit`、佣金状态、周期字段、唯一 `trade_no`)
- [x] `v2_coupon` (`Coupon.php`)
- [x] `v2_payment` (`Payment.php`)
- [x] `v2_gift_card_template` (`GiftCardTemplate.php`)
- [x] `v2_gift_card_code` (`GiftCardCode.php`)
- [x] `v2_gift_card_usage` (`GiftCardUsage.php`)

### 1.4 运营内容、工单、邮件与统计报表
- [x] `v2_settings` (`Setting.php` — 系统动态配置键值表)
- [x] `v2_notice` (`Notice.php`)
- [x] `v2_knowledge` (`Knowledge.php`)
- [x] `v2_ticket` (`Ticket.php`) & `v2_ticket_message` (`TicketMessage.php`)
- [x] `v2_mail_template` (`MailTemplate.php`) & `v2_mail_log` (`MailLog.php`)
- [x] `v2_subscribe_templates` (`SubscribeTemplate.php`)
- [x] `v2_plugins` (`Plugin.php` — 插件启用状态与 JSONB 配置存储)
- [x] `v2_stat` (`Stat.php` — 每日/每月全站订单、收入、注册、流量汇总)
- [x] `v2_stat_user` (`StatUser.php` — 用户按倍率每日流量统计)
- [x] `v2_stat_server` (`StatServer.php` / `ServerStat.php` — 节点每日/每月流量统计)
- [x] `v2_traffic_reset_logs` (`TrafficResetLog.php` — 用户流量重置流水表)

---

## 二、 路由与控制器清单（`routes/` + `app/Http/Routes/`）

### 2.1 Web 入口路由 (`routes/web.php`)
- [x] `GET /` — 用户端 SPA 静态入口与路由回退 (`web-user/dist`，含 `safe_mode_enable` 域名白名单校验)
- [x] `GET /{secure_path}` — 管理后台动态安全路径 SPA 入口与路由回退 (`web-admin/dist`)
- [x] `GET /{subscribe_path}/{token}` — 快捷订阅下发入口 (`ClientController@subscribe`)

### 2.2 V1 访客与认证接口
- [x] **`app/Http/Routes/V1/GuestRoute.php`** (`/api/v1/guest/*`)
  - [x] `GET /plan/fetch` (`V1\Guest\PlanController@fetch`)
  - [x] `GET /comm/config` (`V1\Guest\CommController@config`)
  - [x] `GET|POST /payment/notify/{method}/{uuid}` (`V1\Guest\PaymentController@notify`)
  - [x] `POST /telegram/webhook` (`V1\Guest\TelegramController@webhook`)
- [x] **`app/Http/Routes/V1/PassportRoute.php` & `V2/PassportRoute.php`** (`/api/v1/passport/*` & `/api/v2/passport/*`)
  - [x] `POST /auth/register` (`V1\Passport\AuthController@register`)
  - [x] `POST /auth/login` (`V1\Passport\AuthController@login`)
  - [x] `GET /auth/token2Login` (`V1\Passport\AuthController@token2Login`)
  - [x] `POST /auth/forget` (`V1\Passport\AuthController@forget`)
  - [x] `POST /auth/getQuickLoginUrl` (`V1\Passport\AuthController@getQuickLoginUrl`)
  - [x] `POST /auth/loginWithMailLink` (`V1\Passport\AuthController@loginWithMailLink`)
  - [x] `POST /comm/sendEmailVerify` (`V1\Passport\CommController@sendEmailVerify`)
  - [x] `POST /comm/pv` (`V1\Passport\CommController@pv`)

### 2.3 客户端与订阅接口
- [x] **`app/Http/Routes/V1/ClientRoute.php` & `V2/ClientRoute.php`** (`/api/v1/client/*` & `/api/v2/client/*`)
  - [x] `GET /client/subscribe` (`V1\Client\ClientController@subscribe` & `V2` 兼容入口)
  - [x] `GET /client/app/getConfig` & `GET /client/app/getVersion` (`V1\Client\AppController` & `V2\Client\AppController`)

### 2.4 节点端通信接口（100% 协议兼容红线）
- [x] **`app/Http/Routes/V1/ServerRoute.php`** (`/api/v1/server/*`)
  - [x] `UniProxy` 组：`GET config`, `GET user`, `POST push`, `POST alive`, `GET alivelist`, `POST status` (`V1\Server\UniProxyController`)
  - [x] 旧版兼容评估：`ShadowsocksTidalabController` / `TrojanTidalabController`（按需保留兼容路由转发至统一服务）
- [x] **`app/Http/Routes/V2/ServerRoute.php`** (`/api/v2/server/*`)
  - [x] 节点 V2 组：`GET|POST handshake`, `POST report` (`V2\Server\ServerController`) 及全部 `UniProxyController` 端点
  - [x] 机器托管组：`POST machine/nodes`, `POST machine/status` (`V2\Server\MachineController`)

### 2.5 用户中心接口
- [x] **`app/Http/Routes/V1/UserRoute.php` & `V2/UserRoute.php`** (`/api/v1/user/*` & `/api/v2/user/*`)
  - [x] 账户安全 (`V1\User\UserController`)：`info`, `resetSecurity`, `changePassword`, `update`, `getSubscribe`, `getStat`, `checkLogin`, `transfer`, `getQuickLoginUrl`, `getActiveSession`, `removeActiveSession`
  - [x] 套餐与节点 (`PlanController@fetch`, `ServerController@fetch`, `StatController@getTrafficLog`)
  - [x] 订单收银台 (`OrderController`)：`save`, `checkout`, `check`, `detail`, `fetch`, `getPaymentMethod`, `cancel`
  - [x] 优惠券与礼品卡 (`CouponController@check`；`GiftCardController`: `check`, `redeem`, `history`, `detail`, `types`)
  - [x] 邀请返利 (`InviteController`: `save`, `fetch`, `details`)
  - [x] 工单与佣金提现 (`TicketController`: `save`, `reply`, `close`, `fetch`, `withdraw`)
  - [x] 公告、知识库、公共配置与 Telegram (`NoticeController@fetch`, `KnowledgeController@fetch/getCategory`, `CommController@config/getStripePublicKey`, `TelegramController@getBotInfo`)

### 2.6 管理后台接口 (`app/Http/Routes/V2/AdminRoute.php` — `/api/v2/{secure_path}/*`)
- [x] `config/*` (`V2\Admin\ConfigController`：系统设置读写、模板列表、Telegram Webhook 设置、测试发信)
- [x] `mail/template/*` (`V2\Admin\MailTemplateController`：`list`, `get`, `save`, `reset`, `test`)
- [x] `plan/*` (`V2\Admin\PlanController`：`fetch`, `save`, `drop`, `update`, `sort`)
- [x] `server/group/*` (`V2\Admin\Server\GroupController`：`fetch`, `save`, `drop`)
- [x] `server/route/*` (`V2\Admin\Server\RouteController`：`fetch`, `save`, `drop`)
- [x] `server/manage/*` (`V2\Admin\Server\ManageController`：`getNodes`, `update`, `save`, `drop`, `copy`, `sort`, `batchDelete`, `batchUpdate`, `resetTraffic`, `batchResetTraffic`, `generateEchKey`)
- [x] `server/machine/*` (`V2\Admin\Server\MachineController`：`fetch`, `save`, `drop`, `resetToken`, `getToken`, `installCommand`, `nodes`, `history`)
- [x] `order/*` (`V2\Admin\OrderController`：`fetch`, `update`, `assign`, `paid`, `cancel`, `detail`)
- [x] `user/*` (`V2\Admin\UserController`：`fetch`, `update`, `getUserInfoById`, `generate`, `dumpCSV`, `sendMail`, `ban`, `resetSecret`, `setInviteUser`, `destroy`)
- [x] `stat/*` (`V2\Admin\StatController`：`getOverride`, `getStats`, `getServerLastRank`, `getServerYesterdayRank`, `getOrder`, `getStatUser`, `getRanking`, `getStatRecord`, `getTrafficRank`)
- [x] `notice/*` (`V2\Admin\NoticeController`：`fetch`, `save`, `update`, `drop`, `show`, `sort`)
- [x] `ticket/*` (`V2\Admin\TicketController`：`fetch`, `reply`, `close`)
- [x] `coupon/*` (`V2\Admin\CouponController`：`fetch`, `generate`, `drop`, `show`, `update`)
- [x] `gift-card/*` (`V2\Admin\GiftCardController`：模板 CRUD、兑换码批量生成/开关/导出/删除、核销记录与统计)
- [x] `knowledge/*` (`V2\Admin\KnowledgeController`：`fetch`, `getCategory`, `save`, `show`, `drop`, `sort`)
- [x] `payment/*` (`V2\Admin\PaymentController`：`fetch`, `getPaymentMethods`, `getPaymentForm`, `save`, `drop`, `show`, `sort`)
- [x] `system/*` (`V2\Admin\SystemController`：系统状态、队列负载指标、失败任务查看、管理员审计日志 `getAuditLog`)
- [x] `theme/*` & `plugin/*` (`ThemeController` / `PluginController`：适配为内置驱动配置与主题参数管理)
- [x] `traffic-reset/*` (`V2\Admin\TrafficResetController`：`logs`, `stats`, `user/{userId}/history`, `reset-user`)

---

## 三、 核心业务服务层清单 (`app/Services/` -> `crates/core`)

- [x] `SettingService.php` — 系统动态配置读写与缓存失效广播（L1 `ArcSwap` + L2 Redis + L3 PostgreSQL）
- [x] `AuthService.php` / `Auth/LoginService.php` / `Auth/RegisterService.php` / `Auth/MailLinkService.php` — 登录态签发、设备会话列表、注册风控与邮件快捷登录
- [x] `CaptchaService.php` — ReCaptcha / Cloudflare Turnstile 人机校验
- [x] `UserService.php` — 用户有效态判断、节点流量倍率扣减落库 (`trafficFetch`)、到期与流量阈值检查
- [x] `ServerService.php` — 可用节点过滤、动态端口解析、SS2022 密钥派生、11 种节点 `buildNodeConfig` 构建、节点指标与负载管理
- [x] `NodeRegistry.php` / `NodeSyncService.php` / `DeviceStateService.php` — 节点在线注册表、用户变更增量同步、跨节点在线设备 IP 统计与限流
- [x] `WebSocket/NodeWorker.php` & `NodeEventHandlers.php` — 节点长连接鉴权、心跳与实时设备同步（迁入 `crates/api/src/ws.rs`）
- [x] `PlanService.php` — 套餐容量校验、周期换算与续费资格检查
- [x] `CouponService.php` — 优惠券有效期、指定套餐/周期、总次数与单用户次数核销校验
- [x] `GiftCardService.php` — 礼品卡余额/套餐/流量包/重置卡多类型兑换事务
- [x] `OrderService.php` — 创建订单、旧套餐剩余价值折算 (`surplus_credit`)、余额抵扣、订单开通发放权益、取消回滚
- [x] `PaymentService.php` — 支付驱动路由、手续费计算、异步回调验签分发
- [x] `TicketService.php` — 工单创建、双向回复状态流转、佣金提现工单生成
- [x] `TrafficResetService.php` — 5 种流量重置策略计算 (`next_reset_at`)、自动/手动重置与流水记录
- [x] `StatisticalService.php` — 实时 Redis 统计聚合与历史日/月报表查询
- [x] `MailService.php` — 基于 `lettre` 的动态 SMTP 发信、模板变量渲染与 `v2_mail_log` 记录
- [x] `TelegramService.php` — Telegram Bot API 封装与消息通知

---

## 四、 11 种客户端订阅协议与规则模板 (`app/Protocols/` -> `crates/protocols`)

### 4.1 客户端协议生成器（需包含 `subscription-userinfo` 响应头与虚拟提示节点）
- [x] `Clash.php` — Clash 经典 YAML 配置生成
- [x] `ClashMeta.php` — Mihomo (Clash.Meta) YAML 配置生成（含 VLESS Reality / Hysteria2 / TUIC / AnyTLS / Ech 等新特性）
- [x] `SingBox.php` — Sing-box JSON 配置生成
- [x] `Surge.php` — Surge INI 配置生成
- [x] `QuantumultX.php` — Quantumult X 配置与节点行生成
- [x] `Shadowrocket.php` — Shadowrocket Base64 URI 列表与用户信息头生成
- [x] `Loon.php` — Loon 配置生成
- [x] `Stash.php` — Stash YAML 配置生成
- [x] `Surfboard.php` — Surfboard INI 配置生成
- [x] `Shadowsocks.php` — SIP008 / 原生 Shadowsocks JSON 订阅生成
- [x] `General.php` — 通用 Base64 标准代理 URI (`vmess://`, `vless://`, `trojan://`, `ss://`, `hy2://`, `tuic://`) 生成

### 4.2 默认分流规则模板 (`resources/rules/` -> `rust-xboard/rules/`)
- [x] `default.clash.yaml` & `app.clash.yaml`
- [x] `default.sing-box.json`
- [x] `default.surge.conf`
- [x] `default.surfboard.conf`

---

## 五、 支付网关与核心插件 (`plugins-core/` -> `crates/core/src/payments/` & `telegram/`)

- [x] `AlipayF2f` — 支付宝当面付（RSA2 签名生成二维码与异步验签）
- [x] `Epay` — 彩虹易支付通用协议（MD5 签名跳转与回调验签）
- [x] `Stripe` — Stripe Checkout / Webhook 签名校验（原通过 `stripe-php` 实现）
- [x] `Btcpay` — BTCPay Server 加密货币收款与 HMAC-SHA256 Webhook
- [x] `Coinbase` — Coinbase Commerce 收款与 Webhook 验签
- [x] `CoinPayments` — CoinPayments IPN HMAC 验签
- [x] `Mgate` — Mgate 支付网关对接
- [x] `Telegram` — Telegram Bot Webhook 指令交互（`/bind`, `/unbind`, `/traffic`, `/getlatesturl` 等）

---

## 六、 异步队列任务与定时/运维命令 (`app/Jobs/` & `app/Console/` -> `crates/jobs` & CLI)

### 6.1 异步队列任务 (`app/Jobs/`)
- [x] `OrderHandleJob.php` — 订单异步开通处理（幂等事务）
- [x] `TrafficFetchJob.php` — 节点上报流量异步落库
- [x] `StatUserJob.php` & `StatServerJob.php` — 用户与节点维度流量统计累加
- [x] `NodeUserSyncJob.php` — 用户权限/封禁变更推送到在线节点
- [x] `SendEmailJob.php` — 异步邮件发送队列
- [x] `SendTelegramJob.php` — 异步 Telegram 消息推送队列

### 6.2 周期定时任务（对应 `app/Console/Kernel.php`，需分布式防重叠锁）
- [x] `check:order` (`CheckOrder.php`) — 每分钟检查超时未支付订单自动关闭、待开通订单补偿
- [x] `check:commission` (`CheckCommission.php`) — 每分钟扫描已支付订单自动结算发放邀请佣金
- [x] `check:ticket` (`CheckTicket.php`) — 每分钟检查超时未回复工单自动关闭
- [x] `check:traffic-exceeded` (`CheckTrafficExceeded.php`) — 每分钟扫描流量耗尽用户触发节点同步下线
- [x] `reset:traffic` (`ResetTraffic.php`) — 每分钟扫描到期需重置流量的用户执行重置
- [x] `cleanup:online-status` (`CleanupOnlineStatus.php`) — 每 5 分钟清理过期在线设备状态缓存
- [x] `xboard:statistics` (`XboardStatistics.php`) — 每日 `00:10` 生成前一日运营与流量汇总报表
- [x] `send:remindMail` (`SendRemindMail.php`) — 每日 `11:30` 发送套餐即将到期与流量阈值预警邮件
- [x] `reset:log` (`ResetLog.php`) — 每日定时清理超期邮件日志、统计流水与负载历史

### 6.3 CLI 运维子命令（合并至 `xboard-cli` 二进制子命令）
- [x] `install`（对应 `XboardInstall.php`：初始化管理员账号、生成随机 `server_token` 与 `secure_path`、执行 SQLx 迁移）
- [x] `reset-password`（对应 `ResetPassword.php`：命令行应急重置管理员密码）
- [x] `reset-user` / `clear-user`（对应 `ResetUser.php` / `ClearUser.php`：批量重置用户安全信息或清理长期无效账户）
- [x] `check-server`（对应 `CheckServer.php`：节点状态巡检与离线告警，周期巡检任务已迁入 `crates/jobs`）
- [x] `migrate-from-v2b`（对应 `MigrateFromV2b.php` / 旧库清洗导入工具：按需将存量 MySQL/SQLite 数据清洗导入新 PostgreSQL 库）
- [x] `export-openapi`（新增：导出 `openapi.json` 供 React 19 双端生成强类型接口代码）

---

## 七、 前端工程与容器化交付

- [x] **`web-user/`（React 19 用户端）**：基于 `openapi.json` 强类型 SDK，覆盖登录注册、仪表盘一键导入订阅与二维码、套餐购买收银台、订单、节点状态、邀请返佣、礼品卡、工单、文档中心、个人设置及中英俄繁国际化
- [x] **`web-admin/`（React 19 管理端）**：基于 `openapi.json` 强类型 SDK，覆盖统计大盘图表、系统配置、邮件模板、11 种协议动态节点表单、机器管理、节点组与路由、套餐、订单、用户管理、优惠券、礼品卡、支付配置、工单工作台、流量重置日志与审计日志
- [x] **容器化与发布**：`crates/api` 静态嵌入/托管双端产物 + 多阶段 `Dockerfile` + `docker-compose.yml`（Rust 单二进制 + PostgreSQL + Redis）

---

## 八、 安全与架构审计全量修复 (`AUDIT_REPORT.md`)

- [x] **致命项 (`C1–C4`)**：强制 `JWT_SECRET` 熵值/占位符黑名单校验 + `iss`/`aud`/`nbf` 校验 + `personal_access_tokens` 会话可吊销验证；全 7 个支付网关严格校验实付金额（分）与币种、Coinbase 仅放行 `charge:confirmed`/`charge:resolved`、BTCPay 强制校验 `InvoiceSettled` 与 `status == "Settled"`
- [x] **高危项 (`H1–H10`)**：双层 `governor` IP 限流中间件；白名单严格 CORS 与移除 URL Query 凭证参数；`TRUSTED_PROXIES` 右向左防伪造 `ClientIp`；固定 `app_url` 防 Host/Origin 投毒；`token2Login` 防开放重定向；Telegram 工单回复强制管理员/客服权限校验；支付宝当面付禁用 SHA-1 `RSA` 仅允许 `RSA2`；有界 WebSocket 通道与连接数上限；Argon2 `Semaphore + spawn_blocking` 异步隔离与长度上限；出站网关与配置 DNS Rebinding / 内网 SSRF 拦截
- [x] **中低危、数据库与性能项 (`M1–M16`、`B1–B8`、`C1–C6`)**：`20261201000002_security_and_constraints.sql` 补齐优惠券唯一索引、跨订单 `(payment_id, callback_no)` 防重放唯一索引、`v2_order.plan_id` 外键、`v2_ticket_message.is_admin` 与余额/流量非负 `CHECK` 约束；Redis Lua 原子 `GETDEL` 防一次性令牌并发重放；`x25519-dalek` 替代手写曲线算术；SHA-256 定长常量时间比较；CSV 公式注入转义与 `LIKE` 通配符转义；订阅协议 AST 级防模板/行注入；`CatchPanicLayer` 与安全响应头；`mget` 管道化与连接池 `statement_timeout` 加固
- [x] **安全回归测试套件**：新增 `crates/api/tests/security_audit_regressions.rs` 及支付/电商/Telegram 专项安全回归用例，全工作区 73 项测试套件 100% 通过

---

## 九、 性能、N+1、持久化队列与多实例可靠性深度重构（20 项）

- [x] **设备状态 Redis 管道化与在线数批量落库**：`DeviceStore` 新增分片 `redis::pipe()` 批量 `HGETALL`（`load_users_entries_batch`）与批量 `SET NX EX` 节流 + 单条 PostgreSQL `UNNEST` 更新 `v2_user.online_count`（`sync_users_online_count_batch`）；`process_alive` / `process_online` / WS `node_ws_alive:*` 全链路批处理化
- [x] **WebSocket 设备同步按权限组精准广播与非阻塞解耦**：`broadcast_device_sync_for_node_groups` 仅向与源节点存在权限组交集的在线 WS 节点推送 `sync.devices`，按唯一权限组去重查询用户列表并单次管道化读取 Redis 设备，同时在 `ws.rs` 中以 `tokio::spawn` 异步化，避免阻塞 WS 读循环
- [x] **订阅热路径两级缓存**：`ClientService::from_pg` 新增 `moka` TTL 缓存（权限组节点列表 5s、自定义订阅模板 30s），降低高频订阅拉取对数据库的重复查询压力
- [x] **核心业务 SQL N+1 与逐行写全量消除**：
  - 佣金结算 `settle_commissions` 改为按分佣层级批量预加载邀请人（`find_users_by_ids` + `WHERE id = ANY($1)`，200 单最多 3 次查询并带循环邀请防护）
  - 订单巡检新增 `list_actionable_orders(pending_cutoff, limit)` 避免未过期 `pending` 单占满配额；`cancel_expired_pending_orders_tx` 对零余额过期单执行单条 SQL 批量取消
  - 后台工单分页（`query_tickets`）、流量重置扫描（`list_due_users` / `list_logs`）、用户礼品卡历史（`list_user_history`）全量改为 `ANY($1)` / `JOIN` 批量查询
  - 批量生成用户（`generate_users` + `create_generated_users`）、批量生成礼品码、套餐/支付/公告/知识库排序均改为并发哈希（8 路 `buffered(8)`）与 `UNNEST` 单条批量 SQL
  - `ban_users_by_scope` 与 `ops_cli::rotate_all_user_credentials` 改为 500/1000 行键集游标分批事务，避免长事务锁整表；`PgTicketStore::reply_admin_ticket_tx` 补齐 `is_admin = TRUE`
- [x] **巡检、群发邮件、到期提醒与日志清理加固**：
  - 后台离线节点巡检（`list_offline_servers`）改为单次 `MGET` + 管道化 `SET NX EX`
  - 后台群发邮件（`send_mass_mail`）与定时提醒（`run_send_remind`）改为 8 路并发 `buffer_unordered(8)`，严格仅在 `Ok(None)`（SMTP 真实投递成功）时递增成功计数，并新增到期提醒 24h Redis 去重键（`check_and_mark_expire_reminded`）
  - 流量超限/提醒 SQL 强制 `::numeric` 防止 `BIGINT * 100` 溢出并增加 `ORDER BY id ASC LIMIT 2000`；`cleanup_historical_logs` 改为每批 `LIMIT 5000` 的 `ctid` 分批删除防止触发 `statement_timeout`
- [x] **分页溢出防护与稳定次级排序**：全后台/用户端分页 `offset` 改为 `.max(1).saturating_sub(1).saturating_mul(per_page)` 防止 `overflow-checks = true` 下恶意超大页码 panic；收紧高 `per_page` 上限至 `<= 200`；补齐所有分页查询的 `, id DESC/ASC` 稳定次级排序，并为用户订单/工单/流量日志列表增加安全上限
- [x] **Redis 持久化异步队列、优雅停机、限流器 GC 与多实例一致性**：
  - `JobDispatcher::spawn_with_redis` 基于 Redis `xboard:jobs:pending` + `xboard:jobs:processing`（`LPUSH` / `LMOVE` / `LREM` + 启动残留恢复）持久化异步任务；`AppState` 接入 `job_dispatcher` 并在支付回调与后台标记已付路径主动投递 `AsyncJob::OrderHandle` 与 `AsyncJob::SendTelegramAdmin`
  - `main.rs` 监听 `SIGINT` + Unix `SIGTERM` 信号，停机时调用 `JobRunner::shutdown()` 执行 15 秒优雅排空（`JobWorkerPool::drain`）；后台每 5 分钟执行 `ApiRateLimiter::cleanup_stale()`（`retain_recent` + `shrink_to_fit`）回收过期 IP 状态
  - 多实例一致性：`PgAuthRepository` 通过 Redis Pub/Sub（`xboard:auth:invalidate`）跨副本广播用户认证 L1 缓存失效；`PgTelegramStore` 通过 Redis `SET tg:webhook:update:{id} 1 NX EX 600` 实现跨实例 Webhook 去重
- [x] **回归验证**：补齐佣金批量预加载、可处理订单筛选、群发邮件精确计数、WS 权限组定向广播、`AsyncJob` 序列化与优雅排空、到期提醒去重、限流器 GC 与极端分页防溢出回归测试，全工作区 `cargo clippy -- -D warnings` 零告警、77/77 测试全绿、`cargo build --release` 通过

---

## 十、 默认纯 PostgreSQL 运行与后台 Redis 缓存热切换

- [x] **解除启动强 Redis 依赖**：`EnvConfig::redis_url` 改为可选（默认 `None`）；`docker-compose.yml` 将 `redis` 移入 `profiles: ["redis"]` 并移除 `xboard-rust` 对 Redis 的 `depends_on`；`CoreContext::bootstrap` 默认零 Redis 启动，仅在 PostgreSQL `redis_cache_enable = 1` 时最佳努力连接，失败自动回退
- [x] **零割裂 PostgreSQL 运行时表结构 (`20261201000003_postgres_only_runtime.sql`)**：
  - 验证码、一次性登录链接、登录失败计数、工单通知节流、Telegram Webhook 去重与提醒去重统一由 PostgreSQL `v2_ephemeral_kv`（原子 `DELETE ... RETURNING` / `ON CONFLICT ... WHERE expires_at <= NOW()`）承接，开关切换不影响已发出验证码与令牌
  - 定时任务分布式锁（`PgDistributedLock` / `v2_distributed_lock`）、流量超限待检查队列（`v2_traffic_pending_check`）与持久化异步任务队列（`v2_async_job` + `FOR UPDATE SKIP LOCKED`）统一由 PostgreSQL 承接，杜绝切换期间重复结算
- [x] **设备上报与节点心跳批量落库 + 可选 Redis 读缓存**：
  - `DeviceStore` 新增 `replace_users_node_ips_batch`、`replace_node_device_snapshot_batch`、`clear_node_devices_batch`，单次节点上报无论多少用户仅执行 1–2 条 `UNNEST` 批量 SQL 写入 `v2_user_node_device`；开启 Redis 后读取走 `MGET` 读缓存并在写入时批量失效，未开启或断开时自动走 3s 进程内 `moka` + PG
  - 节点心跳/负载/在线数批量写入 `v2_server_runtime_state`，系统设置与邮件模板采用「进程内短时缓存 + 可选 Redis L2 + PostgreSQL L3」
- [x] **后台无重启开关与自动熔断回退**：
  - `RuntimeRedisCache` 内置 3s 连接探测、800ms 单次缓存操作超时与 15s 熔断自动回退机制；10s 后台同步器自动同步多实例间 PostgreSQL `redis_cache_enable` 开关状态并在 Redis 恢复后自动重连
  - 新增 `GET/POST /api/v2/{secure_path}/system/redisCache` 接口、重新导出 `openapi.json` 及双端 SDK，并在管理后台系统设置页提供单一「启用 Redis 缓存」开关与实时状态提示

---

## 十一、 Xray-core v26.11.9 全特性对齐（无内置内核，支持任意外部 Xray v26.11.9 节点后端）

- [x] **UniProxy 节点下发对齐 ([server.rs](file:///d:/机场面板/Xboard/rust-xboard/crates/core/src/services/server.rs))**：`build_node_config_json` 补齐 `finalmask` 透传、VLESS 抗量子 `decryption` 空串规范化、Trojan Reality `server_name` 回退，以及 `reality_settings`（含 `mldsa65Seed`/`mldsa65Verify`/`spider_x`）、`xhttp` `networkSettings`（含 `mode`/`extra`）、`custom_outbounds`/`custom_routes` 完整透传
- [x] **跨客户端订阅引擎对齐 (`crates/protocols`)**：
  - `general`（Xray / v2rayN / v2rayNG / V2Box）：补齐 REALITY 后量子验证公钥 `pqv`（`mldsa65Verify`）、自定义 `spx`、VLESS `encryption`、XHTTP `mode`/`extra` 及 `finalmask`（`fm`）
  - `clash_meta`（Mihomo）：补齐 `xhttp-opts`（自动映射 `noGRPCHeader`/`xPaddingBytes`/`scMaxEachPostBytes`/`downloadSettings`/`xmux` 等 kebab-case 字段）及 `reality-opts.support-x25519mlkem768`
  - `shadowrocket` / `stash` / `loon`：补齐 `xtls-rprx-vision-udp443`、`encryption`、`pqv`、XHTTP `mode`/`extra` 与 `fm` 参数
- [x] **管理端节点表单无损升级 ([NodeFormDrawer.tsx](file:///d:/机场面板/Xboard/rust-xboard/web-admin/src/components/nodes/NodeFormDrawer.tsx))**：补齐 VLESS `encryption`/`decryption`、`xtls-rprx-vision-udp443`、XHTTP `mode`/`extra` JSON、REALITY `mldsa65Seed`/`mldsa65Verify`/`spider_x`、`finalmask` JSON 与 `custom_outbounds`/`custom_routes` JSON 校验编辑，并在编辑保存时无损保留其他未知扩展字段
