use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::hub_db::HubDb;
use crate::util::DbFileStat;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntigravitySigCacheEntry {
    pub mtime_ns: i64,
    pub size: u64,
    pub wal_mtime_ns: i64,
    pub wal_size: u64,
    #[serde(default)]
    pub sqlite_change_counter: u32,
    pub step_count: usize,
    pub steps_sha256: String,
    pub has_planner_response: bool,
    pub is_ephemeral_t3: bool,
    pub is_aborted_handoff: bool,
    pub handoff_thread_id: Option<String>,
    #[serde(default)]
    pub blob_workspace_uris: Vec<String>,
}

impl AntigravitySigCacheEntry {
    pub fn matches_stat(&self, st: DbFileStat) -> bool {
        self.mtime_ns == st.mtime_ns
            && self.size == st.size
            && self.wal_mtime_ns == st.wal_mtime_ns
            && self.wal_size == st.wal_size
            && self.sqlite_change_counter == st.sqlite_change_counter
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorSigCacheEntry {
    pub mtime_ns: i64,
    pub size: u64,
    pub wal_mtime_ns: i64,
    pub wal_size: u64,
    #[serde(default)]
    pub sqlite_change_counter: u32,
    pub id: String,
    pub title: String,
    pub raw_name: String,
    pub is_subagent: bool,
    pub turn_count: usize,
    pub turn_blob_ids: Vec<String>,
    pub step_count: usize,
    pub blob_count: usize,
    pub latest_root_blob_id: String,
    pub blobs_sha256: String,
    pub created_at: String,
    pub last_used_model: String,
    pub first_user_prompt: String,
    pub last_user_prompt: String,
}

impl CursorSigCacheEntry {
    pub fn matches_stat(&self, st: DbFileStat) -> bool {
        self.mtime_ns == st.mtime_ns
            && self.size == st.size
            && self.wal_mtime_ns == st.wal_mtime_ns
            && self.wal_size == st.wal_size
            && self.sqlite_change_counter == st.sqlite_change_counter
    }
}

/// Watermark & stat-cache state persisted atomically in the SQLite hub DB
/// (`~/.local/share/agent-chat-sync/sync.sqlite` by default).
#[derive(Debug, Clone)]
pub struct SyncState {
    pub root: Map<String, Value>,
}

impl SyncState {
    pub fn empty() -> Self {
        let mut root = Map::new();
        root.insert("antigravity".to_string(), Value::Object(Map::new()));
        root.insert("antigravity_links".to_string(), Value::Object(Map::new()));
        Self { root }
    }

    pub fn load(db_path: &Path) -> Result<Self, String> {
        if !db_path.exists() {
            return Ok(Self::empty());
        }
        let db = HubDb::open_readonly(db_path).map_err(|e| {
            format!(
                "Sync hub database {} is unreadable or corrupt ({e}). \
                 Fix or back up and remove it before syncing so diverged chats are not silently overwritten.",
                db_path.display()
            )
        })?;
        let root = db.load_state_sections().map_err(|e| {
            format!(
                "Sync hub database {} is unreadable or corrupt ({e}). \
                 Fix or back up and remove it before syncing so diverged chats are not silently overwritten.",
                db_path.display()
            )
        })?;
        Ok(Self { root })
    }

    pub fn save(&self, db_path: &Path) -> Result<(), String> {
        let mut db = HubDb::open(db_path)?;
        db.save_state_sections(&self.root)
    }

    pub fn object_section_mut(&mut self, key: &str) -> &mut Map<String, Value> {
        let entry = self
            .root
            .entry(key.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        entry.as_object_mut().unwrap()
    }

    pub fn object_section(&self, key: &str) -> Option<&Map<String, Value>> {
        self.root.get(key).and_then(Value::as_object)
    }

    pub fn load_ag_sig_cache(&self) -> BTreeMap<String, AntigravitySigCacheEntry> {
        let Some(val) = self.root.get("sig_cache_antigravity") else {
            return BTreeMap::new();
        };
        serde_json::from_value(val.clone()).unwrap_or_default()
    }

    pub fn save_ag_sig_cache(&mut self, cache: &BTreeMap<String, AntigravitySigCacheEntry>) {
        // Prune entries whose DB paths no longer exist on disk.
        let pruned: BTreeMap<String, &AntigravitySigCacheEntry> = cache
            .iter()
            .filter(|(path_str, _)| Path::new(path_str).is_file())
            .map(|(k, v)| (k.clone(), v))
            .collect();
        if let Ok(v) = serde_json::to_value(pruned) {
            self.root.insert("sig_cache_antigravity".to_string(), v);
        }
    }

    pub fn load_cursor_sig_cache(&self) -> BTreeMap<String, CursorSigCacheEntry> {
        let Some(val) = self.root.get("sig_cache_cursor") else {
            return BTreeMap::new();
        };
        serde_json::from_value(val.clone()).unwrap_or_default()
    }

    pub fn save_cursor_sig_cache(&mut self, cache: &BTreeMap<String, CursorSigCacheEntry>) {
        let pruned: BTreeMap<String, &CursorSigCacheEntry> = cache
            .iter()
            .filter(|(path_str, _)| Path::new(path_str).is_file())
            .map(|(k, v)| (k.clone(), v))
            .collect();
        if let Ok(v) = serde_json::to_value(pruned) {
            self.root.insert("sig_cache_cursor".to_string(), v);
        }
    }
}
