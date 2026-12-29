use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::cli::default_home;
use crate::util::now_epoch_secs;

pub const HUB_SCHEMA_VERSION: &str = "1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncProvenance {
    pub logical_id: String,
    pub origin_family: String,
    pub origin_store_id: String,
    pub origin_native_id: String,
    pub base_canonical_sha256: String,
    #[serde(default)]
    pub source_store_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogicalConversationRow {
    pub logical_id: String,
    pub origin_family: String,
    pub origin_store_id: String,
    pub origin_native_id: String,
    pub canonical_title: String,
    pub title_authority: String,
    pub workspace_path: String,
    pub handoff_origin_thread_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub canonical_turns_sha256: String,
    pub canonical_turn_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreCopyRow {
    pub copy_id: String,
    pub logical_id: String,
    pub store_id: String,
    pub provider_family: String,
    pub native_id: String,
    pub sync_kind: String, // "native" | "converted"
    pub base_units: usize,
    pub base_sha256: String,
    pub base_canonical_sha256: String,
    pub last_units: usize,
    pub last_sha256: String,
    pub mtime_ns: i64,
    pub file_size: u64,
    pub wal_mtime_ns: i64,
    pub wal_size: u64,
    pub sqlite_change_counter: u32,
    pub is_active: bool,
    pub is_run_backed: bool,
    pub is_current_native: bool,
    pub is_archived: bool,
    pub metadata_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineageEdgeRow {
    pub child_logical_id: String,
    pub parent_logical_id: String,
    pub fork_unit_index: usize,
    pub reason: String,
    pub source_copy_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubCanonicalTurn {
    pub role: String,
    pub text: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct T3DedupDecision {
    pub logical_id: String,
    pub preferred_store_id: String,
    pub preferred_native_id: String,
    pub t3_thread_id: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FtsSearchHit {
    pub logical_id: String,
    pub title: String,
    pub workspace_path: String,
    pub origin_store_id: String,
    pub origin_native_id: String,
    pub updated_at: String,
    pub turn_count: usize,
}

pub fn default_hub_db_path() -> PathBuf {
    if let Some(env_db) = std::env::var_os("AGENT_CHAT_SYNC_DB").filter(|v| !v.is_empty()) {
        return PathBuf::from(env_db);
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg)
            .join("agent-chat-sync")
            .join("sync.sqlite");
    }
    default_home()
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite")
}

pub fn is_sqlite_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("sqlite" | "sqlite3" | "db")
    )
}

pub fn resolve_hub_db_path(state_or_db_path: &Path) -> PathBuf {
    if is_sqlite_path(state_or_db_path) {
        state_or_db_path.to_path_buf()
    } else {
        let mut os = state_or_db_path.as_os_str().to_os_string();
        os.push(".sqlite");
        PathBuf::from(os)
    }
}

pub struct HubDb {
    path: PathBuf,
    con: Connection,
}

impl HubDb {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create hub db dir {}: {e}", parent.display()))?;
        }
        let con = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open hub db {}: {e}", path.display()))?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        con.busy_timeout(Duration::from_secs(10))
            .map_err(|e| format!("hub db busy_timeout: {e}"))?;
        con.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| format!("hub db pragmas: {e}"))?;
        let db = Self {
            path: path.to_path_buf(),
            con,
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let con =
            Connection::open_in_memory().map_err(|e| format!("open in-memory hub db: {e}"))?;
        con.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|e| format!("in-memory hub db pragmas: {e}"))?;
        let db = Self {
            path: PathBuf::from(":memory:"),
            con,
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_readonly(path: &Path) -> Result<Self, String> {
        let con = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open hub db ro {}: {e}", path.display()))?;
        con.busy_timeout(Duration::from_secs(5))
            .map_err(|e| format!("hub db ro busy_timeout: {e}"))?;
        Ok(Self {
            path: path.to_path_buf(),
            con,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn init_schema(&self) -> Result<(), String> {
        self.con
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS kv_meta (
                   key TEXT PRIMARY KEY,
                   value TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS logical_conversations (
                   logical_id TEXT PRIMARY KEY,
                   origin_family TEXT NOT NULL,
                   origin_store_id TEXT NOT NULL,
                   origin_native_id TEXT NOT NULL,
                   canonical_title TEXT NOT NULL DEFAULT '',
                   title_authority TEXT NOT NULL DEFAULT 'auto',
                   workspace_path TEXT NOT NULL DEFAULT '',
                   handoff_origin_thread_id TEXT,
                   created_at TEXT NOT NULL DEFAULT '',
                   updated_at TEXT NOT NULL DEFAULT '',
                   canonical_turns_sha256 TEXT NOT NULL DEFAULT '',
                   canonical_turn_count INTEGER NOT NULL DEFAULT 0
                 );

                 CREATE TABLE IF NOT EXISTS store_copies (
                   copy_id TEXT PRIMARY KEY,
                   logical_id TEXT NOT NULL REFERENCES logical_conversations(logical_id) ON DELETE CASCADE,
                   store_id TEXT NOT NULL,
                   provider_family TEXT NOT NULL,
                   native_id TEXT NOT NULL,
                   sync_kind TEXT NOT NULL DEFAULT 'native',
                   base_units INTEGER NOT NULL DEFAULT 0,
                   base_sha256 TEXT NOT NULL DEFAULT '',
                   base_canonical_sha256 TEXT NOT NULL DEFAULT '',
                   last_units INTEGER NOT NULL DEFAULT 0,
                   last_sha256 TEXT NOT NULL DEFAULT '',
                   mtime_ns INTEGER NOT NULL DEFAULT 0,
                   file_size INTEGER NOT NULL DEFAULT 0,
                   wal_mtime_ns INTEGER NOT NULL DEFAULT 0,
                   wal_size INTEGER NOT NULL DEFAULT 0,
                   sqlite_change_counter INTEGER NOT NULL DEFAULT 0,
                   is_active INTEGER NOT NULL DEFAULT 0,
                   is_run_backed INTEGER NOT NULL DEFAULT 0,
                   is_current_native INTEGER NOT NULL DEFAULT 1,
                   is_archived INTEGER NOT NULL DEFAULT 0,
                   metadata_json TEXT NOT NULL DEFAULT '{}',
                   UNIQUE(store_id, native_id)
                 );
                 CREATE INDEX IF NOT EXISTS idx_store_copies_logical ON store_copies(logical_id);
                 CREATE INDEX IF NOT EXISTS idx_store_copies_store ON store_copies(store_id);

                 CREATE TABLE IF NOT EXISTS lineage_edges (
                   child_logical_id TEXT NOT NULL,
                   parent_logical_id TEXT NOT NULL,
                   fork_unit_index INTEGER NOT NULL DEFAULT 0,
                   reason TEXT NOT NULL DEFAULT '',
                   source_copy_id TEXT NOT NULL DEFAULT '',
                   created_at TEXT NOT NULL DEFAULT '',
                   PRIMARY KEY (child_logical_id, parent_logical_id)
                 );

                 CREATE TABLE IF NOT EXISTS canonical_turns (
                   logical_id TEXT NOT NULL REFERENCES logical_conversations(logical_id) ON DELETE CASCADE,
                   turn_index INTEGER NOT NULL,
                   role TEXT NOT NULL,
                   text TEXT NOT NULL,
                   timestamp TEXT NOT NULL DEFAULT '',
                   source_store_id TEXT NOT NULL DEFAULT '',
                   PRIMARY KEY (logical_id, turn_index)
                 );

                 CREATE VIRTUAL TABLE IF NOT EXISTS search_index USING fts5(
                   logical_id UNINDEXED,
                   title,
                   workspace_path,
                   body,
                   tokenize='unicode61'
                 );

                 CREATE TABLE IF NOT EXISTS legacy_state_sections (
                   section_key TEXT PRIMARY KEY,
                   json_value TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS excluded_targets (
                   logical_id TEXT NOT NULL,
                   store_id TEXT NOT NULL,
                   reason TEXT NOT NULL DEFAULT '',
                   created_at TEXT NOT NULL DEFAULT '',
                   PRIMARY KEY (logical_id, store_id)
                 );

                 CREATE TABLE IF NOT EXISTS t3_dedup_decisions (
                   logical_id TEXT PRIMARY KEY,
                   preferred_store_id TEXT NOT NULL,
                   preferred_native_id TEXT NOT NULL,
                   t3_thread_id TEXT NOT NULL DEFAULT '',
                   updated_at TEXT NOT NULL DEFAULT ''
                 );",
            )
            .map_err(|e| format!("init hub db schema: {e}"))?;

        self.set_meta("schema_version", HUB_SCHEMA_VERSION)?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, String> {
        self.con
            .query_row("SELECT value FROM kv_meta WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| format!("get_meta({key}): {e}"))
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.con
            .execute(
                "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|e| format!("set_meta({key}): {e}"))?;
        Ok(())
    }

    /// Migrate legacy JSON state (`super-projects-chat-sync-state.json`) into `legacy_state_sections`
    /// once if the hub DB does not yet hold any legacy sections and has not already migrated it.
    pub fn migrate_legacy_json_if_needed(&mut self, legacy_json: &Path) -> Result<bool, String> {
        if !legacy_json.is_file() {
            return Ok(false);
        }
        if self.get_meta("migrated_legacy_json")?.is_some() {
            return Ok(false);
        }
        let existing_sections: i64 = self
            .con
            .query_row("SELECT COUNT(*) FROM legacy_state_sections", [], |r| {
                r.get(0)
            })
            .map_err(|e| format!("count legacy_state_sections: {e}"))?;
        if existing_sections > 0 {
            return Ok(false);
        }
        let text = fs::read_to_string(legacy_json)
            .map_err(|e| format!("read legacy state {}: {e}", legacy_json.display()))?;
        let val: Value = serde_json::from_str(&text)
            .map_err(|e| format!("parse legacy state {}: {e}", legacy_json.display()))?;
        let Some(obj) = val.as_object() else {
            return Ok(false);
        };
        let tx = self
            .con
            .transaction()
            .map_err(|e| format!("begin migrate tx: {e}"))?;
        for (k, v) in obj {
            let serialized = serde_json::to_string(v)
                .map_err(|e| format!("serialize legacy section {k}: {e}"))?;
            tx.execute(
                "INSERT INTO legacy_state_sections (section_key, json_value) VALUES (?1, ?2) \
                 ON CONFLICT(section_key) DO UPDATE SET json_value = excluded.json_value",
                params![k, serialized],
            )
            .map_err(|e| format!("insert legacy section {k}: {e}"))?;
        }
        tx.execute(
            "INSERT INTO kv_meta (key, value) VALUES ('migrated_legacy_json', ?1) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [legacy_json.to_string_lossy().as_ref()],
        )
        .map_err(|e| format!("record migrated_legacy_json: {e}"))?;
        tx.commit().map_err(|e| format!("commit migrate tx: {e}"))?;
        Ok(true)
    }

    pub fn load_legacy_sections(&self) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        let mut stmt = self
            .con
            .prepare("SELECT section_key, json_value FROM legacy_state_sections ORDER BY section_key ASC")
            .map_err(|e| format!("prepare load_legacy_sections: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("query load_legacy_sections: {e}"))?;
        for row in rows {
            let (k, raw) = row.map_err(|e| format!("row load_legacy_sections: {e}"))?;
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                out.insert(k, v);
            }
        }
        out.entry("antigravity")
            .or_insert_with(|| Value::Object(Map::new()));
        out.entry("antigravity_links")
            .or_insert_with(|| Value::Object(Map::new()));
        Ok(out)
    }

    pub fn save_legacy_sections(&mut self, root: &Map<String, Value>) -> Result<(), String> {
        let tx = self
            .con
            .transaction()
            .map_err(|e| format!("begin save_legacy_sections tx: {e}"))?;
        tx.execute("DELETE FROM legacy_state_sections", [])
            .map_err(|e| format!("clear legacy_state_sections: {e}"))?;
        let sorted: BTreeMap<&String, &Value> = root.iter().collect();
        for (k, v) in sorted {
            let raw = serde_json::to_string(v)
                .map_err(|e| format!("serialize legacy section {k}: {e}"))?;
            tx.execute(
                "INSERT INTO legacy_state_sections (section_key, json_value) VALUES (?1, ?2)",
                params![k, raw],
            )
            .map_err(|e| format!("save legacy section {k}: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("commit save_legacy_sections tx: {e}"))?;
        Ok(())
    }

    pub fn upsert_logical_conversation(&self, row: &LogicalConversationRow) -> Result<(), String> {
        self.con
            .execute(
                "INSERT INTO logical_conversations (
                   logical_id, origin_family, origin_store_id, origin_native_id,
                   canonical_title, title_authority, workspace_path, handoff_origin_thread_id,
                   created_at, updated_at, canonical_turns_sha256, canonical_turn_count
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(logical_id) DO UPDATE SET
                   canonical_title = CASE
                     WHEN excluded.title_authority = 'explicit' OR logical_conversations.title_authority != 'explicit'
                     THEN CASE WHEN excluded.canonical_title != '' THEN excluded.canonical_title ELSE logical_conversations.canonical_title END
                     ELSE logical_conversations.canonical_title
                   END,
                   title_authority = CASE
                     WHEN excluded.title_authority = 'explicit' THEN 'explicit'
                     ELSE logical_conversations.title_authority
                   END,
                   workspace_path = CASE
                     WHEN excluded.workspace_path != '' THEN excluded.workspace_path
                     ELSE logical_conversations.workspace_path
                   END,
                   handoff_origin_thread_id = COALESCE(excluded.handoff_origin_thread_id, logical_conversations.handoff_origin_thread_id),
                   created_at = CASE
                     WHEN logical_conversations.created_at = '' THEN excluded.created_at
                     WHEN excluded.created_at != '' AND excluded.created_at < logical_conversations.created_at THEN excluded.created_at
                     ELSE logical_conversations.created_at
                   END,
                   updated_at = CASE
                     WHEN excluded.updated_at > logical_conversations.updated_at THEN excluded.updated_at
                     ELSE logical_conversations.updated_at
                   END,
                   canonical_turns_sha256 = CASE
                     WHEN excluded.canonical_turns_sha256 != '' THEN excluded.canonical_turns_sha256
                     ELSE logical_conversations.canonical_turns_sha256
                   END,
                   canonical_turn_count = CASE
                     WHEN excluded.canonical_turn_count > 0 THEN excluded.canonical_turn_count
                     ELSE logical_conversations.canonical_turn_count
                   END",
                params![
                    row.logical_id,
                    row.origin_family,
                    row.origin_store_id,
                    row.origin_native_id,
                    row.canonical_title,
                    row.title_authority,
                    row.workspace_path,
                    row.handoff_origin_thread_id,
                    row.created_at,
                    row.updated_at,
                    row.canonical_turns_sha256,
                    row.canonical_turn_count as i64,
                ],
            )
            .map_err(|e| format!("upsert_logical_conversation({}): {e}", row.logical_id))?;
        Ok(())
    }

    pub fn get_logical_conversation(
        &self,
        logical_id: &str,
    ) -> Result<Option<LogicalConversationRow>, String> {
        self.con
            .query_row(
                "SELECT logical_id, origin_family, origin_store_id, origin_native_id,
                        canonical_title, title_authority, workspace_path, handoff_origin_thread_id,
                        created_at, updated_at, canonical_turns_sha256, canonical_turn_count
                 FROM logical_conversations WHERE logical_id = ?1",
                [logical_id],
                |r| {
                    Ok(LogicalConversationRow {
                        logical_id: r.get(0)?,
                        origin_family: r.get(1)?,
                        origin_store_id: r.get(2)?,
                        origin_native_id: r.get(3)?,
                        canonical_title: r.get(4)?,
                        title_authority: r.get(5)?,
                        workspace_path: r.get(6)?,
                        handoff_origin_thread_id: r.get(7)?,
                        created_at: r.get(8)?,
                        updated_at: r.get(9)?,
                        canonical_turns_sha256: r.get(10)?,
                        canonical_turn_count: r.get::<_, i64>(11)?.max(0) as usize,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("get_logical_conversation({logical_id}): {e}"))
    }

    pub fn list_logical_conversations(&self) -> Result<Vec<LogicalConversationRow>, String> {
        let mut stmt = self
            .con
            .prepare(
                "SELECT logical_id, origin_family, origin_store_id, origin_native_id,
                        canonical_title, title_authority, workspace_path, handoff_origin_thread_id,
                        created_at, updated_at, canonical_turns_sha256, canonical_turn_count
                 FROM logical_conversations ORDER BY updated_at DESC, logical_id ASC",
            )
            .map_err(|e| format!("prepare list_logical_conversations: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LogicalConversationRow {
                    logical_id: r.get(0)?,
                    origin_family: r.get(1)?,
                    origin_store_id: r.get(2)?,
                    origin_native_id: r.get(3)?,
                    canonical_title: r.get(4)?,
                    title_authority: r.get(5)?,
                    workspace_path: r.get(6)?,
                    handoff_origin_thread_id: r.get(7)?,
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                    canonical_turns_sha256: r.get(10)?,
                    canonical_turn_count: r.get::<_, i64>(11)?.max(0) as usize,
                })
            })
            .map_err(|e| format!("query list_logical_conversations: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row list_logical_conversations: {e}"))?);
        }
        Ok(out)
    }

    pub fn upsert_store_copy(&self, copy: &StoreCopyRow) -> Result<(), String> {
        self.con
            .execute(
                "INSERT INTO store_copies (
                   copy_id, logical_id, store_id, provider_family, native_id, sync_kind,
                   base_units, base_sha256, base_canonical_sha256,
                   last_units, last_sha256, mtime_ns, file_size, wal_mtime_ns, wal_size,
                   sqlite_change_counter, is_active, is_run_backed, is_current_native,
                   is_archived, metadata_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                 ON CONFLICT(store_id, native_id) DO UPDATE SET
                   copy_id = excluded.copy_id,
                   logical_id = excluded.logical_id,
                   provider_family = excluded.provider_family,
                   sync_kind = excluded.sync_kind,
                   base_units = excluded.base_units,
                   base_sha256 = excluded.base_sha256,
                   base_canonical_sha256 = excluded.base_canonical_sha256,
                   last_units = excluded.last_units,
                   last_sha256 = excluded.last_sha256,
                   mtime_ns = excluded.mtime_ns,
                   file_size = excluded.file_size,
                   wal_mtime_ns = excluded.wal_mtime_ns,
                   wal_size = excluded.wal_size,
                   sqlite_change_counter = excluded.sqlite_change_counter,
                   is_active = excluded.is_active,
                   is_run_backed = excluded.is_run_backed,
                   is_current_native = excluded.is_current_native,
                   is_archived = excluded.is_archived,
                   metadata_json = excluded.metadata_json",
                params![
                    copy.copy_id,
                    copy.logical_id,
                    copy.store_id,
                    copy.provider_family,
                    copy.native_id,
                    copy.sync_kind,
                    copy.base_units as i64,
                    copy.base_sha256,
                    copy.base_canonical_sha256,
                    copy.last_units as i64,
                    copy.last_sha256,
                    copy.mtime_ns,
                    copy.file_size as i64,
                    copy.wal_mtime_ns,
                    copy.wal_size as i64,
                    copy.sqlite_change_counter as i64,
                    i64::from(copy.is_active),
                    i64::from(copy.is_run_backed),
                    i64::from(copy.is_current_native),
                    i64::from(copy.is_archived),
                    copy.metadata_json,
                ],
            )
            .map_err(|e| format!("upsert_store_copy({}): {e}", copy.copy_id))?;
        Ok(())
    }

    fn row_to_store_copy(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoreCopyRow> {
        Ok(StoreCopyRow {
            copy_id: r.get(0)?,
            logical_id: r.get(1)?,
            store_id: r.get(2)?,
            provider_family: r.get(3)?,
            native_id: r.get(4)?,
            sync_kind: r.get(5)?,
            base_units: r.get::<_, i64>(6)?.max(0) as usize,
            base_sha256: r.get(7)?,
            base_canonical_sha256: r.get(8)?,
            last_units: r.get::<_, i64>(9)?.max(0) as usize,
            last_sha256: r.get(10)?,
            mtime_ns: r.get(11)?,
            file_size: r.get::<_, i64>(12)?.max(0) as u64,
            wal_mtime_ns: r.get(13)?,
            wal_size: r.get::<_, i64>(14)?.max(0) as u64,
            sqlite_change_counter: r.get::<_, i64>(15)?.max(0) as u32,
            is_active: r.get::<_, i64>(16)? != 0,
            is_run_backed: r.get::<_, i64>(17)? != 0,
            is_current_native: r.get::<_, i64>(18)? != 0,
            is_archived: r.get::<_, i64>(19)? != 0,
            metadata_json: r.get(20)?,
        })
    }

    pub fn find_copy_by_store_native(
        &self,
        store_id: &str,
        native_id: &str,
    ) -> Result<Option<StoreCopyRow>, String> {
        self.con
            .query_row(
                "SELECT copy_id, logical_id, store_id, provider_family, native_id, sync_kind,
                        base_units, base_sha256, base_canonical_sha256,
                        last_units, last_sha256, mtime_ns, file_size, wal_mtime_ns, wal_size,
                        sqlite_change_counter, is_active, is_run_backed, is_current_native,
                        is_archived, metadata_json
                 FROM store_copies WHERE store_id = ?1 AND native_id = ?2",
                params![store_id, native_id],
                Self::row_to_store_copy,
            )
            .optional()
            .map_err(|e| format!("find_copy_by_store_native({store_id}:{native_id}): {e}"))
    }

    pub fn list_copies_for_logical(&self, logical_id: &str) -> Result<Vec<StoreCopyRow>, String> {
        let mut stmt = self
            .con
            .prepare(
                "SELECT copy_id, logical_id, store_id, provider_family, native_id, sync_kind,
                        base_units, base_sha256, base_canonical_sha256,
                        last_units, last_sha256, mtime_ns, file_size, wal_mtime_ns, wal_size,
                        sqlite_change_counter, is_active, is_run_backed, is_current_native,
                        is_archived, metadata_json
                 FROM store_copies WHERE logical_id = ?1 ORDER BY store_id ASC, native_id ASC",
            )
            .map_err(|e| format!("prepare list_copies_for_logical: {e}"))?;
        let rows = stmt
            .query_map([logical_id], Self::row_to_store_copy)
            .map_err(|e| format!("query list_copies_for_logical: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row list_copies_for_logical: {e}"))?);
        }
        Ok(out)
    }

    pub fn list_all_copies(&self) -> Result<Vec<StoreCopyRow>, String> {
        let mut stmt = self
            .con
            .prepare(
                "SELECT copy_id, logical_id, store_id, provider_family, native_id, sync_kind,
                        base_units, base_sha256, base_canonical_sha256,
                        last_units, last_sha256, mtime_ns, file_size, wal_mtime_ns, wal_size,
                        sqlite_change_counter, is_active, is_run_backed, is_current_native,
                        is_archived, metadata_json
                 FROM store_copies ORDER BY logical_id ASC, store_id ASC",
            )
            .map_err(|e| format!("prepare list_all_copies: {e}"))?;
        let rows = stmt
            .query_map([], Self::row_to_store_copy)
            .map_err(|e| format!("query list_all_copies: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row list_all_copies: {e}"))?);
        }
        Ok(out)
    }

    pub fn record_lineage_edge(&self, edge: &LineageEdgeRow) -> Result<(), String> {
        self.con
            .execute(
                "INSERT INTO lineage_edges (
                   child_logical_id, parent_logical_id, fork_unit_index, reason, source_copy_id, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(child_logical_id, parent_logical_id) DO NOTHING",
                params![
                    edge.child_logical_id,
                    edge.parent_logical_id,
                    edge.fork_unit_index as i64,
                    edge.reason,
                    edge.source_copy_id,
                    edge.created_at,
                ],
            )
            .map_err(|e| format!("record_lineage_edge: {e}"))?;
        Ok(())
    }

    pub fn list_lineage_edges(&self) -> Result<Vec<LineageEdgeRow>, String> {
        let mut stmt = self
            .con
            .prepare(
                "SELECT child_logical_id, parent_logical_id, fork_unit_index, reason, source_copy_id, created_at
                 FROM lineage_edges ORDER BY created_at ASC",
            )
            .map_err(|e| format!("prepare list_lineage_edges: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LineageEdgeRow {
                    child_logical_id: r.get(0)?,
                    parent_logical_id: r.get(1)?,
                    fork_unit_index: r.get::<_, i64>(2)?.max(0) as usize,
                    reason: r.get(3)?,
                    source_copy_id: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })
            .map_err(|e| format!("query list_lineage_edges: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row list_lineage_edges: {e}"))?);
        }
        Ok(out)
    }

    pub fn mark_excluded_target(
        &self,
        logical_id: &str,
        store_id: &str,
        reason: &str,
        created_at: &str,
    ) -> Result<(), String> {
        self.con
            .execute(
                "INSERT INTO excluded_targets (logical_id, store_id, reason, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(logical_id, store_id) DO UPDATE SET reason = excluded.reason",
                params![logical_id, store_id, reason, created_at],
            )
            .map_err(|e| format!("mark_excluded_target({logical_id}, {store_id}): {e}"))?;
        Ok(())
    }

    pub fn is_target_excluded(&self, logical_id: &str, store_id: &str) -> Result<bool, String> {
        let found: Option<i64> = self
            .con
            .query_row(
                "SELECT 1 FROM excluded_targets WHERE logical_id = ?1 AND store_id = ?2",
                params![logical_id, store_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("is_target_excluded: {e}"))?;
        Ok(found.is_some())
    }

    /// Replace canonical turns and FTS5 search document atomically inside one transaction.
    pub fn replace_canonical_turns_and_fts(
        &mut self,
        logical_id: &str,
        title: &str,
        workspace_path: &str,
        source_store_id: &str,
        turns: &[HubCanonicalTurn],
    ) -> Result<(), String> {
        let tx = self
            .con
            .transaction()
            .map_err(|e| format!("begin replace_canonical_turns tx: {e}"))?;
        tx.execute(
            "DELETE FROM canonical_turns WHERE logical_id = ?1",
            [logical_id],
        )
        .map_err(|e| format!("delete canonical_turns: {e}"))?;
        for (idx, t) in turns.iter().enumerate() {
            tx.execute(
                "INSERT INTO canonical_turns (logical_id, turn_index, role, text, timestamp, source_store_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    logical_id,
                    idx as i64,
                    t.role,
                    t.text,
                    t.timestamp,
                    source_store_id
                ],
            )
            .map_err(|e| format!("insert canonical_turn {idx}: {e}"))?;
        }
        tx.execute(
            "DELETE FROM search_index WHERE logical_id = ?1",
            [logical_id],
        )
        .map_err(|e| format!("delete search_index: {e}"))?;
        let body: String = turns
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        tx.execute(
            "INSERT INTO search_index (logical_id, title, workspace_path, body) VALUES (?1, ?2, ?3, ?4)",
            params![logical_id, title, workspace_path, body],
        )
        .map_err(|e| format!("insert search_index: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit replace_canonical_turns tx: {e}"))?;
        Ok(())
    }

    pub fn load_canonical_turns(&self, logical_id: &str) -> Result<Vec<HubCanonicalTurn>, String> {
        let mut stmt = self
            .con
            .prepare(
                "SELECT role, text, timestamp FROM canonical_turns
                 WHERE logical_id = ?1 ORDER BY turn_index ASC",
            )
            .map_err(|e| format!("prepare load_canonical_turns: {e}"))?;
        let rows = stmt
            .query_map([logical_id], |r| {
                Ok(HubCanonicalTurn {
                    role: r.get(0)?,
                    text: r.get(1)?,
                    timestamp: r.get(2)?,
                })
            })
            .map_err(|e| format!("query load_canonical_turns: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row load_canonical_turns: {e}"))?);
        }
        Ok(out)
    }

    pub fn search_fts(&self, query: &str, limit: usize) -> Result<Vec<FtsSearchHit>, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        // Escape FTS5 double-quote syntax safely as a phrase match.
        let escaped = trimmed.replace('"', "\"\"");
        let fts_query = format!("\"{escaped}\"");
        let lim = if limit == 0 { 1000_i64 } else { limit as i64 };
        let mut stmt = self
            .con
            .prepare(
                "SELECT l.logical_id, l.canonical_title, l.workspace_path,
                        l.origin_store_id, l.origin_native_id, l.updated_at, l.canonical_turn_count
                 FROM search_index s
                 JOIN logical_conversations l ON l.logical_id = s.logical_id
                 WHERE search_index MATCH ?1
                 ORDER BY bm25(search_index, 10.0, 2.0, 1.0), l.updated_at DESC
                 LIMIT ?2",
            )
            .map_err(|e| format!("prepare search_fts: {e}"))?;
        let rows = stmt
            .query_map(params![fts_query, lim], |r| {
                Ok(FtsSearchHit {
                    logical_id: r.get(0)?,
                    title: r.get(1)?,
                    workspace_path: r.get(2)?,
                    origin_store_id: r.get(3)?,
                    origin_native_id: r.get(4)?,
                    updated_at: r.get(5)?,
                    turn_count: r.get::<_, i64>(6)?.max(0) as usize,
                })
            })
            .map_err(|e| format!("query search_fts: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row search_fts: {e}"))?);
        }
        Ok(out)
    }

    pub fn record_t3_dedup(&self, dec: &T3DedupDecision) -> Result<(), String> {
        self.con
            .execute(
                "INSERT INTO t3_dedup_decisions (
                   logical_id, preferred_store_id, preferred_native_id, t3_thread_id, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(logical_id) DO UPDATE SET
                   preferred_store_id = excluded.preferred_store_id,
                   preferred_native_id = excluded.preferred_native_id,
                   t3_thread_id = CASE WHEN excluded.t3_thread_id != '' THEN excluded.t3_thread_id ELSE t3_dedup_decisions.t3_thread_id END,
                   updated_at = excluded.updated_at",
                params![
                    dec.logical_id,
                    dec.preferred_store_id,
                    dec.preferred_native_id,
                    dec.t3_thread_id,
                    dec.updated_at,
                ],
            )
            .map_err(|e| format!("record_t3_dedup: {e}"))?;
        Ok(())
    }

    pub fn get_t3_dedup(&self, logical_id: &str) -> Result<Option<T3DedupDecision>, String> {
        self.con
            .query_row(
                "SELECT logical_id, preferred_store_id, preferred_native_id, t3_thread_id, updated_at
                 FROM t3_dedup_decisions WHERE logical_id = ?1",
                [logical_id],
                |r| {
                    Ok(T3DedupDecision {
                        logical_id: r.get(0)?,
                        preferred_store_id: r.get(1)?,
                        preferred_native_id: r.get(2)?,
                        t3_thread_id: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("get_t3_dedup({logical_id}): {e}"))
    }

    /// Build a lookup map of `(store_id, native_id) -> StoreCopyRow` for fast T3 dedup checks.
    pub fn load_converted_copies_index(&self) -> HashMap<(String, String), StoreCopyRow> {
        let mut map = HashMap::new();
        if let Ok(all) = self.list_all_copies() {
            for c in all {
                map.insert((c.store_id.clone(), c.native_id.clone()), c);
            }
        }
        map
    }

    /// Returns true if `(store_id, native_id)` is a `converted` copy whose logical conversation
    /// is already represented in T3 Code via another copy (or whose origin family is imported via
    /// a different preferred store so T3 Code does not create duplicate threads).
    pub fn should_skip_t3_import_for_copy(&self, store_id: &str, native_id: &str) -> bool {
        let Ok(Some(copy)) = self.find_copy_by_store_native(store_id, native_id) else {
            return false;
        };
        if copy.sync_kind != "converted" {
            return false;
        }
        if let Ok(Some(dec)) = self.get_t3_dedup(&copy.logical_id) {
            return dec.preferred_store_id != store_id || dec.preferred_native_id != native_id;
        }
        // If any native copy of this logical conversation exists in a T3-importable store
        // (or a T3 copy itself already exists), prefer that over a converted copy!
        if let Ok(siblings) = self.list_copies_for_logical(&copy.logical_id) {
            for sib in siblings {
                if sib.store_id == store_id && sib.native_id == native_id {
                    continue;
                }
                if sib.store_id == "t3" {
                    return true;
                }
                if sib.sync_kind == "native"
                    && matches!(
                        sib.provider_family.as_str(),
                        "antigravity" | "claude" | "codex" | "cursor"
                    )
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn now_iso() -> String {
        crate::util::iso_from_mtime(now_epoch_secs())
    }
}
