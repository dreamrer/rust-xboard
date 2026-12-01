use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use chrono::Utc;
use dashmap::DashMap;
use serde_json::{Value, json};
use tokio::sync::mpsc;

pub const WS_CHANNEL_CAPACITY: usize = 256;
pub const MAX_ACTIVE_WS_CONNECTIONS: usize = 1024;

#[derive(Debug, Clone)]
struct NodeHandle {
    conn_id: u64,
    is_machine_mux: bool,
    tx: mpsc::Sender<String>,
}

#[derive(Debug, Clone)]
struct MachineHandle {
    conn_id: u64,
    node_ids: Vec<i64>,
    tx: mpsc::Sender<String>,
}

/// High-concurrency in-process WebSocket node & machine connection registry backed by `DashMap`.
/// Uses bounded channels (`H8`) so slow/stalled node consumers can never exhaust panel memory.
#[derive(Clone, Default)]
pub struct NodeRegistry {
    next_conn_id: Arc<AtomicU64>,
    active_connections: Arc<AtomicUsize>,
    nodes: Arc<DashMap<i64, NodeHandle>>,
    machines: Arc<DashMap<i64, MachineHandle>>,
}

/// RAII guard decrementing `active_connections` when a WebSocket session terminates.
pub struct WsConnectionPermit {
    counter: Arc<AtomicUsize>,
}

impl Drop for WsConnectionPermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

impl NodeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires a bounded WebSocket connection slot (`MAX_ACTIVE_WS_CONNECTIONS`, `H8`).
    pub fn try_acquire_ws_slot(&self) -> Option<WsConnectionPermit> {
        let mut current = self.active_connections.load(Ordering::Relaxed);
        loop {
            if current >= MAX_ACTIVE_WS_CONNECTIONS {
                return None;
            }
            match self.active_connections.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(WsConnectionPermit {
                        counter: Arc::clone(&self.active_connections),
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }

    pub fn active_ws_count(&self) -> usize {
        self.active_connections.load(Ordering::Relaxed)
    }

    pub fn allocate_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Registers a single-node WebSocket session. Dropping the previous `tx` automatically
    /// signals any stale connection task for the same `node_id` to close cleanly.
    pub fn register_node(&self, node_id: i64, conn_id: u64, tx: mpsc::Sender<String>) {
        self.nodes.insert(
            node_id,
            NodeHandle {
                conn_id,
                is_machine_mux: false,
                tx,
            },
        );
    }

    /// Registers a multiplexed machine WebSocket session along with all its enabled `node_ids`.
    pub fn register_machine(
        &self,
        machine_id: i64,
        node_ids: Vec<i64>,
        conn_id: u64,
        tx: mpsc::Sender<String>,
    ) {
        for &nid in &node_ids {
            self.nodes.insert(
                nid,
                NodeHandle {
                    conn_id,
                    is_machine_mux: true,
                    tx: tx.clone(),
                },
            );
        }
        self.machines.insert(
            machine_id,
            MachineHandle {
                conn_id,
                node_ids,
                tx,
            },
        );
    }

    /// Removes `node_id` only if it still belongs to `conn_id` (prevents race with newer reconnect).
    pub fn unregister_node(&self, node_id: i64, conn_id: u64) {
        self.nodes.remove_if(&node_id, |_, h| h.conn_id == conn_id);
    }

    /// Removes `machine_id` and its associated `node_ids` only if still bound to `conn_id`.
    pub fn unregister_machine(&self, machine_id: i64, conn_id: u64) -> Vec<i64> {
        let removed_nodes = match self
            .machines
            .remove_if(&machine_id, |_, m| m.conn_id == conn_id)
        {
            Some((_, handle)) => handle.node_ids,
            None => Vec::new(),
        };
        for &nid in &removed_nodes {
            self.unregister_node(nid, conn_id);
        }
        removed_nodes
    }

    /// Dynamically updates a machine's bound node set (`sync.nodes`).
    pub fn refresh_machine_nodes(&self, machine_id: i64, new_node_ids: Vec<i64>) {
        let Some(mut machine) = self.machines.get_mut(&machine_id) else {
            return;
        };
        let conn_id = machine.conn_id;
        let tx = machine.tx.clone();
        let old_set: HashSet<i64> = machine.node_ids.iter().copied().collect();
        let new_set: HashSet<i64> = new_node_ids.iter().copied().collect();

        for removed in old_set.difference(&new_set) {
            self.unregister_node(*removed, conn_id);
        }
        for &added in &new_node_ids {
            self.nodes.insert(
                added,
                NodeHandle {
                    conn_id,
                    is_machine_mux: true,
                    tx: tx.clone(),
                },
            );
        }
        machine.node_ids = new_node_ids;
    }

    pub fn is_node_online(&self, node_id: i64) -> bool {
        self.nodes
            .get(&node_id)
            .is_some_and(|h| !h.tx.is_closed())
    }

    pub fn connected_node_ids(&self) -> Vec<i64> {
        self.nodes.iter().map(|r| *r.key()).collect()
    }

    pub fn online_node_ids(&self) -> Vec<i64> {
        self.connected_node_ids()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn machine_count(&self) -> usize {
        self.machines.len()
    }

    /// Sends an event frame to `node_id`. For machine-multiplexed sockets, injects `"node_id"`
    /// into `data` (matching `NodeRegistry.php` lines 77-79).
    /// Evicts lagged consumers if the bounded channel (`WS_CHANNEL_CAPACITY`) overflows (`H8`).
    pub fn send_to_node(&self, node_id: i64, event: &str, mut data: Value) -> bool {
        let (conn_id, is_mux, tx) = match self.nodes.get(&node_id) {
            Some(h) => (h.conn_id, h.is_machine_mux, h.tx.clone()),
            None => return false,
        };

        if is_mux
            && event != "sync.nodes"
            && let Value::Object(ref mut map) = data
            && !map.contains_key("node_id")
        {
            map.insert("node_id".to_string(), json!(node_id));
        }

        let payload = json!({
            "event": event,
            "data": data,
            "timestamp": Utc::now().timestamp(),
        });

        match tx.try_send(payload.to_string()) {
            Ok(()) => true,
            Err(_) => {
                self.unregister_node(node_id, conn_id);
                false
            }
        }
    }

    /// Sends a machine-scoped event frame (`sync.nodes`, etc.) directly to `machine_id`.
    pub fn send_to_machine(&self, machine_id: i64, event: &str, data: Value) -> bool {
        let (conn_id, tx) = match self.machines.get(&machine_id) {
            Some(h) => (h.conn_id, h.tx.clone()),
            None => return false,
        };
        let payload = json!({
            "event": event,
            "data": data,
            "timestamp": Utc::now().timestamp(),
        });
        match tx.try_send(payload.to_string()) {
            Ok(()) => true,
            Err(_) => {
                self.unregister_machine(machine_id, conn_id);
                false
            }
        }
    }

    /// Sends a raw `{"event":"ping"}` heartbeat once per unique underlying TCP/WS connection.
    pub fn broadcast_ping(&self) {
        let mut seen = HashSet::new();
        let frame = r#"{"event":"ping"}"#.to_string();

        for entry in self.nodes.iter() {
            if seen.insert(entry.value().conn_id) {
                let _ = entry.value().tx.try_send(frame.clone());
            }
        }
        for entry in self.machines.iter() {
            if seen.insert(entry.value().conn_id) {
                let _ = entry.value().tx.try_send(frame.clone());
            }
        }
    }
}
