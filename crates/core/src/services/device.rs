use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::Utc;
use dashmap::DashMap;
use redis::AsyncCommands;
use sqlx::PgPool;

use crate::error::AppResult;
use crate::redis_pool::RedisPool;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const DEVICE_PREFIX: &str = "user_devices:";
const DEVICE_TTL_SECS: i64 = 300;
const DB_THROTTLE_SECS: u64 = 10;

/// Strips `:port` suffix from IPv4 (`"1.2.3.4:12345"` -> `"1.2.3.4"`) and bracketed IPv6
/// (`"[2001:db8::1]:443"` -> `"2001:db8::1"`), matching `DeviceStateService::normalizeIP`.
pub fn normalize_device_ip(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((ipv6, port_str)) = rest.rsplit_once("]:")
        && !port_str.is_empty()
        && port_str.bytes().all(|b| b.is_ascii_digit())
    {
        return ipv6.to_string();
    }

    // IPv4:port (exactly one colon and valid dotted quad prefix)
    if let Some((ip_part, port_part)) = trimmed.rsplit_once(':')
        && !ip_part.contains(':')
        && ip_part.split('.').count() == 4
        && ip_part
            .split('.')
            .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
        && !port_part.is_empty()
        && port_part.bytes().all(|b| b.is_ascii_digit())
    {
        return ip_part.to_string();
    }

    trimmed.to_string()
}

/// Storage backend for cross-node user device tracking (`user_devices:{uid}`).
pub trait DeviceStore: Send + Sync {
    /// Returns all `(field, unix_timestamp)` pairs for a user (`field` = `"{node_id}:{ip}"`).
    fn load_user_entries(&self, user_id: i64) -> BoxFuture<'_, AppResult<HashMap<String, i64>>>;

    /// Replaces `node_id`'s entries for `user_id` with `ips` at `now_ts` and refreshes TTL.
    fn replace_user_node_ips<'a>(
        &'a self,
        user_id: i64,
        node_id: i64,
        ips: &'a [String],
        now_ts: i64,
    ) -> BoxFuture<'a, AppResult<()>>;

    /// Returns all active `{user_id -> [ip, ...]}` entries previously reported by `node_id`.
    fn load_node_devices(&self, node_id: i64) -> BoxFuture<'_, AppResult<BTreeMap<i64, Vec<String>>>>;

    /// Removes all entries belonging to `node_id` for `user_id`.
    fn remove_user_node_ips(&self, node_id: i64, user_id: i64) -> BoxFuture<'_, AppResult<()>>;

    /// Updates `v2_user.online_count` and `last_online_at` (with optional throttle).
    fn sync_user_online_count(&self, user_id: i64, count: u32) -> BoxFuture<'_, AppResult<()>>;
}

/// Production Redis + PostgreSQL implementation of `DeviceStore`.
pub struct PgRedisDeviceStore {
    db: PgPool,
    redis: RedisPool,
}

impl PgRedisDeviceStore {
    pub fn new(db: PgPool, redis: RedisPool) -> Self {
        Self { db, redis }
    }

    fn user_key(user_id: i64) -> String {
        format!("{DEVICE_PREFIX}{user_id}")
    }

    fn node_users_index_key(node_id: i64) -> String {
        format!("node_device_users:{node_id}")
    }
}

impl DeviceStore for PgRedisDeviceStore {
    fn load_user_entries(&self, user_id: i64) -> BoxFuture<'_, AppResult<HashMap<String, i64>>> {
        Box::pin(async move {
            let mut conn = self.redis.connection();
            let raw: HashMap<String, i64> = conn.hgetall(Self::user_key(user_id)).await?;
            Ok(raw)
        })
    }

    fn replace_user_node_ips<'a>(
        &'a self,
        user_id: i64,
        node_id: i64,
        ips: &'a [String],
        now_ts: i64,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut conn = self.redis.connection();
            let ukey = Self::user_key(user_id);
            let nkey = Self::node_users_index_key(node_id);
            let prefix = format!("{node_id}:");

            let existing_fields: Vec<String> = conn.hkeys(&ukey).await?;
            let stale: Vec<String> = existing_fields
                .into_iter()
                .filter(|f| f.starts_with(&prefix))
                .collect();
            if !stale.is_empty() {
                let _: usize = conn.hdel(&ukey, stale).await?;
            }

            if ips.is_empty() {
                let _: usize = conn.srem(&nkey, user_id).await?;
            } else {
                let pairs: Vec<(String, i64)> = ips
                    .iter()
                    .map(|ip| (format!("{node_id}:{ip}"), now_ts))
                    .collect();
                let _: () = conn.hset_multiple(&ukey, &pairs).await?;
                let _: bool = conn.expire(&ukey, DEVICE_TTL_SECS).await?;
                let _: usize = conn.sadd(&nkey, user_id).await?;
                let _: bool = conn.expire(&nkey, DEVICE_TTL_SECS * 2).await?;
            }
            Ok(())
        })
    }

    fn load_node_devices(&self, node_id: i64) -> BoxFuture<'_, AppResult<BTreeMap<i64, Vec<String>>>> {
        Box::pin(async move {
            let mut conn = self.redis.connection();
            // Secondary set `node_device_users:{node_id}` avoids expensive `KEYS user_devices:*` blocking Redis!
            let user_ids: Vec<i64> = conn.smembers(Self::node_users_index_key(node_id)).await?;
            let prefix = format!("{node_id}:");
            let mut out = BTreeMap::new();

            for uid in user_ids {
                let data: HashMap<String, i64> = conn.hgetall(Self::user_key(uid)).await?;
                let mut ips = Vec::new();
                for field in data.keys() {
                    if let Some(ip) = field.strip_prefix(&prefix) {
                        ips.push(ip.to_string());
                    }
                }
                if !ips.is_empty() {
                    out.insert(uid, ips);
                }
            }
            Ok(out)
        })
    }

    fn remove_user_node_ips(&self, node_id: i64, user_id: i64) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut conn = self.redis.connection();
            let ukey = Self::user_key(user_id);
            let prefix = format!("{node_id}:");
            let fields: Vec<String> = conn.hkeys(&ukey).await?;
            let matching: Vec<String> = fields
                .into_iter()
                .filter(|f| f.starts_with(&prefix))
                .collect();
            if !matching.is_empty() {
                let _: usize = conn.hdel(&ukey, matching).await?;
            }
            let _: usize = conn.srem(Self::node_users_index_key(node_id), user_id).await?;
            Ok(())
        })
    }

    fn sync_user_online_count(&self, user_id: i64, count: u32) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let throttle_key = format!("device:db_throttle:{user_id}");
            let mut conn = self.redis.connection();
            let acquired: Option<String> = redis::cmd("SET")
                .arg(&throttle_key)
                .arg("1")
                .arg("NX")
                .arg("EX")
                .arg(DB_THROTTLE_SECS)
                .query_async(&mut conn)
                .await?;

            if acquired.is_some() {
                sqlx::query(
                    "UPDATE v2_user SET online_count = $1, last_online_at = NOW() WHERE id = $2",
                )
                .bind(i32::try_from(count).unwrap_or(i32::MAX))
                .bind(user_id)
                .execute(&self.db)
                .await?;
            }
            Ok(())
        })
    }
}

/// Lock-free `DashMap` in-memory implementation of `DeviceStore` for deterministic unit & WS tests.
#[derive(Default)]
pub struct InMemoryDeviceStore {
    /// `user_id -> ("{node_id}:{ip}" -> timestamp)`
    entries: DashMap<i64, HashMap<String, i64>>,
    pub online_counts: DashMap<i64, u32>,
}

impl DeviceStore for InMemoryDeviceStore {
    fn load_user_entries(&self, user_id: i64) -> BoxFuture<'_, AppResult<HashMap<String, i64>>> {
        let map = self
            .entries
            .get(&user_id)
            .map(|r| r.value().clone())
            .unwrap_or_default();
        Box::pin(async move { Ok(map) })
    }

    fn replace_user_node_ips<'a>(
        &'a self,
        user_id: i64,
        node_id: i64,
        ips: &'a [String],
        now_ts: i64,
    ) -> BoxFuture<'a, AppResult<()>> {
        let prefix = format!("{node_id}:");
        let mut entry = self.entries.entry(user_id).or_default();
        entry.retain(|k, _| !k.starts_with(&prefix));
        for ip in ips {
            entry.insert(format!("{node_id}:{ip}"), now_ts);
        }
        drop(entry);
        Box::pin(async { Ok(()) })
    }

    fn load_node_devices(&self, node_id: i64) -> BoxFuture<'_, AppResult<BTreeMap<i64, Vec<String>>>> {
        let prefix = format!("{node_id}:");
        let mut out = BTreeMap::new();
        for item in &self.entries {
            let uid = *item.key();
            let mut ips: Vec<String> = item
                .value()
                .keys()
                .filter_map(|f| f.strip_prefix(&prefix).map(str::to_string))
                .collect();
            ips.sort();
            if !ips.is_empty() {
                out.insert(uid, ips);
            }
        }
        Box::pin(async move { Ok(out) })
    }

    fn remove_user_node_ips(&self, node_id: i64, user_id: i64) -> BoxFuture<'_, AppResult<()>> {
        let prefix = format!("{node_id}:");
        if let Some(mut entry) = self.entries.get_mut(&user_id) {
            entry.retain(|k, _| !k.starts_with(&prefix));
        }
        Box::pin(async { Ok(()) })
    }

    fn sync_user_online_count(&self, user_id: i64, count: u32) -> BoxFuture<'_, AppResult<()>> {
        self.online_counts.insert(user_id, count);
        Box::pin(async { Ok(()) })
    }
}

/// Cross-node online device state manager (`App\Services\DeviceStateService`).
#[derive(Clone)]
pub struct DeviceStateService {
    store: Arc<dyn DeviceStore>,
}

impl DeviceStateService {
    pub fn new(store: Arc<dyn DeviceStore>) -> Self {
        Self { store }
    }

    pub fn from_pg_redis(db: PgPool, redis: RedisPool) -> Self {
        Self::new(Arc::new(PgRedisDeviceStore::new(db, redis)))
    }

    /// Records the active IP set of `user_id` on `node_id` (used by HTTP `/alive` and WS `report.devices`).
    /// Enforces `<= 64` unique IPs per user/node and `<= 64` bytes per IP string (`H8`).
    pub async fn set_devices(&self, user_id: i64, node_id: i64, raw_ips: &[String]) -> AppResult<()> {
        let now_ts = Utc::now().timestamp();
        let mut deduped = BTreeSet::new();
        for ip in raw_ips.iter().take(64) {
            let norm = normalize_device_ip(ip);
            if !norm.is_empty()
                && norm.len() <= 64
                && !norm.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
            {
                deduped.insert(norm);
            }
        }
        let normalized_vec: Vec<String> = deduped.into_iter().collect();
        self.store
            .replace_user_node_ips(user_id, node_id, &normalized_vec, now_ts)
            .await?;

        let total = self.get_device_count(user_id).await?;
        self.store.sync_user_online_count(user_id, total).await?;
        Ok(())
    }

    pub async fn get_node_devices(&self, node_id: i64) -> AppResult<BTreeMap<i64, Vec<String>>> {
        self.store.load_node_devices(node_id).await
    }

    pub async fn remove_node_devices(&self, node_id: i64, user_id: i64) -> AppResult<()> {
        self.store.remove_user_node_ips(node_id, user_id).await?;
        let total = self.get_device_count(user_id).await?;
        self.store.sync_user_online_count(user_id, total).await
    }

    /// Clears all device records reported by `node_id` (invoked on WS connect/disconnect).
    pub async fn clear_all_node_devices(&self, node_id: i64) -> AppResult<Vec<i64>> {
        let old = self.store.load_node_devices(node_id).await?;
        let affected: Vec<i64> = old.keys().copied().collect();
        for &uid in &affected {
            self.store.remove_user_node_ips(node_id, uid).await?;
            let total = self.get_device_count(uid).await?;
            self.store.sync_user_online_count(uid, total).await?;
        }
        Ok(affected)
    }

    /// Applies a full per-node device snapshot diff (`NodeEventHandlers::handleDeviceReport`).
    pub async fn apply_node_device_snapshot(
        &self,
        node_id: i64,
        reported: &BTreeMap<i64, Vec<String>>,
    ) -> AppResult<()> {
        let old = self.store.load_node_devices(node_id).await?;
        for &old_uid in old.keys() {
            if !reported.contains_key(&old_uid) {
                self.remove_node_devices(node_id, old_uid).await?;
            }
        }
        for (&uid, ips) in reported {
            self.set_devices(uid, node_id, ips).await?;
        }
        Ok(())
    }

    /// Deduplicated active IP count across all nodes within the 300s TTL window.
    pub async fn get_device_count(&self, user_id: i64) -> AppResult<u32> {
        let entries = self.store.load_user_entries(user_id).await?;
        let now_ts = Utc::now().timestamp();
        let mut unique_ips = BTreeSet::new();

        for (field, ts) in entries {
            if now_ts.saturating_sub(ts) <= DEVICE_TTL_SECS
                && let Some((_, ip)) = field.split_once(':')
                && !ip.is_empty()
            {
                unique_ips.insert(ip.to_string());
            }
        }
        Ok(u32::try_from(unique_ips.len()).unwrap_or(u32::MAX))
    }

    /// Builds the `alive` map for `GET alivelist` (using `BTreeMap<String, u32>` so empty = `{}`).
    pub async fn get_alive_list(&self, user_ids: &[i64]) -> AppResult<BTreeMap<String, u32>> {
        let mut out = BTreeMap::new();
        for &uid in user_ids {
            let cnt = self.get_device_count(uid).await?;
            if cnt > 0 {
                out.insert(uid.to_string(), cnt);
            }
        }
        Ok(out)
    }

    /// Builds `{user_id -> [ip1, ip2, ...]}` for WS `sync.devices` broadcasts.
    pub async fn get_users_devices(
        &self,
        user_ids: &[i64],
    ) -> AppResult<BTreeMap<String, Vec<String>>> {
        let now_ts = Utc::now().timestamp();
        let mut out = BTreeMap::new();

        for &uid in user_ids {
            let entries = self.store.load_user_entries(uid).await?;
            let mut ips = BTreeSet::new();
            for (field, ts) in entries {
                if now_ts.saturating_sub(ts) <= DEVICE_TTL_SECS
                    && let Some((_, ip)) = field.split_once(':')
                    && !ip.is_empty()
                {
                    ips.insert(ip.to_string());
                }
            }
            if !ips.is_empty() {
                out.insert(uid.to_string(), ips.into_iter().collect());
            }
        }
        Ok(out)
    }
}
