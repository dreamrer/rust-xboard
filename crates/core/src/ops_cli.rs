use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::crypto::password::hash_password_argon2;
use crate::db::{create_migration_pg_pool, run_migrations};
use crate::error::{AppError, AppResult};
use crate::models::{Server, User, normalize_email};
use crate::redis_pool::RuntimeRedisCache;
use crate::services::guest::plan_transfer_to_bytes;
use crate::services::telegram::TelegramService;
use crate::services::{cache_keys, random_hex_32, validate_and_normalize_email};
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// =============================================================================
// DTOs & Operation Summaries
// =============================================================================

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    pub email: Option<String>,
    pub password: Option<String>,
    pub secure_path: Option<String>,
    pub server_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallSummary {
    pub admin_user_id: i64,
    pub admin_email: String,
    pub admin_password: String,
    pub secure_path: String,
    pub server_token: String,
    pub created_new_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetPasswordSummary {
    pub user_id: i64,
    pub email: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetUsersSummary {
    pub affected_count: usize,
    pub emails: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClearUsersSummary {
    pub deleted_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineServerAlert {
    pub server_id: i64,
    pub server_type: String,
    pub name: String,
    pub host: String,
    pub last_check_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckServerSummary {
    pub checked_count: usize,
    pub offline_alerted: Vec<OfflineServerAlert>,
}

/// Legacy V2Board / Xboard migration bundle (JSON object or merged JSONL records).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LegacyMigrationBundle {
    #[serde(default)]
    pub settings: HashMap<String, Value>,
    #[serde(default)]
    pub server_groups: Vec<LegacyServerGroupRecord>,
    #[serde(default)]
    pub plans: Vec<LegacyPlanRecord>,
    #[serde(default)]
    pub servers: Vec<LegacyServerRecord>,
    #[serde(default)]
    pub users: Vec<LegacyUserRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyServerGroupRecord {
    pub id: i64,
    pub name: String,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyPlanRecord {
    pub id: i64,
    pub group_id: i64,
    pub transfer_enable: i64,
    pub name: String,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    #[serde(default = "default_true")]
    pub show: bool,
    #[serde(default = "default_true")]
    pub sell: bool,
    #[serde(default = "default_true")]
    pub renew: bool,
    pub content: Option<String>,
    pub month_price: Option<i64>,
    pub quarter_price: Option<i64>,
    pub half_year_price: Option<i64>,
    pub year_price: Option<i64>,
    pub two_year_price: Option<i64>,
    pub three_year_price: Option<i64>,
    pub onetime_price: Option<i64>,
    pub reset_price: Option<i64>,
    #[serde(default)]
    pub prices: BTreeMap<String, i64>,
}

impl LegacyPlanRecord {
    pub fn resolved_prices(&self) -> BTreeMap<String, i64> {
        let mut map = self.prices.clone();
        let legacy_pairs = [
            ("monthly", self.month_price),
            ("quarterly", self.quarter_price),
            ("half_yearly", self.half_year_price),
            ("yearly", self.year_price),
            ("two_yearly", self.two_year_price),
            ("three_yearly", self.three_year_price),
            ("onetime", self.onetime_price),
            ("reset_traffic", self.reset_price),
        ];
        for (key, val) in legacy_pairs {
            if let Some(p) = val {
                map.entry(key.to_string()).or_insert(p);
            }
        }
        map
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyServerRecord {
    pub id: i64,
    #[serde(rename = "type")]
    pub server_type: String,
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub group_ids: Value,
    pub name: String,
    /// Legacy string multiplier (e.g. `"1"`, `"1.5"`, `"0.5"`). Converted to exact `rate_bps` (`10000` = `1x`).
    pub rate: Option<String>,
    pub rate_bps: Option<i64>,
    pub host: String,
    pub port: Value,
    pub server_port: i32,
    #[serde(default)]
    pub tags: Value,
    #[serde(default = "empty_json_obj")]
    pub protocol_settings: Value,
    #[serde(default = "default_true")]
    pub show: bool,
    pub sort: Option<i32>,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyUserRecord {
    pub id: Option<i64>,
    pub email: String,
    pub password: String,
    pub password_algo: Option<String>,
    pub password_salt: Option<String>,
    /// Balance in cents (`i64`).
    #[serde(default)]
    pub balance: i64,
    /// Commission balance in cents (`i64`).
    #[serde(default)]
    pub commission_balance: i64,
    #[serde(default)]
    pub u: i64,
    #[serde(default)]
    pub d: i64,
    /// Quota in bytes (`i64`).
    #[serde(default)]
    pub transfer_enable: i64,
    #[serde(default)]
    pub banned: bool,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub is_staff: bool,
    pub uuid: Option<String>,
    pub token: Option<String>,
    pub group_id: Option<i64>,
    pub plan_id: Option<i64>,
    pub expired_at: Option<i64>,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MigrateSummary {
    pub settings_imported: usize,
    pub groups_imported: usize,
    pub plans_imported: usize,
    pub servers_imported: usize,
    pub users_imported: usize,
}

fn default_true() -> bool {
    true
}

fn empty_json_obj() -> Value {
    json!({})
}

/// Parses a decimal multiplier string (`"1.5"` -> `15000`, `"0.25"` -> `2500`) using pure integer math.
pub fn parse_rate_to_bps(raw: &str) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 10_000;
    }
    let (whole_str, frac_str) = match trimmed.split_once('.') {
        Some((w, f)) => (w, f),
        None => (trimmed, ""),
    };
    let whole = whole_str.parse::<i64>().unwrap_or(1).max(0);
    let mut frac_padded = String::with_capacity(4);
    for ch in frac_str.chars().take(4) {
        if ch.is_ascii_digit() {
            frac_padded.push(ch);
        } else {
            break;
        }
    }
    while frac_padded.len() < 4 {
        frac_padded.push('0');
    }
    let frac = frac_padded.parse::<i64>().unwrap_or(0);
    whole.saturating_mul(10_000).saturating_add(frac)
}

fn ts_or_now(ts: Option<i64>) -> DateTime<Utc> {
    ts.filter(|&v| v > 0)
        .and_then(|v| Utc.timestamp_opt(v, 0).single())
        .unwrap_or_else(Utc::now)
}

fn normalize_json_array_values(val: &Value) -> Vec<Value> {
    match val {
        Value::Array(arr) => arr.clone(),
        Value::String(s) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn normalize_json_string_vec(val: &Value) -> Vec<String> {
    match val {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Value::String(s) => serde_json::from_str::<Vec<String>>(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

// =============================================================================
// Store Trait & PostgreSQL + Redis Implementation
// =============================================================================

pub trait OpsCliStore: Send + Sync {
    fn run_db_migrations(&self) -> BoxFuture<'_, AppResult<()>>;

    fn upsert_admin_user<'a>(
        &'a self,
        email: &'a str,
        password_hash: &'a str,
        uuid: Uuid,
        token: &'a str,
    ) -> BoxFuture<'a, AppResult<(i64, bool)>>;

    fn find_user_by_email<'a>(&'a self, email: &'a str) -> BoxFuture<'a, AppResult<Option<User>>>;

    fn reset_user_password<'a>(
        &'a self,
        user_id: i64,
        password_hash: &'a str,
    ) -> BoxFuture<'a, AppResult<()>>;

    fn rotate_all_user_credentials(&self) -> BoxFuture<'_, AppResult<Vec<String>>>;

    fn clear_inactive_users(&self) -> BoxFuture<'_, AppResult<u64>>;

    fn list_all_servers(&self) -> BoxFuture<'_, AppResult<Vec<Server>>>;

    fn get_cache_i64<'a>(&'a self, key: &'a str) -> BoxFuture<'a, AppResult<Option<i64>>>;
    fn delete_cache_key<'a>(&'a self, key: &'a str) -> BoxFuture<'a, AppResult<()>>;

    fn import_legacy_bundle(
        &self,
        bundle: LegacyMigrationBundle,
        settings_to_save: Vec<(String, Option<String>)>,
    ) -> BoxFuture<'_, AppResult<MigrateSummary>>;
}

#[derive(Clone)]
pub struct PgRedisOpsCliStore {
    db: PgPool,
    migration_database_url: Option<String>,
    redis: RuntimeRedisCache,
}

impl PgRedisOpsCliStore {
    pub fn new(db: PgPool, redis: RuntimeRedisCache) -> Self {
        Self {
            db,
            migration_database_url: None,
            redis,
        }
    }

    pub fn with_migration_database_url(mut self, url: Option<String>) -> Self {
        self.migration_database_url = url;
        self
    }
}

impl OpsCliStore for PgRedisOpsCliStore {
    fn run_db_migrations(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            if let Some(ref migration_url) = self.migration_database_url {
                let mig_pool = create_migration_pg_pool(migration_url).await?;
                let mig_res = run_migrations(&mig_pool).await;
                mig_pool.close().await;
                mig_res
            } else {
                run_migrations(&self.db).await
            }
        })
    }

    fn upsert_admin_user<'a>(
        &'a self,
        email: &'a str,
        password_hash: &'a str,
        uuid: Uuid,
        token: &'a str,
    ) -> BoxFuture<'a, AppResult<(i64, bool)>> {
        Box::pin(async move {
            let existing: Option<(i64,)> =
                sqlx::query_as("SELECT id FROM v2_user WHERE email = $1")
                    .bind(email)
                    .fetch_optional(&self.db)
                    .await?;

            if let Some((uid,)) = existing {
                sqlx::query(
                    r#"
                    UPDATE v2_user
                    SET password = $1,
                        password_algo = NULL,
                        password_salt = NULL,
                        is_admin = TRUE,
                        banned = FALSE,
                        updated_at = NOW()
                    WHERE id = $2
                    "#,
                )
                .bind(password_hash)
                .bind(uid)
                .execute(&self.db)
                .await?;
                Ok((uid, false))
            } else {
                let (uid,): (i64,) = sqlx::query_as(
                    r#"
                    INSERT INTO v2_user (
                        email, password, password_algo, password_salt,
                        uuid, token, is_admin, is_staff, banned,
                        created_at, updated_at
                    )
                    VALUES ($1, $2, NULL, NULL, $3, $4, TRUE, FALSE, FALSE, NOW(), NOW())
                    RETURNING id
                    "#,
                )
                .bind(email)
                .bind(password_hash)
                .bind(uuid)
                .bind(token)
                .fetch_one(&self.db)
                .await?;
                Ok((uid, true))
            }
        })
    }

    fn find_user_by_email<'a>(&'a self, email: &'a str) -> BoxFuture<'a, AppResult<Option<User>>> {
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE email = $1")
                .bind(email)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn reset_user_password<'a>(
        &'a self,
        user_id: i64,
        password_hash: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut tx = self.db.begin().await?;
            sqlx::query(
                r#"
                UPDATE v2_user
                SET password = $1,
                    password_algo = NULL,
                    password_salt = NULL,
                    updated_at = NOW()
                WHERE id = $2
                "#,
            )
            .bind(password_hash)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query("DELETE FROM personal_access_tokens WHERE tokenable_id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await?;

            tx.commit().await?;
            Ok(())
        })
    }

    fn rotate_all_user_credentials(&self) -> BoxFuture<'_, AppResult<Vec<String>>> {
        Box::pin(async move {
            const CHUNK_SIZE: i64 = 500;
            let mut last_id: i64 = 0;
            let mut emails = Vec::new();

            loop {
                let mut tx = self.db.begin().await?;
                let users: Vec<(i64, String)> = sqlx::query_as(
                    "SELECT id, email FROM v2_user WHERE id > $1 ORDER BY id ASC LIMIT $2 FOR UPDATE",
                )
                .bind(last_id)
                .bind(CHUNK_SIZE)
                .fetch_all(&mut *tx)
                .await?;

                if users.is_empty() {
                    tx.rollback().await?;
                    break;
                }

                let mut uids = Vec::with_capacity(users.len());
                let mut uuids = Vec::with_capacity(users.len());
                let mut tokens = Vec::with_capacity(users.len());
                for (uid, email) in users {
                    last_id = uid;
                    uids.push(uid);
                    uuids.push(Uuid::new_v4());
                    tokens.push(random_hex_32());
                    emails.push(email);
                }

                sqlx::query(
                    r#"
                    UPDATE v2_user AS u
                    SET uuid = batch.new_uuid, token = batch.new_token, updated_at = NOW()
                    FROM UNNEST($1::bigint[], $2::uuid[], $3::text[]) AS batch(uid, new_uuid, new_token)
                    WHERE u.id = batch.uid
                    "#,
                )
                .bind(&uids)
                .bind(&uuids)
                .bind(&tokens)
                .execute(&mut *tx)
                .await?;

                tx.commit().await?;
            }

            Ok(emails)
        })
    }

    fn clear_inactive_users(&self) -> BoxFuture<'_, AppResult<u64>> {
        Box::pin(async move {
            // Protect staff/admins, accounts with non-zero balances, and accounts that have any
            // business/financial history (orders, commissions, tickets, gift card usages, or invitees).
            let res = sqlx::query(
                r#"
                DELETE FROM v2_user u
                WHERE u.plan_id IS NULL
                  AND u.transfer_enable = 0
                  AND (u.expired_at IS NULL OR u.expired_at = TO_TIMESTAMP(0))
                  AND u.last_login_at IS NULL
                  AND u.is_admin = FALSE
                  AND u.is_staff = FALSE
                  AND u.balance = 0
                  AND u.commission_balance = 0
                  AND NOT EXISTS (SELECT 1 FROM v2_order o WHERE o.user_id = u.id)
                  AND NOT EXISTS (
                      SELECT 1 FROM v2_commission_log c
                      WHERE c.user_id = u.id OR c.invite_user_id = u.id
                  )
                  AND NOT EXISTS (SELECT 1 FROM v2_ticket t WHERE t.user_id = u.id)
                  AND NOT EXISTS (SELECT 1 FROM v2_gift_card_usage g WHERE g.user_id = u.id)
                  AND NOT EXISTS (SELECT 1 FROM v2_user invited WHERE invited.invite_user_id = u.id)
                "#,
            )
            .execute(&self.db)
            .await?;
            Ok(res.rows_affected())
        })
    }

    fn list_all_servers(&self) -> BoxFuture<'_, AppResult<Vec<Server>>> {
        Box::pin(async move {
            let rows: Vec<Server> =
                sqlx::query_as("SELECT * FROM v2_server ORDER BY sort ASC NULLS LAST, id ASC")
                    .fetch_all(&self.db)
                    .await?;
            Ok(rows)
        })
    }

    fn get_cache_i64<'a>(&'a self, key: &'a str) -> BoxFuture<'a, AppResult<Option<i64>>> {
        Box::pin(async move {
            if let Some(raw) = self.redis.get_string(key).await
                && let Ok(v) = raw.trim().parse::<i64>()
            {
                return Ok(Some(v));
            }
            if let Some((_, id_str)) = key.rsplit_once("_LAST_CHECK_AT_")
                && let Ok(server_id) = id_str.parse::<i64>()
            {
                let ts: Option<Option<i64>> = sqlx::query_scalar(
                    "SELECT last_check_at FROM v2_server_runtime_state WHERE server_id = $1",
                )
                .bind(server_id)
                .fetch_optional(&self.db)
                .await?;
                return Ok(ts.flatten());
            }
            Ok(None)
        })
    }

    fn delete_cache_key<'a>(&'a self, key: &'a str) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            self.redis.del(key).await;
            if let Some((_, id_str)) = key.rsplit_once("_LAST_CHECK_AT_")
                && let Ok(server_id) = id_str.parse::<i64>()
            {
                sqlx::query(
                    "UPDATE v2_server_runtime_state SET last_check_at = NULL, updated_at = NOW() WHERE server_id = $1",
                )
                .bind(server_id)
                .execute(&self.db)
                .await?;
            }
            Ok(())
        })
    }

    fn import_legacy_bundle(
        &self,
        bundle: LegacyMigrationBundle,
        settings_to_save: Vec<(String, Option<String>)>,
    ) -> BoxFuture<'_, AppResult<MigrateSummary>> {
        Box::pin(async move {
            let mut tx = self.db.begin().await?;
            let mut summary = MigrateSummary::default();

            if !settings_to_save.is_empty() {
                let mut names = Vec::with_capacity(settings_to_save.len());
                let mut values = Vec::with_capacity(settings_to_save.len());
                for (k, v) in &settings_to_save {
                    names.push(k.clone());
                    values.push(v.clone());
                }
                sqlx::query(
                    r#"
                    INSERT INTO v2_settings (name, value, created_at, updated_at)
                    SELECT u.name, u.value, NOW(), NOW()
                    FROM UNNEST($1::text[], $2::text[]) AS u(name, value)
                    ON CONFLICT (name)
                    DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()
                    "#,
                )
                .bind(&names)
                .bind(&values)
                .execute(&mut *tx)
                .await?;
                summary.settings_imported = settings_to_save.len();
            }

            for grp in &bundle.server_groups {
                let c_at = ts_or_now(grp.created_at);
                let u_at = ts_or_now(grp.updated_at.or(grp.created_at));
                sqlx::query(
                    r#"
                    INSERT INTO v2_server_group (id, name, created_at, updated_at)
                    VALUES ($1, $2, $3, $4)
                    ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, updated_at = EXCLUDED.updated_at
                    "#,
                )
                .bind(grp.id)
                .bind(&grp.name)
                .bind(c_at)
                .bind(u_at)
                .execute(&mut *tx)
                .await?;
                summary.groups_imported += 1;
            }
            if !bundle.server_groups.is_empty() {
                sqlx::query(
                    "SELECT setval(pg_get_serial_sequence('v2_server_group', 'id'), GREATEST((SELECT COALESCE(MAX(id), 1) FROM v2_server_group), 1), true)",
                )
                .execute(&mut *tx)
                .await?;
            }

            for plan in &bundle.plans {
                let prices = plan.resolved_prices();
                let transfer_bytes = plan_transfer_to_bytes(plan.transfer_enable);
                sqlx::query(
                    r#"
                    INSERT INTO v2_plan (
                        id, group_id, transfer_enable, name, prices, speed_limit, device_limit,
                        show, sell, renew, content, tags,
                        created_at, updated_at
                    )
                    VALUES (
                        $1, $2, $3, $4, $5, $6, $7,
                        $8, $9, $10, $11, '[]'::jsonb,
                        NOW(), NOW()
                    )
                    ON CONFLICT (id) DO UPDATE SET
                        group_id = EXCLUDED.group_id,
                        transfer_enable = EXCLUDED.transfer_enable,
                        name = EXCLUDED.name,
                        prices = EXCLUDED.prices,
                        updated_at = NOW()
                    "#,
                )
                .bind(plan.id)
                .bind(plan.group_id)
                .bind(transfer_bytes)
                .bind(&plan.name)
                .bind(sqlx::types::Json(prices))
                .bind(plan.speed_limit)
                .bind(plan.device_limit)
                .bind(plan.show)
                .bind(plan.sell)
                .bind(plan.renew)
                .bind(&plan.content)
                .execute(&mut *tx)
                .await?;
                summary.plans_imported += 1;
            }
            if !bundle.plans.is_empty() {
                sqlx::query(
                    "SELECT setval(pg_get_serial_sequence('v2_plan', 'id'), GREATEST((SELECT COALESCE(MAX(id), 1) FROM v2_plan), 1), true)",
                )
                .execute(&mut *tx)
                .await?;
            }

            // Pass 1: insert/upsert all servers with `parent_id = NULL` so children appearing
            // before their parent in legacy dumps never fail the self-referencing FK.
            for srv in &bundle.servers {
                let rate_bps = srv
                    .rate_bps
                    .unwrap_or_else(|| srv.rate.as_deref().map_or(10_000, parse_rate_to_bps));
                let port_str = match &srv.port {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => "443".to_string(),
                };
                let group_ids = normalize_json_array_values(&srv.group_ids);
                let tags = normalize_json_string_vec(&srv.tags);
                let c_at = ts_or_now(srv.created_at);

                sqlx::query(
                    r#"
                    INSERT INTO v2_server (
                        id, type, parent_id, group_ids, route_ids, name, rate_bps,
                        tags, host, port, server_port, protocol_settings,
                        show, enabled, sort, created_at, updated_at
                    )
                    VALUES (
                        $1, $2, NULL, $3, '[]'::jsonb, $4, $5,
                        $6, $7, $8, $9, $10,
                        $11, TRUE, $12, $13, NOW()
                    )
                    ON CONFLICT (id) DO UPDATE SET
                        type = EXCLUDED.type,
                        parent_id = NULL,
                        group_ids = EXCLUDED.group_ids,
                        name = EXCLUDED.name,
                        rate_bps = EXCLUDED.rate_bps,
                        host = EXCLUDED.host,
                        port = EXCLUDED.port,
                        server_port = EXCLUDED.server_port,
                        protocol_settings = EXCLUDED.protocol_settings,
                        show = EXCLUDED.show,
                        updated_at = NOW()
                    "#,
                )
                .bind(srv.id)
                .bind(srv.server_type.trim().to_ascii_lowercase())
                .bind(sqlx::types::Json(group_ids))
                .bind(&srv.name)
                .bind(rate_bps)
                .bind(sqlx::types::Json(tags))
                .bind(&srv.host)
                .bind(&port_str)
                .bind(srv.server_port)
                .bind(sqlx::types::Json(srv.protocol_settings.clone()))
                .bind(srv.show)
                .bind(srv.sort)
                .bind(c_at)
                .execute(&mut *tx)
                .await?;
                summary.servers_imported += 1;
            }
            // Pass 2: link valid non-self parent references once all servers exist in `v2_server`.
            for srv in &bundle.servers {
                let Some(parent_id) = srv.parent_id.filter(|&pid| pid > 0 && pid != srv.id) else {
                    continue;
                };
                sqlx::query(
                    r#"
                    UPDATE v2_server AS child
                    SET parent_id = parent.id,
                        updated_at = NOW()
                    FROM v2_server AS parent
                    WHERE child.id = $1
                      AND parent.id = $2
                    "#,
                )
                .bind(srv.id)
                .bind(parent_id)
                .execute(&mut *tx)
                .await?;
            }
            if !bundle.servers.is_empty() {
                sqlx::query(
                    "SELECT setval(pg_get_serial_sequence('v2_server', 'id'), GREATEST((SELECT COALESCE(MAX(id), 1) FROM v2_server), 1), true)",
                )
                .execute(&mut *tx)
                .await?;
            }

            for usr in &bundle.users {
                let norm_email = normalize_email(&usr.email);
                if norm_email.is_empty() {
                    continue;
                }
                let uuid = usr
                    .uuid
                    .as_deref()
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .unwrap_or_else(Uuid::new_v4);
                let token = usr
                    .token
                    .as_deref()
                    .filter(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(str::to_string)
                    .unwrap_or_else(random_hex_32);
                let exp_at = usr
                    .expired_at
                    .filter(|&v| v > 0)
                    .and_then(|v| Utc.timestamp_opt(v, 0).single());
                let c_at = ts_or_now(usr.created_at);

                sqlx::query(
                    r#"
                    INSERT INTO v2_user (
                        email, password, password_algo, password_salt,
                        balance, commission_balance, u, d, transfer_enable,
                        banned, is_admin, is_staff, uuid, token,
                        group_id, plan_id, expired_at, created_at, updated_at
                    )
                    VALUES (
                        $1, $2, $3, $4,
                        $5, $6, $7, $8, $9,
                        $10, $11, $12, $13, $14,
                        $15, $16, $17, $18, NOW()
                    )
                    ON CONFLICT (email) DO UPDATE SET
                        balance = EXCLUDED.balance,
                        commission_balance = EXCLUDED.commission_balance,
                        u = EXCLUDED.u,
                        d = EXCLUDED.d,
                        transfer_enable = EXCLUDED.transfer_enable,
                        group_id = EXCLUDED.group_id,
                        plan_id = EXCLUDED.plan_id,
                        expired_at = EXCLUDED.expired_at,
                        updated_at = NOW()
                    "#,
                )
                .bind(&norm_email)
                .bind(&usr.password)
                .bind(&usr.password_algo)
                .bind(&usr.password_salt)
                .bind(usr.balance)
                .bind(usr.commission_balance)
                .bind(usr.u)
                .bind(usr.d)
                .bind(usr.transfer_enable)
                .bind(usr.banned)
                .bind(usr.is_admin)
                .bind(usr.is_staff)
                .bind(uuid)
                .bind(&token)
                .bind(usr.group_id)
                .bind(usr.plan_id)
                .bind(exp_at)
                .bind(c_at)
                .execute(&mut *tx)
                .await?;
                summary.users_imported += 1;
            }

            tx.commit().await?;
            Ok(summary)
        })
    }
}

// =============================================================================
// OpsCliService
// =============================================================================

#[derive(Clone)]
pub struct OpsCliService {
    settings: SettingService,
    telegram: TelegramService,
    store: Arc<dyn OpsCliStore>,
}

impl OpsCliService {
    pub fn new(
        settings: SettingService,
        telegram: TelegramService,
        store: Arc<dyn OpsCliStore>,
    ) -> Self {
        Self {
            settings,
            telegram,
            store,
        }
    }

    pub fn from_pg_redis(
        db: PgPool,
        redis: RuntimeRedisCache,
        settings: SettingService,
        telegram: TelegramService,
    ) -> Self {
        Self::from_pg_redis_with_migrator(db, None, redis, settings, telegram)
    }

    pub fn from_pg_redis_with_migrator(
        db: PgPool,
        migration_database_url: Option<String>,
        redis: RuntimeRedisCache,
        settings: SettingService,
        telegram: TelegramService,
    ) -> Self {
        Self::new(
            settings,
            telegram,
            Arc::new(
                PgRedisOpsCliStore::new(db, redis)
                    .with_migration_database_url(migration_database_url),
            ),
        )
    }

    /// `xboard-cli install` (`XboardInstall.php`).
    pub async fn install(&self, opts: InstallOptions) -> AppResult<InstallSummary> {
        self.store.run_db_migrations().await?;

        let raw_email = opts
            .email
            .or_else(|| std::env::var("ADMIN_ACCOUNT").ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "admin@demo.com".to_string());
        let admin_email = validate_and_normalize_email(&raw_email)
            .ok_or_else(|| AppError::validation("请输入有效的管理员邮箱地址"))?;

        let admin_password = match opts.password.filter(|s| !s.is_empty()) {
            Some(pw) => {
                if pw.chars().count() < 8 {
                    return Err(AppError::validation("管理员密码长度最小为8位字符"));
                }
                pw
            }
            None => random_hex_32(),
        };

        let existing_secure_path = self
            .settings
            .get_opt_string("secure_path")
            .await?
            .map(|s| s.trim().trim_matches('/').to_string())
            .filter(|s| !s.is_empty());
        let secure_path = opts
            .secure_path
            .map(|s| s.trim().trim_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .or(existing_secure_path)
            .unwrap_or_else(|| random_hex_32()[..8].to_string());

        let existing_server_token = self
            .settings
            .get_opt_string("server_token")
            .await?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let server_token = opts
            .server_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or(existing_server_token)
            .unwrap_or_else(random_hex_32);

        let password_hash = hash_password_argon2(&admin_password)?;
        let uuid = Uuid::new_v4();
        let token = random_hex_32();

        let (admin_user_id, created_new_admin) = self
            .store
            .upsert_admin_user(&admin_email, &password_hash, uuid, &token)
            .await?;

        let mut batch = HashMap::new();
        batch.insert(
            "secure_path".to_string(),
            Value::String(secure_path.clone()),
        );
        batch.insert(
            "server_token".to_string(),
            Value::String(server_token.clone()),
        );
        self.settings.save_batch(&batch).await?;

        Ok(InstallSummary {
            admin_user_id,
            admin_email,
            admin_password,
            secure_path,
            server_token,
            created_new_admin,
        })
    }

    /// `xboard-cli reset-password <email> [password]` (`ResetPassword.php`).
    pub async fn reset_password(
        &self,
        email: &str,
        password: Option<&str>,
    ) -> AppResult<ResetPasswordSummary> {
        let norm_email = normalize_email(email);
        if norm_email.is_empty() {
            return Err(AppError::validation("邮箱不能为空"));
        }

        let user = self
            .store
            .find_user_by_email(&norm_email)
            .await?
            .ok_or_else(|| AppError::NotFound("邮箱不存在".to_string()))?;

        let new_password = match password.filter(|s| !s.is_empty()) {
            Some(pw) => {
                if pw.chars().count() < 8 {
                    return Err(AppError::validation("密码长度最小为8位字符"));
                }
                pw.to_string()
            }
            None => random_hex_32(),
        };

        let hash = hash_password_argon2(&new_password)?;
        self.store.reset_user_password(user.id, &hash).await?;

        Ok(ResetPasswordSummary {
            user_id: user.id,
            email: user.email,
            new_password,
        })
    }

    /// `xboard-cli reset-user` (`ResetUser.php`).
    pub async fn reset_all_users(&self) -> AppResult<ResetUsersSummary> {
        let emails = self.store.rotate_all_user_credentials().await?;
        Ok(ResetUsersSummary {
            affected_count: emails.len(),
            emails,
        })
    }

    /// `xboard-cli clear-user` (`ClearUser.php`).
    pub async fn clear_inactive_users(&self) -> AppResult<ClearUsersSummary> {
        let deleted_count = self.store.clear_inactive_users().await?;
        Ok(ClearUsersSummary { deleted_count })
    }

    /// `xboard-cli check-server` (`CheckServer.php`).
    pub async fn check_offline_servers(&self, now_ts: i64) -> AppResult<CheckServerSummary> {
        let servers = self.store.list_all_servers().await?;
        let mut checked_count = 0usize;
        let mut offline_alerted = Vec::new();

        for srv in servers {
            if srv.parent_id.is_some() {
                continue;
            }
            checked_count += 1;
            let check_key = cache_keys::server_last_check_at(&srv.server_type, srv.id);
            if let Some(last_check) = self.store.get_cache_i64(&check_key).await?
                && last_check > 0
                && (now_ts - last_check) > 1800
            {
                let message = format!(
                    "节点掉线通知\r\n----\r\n节点名称：{}\r\n节点地址：{}\r\n",
                    srv.name, srv.host
                );
                let _ = self
                    .telegram
                    .send_message_with_admin(&message, false)
                    .await?;
                self.store.delete_cache_key(&check_key).await?;
                offline_alerted.push(OfflineServerAlert {
                    server_id: srv.id,
                    server_type: srv.server_type,
                    name: srv.name,
                    host: srv.host,
                    last_check_at: last_check,
                });
            }
        }

        Ok(CheckServerSummary {
            checked_count,
            offline_alerted,
        })
    }

    /// `xboard-cli migrate-from-v2b` (`MigrateFromV2b.php` + JSON/JSONL data importer).
    pub async fn migrate_from_v2b(
        &self,
        raw_json: &str,
        overwrite_settings: bool,
    ) -> AppResult<MigrateSummary> {
        let trimmed = raw_json.trim();
        if trimmed.is_empty() {
            return Err(AppError::validation("迁移数据文件内容为空"));
        }

        let bundle: LegacyMigrationBundle = serde_json::from_str(trimmed).map_err(|err| {
            AppError::validation(format!("解析迁移 JSON 数据失败: {err}"))
        })?;

        let existing = self.settings.all().await?;
        let mut settings_entries: Vec<(String, Option<String>)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (k, v) in &bundle.settings {
            let lower = k.trim().to_ascii_lowercase();
            if lower.is_empty() || !seen.insert(lower.clone()) {
                continue;
            }
            if !overwrite_settings && existing.contains_key(&lower) {
                continue;
            }
            settings_entries.push((lower, SettingService::encode_setting_value(v)));
        }

        // Persist settings and all legacy entities inside ONE atomic PostgreSQL transaction.
        // Only flush the settings cache after the full migration commits cleanly.
        let summary = self
            .store
            .import_legacy_bundle(bundle, settings_entries)
            .await?;
        if summary.settings_imported > 0 {
            self.settings.flush().await?;
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_bps_parser_is_exact_integer_math() {
        assert_eq!(parse_rate_to_bps("1"), 10_000);
        assert_eq!(parse_rate_to_bps("1.5"), 15_000);
        assert_eq!(parse_rate_to_bps("0.25"), 2_500);
        assert_eq!(parse_rate_to_bps("2.125"), 21_250);
    }

    #[test]
    fn migration_files_and_compose_enforce_security_and_length_invariants() {
        let m2 = include_str!("../../../migrations/20261201000002_security_and_constraints.sql");
        assert!(
            m2.contains("LEFT(rec.code, GREATEST(0, 64 - LENGTH(suffix))) || suffix")
                && m2.contains("SELECT 1 FROM v2_coupon WHERE code = candidate AND id <> rec.id"),
            "coupon deduplication migration must probe collision-free codes within VARCHAR(64)"
        );
        assert!(
            m2.contains("LEFT(rec.callback_no, GREATEST(0, 255 - LENGTH(suffix))) || suffix")
                && m2.contains("callback_no = candidate"),
            "callback_no deduplication migration must probe collision-free values within VARCHAR(255)"
        );

        let m8 = include_str!("../../../migrations/20261201000008_manual_paid_flag.sql");
        assert!(m8.contains("ADD COLUMN IF NOT EXISTS manual_paid BOOLEAN NOT NULL DEFAULT FALSE"));

        let m4 = include_str!("../../../migrations/20261201000004_hardening_and_indexes.sql");
        assert!(m4.contains("fk_v2_order_user_id_restrict"));
        assert!(m4.contains("fk_v2_commission_log_user_id_restrict"));
        assert!(m4.contains("fk_v2_commission_log_invite_user_id_restrict"));
        assert!(m4.contains("uq_v2_user_telegram_id"));
        assert!(m4.contains("idx_v2_user_plan_expired"));
        assert!(m4.contains("idx_v2_order_plan_pending_user"));
        assert!(m4.contains("idx_v2_order_paid_effective_at"));
        assert!(m4.contains("v2_traffic_report_dedup"));
        assert!(m4.contains("lease_token"));

        let compose = include_str!("../../../docker-compose.yml");
        assert!(
            !compose.contains("./migrations:/docker-entrypoint-initdb.d"),
            "docker-compose must not double-mount raw SQLx migrations into initdb"
        );
        assert!(
            compose.contains("xboard_app") && compose.contains("MIGRATION_DATABASE_URL"),
            "docker-compose must run xboard-rust as least-privilege role xboard_app"
        );
    }
}
