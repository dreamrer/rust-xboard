use redis::AsyncCommands;
use redis::aio::ConnectionManager;
use tracing::info;

use crate::error::AppResult;

/// Shared multiplexed async Redis connection manager.
/// Cloning `RedisPool` is cheap and lock-free across Tokio tasks.
#[derive(Clone)]
pub struct RedisPool {
    client: redis::Client,
    manager: ConnectionManager,
}

impl RedisPool {
    pub async fn connect(redis_url: &str) -> AppResult<Self> {
        let client = redis::Client::open(redis_url)?;
        let manager = ConnectionManager::new(client.clone()).await?;
        info!("Redis async ConnectionManager initialized");
        Ok(Self { client, manager })
    }

    pub fn client(&self) -> &redis::Client {
        &self.client
    }

    pub fn connection(&self) -> ConnectionManager {
        self.manager.clone()
    }

    pub async fn ping(&self) -> AppResult<String> {
        let mut conn = self.manager.clone();
        let pong: String = redis::cmd("PING").query_async(&mut conn).await?;
        Ok(pong)
    }

    pub async fn get_string(&self, key: &str) -> AppResult<Option<String>> {
        let mut conn = self.manager.clone();
        let val: Option<String> = conn.get(key).await?;
        Ok(val)
    }

    pub async fn set_string(&self, key: &str, value: &str, ttl_secs: Option<u64>) -> AppResult<()> {
        let mut conn = self.manager.clone();
        match ttl_secs {
            Some(ttl) => {
                let _: () = conn.set_ex(key, value, ttl).await?;
            }
            None => {
                let _: () = conn.set(key, value).await?;
            }
        }
        Ok(())
    }

    pub async fn del(&self, key: &str) -> AppResult<()> {
        let mut conn = self.manager.clone();
        let _: usize = conn.del(key).await?;
        Ok(())
    }

    /// Atomically fetches and deletes `key` in a single server-side Lua execution (`M13` TOCTOU prevention).
    pub async fn get_del(&self, key: &str) -> AppResult<Option<String>> {
        let mut conn = self.manager.clone();
        let val: Option<String> = redis::Script::new(
            "local v = redis.call('GET', KEYS[1]); if v then redis.call('DEL', KEYS[1]) end; return v",
        )
        .key(key)
        .invoke_async(&mut conn)
        .await?;
        Ok(val)
    }

    /// Atomically increments `key` and sets `EXPIRE` on first creation.
    pub async fn incr_with_ttl(&self, key: &str, ttl_secs: u64) -> AppResult<i64> {
        let mut conn = self.manager.clone();
        let count: i64 = redis::Script::new(
            "local c = redis.call('INCR', KEYS[1]); if c == 1 then redis.call('EXPIRE', KEYS[1], ARGV[1]) end; return c",
        )
        .key(key)
        .arg(ttl_secs)
        .invoke_async(&mut conn)
        .await?;
        Ok(count)
    }

    /// Fetches multiple keys in a single `MGET` round-trip (`C1-perf` N+1 fix).
    pub async fn mget_strings(&self, keys: &[String]) -> AppResult<Vec<Option<String>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.manager.clone();
        let vals: Vec<Option<String>> = redis::cmd("MGET").arg(keys).query_async(&mut conn).await?;
        Ok(vals)
    }

    /// Writes multiple `(key, value, ttl_secs)` entries using chunked Redis pipelines.
    pub async fn set_strings_ex_batch(&self, entries: &[(String, String, u64)]) -> AppResult<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut conn = self.manager.clone();
        for chunk in entries.chunks(256) {
            let mut pipe = redis::pipe();
            for (k, v, ttl) in chunk {
                pipe.cmd("SET").arg(k).arg(v).arg("EX").arg((*ttl).max(1)).ignore();
            }
            let _: () = pipe.query_async(&mut conn).await?;
        }
        Ok(())
    }

    /// Deletes multiple keys in a single `DEL` round-trip.
    pub async fn del_many(&self, keys: &[String]) -> AppResult<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut conn = self.manager.clone();
        let _: usize = redis::cmd("DEL").arg(keys).query_async(&mut conn).await?;
        Ok(())
    }

    /// Atomically sets `key` only if absent (`SET key value NX EX ttl`). Returns `true` if acquired.
    pub async fn set_nx_ex(&self, key: &str, value: &str, ttl_secs: u64) -> AppResult<bool> {
        let mut conn = self.manager.clone();
        let res: Option<String> = redis::cmd("SET")
            .arg(key)
            .arg(value)
            .arg("NX")
            .arg("EX")
            .arg(ttl_secs.max(1))
            .query_async(&mut conn)
            .await?;
        Ok(res.as_deref() == Some("OK"))
    }
}
