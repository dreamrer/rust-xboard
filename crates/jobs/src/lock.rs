use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tracing::warn;
use uuid::Uuid;
use xboard_core::error::AppResult;
use xboard_core::redis_pool::RedisPool;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Distributed lock abstraction guaranteeing `onOneServer()` + `withoutOverlapping()`
/// semantics across horizontally scaled `xboard-api` replicas.
pub trait DistributedLock: Send + Sync {
    /// Attempts to acquire `key` for `ttl_secs`. Returns `Some(token)` if acquired,
    /// or `None` if another worker currently holds the lock.
    fn acquire(&self, key: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<Option<String>>>;

    /// Atomically releases `key` only if its stored value still equals `token`.
    fn release(&self, key: &str, token: &str) -> BoxFuture<'_, AppResult<()>>;
}

/// Redis-backed distributed lock using `SET key token NX EX ttl` + atomic Lua release.
#[derive(Clone)]
pub struct RedisDistributedLock {
    redis: RedisPool,
}

impl RedisDistributedLock {
    pub fn new(redis: RedisPool) -> Self {
        Self { redis }
    }
}

const RELEASE_LOCK_LUA: &str = r#"
if redis.call("GET", KEYS[1]) == ARGV[1] then
    return redis.call("DEL", KEYS[1])
else
    return 0
end
"#;

impl DistributedLock for RedisDistributedLock {
    fn acquire(&self, key: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<Option<String>>> {
        let key_owned = key.to_string();
        let token = Uuid::new_v4().to_string();
        let ttl = ttl_secs.max(1);
        Box::pin(async move {
            let mut conn = self.redis.connection();
            let result: Option<String> = redis::cmd("SET")
                .arg(&key_owned)
                .arg(&token)
                .arg("NX")
                .arg("EX")
                .arg(ttl)
                .query_async(&mut conn)
                .await?;
            if result.as_deref() == Some("OK") {
                Ok(Some(token))
            } else {
                Ok(None)
            }
        })
    }

    fn release(&self, key: &str, token: &str) -> BoxFuture<'_, AppResult<()>> {
        let key_owned = key.to_string();
        let token_owned = token.to_string();
        Box::pin(async move {
            let mut conn = self.redis.connection();
            let _: i64 = redis::Script::new(RELEASE_LOCK_LUA)
                .key(&key_owned)
                .arg(&token_owned)
                .invoke_async(&mut conn)
                .await?;
            Ok(())
        })
    }
}

/// In-memory lock implementation for unit tests and single-node test harnesses.
#[derive(Default, Clone)]
pub struct InMemoryDistributedLock {
    entries: Arc<Mutex<HashMap<String, (String, Instant)>>>,
}

impl InMemoryDistributedLock {
    pub fn new() -> Self {
        Self::default()
    }
}

impl DistributedLock for InMemoryDistributedLock {
    fn acquire(&self, key: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<Option<String>>> {
        let key_owned = key.to_string();
        let ttl = Duration::from_secs(ttl_secs.max(1));
        Box::pin(async move {
            let now = Instant::now();
            let mut map = self
                .entries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.retain(|_, (_, exp)| *exp > now);
            if map.contains_key(&key_owned) {
                return Ok(None);
            }
            let token = Uuid::new_v4().to_string();
            map.insert(key_owned, (token.clone(), now + ttl));
            Ok(Some(token))
        })
    }

    fn release(&self, key: &str, token: &str) -> BoxFuture<'_, AppResult<()>> {
        let key_owned = key.to_string();
        let token_owned = token.to_string();
        Box::pin(async move {
            let mut map = self
                .entries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if map
                .get(&key_owned)
                .is_some_and(|(stored, _)| stored == &token_owned)
            {
                map.remove(&key_owned);
            }
            Ok(())
        })
    }
}

/// Runs `work` exclusively while holding `key` for up to `ttl_secs`.
/// Returns `Ok(None)` when another node holds the lock, or `Ok(Some(result))` when executed.
pub async fn run_with_lock<F, Fut, T>(
    lock: &Arc<dyn DistributedLock>,
    key: &str,
    ttl_secs: u64,
    work: F,
) -> AppResult<Option<T>>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<T>>,
{
    let Some(token) = lock.acquire(key, ttl_secs).await? else {
        return Ok(None);
    };
    let outcome = work().await;
    if let Err(err) = lock.release(key, &token).await {
        warn!(lock_key = %key, error = %err, "Failed to release distributed lock");
    }
    outcome.map(Some)
}
