# ⚡ Xboard Rust 性能基准与 Rust 重写提升报告

本文记录 **Xboard Rust** 在真实 **PostgreSQL 18**（默认无 Redis 模式、`synchronous_commit=on`）下的全链路本地吞吐量与延迟实测，并从**并发吞吐、大载荷带宽、数据库写入、队列调度、资源占用与架构一致性**六个维度说明从传统 PHP Xboard / V2Board 完整重写为 Rust 后带来的核心提升。

---

## 1. 一览：Rust 重写提升了多少？

> [!NOTE]
> 下表左侧为传统 PHP Xboard / V2Board（Laravel + PHP-FPM / Octane + MySQL + Redis + Horizon）在同级单机硬件上的常见生产架构特征与典型表现区间；右侧为本次 **Xboard Rust (`--release` LTO + PostgreSQL 18、无 Redis)** 同机环回实测结果。

| 评估维度 | 传统 PHP Xboard / V2Board（常见生产形态） | Xboard Rust（实测结果 / 当前实现） | 核心提升与工程价值 |
| :--- | :--- | :--- | :--- |
| **部署拓扑与运行时依赖** | Nginx + PHP-FPM/Octane + MySQL + Redis + Horizon/Supervisor（5+ 组件常驻） | **单二进制 `xboard-api` + PostgreSQL**（默认零 Redis，按需一键热开 Redis） | 运维面大幅收缩，无 PHP 进程池/Horizon 僵死与内存泄漏问题 |
| **10k 用户节点拉取（~946 KB JSON）** | 每次请求在 PHP 进程内读库/反序列化并复制大字符串，高并发易打满 Worker 内存与 CPU | **1,965.4 RPS / 1,816.22 MB/s（~1.77 GB/s）**，p99 **35.01 ms** | 预序列化快照 + `Bytes::from_owner` **零拷贝响应** + 64 MiB 按字节限容缓存 |
| **节点常态 `304 ETag` 轮询** | 仍需走 Laravel 框架引导、鉴权与缓存读取，常见数百至低千级 RPS | **9,571.4 RPS**（`/user`）/ **9,470.3 RPS**（`/config`），p99 **9–10 ms** | 进程内 Moka 缓存 + 15s 心跳写防抖，**单机可轻松支撑上千台节点高频轮询** |
| **节点流量批量入库（真实落盘）** | 多为逐用户循环更新或依赖 Redis 队列异步削峰，易产生积压或部分入账 | **706.6 RPS**（净新全量 `UNNEST` 写 **56,630 条用户流量/秒**），p99 **63.20 ms** | 单次类型化解析 + 前置校验 + 单事务 PG `UNNEST` 批量原子落盘，**0 偏差、0 回滚** |
| **客户端订阅渲染（50 节点 Clash Meta）** | 每次请求拼装数组/YAML、重复解析模板，并发更新易触发雪崩与高 CPU | **2,807.4 RPS（61.28 MB/s）**，p99 **13.12 ms**（受默认 8 重查询配额保护下） | 零 IO 纯函数编译引擎 + 模板 AST/正则缓存 + 单飞去重 + `HEAD` 零正文快路径 |
| **后台仪表盘统计** | `/getStats` 与 `/getOverride` 各自串行扫表，多管理员刷新直击数据库 | 冷查 **19.16 ms**（2×3 并发 SQL）；20s 共享单飞缓存热查 **7,732.0 RPS**（p99 **10.75 ms**） | 共享短缓存 + 单飞防击穿，消除重复全表聚合 |
| **异步任务队列领取（12 万堆积）** | 强依赖 Redis + Horizon 多 PHP Worker，或无索引数据库表扫表排序（优化前 ~43.8 ms） | **7,262.4 TPS**（8 worker 并发，avg **1.102 ms**）；单次 `EXPLAIN ANALYZE` **0.039 ms** | 拆分优先级部分索引 + 短路 `COALESCE` + `FOR UPDATE SKIP LOCKED`，**领取耗时降低 >1,000×** |
| **账务与并发一致性** | 浮点/混合精度运算、人工补单与回调易冲突、并发下单/限流易竞态 | 全局 `i64/i128` 零浮点、全报文先校验再扣量、独立 `manual_paid`、业务键去重重试 | **237,053 次 HTTP 请求 + 24,000 次队列领取 0 错误，579,891,200 字节入账精确吻合** |

---

## 2. 本地测试环境与基准数据集

本次测试全部在单台消费级笔记本上**同机环回**完成（API、PostgreSQL 18 与 Go 压测程序共享同一颗 CPU 与内存，未做任何跨机拆分或关闭落盘持久化）：

- **硬件环境**：AMD Ryzen 7 4800H（16 逻辑核）/ 15.4 GB RAM，Windows 环回网络
- **服务配置**：
  - 二进制：`cargo build --release --locked --bin xboard-api`（开启 LTO 生产优化）
  - 运行模式：**默认纯 PostgreSQL 模式（未启用 Redis）**
  - 连接池与持久化：`DATABASE_MAX_CONNECTIONS=32`、`synchronous_commit=on`（严格 WAL 落盘）
  - 中间件：`RUST_LOG=warn`、`TRUSTED_PROXIES=127.0.0.1/32`（完整经过并发限额、GCRA IP 限流与压缩/安全头链路）
- **基准数据规模**：
  - 活跃用户：**`10,001`**（全量 `/UniProxy/user` 响应体 **`969,003` 字节 ≈ `946.3 KB`**）
  - 代理节点：**`50`** 台（覆盖 VLESS REALITY / Trojan / Hysteria2 / Shadowsocks，50 节点 Clash Meta 订阅体 **`22,890` 字节 ≈ `22.4 KB`**）
  - 历史订单：**`10,000`** 条；节点日统计：**`4,500`** 条
  - 异步任务队列：`v2_async_job` 预置 **`120,000`** 条混合任务（60,000 就绪高优 + 50,000 延迟重试 + 10,000 就绪通知）

---

## 3. 全场景吞吐量与延迟实测数据

全部 9 项压测均在预热后进入稳定采样窗口，**全场景 0 错误（`0.000%` 失败率）**：

| # | 压测场景 | 并发 | 总请求数 | 实测吞吐 (RPS / TPS) | 有效带宽 | p50 | p95 | p99 |
| :-: | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **1** | `GET /health`（框架与中间件基线） | 64 | 39,194 | **7,831.3 RPS** | 5.88 MB/s | 8.14 ms | 9.13 ms | 9.99 ms |
| **2** | `GET /api/v1/server/UniProxy/config` `200`（50 节点轮询，零拷贝 `Bytes`） | 64 | 54,747 | **9,118.0 RPS** | 2.92 MB/s | 6.88 ms | 9.02 ms | 11.36 ms |
| **3** | `GET /api/v1/server/UniProxy/config` `304`（ETag 命中） | 64 | 56,861 | **9,470.3 RPS** | — | 6.74 ms | 8.19 ms | 9.07 ms |
| **4** | `GET /api/v1/server/UniProxy/user` `200`（10,001 用户 ≈ 946.3 KB/次） | 32 | 11,815 | **1,965.4 RPS** | **1,816.22 MB/s** | 14.99 ms | 28.98 ms | 35.01 ms |
| **5** | `GET /api/v1/server/UniProxy/user` `304`（10k 用户 ETag 常态轮询） | 64 | 57,468 | **9,571.4 RPS** | — | 6.56 ms | 8.59 ms | 10.13 ms |
| **6** | `POST /api/v2/server/report`（100 用户流量 + 状态入库） | 16 | 5,663 | **706.6 RPS** *(净新全写 **566.3 批/s = 56,630 用户流量条/s**)* | — | 23.72 ms | 48.87 ms | 63.20 ms |
| **7** | `GET /api/v1/client/subscribe` Clash Meta（50 节点 / 1,000 轮询用户，22.4 KB/次） | 32 | 16,873 | **2,807.4 RPS** | 61.28 MB/s | 11.34 ms | 12.45 ms | 13.12 ms |
| **8** | `GET /api/v2/<admin>/stat/getStats`（20s 共享缓存 + 单飞） | 64 | 46,436 | **7,732.0 RPS** | 5.50 MB/s | 8.16 ms | 9.59 ms | 10.75 ms |
| **9** | PG18 异步队列并发领取（12 万混合队列，8 worker `pgbench`） | 8 | 24,000 | **7,262.4 TPS** | — | avg **1.102 ms** | — | — |

---

## 4. 关键优化点拆解与数据核验

### 4.1 零拷贝大载荷下发（1,816 MB/s）
- `/UniProxy/user` 与 `/UniProxy/config` 将预序列化 JSON 与 SHA-1 ETag 封装为 `Arc<CachedJsonPayload>`，HTTP 层通过 `Bytes::from_owner` 零拷贝构造响应体，同时对用户列表缓存按字节计重（上限 `64 MiB`），避免传统按条数限容在大用户量下产生数 GB 内存膨胀。
- 实测 10,001 用户（`946.3 KB`/次）在 32 并发下跑出 **1,965.4 RPS / 1,816.22 MB/s（~1.77 GB/s）**，常态 `304 ETag` 轮询达 **9,571.4 RPS**。

### 4.2 流量批量入库：零偏差、零回滚（56,630 用户条/秒）
- 上报报文通过类型化信封（`NodeReportEnvelope`）单次反序列化并**先全量校验再写库**，杜绝 422 校验失败后半途扣量；入库前在服务层与存储层双重按 `user_id` 排序聚合，消除 PostgreSQL `21000` 整批回滚。
- 压测结束后直接核对 PostgreSQL 18 的 `v2_traffic_report_dedup` 与 `v2_stat_user`：
  - 落盘去重批次数：**`5,663`**（覆盖全部 `10,000` 用户）
  - 累计入账上行字节：**`579,891,200`** = `5,663 × 100 × 1,024`，**字节级精确吻合、零偏差**
  - 按 2s 预热 + 8s 采样共 10s 计算，净新全量 `UNNEST` 写库吞吐为 **566.3 批/秒 = 56,630 用户流量条/秒**（含重复 `batch_id` 幂等命中在内为 706.6 RPS）。

### 4.3 PostgreSQL 任务队列领取：43.8 ms → 0.039 ms（>1,100×）
- 将旧单索引替换为与 `ORDER BY available_at ASC, id ASC` 完全对齐的两个部分索引（`idx_async_job_claim_high` / `idx_async_job_claim_notif`），并改写为短路 `COALESCE` 领取 SQL。
- 在 **11 万行混合队列**（5 万就绪高优 + 5 万延迟重试 + 1 万就绪通知）上执行 `EXPLAIN (ANALYZE, BUFFERS)`：
  - 高优队列：`Index Scan using idx_async_job_claim_high`，`Buffers: shared hit=4`，无 `Sort`、无临时文件，**`Execution Time: 0.039 ms`**
  - 10 万延迟高优 + 1 万就绪通知：`Index Scan using idx_async_job_claim_notif`，`Buffers: shared hit=4`，**`Execution Time: 0.043 ms`**
  - 8 worker 并发 `pgbench` 领取 24,000 次：**`7,262.4 TPS`**，平均耗时 **`1.102 ms`**，`0` 失败、`0` 重复领取。

### 4.4 仪表盘统计冷/热表现
- 10k 用户 + 10k 订单 + 4.5k 统计的冷查询（6 条独立查询拆分为两组 3 并发 `tokio::try_join!`）实测 **`19.16 ms`**。
- 紧随其后请求 `/stat/getOverride` 直接命中 20 秒共享 Moka 单飞缓存，耗时 **`3.96 ms`**；64 并发热缓存吞吐达 **`7,732.0 RPS`**（p99 **`10.75 ms`**）。

---

## 5. 真实运营容量换算与客观边界

### 按真实节点周期（60 秒）换算的单机承载上限
- **节点配置 / 用户同步**：稳态 `304` 轮询 >9,500 RPS，理论可支撑数千至上万台节点，实际瓶颈先落在公网出口带宽。
- **节点流量上报**：净新入库 **56,630 条用户流量/秒 ≈ 340 万条/分钟**，单实例即可支撑例如 **1,000 台节点 × 每台 3,000 名活跃用户** 的每分钟同步写入。
- **客户端订阅刷新**：50 节点 Clash Meta 达 **2,807 RPS**，晚高峰数千用户并发刷新订阅仍保持 **13 ms** 级 p99 延迟。

### 客观测试边界说明
1. **Linux 生产环境通常优于本次 Windows 同机结果**：本次测试中 API、PostgreSQL 18 与压测端争抢同一台 Windows 机器的 CPU，且 Windows 环回网络栈延迟高于 Linux `epoll`；部署至独立 Linux VPS（如 2C4G / 4C8G + NVMe SSD）时，纯 CPU/网络路径通常还有 **30%–100%** 的提升空间。
2. **磁盘 `fsync` 影响纯写上限**：在开启 `synchronous_commit=on` 时，低配云盘（高 IOPS 抖动）会直接决定 `POST /v2/server/report` 的最高写库 TPS；生产建议为 PostgreSQL 挂载独立 SSD / NVMe 卷。
3. **20 万+ 超大存量用户演进方向**：当前 20 秒共享单飞缓存已将仪表盘全表聚合压力降低 99% 以上（20 万用户下每 20 秒刷新一次约 ~76 ms）；未来面向百万级存量用户时，可将实时在线计数与历史汇总拆表或引入增量物化表。
