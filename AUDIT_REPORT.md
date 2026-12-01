# Xboard Rust 后端安全与性能审计报告

审计对象：`rust-xboard/crates/{api,core,jobs,protocols}`（92 个 `.rs`）、`rust-xboard/migrations/`、`rust-xboard/Cargo.toml`、`.env.example`、`docker-compose.yml`、`Dockerfile`。已阅读 `agent.md`。**未审查** `web-admin` / `web-user` 前端与 PHP 主站。本报告所有结论均来自真实读取代码；每条标注 **[已确认]**（代码直接可证）或 **[推断]**（基于代码推断、需外部条件成立）。

> 综合评价：Rust 重写在类型安全与 SQL 参数化上做得很好——全量 `sqlx` 运行时查询 + `QueryBuilder push/push_bind`、排序/过滤列白名单、无 `unsafe`、无命令执行、路径穿越防护、常量时间比较、订单/礼品卡/优惠券 `SELECT FOR UPDATE` + 状态机 + `trade_no` 唯一 + 幂等、整数用 `i64/i128` + `saturating_*`、`unsafe_code=forbid`、rustls、单例 reqwest。**主要风险集中在：(1) 已知默认 JWT secret + 接受无状态 JWT；(2) 支付 webhook 不校验金额 + 部分渠道不校验事件类型/支付状态；(3) 全局无限流；(4) CORS permissive；(5) X-Forwarded-For 无条件信任；(6) WS 无消息大小上限 + unbounded channel；(7) Argon2/Bcrypt 在 async 上下文阻塞 tokio；(8) 分页整数溢出；(9) N+1；(10) Telegram 工单 admin 回复未校验 admin；(11) 魔法链接/支付 notify/return URL 使用不可信 Origin/Host。** 无确认的 SQL 注入、无确认的 RCE、无确认的 IDOR、无确认的路径穿越、无 `unsafe`。

---

## 严重 (Critical)

### C1. 已知默认 JWT secret + 无占位符拒绝 + 接受无状态 HS256 JWT → 伪造任意用户/管理员

- **位置**：`crates/core/src/config.rs:44-48`；`crates/core/src/auth.rs:139-145` `JwtManager::verify`；`crates/core/src/auth.rs:369-418` `verify_user_bearer` / `verify_admin_bearer`；`docker-compose.yml:58`；`.env.example:13`；`docker-compose.yml:45-46`
- **证据**：
  - `config.rs` 仅校验 `if jwt_secret.len() < 16 { bail! }`，**不拒绝默认占位符**。
  - `docker-compose.yml` 默认 `JWT_SECRET: ${JWT_SECRET:-please-change-this-32-byte-jwt-secret-key}`（`please-change-this-32-byte-jwt-secret-key` 共 38 字符，过 `>=16` 检查）。`.env.example` 默认 `JWT_SECRET=replace-with-random-secret-at-least-32-chars`（共 43 字符）。两者都是公开可见字符串。Postgres 默认密码同样 `xboard_secure_password`。
  - `JwtManager::verify` 用 `Validation::new(Algorithm::HS256)`、`validate_exp=true`，HS256 单算法，`required={"exp"}`，无 `iss`/`aud`/`nbf` 校验，无撤销；`verify_user_bearer` JWT 分支（`token.split('.').count()==3`）用 `claims.sub` 查 `v2_user`，**不要求该 token 曾由本服务签发、不检查 `personal_access_tokens`**。
  - `verify_admin_bearer` 检查的是 **DB `v2_user.is_admin`**（`find_user_by_id` 返回的 `found`），而非 JWT `is_admin` claim；但 `sub` 由攻击者控制。
- **影响**：若部署未覆盖 `JWT_SECRET`（`docker compose up` 直接跑，或复制 `.env.example`），攻击者用公开 secret 签 `{"sub": <admin_id>, "exp": ...}` HS256 JWT，`sub=1`（首个管理员）即 `verify_admin_bearer` 通过 → **完全接管管理面**（改配置、`secure_path`、支付、`server_token`、建 admin、dump 用户 CSV 含 `sub_url` token、`resetSecret`…）。即使不取默认值，任何泄露的 `JWT_SECRET`（日志/备份/仓库）都等价于全盘沦陷。JWT TTL 默认 1 年（`.env.example:14` `31536000`），无撤销。
- **修复**：(1) `EnvConfig` 启动时拒绝默认/占位 secret 与弱 secret，`docker-compose` 去掉 `:-` 默认值、改用 `${JWT_SECRET:?}`；最小长度 ≥32，建议要求 256-bit 随机；(2) 若不需要兼容旧 JWT，**关闭 JWT 分支**只接受 Sanctum token；(3) `Validation` 设 `validate_nbf`、`set_issuer`/`set_audience`、缩短 `leeway`、缩短 TTL；(4) 增加 `kid` + 密钥轮转；(5) 检查 `sid` 对应 `personal_access_tokens` 仍有效（可撤销）。
- **状态**：已确认（默认值与验证逻辑）；管理面接管为推断（需默认 secret 未被覆盖 + 已知 admin id）。

### C2. 支付 webhook 不校验实付金额 → 低价/0 元完成订单

- **位置**：`crates/core/src/payments/mod.rs:114-129` `VerifiedNotify`（仅 `trade_no/callback_no/custom_result`）；`crates/core/src/services/order.rs:1095-1163` `mark_paid_and_open_tx`；`crates/core/src/services/payment.rs:309-334` `verify_notify`；`crates/core/src/routes/guest.rs`→`handle_payment_notify`；`payments/epay.rs:129-185`；`payments/alipay_f2f.rs:268-315`；`payments/stripe.rs:269-365`；`payments/btcpay.rs:143-211`；`payments/coinbase.rs:134-177`；`payments/coinpayments.rs:124-192`；`payments/mgate.rs:170-209`；`payments/order.rs prepare_checkout_tx` `payable_total_amount`
- **证据**：`VerifiedNotify` **不携带实付金额/货币**；`mark_paid_and_open_tx` 对 `v2_order WHERE trade_no=$1 FOR UPDATE` 仅做 `status==STATUS_PENDING→PROCESSING→COMPLETED` 状态转换，**从不将回调金额与 `order.total_amount + order.handling_amount` 比对**。各渠道 `verify_notify` 只验签名/状态，不比对订单金额：
  - EPay：`money` 虽参与 MD5 验签，但不比对订单；用户能否少付取决于上游易支付是否强制，**本服务不兜底**。
  - AlipayF2F：`total_amount` 参与 RSA 验签，不比对订单。
  - Stripe：`amount_total`/`amount_paid` 不比对；`checkout.session.async_payment_succeeded` 等。
  - BTCPay：重新拉取 invoice，仅排除 `Expired/Invalid`，不要求 `Settled`。
  - Coinbase：不检查 `event.type`、`amount`（见 C3）。
  - CoinPayments：`status>=100||status==2` 付费，`amount1/amount2/amountf` 不比对。
  - MGate：`total_amount` 参与 MD5，不比对。
- **影响**：对**不强制金额/不校验最终支付状态**的渠道（尤其加密货币 Coinbase/CoinPayments/BTCPay、第三方 EPay/MGate 实例），低付/少付/部分支付/`status` 边界可**以更低金额完成订阅并发放权益 + 邀请佣金**。重放由 `trade_no`+`FOR UPDATE`+状态机防住，但金额无兜底。
- **修复**：`VerifiedNotify` 增加 `paid_amount: i64` + `currency`；`mark_paid_and_open_tx` 在事务内 `FOR UPDATE` 后校验 `paid_amount >= order.total_amount + order.handling_amount`（与币种一致），不足则拒绝/转 `processing` 待补；各渠道解析并回传实付金额；要求终态事件。
- **状态**：已确认代码行为；具体可利用性取决于上游渠道是否自身强制金额（推断）。

### C3. Coinbase Commerce webhook 不校验 `event.type` → `charge:created` 等非支付事件即完成订单（免费领取）

- **位置**：`crates/core/src/payments/coinbase.rs:134-177`
- **证据**：`verify_notify` 仅 (a) HMAC-SHA256 `X-CC-Webhook-Signature` 验签；(b) 取 `/event/data/metadata/outTradeNo`；(c) 取 `/event/id`。**不检查 `event.type`，不检查 `amount`/`local_price`，不检查 `charge:confirmed` 之外的任何状态**。`match` 在 `payments/mod.rs` 上层只要返回 `NotifyOutcome::Verified` 即 `mark_paid_and_open`。Coinbase Commerce 会对同一 charge 发 `charge:created`（创建时）、`charge:pending`、`charge:confirmed`、`charge:failed`、`charge:resolved`、`charge:delayed` 等 webhook；其中 **`charge:created` 在无任何支付时即触发**。
- **影响**：商户在 Coinbase 配置 webhook（提供 `coinbase_webhook_key`）后，**用户发起结账 → 本服务 `pay()` 在 Coinbase 创建 charge → Coinbase 回调 `charge:created`（合法 HMAC）→ 订单被标记已付 + 开通订阅**，无需支付。同理 `charge:pending`/`charge:failed`。`metadata.outTradeNo` 由本服务在 `pay()` 写入。
- **修复**：仅接受 `event.type == "charge:confirmed"`（可选 `charge:resolved`），并校验 `event.data.amount`/`local_price.amount+currency` 与订单一致（见 C2）；`event.id` 用于回调幂等。
- **状态**：已确认代码行为；免费开通为推断（依赖 Coinbase 发 `charge:created` webhook + 商户配置 webhook）。

### C4. BTCPay webhook 不校验事件名 + invoice 状态仅排除 Expired/Invalid → `InvoiceCreated`/`InvoiceReceivedPayment` 即完成订单

- **位置**：`crates/core/src/payments/btcpay.rs:143-211`
- **证据**：`verify_notify` 仅 (a) HMAC-SHA256 `BTCPay-Sig`；(b) `invoiceId`；(c) 重新 `GET /api/v1/stores/{store}/invoices/{id}`，**仅 `if status==Expired||Invalid → err`，不要求 `Settled`/`PaidInFull`**；(d) `metadata.orderId`。**不检查 `event` 字段名**（`InvoiceCreated`、`InvoiceReceivedPayment`、`InvoiceProcessing`、`InvoicePaidInFull`、`InvoiceSettled`、`InvoiceExpired`、`InvoiceInvalid`…）。HMAC 用 `trimmed_body_str` 原始体。`api_key` 用于回拉。
- **影响**：BTCPay 创建 invoice 即回调 `InvoiceCreated`（invoice 状态 `New`，未收款），合法 HMAC，invoice 非 Expired/Invalid → **订单完成 + 权益开通，无需支付**。`InvoiceReceivedPayment`（部分收款）同理。结合 C2 无金额校验。
- **修复**：仅处理 `event=="InvoiceSettled"`（或 `InvoicePaidInFull`+确认），回拉后要求 `status=="Settled"`；校验 `amount`/`currency`（C2）；保留 HMAC。
- **状态**：已确认代码行为；免费开通为推断。

---

## 高 (High)

### H1. 全局无限流 / 无并发上限 → 暴力破解、邮件轰炸、资源耗尽

- **位置**：`crates/api/src/lib.rs:311-329`（仅 Compression + 16MiB body + 30s timeout + CORS + trace + request-id，**无 `tower::limit` / `ConcurrencyLimitLayer` / `tower_http::limit::RequestBodyLimitLayer` / `governor`**）；`Cargo.toml` 无 `governor`（agent.md 仅推荐）；登录 `crates/core/src/services/passport.rs:818-905`；注册 `:619-815`；`register_limit_by_ip_enable` 默认 `false` `:629-650`；验证码 `send_email_verify` `:535-606`；`loginWithMailLink` `:977-1041`；gift `/api/v1/user/gift-card/redeem`；`/api/v1/user/coupon/check`；`/api/v1/guest/payment/notify/*`；`/api/v1/guest/telegram/webhook`；WS `/ws`
- **证据**：**无任何全局 HTTP 限流/并发限制**。仅应用级：登录 `password_limit_enable` 默认 `true`、`password_limit_count=5`、`password_limit_expire=60`，**按 email 键**（`cache_keys::password_error_limit(email)`），**不按 IP**，且 **`find_user_by_email` 为空时提前返回、不校验密码、不累加失败** → 可用户枚举 + 针对已存在用户锁号（DoS）。注册 per-IP `register_limit_by_ip_enable` 默认关；`reset` 3 次/5min 按 email；`sendEmailVerify` 60s/email + 可选 captcha（`captcha_enable` 默认 `false`）；`loginWithMailLink` 60s/email、不要 captcha；**`temp_token` 校验后才删除，非原子**。
- **影响**：(a) 无限流 → 对 `/auth/login` 暴力破解只受 per-email 5/60min 限制、可轮换 email/IP 绕过；对 `sendEmailVerify`/`loginWithMailLink` 邮件轰炸；对 `gift-card/redeem`/`coupon/check` 猜码；对 CPU 密集的 Argon2 登录/注册/改密 **DoS tokio worker**；(b) per-email 锁号 = 可用性 DoS；(c) WS 无限连接/消息。
- **修复**：`tower_http::limit::RequestBodyLimitLayer` + `tower::limit::ConcurrencyLimitLayer` + `tower_governor`/`governor` 按 **可信真实 IP** + email 多维度限流；`CatchPanicLayer`；限制 WS 连接数；**per-IP + per-email 双计**；nonexistent-user 分支做 dummy Argon2 verify 抹平时序；`subtle` 长度安全比较；**原子消费一次性 token**（Redis `GETDEL`/Lua）。`agent.md` 推荐 `governor`/`redis` 但未实现。
- **状态**：已确认无全局限流；可利用性为推断。

### H2. `CorsLayer::permissive()` → 任意源跨站调用 API

- **位置**：`crates/api/src/lib.rs:329`
- **证据**：`CorsLayer::permissive()`（任意 origin、任意 method、任意 header、任意 exposed header）。**认证用 `Authorization` Bearer 而非 Cookie，无 `allow_credentials`**；但同时 **接受 `auth_data`/`authorization` query 参数**（`extractors.rs:148-159`）。admin secure_path 是路径隐藏，非 CORS 防护。`token2Login`/`loginWithMailLink` 产出 `verify` 在 URL fragment。支付 webhook 在 CORS 内。
- **影响**：任意网页可代用户/管理员发起请求（前提持有 token），读取响应；无 cookie 故非 CSRF，但**token 在 URL query 时可被同源读取/记录**，且 `*` 不限制来源。无 CSRF 因无 cookie。
- **修复**：白名单 origin（`app_url`/配置）；不开 `allow_credentials` + `*`；**移除 `auth_data`/`authorization` query 兼容**或限定；避免 token 入 URL；`SameSite` 不适用因无 cookie。
- **状态**：已确认。

### H3. `X-Forwarded-For` / `X-Real-IP` 无条件信任 → 限流/IP 记录/审计/邀请 IP 伪造

- **位置**：`crates/api/src/extractors.rs:48-85` `ClientIp`；`crates/api/src/routes/admin/mod.rs:168-188` `extract_client_ip`；用于 `register` per-IP `cache_keys::register_ip_rate_limit` `passport.rs:633`、captcha `remote_ip`、`v2_user.last_login_ip` `record_login`、`v2_admin_audit_log.ip`、`v2_gift_card_usage.ip_address`、`v2_user` 邀请 `last_login_ip`
- **证据**：`ClientIp` 优先取 `X-Forwarded-For` 首段、`X-Real-IP`，**无可信代理/白名单、无 fallback 仅 socket**；`x-forwarded-proto` 也无校验（`RequestOrigin`、`resolve_request_origin` `routes/client.rs`、`v2_handshake`）。无 `ConnectInfo` 接线验证（`axum::serve` 未 `into_make_service_with_connect_info`，`ConnectInfo` 仅在存在时回退）。
- **影响**：攻击者伪造 `X-Forwarded-For` → **绕过 per-IP 注册限流**、污染 `last_login_ip`/审计 `ip`、`gift-card` 记录、captcha `remoteip`；**Host header injection** → 见 H4/H5。
- **修复**：仅在 `app` 前有可信反代时读 XFF；配置可信 proxy CIDR，取链路最右非可信 IP；`axum::serve(...into_make_service_with_connect_info())`；校验 `x-forwarded-proto`。
- **状态**：已确认。

### H4. 魔法登录链接 / 支付 notify & return URL / 订阅 URL 使用不可信 `Origin`/`Referer`/`Host`；`app_url` 为空时可 host header 注入

- **位置**：`crates/core/src/services/passport.rs:966-1132` `resolve_base_url`（`app_url` 否则 `fallback_origin`）、`send_login_mail_link`、`token_to_login`、`get_quick_login_url`；`extractors.rs` `RequestOrigin`（`Origin`→`Referer`→`Host` + `x-forwarded-proto`）；`crates/core/src/services/payment.rs:271-289`；`services/user.rs:1111-1139` `build_subscribe_url`、`get_quick_login_url`；`routes/client.rs` `resolve_request_origin`；`user.rs get_quick_login_url`（`redirect` **不 URL-encode** `user.rs:1321-1324` vs `passport` 用 `byte_serialize`）；`services/admin/mod.rs build_machine_install_command` `fallback_origin` + `RequestOrigin`
- **证据**：
  - `resolve_base_url`：`app_url` 设置非空用之，**否则 `fallback_origin`**（`Origin`/`Referer`/`Host`）。`app_url` 默认 `""`。
  - `loginWithMailLink`（仅需 `login_with_mail_link_enable`，**无 captcha**，60s/email，对未注册邮箱静默 `true`）：`link = {base_url}/#/login?verify={code}&redirect={encoded}`。**`base_url` 来自攻击者 `Origin`**；`redirect` 攻击者控制（URL-encoded 但 `redirect` 后续 open redirect 由前端处理，且 `passport token_to_login` `Redirect::temporary` `{base}/#/login?...&redirect=` 用不可信 `base`）。
  - 支付 `PaymentService::pay`：`app_url` 否则 `request_origin`（不可信）→ `notify_url` 发给支付网关；`return_url = {request_origin}/#/order/{trade_no}`。`notify_domain` admin。
  - `getQuickLoginUrl`：60s `temp_token`，`base` = `app_url` 否则 `request_origin`；`redirect` raw。
  - 机器 `build_machine_install_command`：`app_url` 否则 `fallback_origin`，`--panel`（`shell_quote` 防 shell 注入，但 host 可控），`curl ... | sudo bash`。
- **影响**：**账户接管**：若 `app_url` 未配置，攻击者对受害者邮箱 `POST /loginWithMailLink` 带 `Origin: https://evil.com` → 邮件中魔法链接 host=`evil.com` → 受害者点击 → `evil.com` 收到 `verify` → 攻击者 `token2Login?verify=` → **拿到 `auth_data` 会话**。**支付**：`app_url` 未配置 → `notify_url` 指向攻击者 → 支付回调不到本服务 + 攻击者截获网关通知（仍无法伪造，见 C2）；`return_url` open redirect；**订阅 URL** host 伪造；**`sudo bash` 安装命令** `--panel` host 伪造（admin-only）。`user.getQuickLoginUrl` `redirect` 未编码可二次注入 `&verify=`。
- **修复**：**强制 `app_url` 非空**或仅用配置 `app_url` 构造外发链接；不信 `Origin/Referer/Host`；`redirect` 白名单相对路径 + URL-encode；`notify_url/return_url` 用 `app_url`；`Host` 校验；一次性 token 原子消费 + 邮件中明示域名。
- **状态**：已确认代码路径；账户接管为推断（需 `app_url` 未配置 + `login_with_mail_link_enable` + 受害者点击）。

### H5. `redirect` 开放重定向（`token2Login` / `loginWithMailLink` / `getQuickLoginUrl`）

- **位置**：`crates/api/src/routes/passport.rs` `token_to_login` `Redirect::temporary(&target)`；`passport.rs:1013-1023` `target_redirect`；`passport.rs:1052-1067`；`user.rs:1310-1324` `redirect_path` raw
- **证据**：`query.redirect`/`req.redirect` 仅 trim、默认 `dashboard`、`byte_serialize`（passport）或 raw（user），**无白名单/无 `/` 前缀检查**；`token2Login` `query.token` 分支产出 `{base}/#/login?verify=<token>&redirect=<redirect>` 并 302；`query.token` 分支**不校验 `temp_token` 是否存在**。与 H4 base host 叠加。
- **影响**：钓鱼/会话泄露；`query.token` 分支把任意 `token` 转发为 `verify`（仍需 cache 命中才能换会话，但 `redirect` 仍开放）。
- **修复**：`redirect` 白名单（相对路径 `/` 开头、禁 `//`/`\\`/scheme）；URL-encode；`query.token` 分支校验 token 存在或移除。
- **状态**：已确认代码；最终跳转取决于前端处理 `redirect`（推断）。

### H6. Telegram 工单「admin 回复」未校验调用者是否 admin → 非 admin 注入 admin 回复

- **位置**：`crates/core/src/services/admin_ops.rs:1052-1105` `reply_ticket_by_admin`（`let is_admin = admin_user_id != existing.user_id;` `:1065`）；`admin_ops.rs` `impl TelegramTicketReplier` `:1120-1133`；`crates/core/src/services/telegram.rs:1030-1091` `handle_reply_message`；`telegram.rs` `load_bound_user` `:1093-1104`；`add_ticket_reply_tx` `:637-...`（`reply_status` 据 `is_admin_reply`，**无 `is_admin` 列/校验**）；HTTP 路径 `routes/admin/user_content.rs` `reply_ticket` `AdminUser` + `admin.user().id`（对比）
- **证据**：`handle_reply_message` 对**任意已绑定 Telegram 的普通用户**触发：`reply_to_message.text` 匹配 `/(📮.*?工单提醒.*?#?|工单ID: ?)(\d+)/` → `ticket_id`；`load_bound_user` 仅查 `find_user_by_telegram_id`；`ticket_service.reply_ticket(ticket_id, text, user.id)` → `AdminOpsService::reply_ticket_by_admin(..., admin_user_id=user.id)`。`reply_ticket_by_admin` **不检查 `admin_user_id` 是 `is_admin`/`is_staff`**，仅 `is_admin = admin_user_id != existing.user_id`；`add_ticket_reply_tx` 据此设 `reply_status=REPLIED`、`last_reply_user_id=user.id`、`v2_ticket_message.user_id=user.id`。`TicketDto` `is_me = m.user_id==ticket.user_id` → 非 admin 消息 `is_me=false`。攻击者可自造含 `工单提醒 #N` 的消息再 reply。`reply_ticket_by_admin` 还**触发工单主邮件**“工单得到了回复”。
- **影响**：非 admin 可在**任意工单**（含他人工单）**注入标记为「admin 回复」的消息 + 置 `reply_status=已回复` + 触发邮件**，社工/伪造客服。`v2_ticket_message` 无 `is_admin` 列，前端靠 `is_me` 区分。**Telegram webhook 自身认证见 M-TG**。
- **修复**：`reply_ticket_by_admin` 内 `SELECT is_admin FROM v2_user WHERE id=$1` 校验；Telegram `handle_reply_message` 额外要求 `user.is_admin`/`is_staff` 且原消息 `message.from.id==chat_id` 且 `reply_to_message.from.is_bot`；`v2_ticket_message` 增 `is_admin` 列；`reply_to_message` 校验原消息来自 bot 且含工单ID。
- **状态**：已确认代码。

### H7. 支付相关鉴权边缘：AlipayF2F 接受 RSA-SHA1；`sign_type` 由回调控制；constant-time 长度短路；`md5`/`md5salt`/`sha256` 传统密码

- **位置**：`payments/alipay_f2f.rs:93-111` `verify_rsa`（`sign_type!=RSA2→Sha1`）`:287-306`；`crypto/mod.rs:8-10` `constant_time_eq_str`（`subtle::ct_eq` slice **长度短路**）；`crypto/password.rs` `md5`/`md5salt`/`sha256`/`sha256salt` + rehash；`payments/epay.rs`/`mgate.rs`/`telegram` **MD5** 签名；`payments/mod.rs join_raw_sorted` 不转义
- **证据**：Alipay `verify_rsa` `sign_type`（回调参数，已从待验签集移除）非 `RSA2` → `pkcs1v15_verify::<Sha1>`；`pay()` 用 RSA2。`constant_time_eq_str` 用 `subtle::ConstantTimeEq::ct_eq`，**长度不等时短路**（subtle 文档），token 长度可被时序推断；HMAC 输出定长 hex，影响小。传统密码 `md5/sha256(+salt)` 可验证 + `needs_rehash→Argon2id` 登录重哈希，**agent.md 要求保留**。`join_raw_sorted` 验签 `k=v&k=v` 不转义，匹配 PHP，但 `merged_params` query+form 合并 form 覆盖 query，`split_once(':')` 等。
- **影响**：RSA-SHA1 验签（碰撞抗性弱）；长度时序；传统哈希库若泄露可离线破解（已缓解 rehash）。MD5/HMAC-MD5 签名为渠道协议要求。
- **修复**：Alipay 强制 `sign_type=="RSA2"`；`ct_eq` 前哈希或定长；继续 rehash；尽快清除 `md5`/`sha1`。
- **状态**：已确认。

### H8. WebSocket：无消息/帧大小上限 + unbounded channel + 无速率限制 + token in query + `DefaultBodyLimit` 不适用

- **位置**：`crates/api/src/ws.rs:40-46` `node_ws_upgrade`（**未 `.max_message_size()/.max_frame_size()`**，axum 默认 64 MiB/16 MiB）；`ws.rs:165` `mpsc::unbounded_channel::<String>()`；`crates/core/src/services/node_registry.rs` `UnboundedSender`；`ws.rs` inbound `serde_json::from_str` 无长度；`NodeAuthQuery` token in query；`AUTH_TIMEOUT_SECS=10`
- **证据**：WS upgrade `ws.on_upgrade(...)`，**不设 `max_message_size/max_frame_size`**（lib `DefaultBodyLimit` 仅 HTTP body）。出站 `unbounded_channel`，`send_to_node` 不阻塞；慢/恶意已认证 node → 出站缓冲无界。入站 `report.devices` IPs 数量无上限写 Redis（`device.rs`）。WS 认证 `verify_node_v2`/`authenticate_machine`，machine 节点事件限 `node_ids`。**token/machine token in query string**（且 `TraceLayer` 记录 URI，见 M）。无连接数/消息速率限制。无 `CatchPanic`。
- **影响**：已认证 node → 内存耗尽/CPU JSON；慢消费者 → unbounded 缓冲 OOM；token 日志泄露；连接洪泛。`node` 权限本就高，但应限爆破面 + 资源。
- **修复**：`.max_message_size(...)/.max_frame_size(...)`；`mpsc::channel(N)` 有界 + `try_send` 丢弃/断开；WS 连接/消息限流；token 改 `auth` 帧（首帧已支持）或 header；日志脱敏 `token`；device 数量上限。
- **状态**：已确认。

### H9. Argon2id / Bcrypt CPU 密集运行在 async tokio worker，无 `spawn_blocking` → 登录/注册/改密 DoS

- **位置**：`crates/core/src/crypto/password.rs:19-35,97-128`；`passport.rs login/register/reset_password`；`user.rs change_password`；`admin/mod.rs update_user`；`admin generate_users`；无 `spawn_blocking`（全库 grep 无）；`Cargo.toml` 无 tokio `blocking`
- **证据**：`Argon2::default()`（argon2 0.6；**m=19456 KiB, t=2, p=1** Argon2id）`hash_password`/`verify_password` 同步调用在 async handler；`bcrypt::verify/hash`（DEFAULT_COST=12）同步；无 `tokio::task::spawn_blocking`、无 `rayon`、无 `Semaphore`；无全局限流（H1）。用户密码**无最大长度**。16MiB body + 30s timeout 不能限制 CPU。
- **影响**：并发登录/注册/改密 → N × 19MiB 内存 + CPU 阻塞 tokio worker → **线程池饿死、全局吞吐崩溃**（对 C1 放大）。超长密码加大输入。
- **修复**：`spawn_blocking`（或 `rayon` 受限线程池）；限制并发（`Semaphore`）；密码最大长度；可考虑 `Argon2Params` 调优；限流。
- **状态**：已确认无 `spawn_blocking`；影响为推断。

### H10. 支付 / SSRF：notify_url 与多处 admin 配置 URL 无 scheme/主机白名单 + `notify_domain` + `app_url` 派生

- **位置**：`payment.rs build_notify_url` `:83-103`；`pay` `:257-302`；`app_url`/`request_origin` H4；admin `save_config` `url::Url::parse` 仅校验可解析 `"app_url"|"tos_url"|"logo"|"telegram_webhook_url"|"telegram_discuss_link"|"frontend_background_url"|"server_ws_url"` `:493-504` **无 http(s) scheme 限制/无 SSRF 过滤**；`v2_payment.notify_domain`；`notify_domain`；payment `url/btcpay_url/coinbase_url/mgate_url/stripe_api_base/gateway_url`；`telegram_api_base`；`email_host`；`server_ws_url`
- **证据**：`Url::parse` 校验格式但 **不限制 scheme、不禁内网/`127.0.0.1`/`169.254.169.254`/`file:`**；notify_url `Origin` 派生 H4；admin 可配内网 `btcpay_url` → **SSRF**（POST invoice + `api_key` header 发送给任意 host！`btcpay` `Authorization: token {api_key}` + re-fetch；`coinbase` `X-CC-Api-Key`；`mgate`；`telegram_api_base` `GET {base}/bot{token}/getMe` → **token 发送到攻击者 host**；SMTP `email_host`）。`server_ws_url` 输出 ws_url。
- **影响**：**admin 配置者**可对内网/云元数据发请求、把 secret（`api_key`/`bot_token`/`app_secret`）发往任意 host、`notify_domain` 把支付回调导向他处。攻击者若能改设置（见 C1/H1）→ SSRF。**非 admin 路径**：notify_url `request_origin` H4。无响应体回显给非 admin 多，admin 见错误。 
- **修复**：scheme `http/https`；**SSRF 出站过滤**（禁 loopback/link-local/RFC1918/`169.254.169.254`、DNS 解析后再判、禁重定向跟随或校验重定向目标）；`notify_domain` 白名单；app_url 强制 https 公网；admin-only。
- **状态**：已确认代码；可利用性需 admin 配置或 C1/H1（推断）。

---

## 中 (Medium)

### M1. `v2_coupon.code` 非唯一 + `LIMIT 1` + `FOR UPDATE` 任选 → 优惠券歧义；无 `UNIQUE`

- **位置**：`migrations/...sql` `v2_coupon` + `idx_v2_coupon_code`（非 UNIQUE）；`coupon.rs find_coupon_by_code` `SELECT * ... WHERE code=$1 LIMIT 1`；`order.rs create_order_tx` `SELECT * FROM v2_coupon WHERE code=$1 FOR UPDATE`；admin coupon save
- **影响**：重复 `code` → 验证一个 `coupon.id`、扣减另一个；`LIMIT 1` 任选。`coupon.limit_use` `WHERE id AND limit_use>0` 行锁正确但指向歧义行。**修复**：`code` `UNIQUE`；admin 创建校验。已确认。

### M2. `v2_order.callback_no` 非唯一；回调幂等靠 `trade_no`+`FOR UPDATE`，未对 `callback_no` 去重；`v2_order.plan_id` 无 FK

- **位置**：migration `v2_order`；`order.rs mark_paid_and_open_tx`；agent.md“trade_no 唯一 + DB 约束”。**`v2_order.trade_no` UNIQUE**。`callback_no` 无 UNIQUE。`plan_id BIGINT NOT NULL` 无 `REFERENCES v2_plan`。`payment_id` FK OK。
- **影响**：`trade_no` 幂等已足；但 `callback_no` 重放审计/去重不足；`plan_id` 悬挂→ `open_order_inner` “订阅不存在”。**修复**：`callback_no` 加唯一索引（`trade_no` 作用域）；`plan_id` FK `ON DELETE SET NULL/RESTRICT`；`v2_order.trade_no` 已 OK。已确认。

### M3. `admin_ops::cancel_order_tx` 退款 `balance + $1` 未 `SELECT FOR UPDATE` 用户行（对比 `order::cancel_order_tx` 有锁）

- **位置**：`admin_ops.rs cancel_order_tx` `:456-494`；对比 `order.rs cancel_order_tx` `SELECT id FROM v2_user WHERE id=$1 FOR UPDATE` `:1219-1224`
- **影响**：并发退款/扣减 `balance` 原子 SQL 行锁仍正确，但锁序不一致风险；订单 `FOR UPDATE`+status=PENDING 已防双退。**修复**：补 `SELECT FOR UPDATE` 用户。已确认。

### M4. `fetch_available_users`（节点同步）`transfer_enable=0` 处理与 `user_is_subscription_available` 不一致 + `(u + d)` 溢出面

- **位置**：`server.rs fetch_available_users` `:634-647`；`client.rs list_available_servers_for_group`；`plan.rs user_is_subscription_available` `:40-43`；`models::User::is_available`
- **证据**：节点同步 `WHERE (u + d) < transfer_enable` **无 `transfer_enable=0`（不限）分支**，而 `v2_user.transfer_enable` NOT NULL DEFAULT 0、迁移注释“NULL or 0 means unlimited”，`list_available_servers_for_group`（订阅侧 v2_server）有 `transfer_enable IS NULL OR =0 OR...`。`user_is_subscription_available` 仅 `transfer_enable > 0`，**不检查 `(u+d) < transfer_enable`**，但 PHP `isAvailable()=isActive()&&getRemainingTraffic()>0`。`User::is_available`（检查 `remaining>0`）**存在但未用**于订阅。`(u + d)` 无 CHECK；恶意 node 膨胀 `u`（见 M5）→ `u+d` 溢出或 `u+d>=transfer_enable`。
- **影响**：(a) **不限流量用户从节点排除**（正确性，潜在拒绝服务）；(b) **超额用户仍可获取订阅渲染（节点数据/uuid）**（安全，PHP 行为不同）；(c) `u+d` 溢出。**修复**：`transfer_enable=0 OR (u+d)<transfer_enable`；`user_is_subscription_available` 用 `is_available`；`saturating`/`GREATEST`。已确认（Rust 行为）；与 PHP 对比为推断。

### M5. 节点可上报任意 `user_id` + 任意大 `u/d`，无 per-user/per-node 速率/幅度校验 → 流量伪造/膨胀；SQL `u + du` 溢出

- **位置**：`server.rs process_traffic` `:944-1014`；`commit_traffic_batch` `UNNEST UPDATE v2_user SET u=u+...,d=d+... WHERE u.id=batch.uid` `:687-702`；`apply_rate_bps` `:116-122`（`i64::try_from(scaled).unwrap_or(i64::MAX)`）；`routes/server.rs` `process_traffic` 无 user/group 过滤；`v2_stat_user` upsert；node auth `server_token`/`machine token`
- **证据**：`process_traffic` 仅 `u_raw>=0,d_raw>=0`,`as_i64`,`len==2`；`apply_rate_bps` saturate `i64::MAX`；`UPDATE v2_user ... WHERE u.id=batch.uid` **不校验 `u.group_id` 属该 node**；**`user_id` 不存在静默忽略**（`v2_stat_user` INNER JOIN）；`raw_total_* saturating`；节点共享**全局 `server_token`**（或 per-machine token）。`UNNEST` 批量良好。**`u=u+du` 若 `u+du>i64::MAX` PG `numeric_value_out_of_range` → 该请求失败但前值保留**；**`(u+d)` 溢出**见 M4。`v2_user.u/d` 无 CHECK `>=0`、无上限。
- **影响**：被攻破的任意 node 或 `server_token` 持有者可**灌满任意用户 `u/d`**（封号/超额 `check:traffic-exceeded` 移除 + `u+d>=transfer_enable` 不发订阅）、污染 `v2_stat_user/v2_stat_server`、节点 `v2_server.u/d`、触发 `check:traffic-exceeded`；`i64::MAX` 单发触发 SQL 溢出错误（不持久但可探测）。
- **修复**：`WHERE u.id=batch.uid AND u.group_id = ANY(<node groups>)` 或至少记录；`du/dd` 上限/per-report 上限；SQL `u = LEAST(u + du, ...)` 或 `checked`；`v2_user u/d >=0 CHECK`；per-node token（已有 machine，global server_token 收紧）；node auth 限流。
- **状态**：已确认代码；可利用性需 node token（推断）。

### M6. CSV 注入（Formula Injection）

- **位置**：`admin/mod.rs csv_escape` `:153-159`；`dump_users_csv` `:1769-1800`；`user/dumpCSV`；`csv_attachment_response`；`user_generate` `AdminUserGenerateOutcome::BatchCsv`；`gift-card` CSV
- **证据**：`csv_escape` 仅转义 `, " \n \r`，**不过滤前导 `= + - @ \t \r`**。CSV 字段含用户可控 `email`（`validate_and_normalize_email` 允许 local 含 `=+@`，如 `=cmd|'/c calc'!A0@evil.com`）、`plan_name`、`sub_url` 等。`Content-Type: text/csv` + `Content-Disposition: attachment`。
- **影响**：管理员用 Excel/LibreOffice 打开导出 CSV → **公式执行/数据外泄**。**修复**：字段前 `'` 或 `\t`、过滤前导危险字符；`csv_escape` 增强。已确认。

### M7. `LIKE`/`ILIKE` 元字符未转义（非 SQL 注入，但过滤绕过）

- **位置**：`pg_store.rs push_dynamic_filter` `format!("%{val_str}%")`/`%{plain}%` bound；`user.rs list_visible_knowledge` `format!("%{k}%")` bound；`query_audit_logs` `format!("%{}%",kw)` bound
- **证据**：值已 `push_bind`（**非 SQL 注入**），但 `%`/`_`/`\` 不转义。**修复**：`ESCAPE` + `\` escape。已确认。

### M8. 分页整数溢出 `(page-1)*page_size` / `(current-1)*page_size` + 未上限 `page_size`

- **位置**：`pg_store.rs query_audit_logs :532-534`,`query_orders :1508-1510`,`query_users :1638-1640`,`list_logs`,`traffic_reset :400`,`traffic_reset_admin :524`,`gift_card :897`,`statistical :607`,`user.rs :941,971`,`jobs/metrics.rs :287`；`gift_card.history` `total+safe_per_page-1`；`traffic_reset_admin list_logs` `total+per_page-1`；`PaginatedEnvelope::new`
- **证据**：`current/page` `.max(1)` 无上界；`page_size/per_page` 多处 `.max(1)`/`.clamp(1,200|10000)` 不全；`offset=(page-1)*per_page` 原生 i64 乘法 → **溢出 panic(调试)/wrap(发布)→PG `OFFSET` 错误→500**；`page_size.max(1)` 直接 bound `LIMIT`（`statistical.paginate_stat_user` `page_size` **不 clamp 上限**；`fetch_invite_details` `page_size.max(10)`）。`PaginatedEnvelope total+safe_per_page-1`。jobs metrics `(current-1)*page_size` `as usize` + `take(page_size)`。
- **影响**：可用极端 `page` 触发 panic/500 或巨大 `OFFSET` 慢查询/资源耗尽；巨大 `page_size` → 大结果集内存。**修复**：`page_size.clamp(1, MAX)`；`page` 上界；`offset = page.saturating_sub(1).saturating_mul(per_page)`；`CatchPanicLayer`。已确认。

### M9. Telegram webhook 认证弱：`access_token=md5(bot_token)` in query + 无 Telegram `secret_token` + Trace 记录 URI + 无时间戳/重放 + 无限流

- **位置**：`telegram.rs handle_webhook` `:692-715`；`set_webhook` `access_token=md5(token)` `:564-565`；**未设 `secret_token`**；`X-Telegram-Bot-Api-Secret-Token` 不校验；`constant_time_eq_str`；`guest.rs guest_telegram_webhook`；`update_id` 未去重；`TraceLayer`
- **证据**：唯一认证 `access_token==md5(bot_token)`（query）。`set_webhook` 注册 `webhook_url=...?access_token=md5(token)`，**不传 Telegram `secret_token`**，不校验 `X-Telegram-Bot-Api-Secret-Token`。MD5(token) in query → **日志/Referer/代理泄露 → 任意伪造 Telegram update**。`update_id` 未用于重放去重。无限流。结合 H6 工单。`constant_time_eq_str` 长度短路。`update.message` 全 `Value` 任意。`parse_mode=markdown`。
- **影响**：泄露 `access_token` → 伪造 `chat.id/from.id` → **绑定/解绑他人账号、注入工单回复（H6）、审批/拒绝 `chat_join_request`**。`handle_chat_join_request` `approve` 基于 `find_user_by_telegram_id(user_id)`。`cmd_bind` 私聊 + `is_private`。**修复**：`setWebhook secret_token` + 校验 header；`access_token` 改随机独立 + 不入 URL（或 header）；日志脱敏；`update_id` 幂等；限流；admin 校验（H6）。已确认代码；可利用性需 token 泄露（推断）。

### M10. 敏感数据暴露

- **位置**：`TraceLayer::new_for_http()` `lib.rs:330` + `extract_credential` query `auth_data/authorization` `extractors.rs:148-159` + `NodeAuthQuery.token` query + `telegram access_token` query → URI 日志；`v2_admin_audit_log.uri` 存 **完整 `full_path`（含 query）** `admin/mod.rs` `:278` + `extract_raw_credential` `:148-166`（query `auth_data/authorization`）`sanitize_audit_payload` 仅清 `request_data` `:194-216`；`v2_mail_log`；`PersonalAccessToken.token` `skip_serializing` `:94-95`（但 `User.token` **未** `skip_serializing` `models/user.rs:47`，虽不直接返回）；`AdminUserDto.token`；`AdminPaymentDto.config`；`v2_settings` `fetch_config`；`AuthenticatedUser`/`AdminPrincipal` `Serialize`；`AppError::client_message` `Database/Redis/Internal→"服务器错误"` 安全但 `Validation/Business` 透传 + `error` `validation_errors`；`last_login_ip`；`v2_gift_card_usage` ip/UA；`v2_admin_audit_log`
- **证据**：`TraceLayer` 默认记 `uri`（`token=`/`auth_data=`/`access_token=`/`authorization=`），`RUST_LOG=xboard_api=debug`；`v2_admin_audit_log.uri` 存原始 `full_path` 含 query；**不记 body**；`sanitize_audit_payload` 去 key/password/token/secret/`*_key` 但不清 `uri`。`email_password`、`telegram_bot_token`、`server_token`、`secure_path`、`turnstile_secret_key`、`recaptcha_*_secret_key`、`stripe_sk_live`（in v2_payment.config）等存 `v2_settings`/`v2_payment` 明文，admin `fetch_config`/`payment/fetch` 返回。错误消息 `Validation`/`Business`/`NotFound`/`Forbidden`/`TooManyRequests` 透传给用户；`format!("Invalid ... {err}")` 含解析/下游错误（如 `Invalid Alipay private key: {err}`、`Telegram API 错误: {desc}`、`SMTP send error`、`BTCPay ... {err}`、`Stripe API request failed: {err}`、`从支付宝请求失败: {err}`）→ **可能回显下游响应/错误细节**。`User.password* skip_serializing` ✓；`Payment.config` 仅 admin DTO。
- **影响**：secret in logs/db audit；`User` raw `Serialize` 风险；错误回显；admin secret 返回（admin-only）。**修复**：URI `token` 脱敏（tower-http `TraceLayer` `make_span`）；审计 `uri` 去 query；`skip_serializing` `User.token`；DB secret 加密 at rest；错误统一 `服务器错误`；`request_id` 已有。已确认。

### M11. `subtle` 常量时间比较长度短路 + 传统 `md5`/`sha1`/`md5salt` + RSA-SHA1 + `md5(access_token)`

- **位置**：`crypto/mod.rs`；`subtle-2.6.1`；`password.rs`；`payments`；`telegram`；`sha1` ETag；`derive_server_key`。见 H7/M9。已确认。

### M12. Panic DoS 面：无 `CatchPanicLayer` + 散点 `.expect/.unwrap` + 整数溢出（debug panic / release wrap）+ `i64::MIN.abs`

- **位置**：无 `tower_http::catch_panic` `lib.rs`；`unsafe` forbid `Cargo.toml:76-77`；**无 `[profile.release]` `overflow-checks` / `panic=abort`** `Cargo.toml`；`stripe.rs verify_stripe_signature` `(now_ts - ts).abs()` `:67`（`ts` 攻击者 i64 → `now-ts` 溢出 `.abs()` `i64::MIN` panic / wrap **且 `i64::MIN > tol` false**——但需合法签名才到此步，无直接攻击）；`traffic_reset.rs days_in_month/add_months_clamped` `.expect` `:81-82` + `as i32` `:90`；`M8`；`protocols` `caps.get` 安全；`ech.rs` `i64` `mul_gf`（见 M14）；`.unwrap()` ~138（生产多在不可达路径/`Regex::new` 已知/`east_opt`）；`json_with_sha1_etag unwrap_or`；`PaginatedEnvelope`
- **证据**：axum 默认 **不捕获 handler panic**；无 `CatchPanicLayer`；`panic=unwind` 默认；无 `overflow-checks`。单 handler panic → 该连接断、**不杀进程**，但**无任何捕获/日志标准/恢复** + 可被触发（M8 `offset`、`(now-ts)`、`(u+d)`、`days_in_month`）→ **Panic DoS**。`unsafe` 全禁。
- **修复**：`CatchPanicLayer` + `tracing`；`checked_*`/`saturating_*`；`ts` 解析 `saturating_*` + `(now-ts).unsigned_abs` 或 `i128`；`overflow-checks=true` + `panic=abort` 评估；`days_in_month` 不 `expect`。已确认 + 推断。

### M13. 一次性 token 非原子消费 → 并发重放

- **位置**：`passport.rs token_to_login` `cache_get(&temp_key)` `:1074` → `cache_del` `:1089`；`cache_keys::temp_token`；`email_verify_code` `register`/`reset_password` `cache_get`→`cache_del`；`forget_request_limit`
- **影响**：并发同 `verify`/`email_code` 两请求皆读到值 → **两会话/两次重置**。**修复**：Redis `GETDEL`/`SET NX`/Lua。已确认。

### M14. 手写 X25519（`crypto/ech.rs`）非常规加密 + `mul_gf` i64 溢出面 + 自定义 ECH

- **位置**：`crates/core/src/crypto/ech.rs` 全文；`mul_gf` `t[i+j] += a[i]*b[j]` `:100`；`car25519`；`sel25519`；`x25519`；`generate_ech_key_pair`；admin `generateEchKey`
- **证据**：**纯 Rust 手写 RFC7748 X25519**（`FieldElem=[i64;16]`，Montgomery ladder，`sel25519` 常量时间），有 RFC7748 测试向量；**无 `unsafe`**；`rand::rng()` CSPRNG。`mul_gf` i64 累加（TweetNaCl 参考实现风格）。`agent.md` 要求 `rustls` 不禁自研但安全实践不建议。ECH keypair admin-only。`name_len u8` `try_from`。**修复**：用 `x25519-dalek`；增 `curve25519-dalek`。已确认；正确性靠测试，安全边缘未审计（推断）。

### M15. `$app_name` 序列化后字符串替换 + `subscribe_domain`/`Host` 派生 `DOMAIN,...,DIRECT` + 协议输出格式注入

- **位置**：`protocols/helpers.rs render_clash_family_yaml` `serialized.replace("$app_name", app_name)` `:515`；`subscribe_domain`→`DOMAIN,{host_only},DIRECT` `:502-510`；`routes/client.rs resolve_request_origin` `HOST`/`x-forwarded-proto`；`surge/loon/surfboard/quantumult_x/shadowrocket` `parts.push(format!)` + `join(",")`/`join("\n")`；`render_*`；`app_name` admin
- **证据**：YAML 序列化后 `.replace("$app_name", app_name)` **绕过 serde-saphyr 转义**；`app_name` admin 可注入 YAML。`subscribe_domain` 来自 **`Host` header** `extract_host_without_port`，`host_only.split(':').next()`，**逗号未过滤** → `DOMAIN,a,REJECT,DIRECT` 规则注入（自残/本域，HTTP header 不含 `\n`）。Surge/Loon/QuantumultX `name/host/sni/...` **admin** node `name`/`protocol_settings` 逗号/换行 → 行/字段注入到 **用户自己的** 客户端配置。Clash/SingBox 用 serde 序列化较安全。`subscription-userinfo` i64。`content-disposition raw_urlencode(app_name)`。`HeaderValue::from_str` 兜底。
- **影响**：admin → YAML/协议输出注入；用户 `Host` → 自身输出注入；普通用户影响有限。**修复**：`$app_name` 替换前转义/在序列化结构里替换；`host_only` 严格 DNS 校验 + `,`；协议输出转义。已确认；用户侧利用为推断。

### M16. 无 `CatchPanic` + `TimeoutLayer 30s` 不取消已开始 DB 工作 + `JobDispatcher` `spawn_blocking` 缺失 + 内存 job 非持久

- **位置**：`lib.rs TimeoutLayer` `:321-324`；`jobs/queue.rs`；`jobs/lib.rs` `JobDispatcher::spawn(1024,4,3)`；`AsyncJob` 内存；agent.md apalis 建议未用；**`AsyncJob::OrderHandle` 定义未 `dispatch`** `queue.rs:23,96` + `order.rs` 不触发
- **证据**：30s `TimeoutLayer` 返回 408 但**不取消已开始 handler/DB 事务**（`sqlx` future drop → 事务回滚通常，但 DB 仍执行）；job 内存 `mpsc::channel(1024)` 有界 + 重试 backoff，**非持久化**，`OrderHandle` 未用，`check:order` 调度兜底 `STATUS_PROCESSING`；`AsyncJob::TelegramWebhook` 入 job。**修复**：持久化队列（agent.md `apalis-postgres`）；DB `statement_timeout`；`spawn_blocking`；`OrderHandle` 接线或移除。已确认。

---

## 低 (Low) / 信息

- **L1 `secure_path` 校验 + 自定义常量时间比较** `admin/mod.rs constant_time_eq_str` `:29-40` + `admin_service.resolve_secure_path` `:291-303`（默认 `"admin"`，min8 alnum `_-`，设置 `secure_path`/`frontend_admin_path`）+ 404。**自定义 `constant_time_eq_str` 长度短路**（`if ab.len()!=bb.len() return false`）；secure_path 长度可推断（低）。secure_path 是**路径隐藏非认证**；**每个 admin 路由仍 `AdminUser`**。`spa.rs` 同。`original` `Xboard` secure_path 语义。建议用 `subtle`。[已确认]
- **L2 `user_cache` 15s + `invalidate_user` 从未调用** `auth.rs:178-194`. banned/is_admin 变更最长 15s 窗口；token 撤销不缓存。[已确认]
- **L3 `personal_access_tokens` 不校验 `tokenable_type`/`abilities`** `auth.rs find_user_by_sanctum_hash`；schema `tokenable_type NOT NULL DEFAULT`、FK `tokenable_id→v2_user CASCADE`；`abilities '["*"]'`。仅用户 token 可存，但未检查 `App\Models\User`；`abilities` 不强制。会话 1 年。`token` sha256 UNIQUE。`expires_at`。**建议**校验 `tokenable_type` + abilities + 更短 TTL + 撤销。[已确认]
- **L4 `change_user_password_tx`/`reset_user_password` 撤销 Sanctum 会话但无法撤销无状态 JWT**；`reset_security` 不撤销会话；`user.reset_security` 新 `token/uuid`。[已确认]
- **L5 `AuthenticatedUser`/`AdminPrincipal`/`JwtClaims` `Serialize`**；`session_id`. [信息]
- **L6 无 `Content-Security-Policy`/`X-Content-Type-Options`/`X-Frame-Options`/`Strict-Transport-Security`/`Referrer-Policy`**；`spa` `CACHE_CONTROL`，HTML no-cache；CORS permissive H2。`force_https` 仅设置标志未强制重定向。`static` MIME `application/octet-stream` + `nosniff` 缺。[已确认]
- **L7 路径穿越：`safe_join_dist`** `spa.rs` 拒 `..`/Root/Prefix/NUL；`CurDir` ok；**无 `canonicalize`/symlink 检查**；`secure_path` 验证 alnum；`subscribe_path` trim `/`；`WEB_*_DIST` admin。`safe_mode_enable` `is_root_host_allowed`. [已确认；symlink 推断]
- **L8 无 `unsafe`** `workspace.lints.rust.unsafe_code="forbid"`. [已确认]
- **L9 无命令执行**（仅 `std::process::id()`）；`shell_quote` 仅输出 `curl|sudo bash` 字符串 + `shell_quote`；`shell_quote` `'` escaping；H4 `--panel`. [已确认]
- **L10 `email_password`/`telegram_bot_token`/`server_token`/`secure_path`/`*_secret_key`/`stripe_sk_live` 明文存 `v2_settings`/`v2_payment.config`；DB/Redis 无 TLS 选项强制；`.env.example` 示例密码 `xboard_secure_password`.** [已确认]
- **L11 `PaginatedEnvelope` `last_page = (total+per-1)/per`.** [信息]
- **L12 `fetch_invite_details page_size.max(10)` 无上界；`statistical.paginate_stat_user page_size` 无上界；`traffic_reset list_logs per_page.clamp(1,10000)`.** 见 M8. [已确认]
- **L13 `validate_password_input` `chars().count()<8`（“must be greater than 8” 文案错；8 允许）；无最大长度；无复杂度；admin 改密 `<8`；无 HIBP；注册 `email` `<=64`.** [已确认]
- **L14 `login` `validate_password_input` 对登录也校验 `password.len<8`** → 旧短密码用户无法登录；`register` `email_verify` code 6-digit `random_six_digit_code` `100000..=999999`. [已确认]
- **L15 邮箱验证码 `register` 无尝试计数 + `reset` 3 + `captcha` 可选 + `sendEmailVerify` 任意邮箱 → 6 位码暴力 + 邮件轰炸** 见 H1/M13. `reset_password` 3/5min. `constant_time_eq_str`. 码 TTL 300. `email_verify_code` key 与 `forget`/`register` 共享. [已确认]
- **L16 `random_*` CSPRNG `rand::rng()`; `random_hex_32` 16B; `random_six_digit_code`; `random_upper_alphanum`; `generate_order_no` 时间戳+微秒+5位rand (非安全，但 `trade_no` 不需要秘密); invite 8 alnum; `Uuid::new_v4`; machine token `random_hex_32*2`; `reset` token.** [信息]
- **L17 `AppError` `TooManyRequests` 429; `Database/Redis/Internal→"服务器错误"`; `Validation/Business` 透传; `error` validation_errors. `fmt` sanitized.** [已确认] 见 M10.
- **L18 `DefaultBodyLimit 16MiB` + `OptionalFlexibleBody` `to_bytes 16MiB` + `MAX_AUDIT_BODY_BYTES 16MiB` + `multipart` 无 + WS 64MiB; `FlexibleBody` form/json; `DefaultBodyLimit` 应用 `.layer`.** 见 H8. [已确认]
- **L19 `jsonwebtoken` `leeway=60`, `validate_exp`, HS256; `iat` 不校验; `sub: i64`.** [信息]
- **L20 `Sanctum` `reset_password` `DELETE personal_access_tokens WHERE tokenable_id`; `change_user_password_tx` `keep_session`. `reset_user_password`. `resetSecurity`.** [信息]
- **L21 `normalize_email` `COLLATE "C" UNIQUE`; `url::Host::parse` IDNA; `verify_email_suffix`; gmail `+`/`.` `email_gmail_limit_enable`.** [信息]
- **L22 `fetch_knowledge` `process_knowledge_content` `<!--access start-->` 红acts for `show`/`is_available`.** `RE_ACCESS`. [信息]
- **L23 admin `sanitize_audit_payload`.** [信息]
- **L24 `is_root_host_allowed safe_mode`.** [信息]
- **L25 `serde` `deny_unknown_fields` 未用; `serde_json preserve_order`; `Json` sqlx; `serde` safe; `serde-saphyr`.** [信息]
- **L26 `render_placeholders` `{{key|default}}`, vars `escape_html`, `render_default_template`, `Content-Type TEXT_HTML`, `Mailbox::parse`, `lettre`, `SMTP starttls/tls/dangerous`, `email_encryption` default `tls`, `builder_dangerous` for `_` → **plain SMTP allowed** `_ => builder_dangerous(host)`.** `email_host`. [已确认] **`email_encryption` 非 `tls/starttls/ssl` → 明文 SMTP**。H10 SSRF email_host. 
- **L27 `derive_server_key` `md5(timestamp)` → SS2022 server key; `uuid_to_base64`.** [信息]
- **L28 `getV2AppConfig` 公开 `recaptcha_site_key`/`turnstile_site_key`（公钥，可公开）；`is_email_verify`...** [信息]
- **L29 `AsyncJob::NodeUserSync/TrafficFetch/...` in-memory; `NodeRegistry` unbounded; `dashmap`.** [信息]
- **L30 `Docker` non-root, ca-certificates, no `openssl-sys`, `rustls`, `unsafe` forbid, `cargo build --release`, `USER xboard`, `HEALTHCHECK`, `migrations` embedded `sqlx::migrate!`. `docker-compose` no TLS redis/PG, default secrets C1, `.dockerignore`.** [已确认]
- **L31 `admin_ops::cancel_order_tx` vs `order::cancel_order_tx` 锁序; `settle_commissions` N+1; `cancel_expired_pending_orders_tx` per-order tx + LIMIT 200; `run_check_order` `admin_ops.cancel_order_tx` + `open` per order.** [性能] 见 B/C.
- **L32 `OrderService::checkout` `FreeCompleted` `mark_paid_and_open(trade_no, trade_no)`; `prepare_checkout_tx` `total_amount==0`.** [信息]
- **L33 `Payment` `uuid`; `payment.find_payment_by_uuid`; `method eq_ignore_case` + `enable`.** [信息]
- **L34 `stripe` `currency` config; `payment_method_types`; `STRIPE` `metadata[user_id]`.** [信息]
- **L35 `Rate limiting` app `AppError::TooManyRequests`. `register_limit_by_ip`. `password_limit`. `forget`. `invite`. `reset`. `ticket_email_throttle`. `acquire_ticket_email_throttle`. `traffic remind`. `reset`.** 见 H1. [信息]

---

## B. SQL / 数据库

### B1. sqlx 连接池
`crates/core/src/db.rs`. `PgPoolOptions` `max_connections` `DATABASE_MAX_CONNECTIONS` 默认 32、`min_connections` 4、`acquire_timeout=10s`、`idle_timeout=600s`、`max_lifetime=1800s`、`sqlx` `tls-rustls`. `connect(database_url)`. **无 `application_name`,无 `statement_timeout`,无 `after_connect`,无 `test_before_acquire`,无 `max_connections` 上限校验**。`run_migrations` `sqlx::migrate!("../../migrations")`. `.env.example` `DATABASE_URL` `xboard_secure_password`. **建议**：`statement_timeout`, `idle_in_transaction_session_timeout`, `application_name`, `max_connections` vs PG `max_connections`。已确认。**[B]**

### B2. SQL 注入：**未发现** **[已确认]**
- 全部 `sqlx::query / query_as / query_scalar` 运行时 + `.bind($n)`；**无 `sqlx::query!`/`query_as!` 编译期宏**；**无 `format!`/`+` 拼接进 SQL**；唯一 `format!` SQL 是 `QueryBuilder::new(format!("SELECT COUNT(*)::BIGINT {base_from}"))` `pg_store` `base_from` 常量 + `push`/`push_bind`；`push_dynamic_filter` `format!("%...%")` 作**绑定参数**；排序 `ORDER BY` `col` **白名单 match**；`CAST(... AS TEXT)`；`LIMIT/OFFSET` `push_bind`/`$n`；`WHERE id = ANY($1)`/`UNNEST`/`@> jsonb` 绑定；`INSERT/UPDATE` 列名固定字符串 + `QueryBuilder push` 固定 + `push_bind`；`ON CONFLICT` 固定；`LOWER(name)=$1`. `LIKE` 元字符 M7. `push(", show = ")` 等固定。**`raw_str.split_once(':')` op 白名单**. **动态表名：无。** [B2]

### B3. N+1 / 循环内 query **[已确认]** 见 C3. 已有良好 `UNNEST`/`id=ANY`/`GROUP BY`/`JOIN`/`INNER JOIN`/`COUNT(*)`/`EXISTS`/`ON CONFLICT DO UPDATE`. 

### B4. 分页 **[已确认]** 见 M8. `LIMIT/OFFSET` 绑定；keyset `after_id` `batch_check_reset`; `ORDER BY`+`LIMIT`. `LIMIT 200/500/1000/10000`. `list_users_by_scope` **无 LIMIT**（admin bulk/CSV）. `list_visible_knowledge` 无分页. `get_available_users` 全量. `list_orders`... 

### B5. 批量写入 `UNNEST`/`COPY` **[已确认]** `commit_traffic_batch` `UNNEST($1::bigint[],$2,$3)`；`id=ANY`; `ON CONFLICT DO UPDATE`; `cancel ... id=ANY`; settings `upsert` 单事务循环（`upsert_entries` `for ... execute` in `tx`，**非 UNNEST**，建议 `UNNEST`）; `settle_single_order_commission_tx` per-order `tx`; `list` `LIMIT`. `COPY` 未用。`agent.md` 建议 `UNNEST`. **[B5]**

### B6. 事务/锁 **[已确认]** `BEGIN`+`SELECT FOR UPDATE`+状态机+`rows_affected==1`+commit + 全局锁序 + `updated.rows_affected` + 幂等. `FOR UPDATE`. `open_order_inner` `WHERE status=PROCESSING`. `mark_paid_and_open_tx`. `cancel_order_tx`. `create_order_tx`. `gift redeem_tx`. `transfer_commission_tx`. `settle_single_order_commission_tx`. `reset_user_traffic_in_tx`. `assign_order_tx`. `ticket`. **M3/M5** 边缘. `Redis` distributed lock. `admin_ops.cancel` M3. 

### B7. 迁移质量 **[已确认]** 单 `20261201000001_init_schema.sql` 28KB；`CREATE TABLE IF NOT EXISTS`/`CREATE INDEX IF NOT EXISTS`；`CONSTRAINT`; `COLLATE "C"`; `TIMESTAMPTZ`; BIGINT cents/bytes; `*_bps`; JSONB GIN; `NOT NULL DEFAULT`; `ON DELETE CASCADE/SET NULL`; **无 down 迁移**；`_sqlx_migrations`; `IF NOT EXISTS`。`v2_order.plan_id` 无 FK M2；`v2_coupon.code` 无 UNIQUE M1；`callback_no` 无 UNIQUE M2；`v2_server.code` nullable UNIQUE(`type`,code); `v2_settings`... **无 `CHECK` 约束**（balance>=0,u>=0,transfer>=0,status ranges,commission_rate 0..100,discount...）。**建议** CHECK + FK + UNIQUE。 

### B8. 索引 vs 查询 **[已确认]** 大体匹配；缺口见“数据库表/索引清单” + 建议。`v2_order` `trade_no` UNIQUE, `user_status_created`, `status_created`, `commission_sweep`, `invite_user`, `created`,`updated`. `v2_stat_user`/`v2_stat_server` unique+idx. `v2_user` `email` UNIQUE, `token` UNIQUE, `uuid` UNIQUE, `node_available`, `next_reset_at`, `invite`, `telegram`, `t`, `online`, `created`, `plan/group` via `node_available`. `v2_server` GIN `group_ids`, `show_sort`, `machine_enabled`, UNIQUE type+code. `v2_plan`. `v2_payment`. `v2_coupon` `code` (非 UNIQUE M1). `personal_access_tokens` `token` UNIQUE + `tokenable`. `v2_ticket*`. `v2_gift_card*`. `v2_admin_audit_log`. `v2_stat`. `v2_mail_log`. `v2_server_machine*`. `v2_traffic_reset_logs`. 

---

## C. 性能

### C1. 每请求 DB 查询数 / N+1 **[已确认]**
- `PgAuthRepository::find_user_by_id` **moka 15s** `user_cache`（10k）+ `find_user_by_sanctum_hash` `UPDATE...RETURNING` + `find_user_by_id`. 但 `is_admin/banned` 15s 陈旧 L2. 
- `SettingService` **L1 `ArcSwap` 10s + L2 Redis 3600s + L3 PG**；`ensure_loaded` 一次加载全 `v2_settings`；`get_*` 缓存；`refresh_lock`. **moka** `PgAuthRepository`. `PgRedisMailStore` mail tpl Redis. `node`... `touch_node` Redis. `cache`. 
- **N+1**:
  1. `services/admin/mod.rs fetch_users` `for rel { map_user_dto(rel).await }`（`map_user_dto`→`build_subscribe_url`→settings cached，**无 per-row DB**，但 N awaits）；`build_subscribe_url`. 
  2. `admin_ops::settle_commissions` `list_issuing_commission_orders(200)` + `for order { find_user_by_id(inviter) ... per level }` + `settle_single_order_commission_tx` per order. **N+1 + N tx**. 
  3. `order::cancel_expired_pending_orders_tx` `for trade_no { cancel_order_tx }` + `SELECT` `LIMIT 200`. 
  4. `order::list_user_orders` orders + `id=ANY plans`（**已批量**！`plan_map`）+ ... `find_user_order_detail` `payment` + `surplus`. `guest` `list_visible_sellable_plans` + `GROUP BY count`（**已避免 N+1**！注释）. `list_available_servers`... 
  5. `user::fetch_user_servers` `for srv { cache_get(SERVER_..._LAST_CHECK_AT) }` **Redis N+1**（无 MGET）. 
  6. `device::*` `get_alive_list`/`get_users_devices`/`clear_all_node_devices`/`apply_node_device_snapshot` `for uid { load_user_entries / hgetall }` + `sync_user_online_count` `SET NX EX` + `UPDATE` **N+1 Redis + DB**. `load_node_devices` `smembers` + `hgetall` per uid. 
  7. `server::push_device_state_to_node` `find_server_by_id` + `get_available_users` + `get_users_devices`. `broadcast_device_sync_for_node_groups` `for nid { push_device_state_to_node }`. 
  8. `jobs::run_check_traffic_exceeded` `for group { find_servers_for_group }`. 
  9. `admin_ops::process_pending_and_processing_orders` `list_open_or_pending_orders(500)` + per order `cancel/open`. 
  10. `services/admin::send_mass_mail` `list_users_by_scope` + per user `mail.send_email` sequential. `dump_users_csv`. `list_users_by_scope` no LIMIT. 
  11. `jobs::run_send_remind` `for user { send_email; send_message }` sequential; `run_check_server` `send_node_offline_notify`. 
  12. `telegram::send_message_with_admin` `for chat_id { send_message }`. 
  13. `ticket`... `fetch`. 
  14. `services/user::fetch_invite_details`. 
**`UNNEST`/`ANY`/`JOIN`/`GROUP BY` 已广泛用。** **建议**：`MGET`、批量 `id=ANY`、`join`、事务批量、并发 `try_join_all`（`futures_util`）+ `JobDispatcher`. **C1** 

### C2. 缓存 moka **[已确认]** `moka::future::Cache` 1.0.229→moka 0.12.16 `PgAuthRepository` 15s；`SettingService`; **`PlanService`/套餐未单独 moka**（settings + `list_visible...` SQL；agent.md 建议 moka 套餐/公共配置；**红线库存/优惠券/余额不缓存**，确实 `FOR UPDATE`）；`node`... `DeviceState` Redis; `jobs`; `Mail`. **`arc-swap`**. 

### C3. 序列化开销 / clone / alloc **[已确认/推断]**
- `serde_json` `Value` 大量；`Json(Value)`; `clone()`；`Box::pin(async move {})`；`Arc`；`AuthenticatedUser::clone`; `Order.clone`; `payload.clone()` `NodeUserSync`; `Json::clone`; `Full clone` `rel.user`. `SettingService::all` `values.clone()`. `Vec::with_capacity`. `render_*`. `csv`. 
- `protocols` `serialized.replace`. 
- `ApiEnvelope`. `CompressionLayer`. 
- `get_v2_app_config` builds `cfg.clone()` then `serde_json::to_vec(&partial)` for `config_hash`. 
- `moka` `AuthenticatedUser`. 
- **f64**: `AdminUserDto.balance` `u.balance as f64 /100`, `commission_balance as f64`, `handling_fee_percent: Option<f64>`, `cents`→`Value` exact string `format_cents...` 分段; `format_rate_bps_json`; `statistical` `rounded as f64/10`; `Payment`...; `balance_yuan`. **money in i64 core; output f64**; `u.total_bytes - used`. agent.md zero-float core. `parse_yuan_value_to_cents` i128. **建议** output string/cents. 
- `sqlx` `query_as` allocs; `SELECT *`. `SELECT *` everywhere → **wide rows** (e.g. `SELECT * FROM v2_user` incl `password`, `remarks`). `fetch_available_users` selects subset. `v2_user SELECT *`. `JoinedUserRow u.*`. **`password` read for login only; `SELECT *` v2_user elsewhere** `find_user_by_id` `SELECT *`. 

### C4. 异步陷阱 **[已确认]**
- **无 `spawn_blocking`** H9；**无 sync `std::fs`**（`tokio::fs` + `dotenvy` startup); **同步 reqwest 无** (async + rustls + 单例 + timeout); **CPU**: Argon2/Bcrypt, SHA, RSA `rsa` verify (sync), serde, CSV, protocols, YAML, base64, **手写 X25519** M14, regex (linear), `render_*`, `json_with_sha1`, `config_hash`. `bcrypt`/`argon2`. 
- `std::sync::Mutex` jobs (`unwrap_or_else poisoned.into_inner`); `tokio::sync::Mutex` `refresh_lock`. `DashMap`. 
- `tokio::time::timeout` WS auth. `tokio-cron-scheduler`. 
- `futures_util`. 

### C5. 背压与并发 **[已确认]**
- HTTP 无 `ConcurrencyLimit` H1; `DefaultBodyLimit`; `TimeoutLayer` M16; `Compression`. 
- JobDispatcher `mpsc::channel(1024)` `dispatch` backpressure `try_dispatch`, `workers=4`, `attempts=3`, backoff; `run_with_lock` `ttl`. 
- WS `unbounded` H8; `send_to_node` 不阻塞; `NodeRegistry`. 
- sqlx pool `acquire_timeout`. 
- `Semaphore` 无. `agent.md`. 

### C6. jobs 定时任务批量 **[已确认]** `tasks.rs` `run_with_lock` Redis `SET NX EX`+Lua `release token`, 10 cron + heartbeat; `check_order` `list_open_or_pending_orders(500)` + per order; `check_commission` `promote_due` + `list_issuing(200)` + N+1 C1; `check_ticket` `close_stale`; `check_traffic_exceeded` `pop_pending 500` + `id=ANY` + group + per node; `reset_traffic` `batch_check_reset(200)` **keyset loop**; `cleanup_online`; `daily_statistics` `generate_and_upsert_daily_stat`; `send_remind` sequential; `reset_log` `cleanup_historical_logs`; `check_server`. `cancel...LIMIT 200`. `batch_check_reset` clamp 1000. `machine load` `5% cleanup DELETE`. `reset:log`. 

---

## 安全相关依赖版本

来源 `rust-xboard/Cargo.toml` + `Cargo.lock`（锁定精确版本）。`agent.md` 基线已遵守（无 `serde_yaml`，用 `serde-saphyr`；无 `openssl-sys`，`rustls`；`reqwest rustls`；sqlx 0.9.1；axum 0.8.9）。

| Crate | 版本 | 用途/安全备注 |
|---|---|---|
| tokio | 1.54.1 | async; `fs`; `rt-multi-thread`; **无 `spawn_blocking` 使用** |
| axum | 0.8.9 | `ws`,`macros`; `DefaultBodyLimit`; `ConnectInfo`(未接线); **无 CatchPanic** |
| tower | 0.5.3 | `util` |
| tower-http | 0.7.1 (+0.6.11 transitive) | `trace,timeout,limit,compression-gzip,compression-zstd,cors,request-id`; **`limit` 未用 `RequestBodyLimitLayer`; `CorsLayer::permissive`; 无 `catch-panic`; `TimeoutLayer 30s`; request-id UUID; `TraceLayer`** |
| sqlx | 0.9.1 | `runtime-tokio,tls-rustls,postgres,macros,migrate,chrono,json,uuid`; **无编译期 `query!`**; `QueryBuilder`; `migrate!` |
| serde | 1.0.229 | `deny_unknown_fields` 未用 |
| serde_json | 1.0.154 | `preserve_order` |
| serde-saphyr | 2.2.0 | YAML (no serde_yaml) |
| tracing | 0.1.44 | `TraceLayer` URI |
| tracing-subscriber | 0.3.23 | `env-filter,json`; `RUST_LOG`; main 默认 `xboard_api=debug` |
| redis | 1.8.3 | `tokio-comp,connection-manager`; `ConnectionManager`; **无 TLS/auth 默认**; Lua; `GETDEL` 未用 |
| arc-swap | 1.9.5 | `SettingService` |
| moka | 0.12.16 | `future`; `PgAuthRepository` 15s; `SettingService` 共享; |
| bcrypt | 0.19.3 | `$2y$` verify; `DEFAULT_COST=12`; **同步** |
| argon2 | 0.6.0 | Argon2id PHC; `Argon2::default()` m=19456,t=2,p=1; **同步**; no max pw len |
| md-5 | 0.11.0 | EPay/Alipay/MGate/telegram `md5(access_token)`/SS2022/gravatar; legacy pw; **仅遗留协议** |
| sha1 | 0.11.0 (+0.10.7) | ETag; SS2022; Alipay RSA-SHA1 verify; **ETag 非安全** |
| sha2 | 0.11.3 | Sha256/Sha512; `constant_time`; `sha256_hex` token; `hmac` |
| hmac | 0.13.0 | HMAC-SHA256/512; **未用 `Mac::verify_slice`，改 hex+subtle** |
| subtle | 2.6.1 | `ConstantTimeEq`; **slice 长度短路** |
| jsonwebtoken | 12.0.0 | `rust_crypto`; **HS256 only**; `Validation::new(HS256)` exp required +60s leeway; **无 iss/aud/nbf/撤销** |
| rsa | 0.10.0 | `pkcs1v15,sha1`; Alipay RSA2 + **RSA-SHA1**; pure rust no openssl |
| rustls | 0.23.46 | TLS; `ring 0.17.14`; `tls-rustls`; no openssl-sys |
| reqwest | 0.13.5 | `json,form,rustls`; default-features=false; 单例 `Client`; `timeout 30s`; **无 SSRF 出站过滤; `builder_dangerous`?** payment/telegram `Url::parse`; 重定向默认跟随(待校验) |
| lettre | 0.11.24 | `tokio1-rustls-tls,smtp-transport,builder`; `AsyncSmtpTransport`; **`builder_dangerous` plain SMTP for non-tls `email_encryption`**; `Mailbox::parse`; `Credentials`; |
| url | 2.5.9 | `serde`; `Url::parse`; `Host::parse` IDNA; `form_urlencoded` |
| base64 | 0.23.1 (+0.22.1) | SS2022; ECH; RSA |
| rand | 0.10.4 (+0.9.5) | `rng()` CSPRNG; `random_range`; `random`; `fill` |
| uuid | 1.29.3 | `v4`,`serde`; `Uuid::new_v4` |
| regex | 1.13.2 | linear-time (no ReDoS); `RegexBuilder`; `regex::escape`; `parse_delimited_regex`; `Regex::new(...).expect` 已知常量 |
| dashmap | 6.2.1 | `NodeRegistry`,`DeviceStore`,metrics |
| tokio-tungstenite | 0.30.0 | `rustls-tls-webpki-roots`; WS client 未广用; **server WS via axum** |
| tokio-cron-scheduler | 0.15.1 | cron; **分布式锁靠 `RedisDistributedLock`** |
| chrono | 0.4.45 | `serde`; `DateTime<Utc>` TIMESTAMPTZ |
| thiserror | 2.0.21 | `AppError` |
| anyhow | 1.0.105 | `Internal`; `context` |
| dotenvy | 0.15.7 | `.env` |
| utoipa | 6.0.0 + utoipa-axum 0.3.0 | OpenAPI; `security bearer_auth`; **不是 runtime 鉴权** |
| hex | 0.4.3 | |
| zeroize | 1.9.2 | transitive only; **secrets 不显式 zeroize** |
| `[workspace.lints] unsafe_code` | `"forbid"` | **无 unsafe** |
| `[profile]` | — | **无 `[profile.release]`; `overflow-checks` 默认 false(发布); `panic` 默认 unwind; 无 `panic=abort`; `debug-assertions`**; `edition 2024`; `resolver 3`; `opt-level` 默认 |
| Postgres | 17 (docker) | `rustls`; schema BIGINT; `COLLATE "C"`; JSONB; |
| Redis | 7 | `redis-server`; **无 auth/TLS**; appendonly |

**缺失/未启用**：`governor`(agent.md 推荐，未实现)、`CatchPanicLayer`、`tower::limit`、`ConcurrencyLimitLayer`、CSP/HSTS/nosniff、`secure_path`... `cors` 白名单、CSRF(无 cookie 故 N/A)、`apalis`(agent.md 推荐，用 in-memory `JobDispatcher`)、`moka` 套餐缓存(仅设置+用户)、`x25519-dalek`(手写 `ech.rs`)、`zeroize`、`rustls` `secret`... `subtle` `ct_eq` 长度短路、`md5/sha1`(协议要求)。

---

## 数据库表 / 索引清单

来源 `migrations/20261201000001_init_schema.sql`。所有 `id BIGSERIAL PK`；`created_at/updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()`。无 `CHECK` 约束。`v2_*`。

### v2_settings
`id`, `"group" VARCHAR(64)`, `"type" VARCHAR(32)`, `name VARCHAR(128) NOT NULL UNIQUE`, `value TEXT`. **secrets 明文** (`server_token`,`telegram_bot_token`,`email_password`,`secure_path`,`*_secret_key`,`app_url`,`subscribe_url`,...). PK(id); UNIQUE(name). → L1/L2/L3.

### v2_server_group
`id`, `name VARCHAR(255) NOT NULL`. PK.

### v2_server_route
`id`, `remarks VARCHAR(255) NOT NULL`, `match JSONB NOT NULL DEFAULT '[]'`, `action VARCHAR(32) NOT NULL`, `action_value VARCHAR(255)`. PK.

### v2_server_machine
`id`, `name`, `token VARCHAR(64) NOT NULL UNIQUE`, `notes`, `is_active BOOL NOT NULL DEFAULT TRUE`, `last_seen_at TIMESTAMPTZ`, `load_status JSONB`. PK; UNIQUE(token).

### v2_server_machine_load_history
`id`, `machine_id BIGINT NOT NULL REFERENCES v2_server_machine(id) ON DELETE CASCADE`, `cpu_bps INTEGER NOT NULL DEFAULT 0`, `mem_total/used BIGINT`, `disk_total/used BIGINT`, `net_in_speed/net_out_speed BIGINT`, `recorded_at TIMESTAMPTZ NOT NULL DEFAULT NOW()`. PK; `idx_machine_load_history_machine_recorded (machine_id, recorded_at DESC)`. (5% `DELETE` 24h).

### v2_server (11 protocols)
`id`, `"type" VARCHAR(32) NOT NULL`, `code VARCHAR(64)`, `parent_id BIGINT REF v2_server ON DELETE SET NULL`, `machine_id BIGINT REF v2_server_machine ON DELETE SET NULL`, `group_ids JSONB NOT NULL DEFAULT '[]'`, `route_ids JSONB NOT NULL DEFAULT '[]'`, `name`, `rate_bps BIGINT NOT NULL DEFAULT 10000`, `rate_time_enable BOOL NOT NULL DEFAULT FALSE`, `rate_time_ranges JSONB`, `transfer_enable BIGINT`, `u BIGINT NOT NULL DEFAULT 0`, `d BIGINT NOT NULL DEFAULT 0`, `tags JSONB NOT NULL DEFAULT '[]'`, `excludes JSONB`, `ips JSONB`, `host VARCHAR(255) NOT NULL`, `port VARCHAR(32) NOT NULL`, `server_port INTEGER NOT NULL`, `protocol_settings JSONB NOT NULL DEFAULT '{}'`, `custom_outbounds JSONB`, `custom_routes JSONB`, `cert_config JSONB`, `show BOOL NOT NULL DEFAULT FALSE`, `enabled BOOL DEFAULT TRUE`, `sort INTEGER`. **CONSTRAINT uq_v2_server_type_code UNIQUE("type", code)** (nullable code). `idx_v2_server_group_ids_gin (GIN group_ids)`, `idx_v2_server_show_sort (show, sort ASC NULLS LAST)`, `idx_v2_server_machine_enabled (machine_id, enabled)`. **transfer_enable 不限=0/NULL 但 `fetch_available_users` 不处理 M4; `u+d` 无 CHECK M5.**

### v2_plan
`id`, `group_id BIGINT REF v2_server_group ON DELETE SET NULL`, `transfer_enable BIGINT NOT NULL DEFAULT 0`, `name`, `prices JSONB NOT NULL DEFAULT '{}'`, `sell BOOL NOT NULL DEFAULT FALSE`, `speed_limit INTEGER`, `device_limit INTEGER`, `show BOOL NOT NULL DEFAULT FALSE`, `sort INTEGER`, `renew BOOL NOT NULL DEFAULT TRUE`, `content`, `tags JSONB NOT NULL DEFAULT '[]'`, `reset_traffic_method SMALLINT`, `capacity_limit INTEGER`. `idx_v2_plan_show_sell_sort (show, sell, sort ASC NULLS LAST)`. **无 CHECK.**

### v2_user
`id`, `invite_user_id REF v2_user ON DELETE SET NULL`, `parent_id REF v2_user ON DELETE SET NULL`, `telegram_id BIGINT`, `email VARCHAR(64) COLLATE "C" NOT NULL UNIQUE`, `password VARCHAR(255) NOT NULL`, `password_algo VARCHAR(16)`, `password_salt VARCHAR(32)`, `balance BIGINT NOT NULL DEFAULT 0`, `discount INTEGER`, `commission_type SMALLINT NOT NULL DEFAULT 0`, `commission_rate INTEGER`, `commission_auto_check BOOL NOT NULL DEFAULT TRUE`, `commission_balance BIGINT NOT NULL DEFAULT 0`, `t TIMESTAMPTZ`, `u BIGINT NOT NULL DEFAULT 0`, `d BIGINT NOT NULL DEFAULT 0`, `transfer_enable BIGINT NOT NULL DEFAULT 0`, `banned BOOL NOT NULL DEFAULT FALSE`, `is_admin BOOL NOT NULL DEFAULT FALSE`, `is_staff BOOL NOT NULL DEFAULT FALSE`, `last_login_at`, `last_login_ip VARCHAR(128)`, `uuid UUID NOT NULL UNIQUE`, `group_id REF v2_server_group ON DELETE SET NULL`, `plan_id REF v2_plan ON DELETE SET NULL`, `speed_limit INTEGER`, `device_limit INTEGER`, `online_count INTEGER NOT NULL DEFAULT 0`, `last_online_at`, `remind_expire BOOL NOT NULL DEFAULT TRUE`, `remind_traffic BOOL NOT NULL DEFAULT TRUE`, `token VARCHAR(64) NOT NULL UNIQUE`, `expired_at`, `next_reset_at`, `last_reset_at`, `reset_count INTEGER NOT NULL DEFAULT 0`, `remarks`, ... PK; UNIQUE(email,uuid,token). `idx_v2_user_node_available (group_id, banned, expired_at) WHERE banned=FALSE`, `idx_v2_user_next_reset_at WHERE NOT NULL`, `idx_v2_user_invite_user_id WHERE NOT NULL`, `idx_v2_user_telegram_id WHERE NOT NULL`, `idx_v2_user_t (t DESC NULLS LAST)`, `idx_v2_user_online_count (online_count DESC)`, `idx_v2_user_created_at (created_at DESC)`. **无 balance/u/d CHECK M5; password `skip_serializing`; token 未 skip M10.**

### personal_access_tokens (Sanctum)
`id`, `tokenable_type VARCHAR(128) NOT NULL DEFAULT 'App\Models\User'`, `tokenable_id BIGINT NOT NULL REFERENCES v2_user(id) ON DELETE CASCADE`, `name VARCHAR(255) NOT NULL`, `token VARCHAR(64) NOT NULL UNIQUE`, `abilities JSONB NOT NULL DEFAULT '["*"]'`, `last_used_at`, `expires_at`, ... `idx_personal_access_tokens_tokenable (tokenable_type, tokenable_id)`. **token sha256; type 不校验 L3; abilities 不校验; `UPDATE last_used`; `expires_at`; `tokenable_id`.** `reset` `DELETE tokenable_id`.

### v2_payment
`id`, `uuid VARCHAR(36) NOT NULL UNIQUE`, `payment VARCHAR(32) NOT NULL`, `name`, `icon`, `config JSONB NOT NULL DEFAULT '{}'` (**secrets**), `notify_domain VARCHAR(255)`, `handling_fee_fixed BIGINT`, `handling_fee_percent_bps INTEGER`, `enable BOOL NOT NULL DEFAULT FALSE`, `sort INTEGER`. `idx_v2_payment_enable_sort (enable, sort ASC NULLS LAST)`.

### v2_coupon
`id`, `code VARCHAR(64) NOT NULL`, `name`, `"type" SMALLINT NOT NULL`, `value BIGINT NOT NULL`, `show BOOL NOT NULL DEFAULT FALSE`, `limit_use INTEGER`, `limit_use_with_user INTEGER`, `limit_plan_ids JSONB`, `limit_period JSONB`, `started_at/ended_at TIMESTAMPTZ NOT NULL`. **`idx_v2_coupon_code (code)` 非 UNIQUE M1; `code` 无 UNIQUE. `limit_use` 无 CHECK.**

### v2_order
`id`, `invite_user_id REF v2_user ON DELETE SET NULL`, `user_id BIGINT NOT NULL REFERENCES v2_user(id) ON DELETE CASCADE`, `plan_id BIGINT NOT NULL` **无 FK M2**, `coupon_id REF v2_coupon ON DELETE SET NULL`, `payment_id REF v2_payment ON DELETE SET NULL`, `"type" SMALLINT NOT NULL`, `period VARCHAR(32) NOT NULL`, `trade_no VARCHAR(36) NOT NULL UNIQUE`, `callback_no VARCHAR(255)` **无 UNIQUE M2**, `total_amount BIGINT NOT NULL DEFAULT 0`, `handling_amount`, `discount_amount`, `surplus_amount`, `surplus_credit`, `balance_amount`, `surplus_order_ids JSONB`, `status SMALLINT NOT NULL DEFAULT 0`, `commission_status SMALLINT NOT NULL DEFAULT 0`, `commission_balance BIGINT NOT NULL DEFAULT 0`, `actual_commission_balance`, `paid_at`, ... `idx_v2_order_user_status_created (user_id, status, created_at DESC)`, `idx_v2_order_status_created (status, created_at)`, `idx_v2_order_commission_sweep (status, commission_status, updated_at)`, `idx_v2_order_invite_user (invite_user_id, commission_status) WHERE NOT NULL`, `idx_v2_order_created_at (created_at DESC)`, `idx_v2_order_updated_at (updated_at DESC)`. **无 CHECK.**

### v2_invite_code
`id`, `user_id REF v2_user ON DELETE CASCADE`, `code VARCHAR(32) NOT NULL UNIQUE`, `status BOOL NOT NULL DEFAULT FALSE`, `pv INTEGER NOT NULL DEFAULT 0`. `idx_v2_invite_code_user_status (user_id, status)`.

### v2_commission_log
`id`, `invite_user_id REF v2_user ON DELETE CASCADE`, `user_id REF v2_user ON DELETE CASCADE`, `trade_no VARCHAR(36) NOT NULL`, `order_amount BIGINT NOT NULL DEFAULT 0`, `get_amount BIGINT NOT NULL DEFAULT 0`. `idx_v2_commission_log_invite_created (invite_user_id, created_at DESC)`, `idx_v2_commission_log_trade_no (trade_no)`.

### v2_gift_card_template
`id`, `name`, `description`, `"type" SMALLINT NOT NULL`, `status BOOL NOT NULL DEFAULT TRUE`, `conditions JSONB`, `rewards JSONB NOT NULL DEFAULT '{}'`, `limits JSONB`, `special_config JSONB`, `icon`, `background_image`, `theme_color VARCHAR(16) NOT NULL DEFAULT '#1890ff'`, `sort INTEGER NOT NULL DEFAULT 0`, `admin_id BIGINT NOT NULL`, ... `idx_gift_template_type_status ("type", status)`.

### v2_gift_card_code
`id`, `template_id REF v2_gift_card_template ON DELETE CASCADE`, `code VARCHAR(32) NOT NULL UNIQUE`, `batch_id`, `status SMALLINT NOT NULL DEFAULT 0`, `user_id REF v2_user ON DELETE SET NULL`, `used_at`, `expires_at`, `actual_rewards JSONB`, `usage_count INTEGER NOT NULL DEFAULT 0`, `max_usage INTEGER NOT NULL DEFAULT 1`, `metadata`. `idx_gift_code_lookup (code, status, expires_at)`, `idx_gift_code_template_batch (template_id, batch_id)`, `idx_gift_code_user_id WHERE NOT NULL`. `WHERE id AND usage_count<max_usage`.

### v2_gift_card_usage
`id`, `code_id REF v2_gift_card_code ON DELETE CASCADE`, `template_id REF v2_gift_card_template ON DELETE CASCADE`, `user_id REF v2_user ON DELETE CASCADE`, `invite_user_id REF v2_user ON DELETE SET NULL`, `rewards_given JSONB NOT NULL DEFAULT '{}'`, `invite_rewards JSONB`, `user_level_at_use`, `plan_id_at_use`, `multiplier_bps INTEGER NOT NULL DEFAULT 10000`, `ip_address VARCHAR(128)`, `user_agent`, `notes`. `idx_gift_usage_user_created (user_id, created_at DESC)`, `idx_gift_usage_template_created (template_id, created_at DESC)`.

### v2_notice
`id`, `sort`, `title`, `content`, `show BOOL NOT NULL DEFAULT FALSE`, `img_url VARCHAR(512)`, `tags JSONB NOT NULL DEFAULT '[]'`. `idx_v2_notice_show_sort (show, sort ASC NULLS LAST, created_at DESC)`.

### v2_knowledge
`id`, `language VARCHAR(16) NOT NULL`, `category VARCHAR(255) NOT NULL`, `title`, `body`, `sort`, `show BOOL NOT NULL DEFAULT FALSE`. `idx_v2_knowledge_lang_show_sort (language, show, sort ASC NULLS LAST)`. (`ILIKE` 见 M7.)

### v2_ticket
`id`, `user_id REF v2_user ON DELETE CASCADE`, `subject VARCHAR(255) NOT NULL`, `level SMALLINT NOT NULL DEFAULT 0`, `status SMALLINT NOT NULL DEFAULT 0`, `reply_status SMALLINT NOT NULL DEFAULT 0`, `last_reply_user_id BIGINT`, ... `idx_v2_ticket_user_status (user_id, status, updated_at DESC)`, `idx_v2_ticket_status_updated (status, reply_status, updated_at DESC)`. **无 `is_admin` 消息列 H6.**

### v2_ticket_message
`id`, `user_id REF v2_user ON DELETE CASCADE`, `ticket_id REF v2_ticket ON DELETE CASCADE`, `message`, ... `idx_v2_ticket_message_ticket_created (ticket_id, created_at ASC)`. `is_me`. **无 `is_admin`.**

### v2_mail_templates
`id`, `name VARCHAR(64) NOT NULL UNIQUE`, `subject VARCHAR(255) NOT NULL`, `content`. 

### v2_mail_log
`id`, `email VARCHAR(64) NOT NULL`, `subject VARCHAR(255) NOT NULL`, `template_name VARCHAR(64) NOT NULL`, `error`, ... `idx_v2_mail_log_created_at (created_at DESC)`. **email/subject/error 存.**

### v2_subscribe_templates
`id`, `name VARCHAR(64) NOT NULL UNIQUE`, `content`. 

### v2_plugins
`id`, `name`, `code VARCHAR(64) NOT NULL UNIQUE`, `"type" VARCHAR(20) NOT NULL DEFAULT 'feature'`, `version`, `is_enabled BOOL NOT NULL DEFAULT FALSE`, `config JSONB`, `installed_at`. `idx_v2_plugins_type_enabled ("type", is_enabled)`. **`config` secrets; Telegram `v2_plugins code='telegram'`.**

### v2_admin_audit_log
`id`, `admin_id BIGINT NOT NULL`, `action VARCHAR(64) NOT NULL`, `method VARCHAR(10) NOT NULL`, `uri VARCHAR(512) NOT NULL`, `request_data JSONB`, `ip VARCHAR(128)`, ... `idx_v2_admin_audit_log_admin_created (admin_id, created_at DESC)`, `idx_v2_admin_audit_log_action_created (action, created_at DESC)`. **`uri` 存 query M10; `request_data` sanitized; `uri` 截断 512.**

### v2_stat
`id`, `record_at NOT NULL`, `record_type CHAR(1) NOT NULL DEFAULT 'd'`, `order_count INTEGER`, `order_total BIGINT`, `commission_count`, `commission_total`, `paid_count`, `paid_total`, `register_count`, `invite_count`, `transfer_used_total`, ... **CONSTRAINT uq_v2_stat_record UNIQUE(record_type, record_at)**. `idx_v2_stat_record_at (record_at DESC)`. `ON CONFLICT DO UPDATE`.

### v2_stat_user
`id`, `user_id REF v2_user ON DELETE CASCADE`, `server_rate_bps BIGINT NOT NULL DEFAULT 10000`, `u BIGINT NOT NULL DEFAULT 0`, `d BIGINT NOT NULL DEFAULT 0`, `record_type VARCHAR(2) NOT NULL DEFAULT 'd'`, `record_at`, ... **CONSTRAINT uq_v2_stat_user_rate_record UNIQUE(user_id, server_rate_bps, record_type, record_at)**. `idx_v2_stat_user_record_user (record_at DESC, user_id)`, `idx_v2_stat_user_user_record (user_id, record_at DESC)`. `ON CONFLICT DO UPDATE`. `v2_user u/d`... `u+d`. 

### v2_stat_server
`id`, `server_id REF v2_server ON DELETE CASCADE`, `server_type VARCHAR(32) NOT NULL`, `u/d BIGINT NOT NULL DEFAULT 0`, `record_type CHAR(1) NOT NULL DEFAULT 'd'`, `record_at`, ... **CONSTRAINT uq_v2_stat_server_record UNIQUE(server_id, server_type, record_type, record_at)**. `idx_v2_stat_server_record_server (record_at DESC, server_id)`, `idx_v2_stat_server_server_record (server_id, record_at DESC)`. `ON CONFLICT`.

### v2_traffic_reset_logs
`id`, `user_id REF v2_user ON DELETE CASCADE`, `reset_type VARCHAR(50) NOT NULL`, `reset_time`, `old_upload/old_download/old_total`, `new_upload/new_download/new_total`, `trigger_source VARCHAR(50) NOT NULL`, `metadata JSONB`, ... `idx_v2_traffic_reset_logs_user_time (user_id, reset_time DESC)`, `idx_v2_traffic_reset_logs_reset_time (reset_time DESC)`.

**`_sqlx_migrations`.** 

---

## agent.md 符合性要点（针对审计目标）

- **`unsafe` 全禁** ✓ (`unsafe_code=forbid`，无 unsafe 块)；**无命令执行** ✓；**rustls 无 openssl** ✓；**sqlx 0.9.1 + PostgreSQL + migrate** ✓；**不选 `serde_yaml` 用 serde-saphyr** ✓；**整数 cents/bytes/`*_bps` 无 float 核心** ✓（输出 `f64`/`format_hundredths` 仍为兼容）；**`trade_no` 唯一 + DB + `FOR UPDATE` + 状态机 + 幂等** ✓；**`governor`/`moka`/`apalis`/`UNNEST`/`COPY`/`CatchPanic`/`secret`...** 部分或未实现；**`moka` 套餐缓存红线**（库存/优惠券/余额 `FOR UPDATE` 不缓存）✓；**多实例 `onOneServer`+`withoutOverlapping`** Redis lock ✓（但 `cancel_expired...` `LIMIT` vs admin_ops 双路径）；**HMAC 验签** ✓ 但 C2-C4。
- **`agent.md` 强制最新版**：`jsonwebtoken 12.0.0`,`sqlx 0.9.1`,`axum 0.8.9`,`reqwest 0.13.5`,`tower-http 0.7.1`,`argon2 0.6`,`hmac 0.13`,`sha2 0.11`,`rsa 0.10`,`rustls 0.23.46`,`tokio 1.54.1`,`serde-saphyr 2.2`,`moka 0.12.16`,`subtle 2.6.1`,`redis 1.8.3`,`lettre 0.11.24`,`dashmap 6.2.1`. **`POSTGRES` 17. `Rust edition 2024`.**

---

## 建议优先级

1. **C1** 拒绝默认/弱 JWT secret；`docker-compose` `${JWT_SECRET:?}`；强烈考虑**关闭无状态 JWT 分支**或加 `iss/aud/kid/撤销` + 缩短 TTL。 
2. **C2** `VerifiedNotify` 加 `paid_amount+currency`；`mark_paid_and_open_tx` 事务内 `>= order.total_amount+handling_amount` + 币种；各渠道解析。 
3. **C3** Coinbase 仅 `charge:confirmed` + 金额。 
4. **C4** BTCPay 仅 `InvoiceSettled` + `Settled` + 金额。 
5. **H1** `governor`/Redis 多维限流 + `CatchPanicLayer` + `ConcurrencyLimit` + `RequestBodyLimitLayer`. 
6. **H2** CORS 白名单 + 去 `auth_data/authorization` query。 
7. **H3** 可信代理 + `into_make_service_with_connect_info` + `x-forwarded-proto` 校验。 
8. **H4/H5** `app_url` 强制 + 不信 Origin/Host + `redirect` 白名单 + URL-encode + 原子一次性 token。 
9. **H6** `reply_ticket_by_admin` admin 校验 + Telegram 原消息校验 + `is_admin` 列。 
10. **H8** WS 大小上限 + bounded channel + 限流 + 脱敏。 
11. **H9** `spawn_blocking` + 密码长度上限 + 限流。 
12. **H10** SSRF 出站过滤 + scheme 白名单 + `notify_domain` 白名单。 
13. **M1/M2** `v2_coupon.code UNIQUE`, `callback_no`, `v2_order.plan_id FK`, CHECK。 
14. **M4/M5** `transfer_enable=0` + `user_is_subscription_available` + node `group` 过滤 + 幅度限制 + `saturating` + `CHECK`. 
15. **M8** 分页 `clamp` + `saturating_mul`. 
16. **M10** 日志/URI 脱敏 + `skip_serializing token` + 明文 secret 加密 + 错误统一 + HSTS/nosniff/CSP。 
17. **C1(perf)** N+1 + MGET + 批量 + `SELECT` 子集 + `statement_timeout`. 

*(本报告由真实读取 `rust-xboard` 代码生成；行号以审计时源码为准。)*
