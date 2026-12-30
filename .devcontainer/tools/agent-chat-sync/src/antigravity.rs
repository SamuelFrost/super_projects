use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rusqlite::types::{ToSql, ValueRef};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::cli::default_home;
use crate::protobuf::{
    PbField, RawSummaryPatch, decode_fields, derive_cli_cid, derive_fork_cid, derive_ide_cid,
    derive_traj_id, encode_fields, extract_file_uris_from_blob, extract_step_cascade_id,
    extract_step_timestamp_secs, rewrite_raw_summary_patch, set_trajectory_metadata_fields,
};
use crate::signal::TimeBudget;
use crate::state::{AntigravitySigCacheEntry, SyncState};
use crate::t3_db::{
    T3_TITLE_GEN_MARKER, extract_t3_handoff_thread_id_from_text, is_t3_ephemeral_workspace_uris,
    is_t3_thread_currently_running, read_active_t3_runs, read_t3_local_provider_instances,
    read_t3_projects, read_t3_provider_thread_info,
};
use crate::util::{
    append_suffix, atomic_write_file, clean_antigravity_user_text, expand_tilde,
    extract_folder_uris, file_mtime_secs, file_uri_to_path, find_unique_prefix_superset,
    hash_sqlite_value, hex_encode, is_path_recently_modified, is_symlink, iso_from_mtime,
    open_sqlite_ro, open_sqlite_rw, parallel_map, parse_iso_epoch, preserve_db_mtime,
    realpath_lossy, set_path_times_ns, sqlite_backup_conn, stat_sqlite_db, truncate_chars, which,
};
use crate::ws_rpc::LazyT3Rpc;

#[derive(Debug, Clone)]
pub struct AntigravityStore {
    pub label: String,
    pub root: PathBuf,
    pub app_data_dir: String,
}

#[derive(Debug, Clone)]
pub enum SqlCell {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl SqlCell {
    pub fn from_ref(r: ValueRef<'_>) -> Self {
        match r {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(i) => Self::Int(i),
            ValueRef::Real(f) => Self::Real(f),
            ValueRef::Text(b) => Self::Text(String::from_utf8_lossy(b).into_owned()),
            ValueRef::Blob(b) => Self::Blob(b.to_vec()),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            Self::Real(f) => Some(*f as i64),
            Self::Text(s) => s.parse().ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Self::Int(i) => *i != 0,
            Self::Real(f) => *f != 0.0,
            Self::Text(s) => !s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false"),
            Self::Blob(b) => !b.is_empty(),
            Self::Null => false,
        }
    }

    pub fn as_blob(&self) -> Option<&[u8]> {
        match self {
            Self::Blob(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    pub fn to_rusqlite_value(&self) -> rusqlite::types::Value {
        match self {
            Self::Null => rusqlite::types::Value::Null,
            Self::Int(i) => rusqlite::types::Value::Integer(*i),
            Self::Real(f) => rusqlite::types::Value::Real(*f),
            Self::Text(s) => rusqlite::types::Value::Text(s.clone()),
            Self::Blob(b) => rusqlite::types::Value::Blob(b.clone()),
        }
    }
}

pub type SummaryRecord = HashMap<String, SqlCell>;

#[derive(Debug, Clone)]
pub struct StoreSummaryData {
    pub cols: Vec<String>,
    pub schema_sql: Vec<String>,
    pub rows: HashMap<String, SummaryRecord>,
}

#[derive(Debug, Clone)]
pub struct InspectedAntigravityDb {
    pub step_count: usize,
    pub steps_sha256: String,
    pub has_planner_response: bool,
    pub is_ephemeral_t3: bool,
    pub is_aborted_handoff: bool,
    pub handoff_thread_id: Option<String>,
    pub has_running_step: bool,
    pub blob_workspace_uris: Vec<String>,
}

impl InspectedAntigravityDb {
    pub fn sig(&self) -> (usize, String) {
        (self.step_count, self.steps_sha256.clone())
    }
}

pub fn is_antigravity_ide_store(store: &AntigravityStore) -> bool {
    matches!(
        store.app_data_dir.as_str(),
        "antigravity" | "antigravity-ide"
    )
}

pub fn discover_antigravity_stores(
    base_dir: &Path,
    explicit_specs: Option<&[String]>,
) -> Result<Vec<AntigravityStore>, String> {
    let mut stores = Vec::new();
    let mut seen = HashSet::new();

    let mut add_store =
        |label: String, path: PathBuf, app_data_dir: String, require_existing: bool| {
            if require_existing
                && !(path.join("conversation_summaries.db").is_file()
                    || path.join("conversations").is_dir())
            {
                return;
            }
            let resolved = realpath_lossy(&path.to_string_lossy());
            if !seen.insert(resolved) {
                return;
            }
            stores.push(AntigravityStore {
                label,
                root: path,
                app_data_dir,
            });
        };

    if let Some(specs) = explicit_specs {
        for spec in specs {
            let Some((label, raw_path)) = spec.split_once('=') else {
                return Err(format!(
                    "Expected --antigravity-store in label=path format, got {spec:?}"
                ));
            };
            let path = expand_tilde(raw_path);
            let app_data_dir = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            add_store(label.trim().to_string(), path, app_data_dir, false);
        }
        return Ok(stores);
    }

    let home = default_home();
    add_store(
        "antigravity-ide".to_string(),
        home.join(".gemini").join("antigravity"),
        "antigravity".to_string(),
        true,
    );
    add_store(
        "antigravity-ide-alt".to_string(),
        home.join(".gemini").join("antigravity-ide"),
        "antigravity-ide".to_string(),
        true,
    );
    add_store(
        "antigravity-cli".to_string(),
        home.join(".gemini").join("antigravity-cli"),
        "antigravity-cli".to_string(),
        true,
    );

    let t3_ag_root = base_dir
        .join("userdata")
        .join("providers")
        .join("antigravity");
    if t3_ag_root.is_dir()
        && let Ok(entries) = fs::read_dir(&t3_ag_root)
    {
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for entry in children {
            let acp_dir = entry.join("antigravity-acp");
            if acp_dir.is_dir() {
                let name = entry
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let short: String = name.chars().take(8).collect();
                add_store(
                    format!("antigravity-t3:{short}"),
                    acp_dir,
                    "antigravity-acp".to_string(),
                    true,
                );
            }
        }
    }

    Ok(stores)
}

pub fn read_antigravity_summaries(store: &AntigravityStore) -> Result<StoreSummaryData, String> {
    let db_path = store.root.join("conversation_summaries.db");
    if !db_path.is_file() {
        return Ok(StoreSummaryData {
            cols: Vec::new(),
            schema_sql: Vec::new(),
            rows: HashMap::new(),
        });
    }
    let con = open_sqlite_ro(&db_path).map_err(|e| e.to_string())?;
    let mut schema_sql = Vec::new();
    {
        let mut stmt = con
            .prepare(
                "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND type IN ('table', 'index')",
            )
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for s in iter.flatten() {
            if !s.contains("sqlite_") {
                schema_sql.push(s);
            }
        }
    }

    let mut stmt = con
        .prepare("SELECT * FROM conversation_summaries")
        .map_err(|e| e.to_string())?;
    let cols: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(ToString::to_string)
        .collect();
    let mut rows = HashMap::new();
    let mut qrows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = qrows.next().map_err(|e| e.to_string())? {
        let mut rec = HashMap::with_capacity(cols.len());
        for (idx, col_name) in cols.iter().enumerate() {
            let cell = row
                .get_ref(idx)
                .map(SqlCell::from_ref)
                .unwrap_or(SqlCell::Null);
            rec.insert(col_name.clone(), cell);
        }
        if let Some(cid) = rec
            .get("conversation_id")
            .and_then(SqlCell::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
        {
            rows.insert(cid, rec);
        }
    }
    Ok(StoreSummaryData {
        cols,
        schema_sql,
        rows,
    })
}

pub fn matches_workspace_uris(
    workspace_uris_json: Option<&str>,
    workspace_filter: Option<&str>,
) -> bool {
    let Some(filter) = workspace_filter else {
        return true;
    };
    let Some(raw) = workspace_uris_json else {
        return false;
    };
    if raw.is_empty() {
        return false;
    }
    let target = realpath_lossy(filter);
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(arr)) => arr.iter().any(|u| {
            u.as_str()
                .and_then(file_uri_to_path)
                .is_some_and(|p| realpath_lossy(&p) == target)
        }),
        _ => raw.contains(&target),
    }
}

pub fn extract_workspace_paths_from_uris(
    workspace_uris_json: Option<&str>,
    blob_uris: &[String],
) -> Vec<String> {
    let mut paths = Vec::new();
    let mut add = |uri: &str| {
        if let Some(p) = file_uri_to_path(uri)
            && !paths.iter().any(|x| x == &p)
        {
            paths.push(p);
        }
    };
    if let Some(raw) = workspace_uris_json
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw)
    {
        for u in arr {
            if let Some(s) = u.as_str() {
                add(s);
            }
        }
    }
    for u in blob_uris {
        add(u);
    }
    paths
}

/// Inspect a single Antigravity conversation `.db` in a single read-only SQLite pass,
/// computing `step_count`, `steps_sha256` (byte-identical to Python), `has_planner_response`,
/// `is_ephemeral_t3`, `is_aborted_handoff`, `handoff_thread_id`, `has_running_step`, and
/// optional fallback `blob_workspace_uris`.
pub fn inspect_antigravity_db_uncached(
    db_path: &Path,
    workspace_uris: Option<&str>,
    need_blob_uris: bool,
) -> Result<InspectedAntigravityDb, String> {
    let con = open_sqlite_ro(db_path).map_err(|e| e.to_string())?;
    let mut stmt = con
        .prepare("SELECT * FROM steps ORDER BY rowid")
        .map_err(|e| e.to_string())?;
    let col_names: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let col_count = col_names.len();
    let step_type_idx = col_names.iter().position(|c| c == "step_type");
    let status_idx = col_names.iter().position(|c| c == "status");
    let payload_idx = col_names.iter().position(|c| c == "step_payload");

    let mut hasher = Sha256::new();
    let mut row_count = 0usize;
    let mut planner_count = 0usize;
    let mut has_running_step = false;
    let mut first_payload_text = String::new();

    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        row_count += 1;
        for idx in 0..col_count {
            let vref = row.get_ref(idx).unwrap_or(ValueRef::Null);
            hash_sqlite_value(&mut hasher, vref);
            if Some(idx) == step_type_idx
                && let ValueRef::Integer(15) = vref
            {
                planner_count += 1;
            }
            if Some(idx) == status_idx
                && let ValueRef::Integer(2) = vref
            {
                has_running_step = true;
            }
            if row_count == 1 && Some(idx) == payload_idx {
                first_payload_text = match vref {
                    ValueRef::Blob(b) | ValueRef::Text(b) => {
                        String::from_utf8_lossy(b).into_owned()
                    }
                    _ => String::new(),
                };
            }
        }
    }
    drop(rows);
    drop(stmt);

    let mut blob_workspace_uris = Vec::new();
    if need_blob_uris
        && let Ok(blob) = con.query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        )
    {
        blob_workspace_uris = extract_file_uris_from_blob(&blob);
    }

    let full_digest = hex_encode(&hasher.finalize());
    let steps_sha256 = full_digest[..32].to_string();

    let mut is_ephemeral_t3 = is_t3_ephemeral_workspace_uris(workspace_uris)
        || blob_workspace_uris
            .iter()
            .any(|u| is_t3_ephemeral_workspace_uris(Some(u)));
    if first_payload_text.contains(T3_TITLE_GEN_MARKER) {
        is_ephemeral_t3 = true;
    }
    let handoff_thread_id = extract_t3_handoff_thread_id_from_text(&first_payload_text);
    let is_aborted_handoff = handoff_thread_id.is_some() && planner_count == 0 && row_count <= 2;

    Ok(InspectedAntigravityDb {
        step_count: row_count,
        steps_sha256,
        has_planner_response: planner_count > 0,
        is_ephemeral_t3,
        is_aborted_handoff,
        handoff_thread_id,
        has_running_step,
        blob_workspace_uris,
    })
}

/// Inspect a batch of Antigravity `.db` files using `sig_cache` + parallel multi-threaded hashing.
pub fn inspect_antigravity_dbs_batch(
    jobs: Vec<(String, PathBuf, Option<String>, bool)>,
    sig_cache: &mut BTreeMap<String, AntigravitySigCacheEntry>,
    recent_write_window_s: f64,
) -> (HashMap<String, InspectedAntigravityDb>, bool) {
    let mut results = HashMap::with_capacity(jobs.len());
    let mut misses = Vec::new();
    let mut cache_dirty = false;

    for (key, db_path, ws_uris, need_blob_uris) in jobs {
        let path_key = db_path.to_string_lossy().into_owned();
        let st_opt = stat_sqlite_db(&db_path);
        let recently_mod = is_path_recently_modified(&db_path, recent_write_window_s);

        if let Some(st) = st_opt
            && !recently_mod
            && let Some(cached) = sig_cache.get(&path_key)
            && cached.matches_stat(st)
            && (!need_blob_uris || !cached.blob_workspace_uris.is_empty() || ws_uris.is_some())
        {
            let mut is_ephemeral = cached.is_ephemeral_t3;
            if is_t3_ephemeral_workspace_uris(ws_uris.as_deref()) {
                is_ephemeral = true;
            }
            results.insert(
                key,
                InspectedAntigravityDb {
                    step_count: cached.step_count,
                    steps_sha256: cached.steps_sha256.clone(),
                    has_planner_response: cached.has_planner_response,
                    is_ephemeral_t3: is_ephemeral,
                    is_aborted_handoff: cached.is_aborted_handoff,
                    handoff_thread_id: cached.handoff_thread_id.clone(),
                    has_running_step: false,
                    blob_workspace_uris: cached.blob_workspace_uris.clone(),
                },
            );
            continue;
        }
        misses.push((
            key,
            path_key,
            db_path,
            ws_uris,
            need_blob_uris,
            st_opt,
            recently_mod,
        ));
    }

    if !misses.is_empty() {
        let computed = parallel_map(
            misses,
            |(key, path_key, db_path, ws_uris, need_blob_uris, st_opt, recently_mod)| {
                let res =
                    inspect_antigravity_db_uncached(&db_path, ws_uris.as_deref(), need_blob_uris);
                (key, path_key, st_opt, recently_mod, res)
            },
        );
        for (key, path_key, st_opt, recently_mod, res) in computed {
            if let Ok(info) = res {
                // Only cache idle, non-recently-modified DBs so running steps are always re-checked.
                if let Some(st) = st_opt
                    && !recently_mod
                    && !info.has_running_step
                {
                    sig_cache.insert(
                        path_key,
                        AntigravitySigCacheEntry {
                            mtime_ns: st.mtime_ns,
                            size: st.size,
                            wal_mtime_ns: st.wal_mtime_ns,
                            wal_size: st.wal_size,
                            sqlite_change_counter: st.sqlite_change_counter,
                            step_count: info.step_count,
                            steps_sha256: info.steps_sha256.clone(),
                            has_planner_response: info.has_planner_response,
                            is_ephemeral_t3: info.is_ephemeral_t3,
                            is_aborted_handoff: info.is_aborted_handoff,
                            handoff_thread_id: info.handoff_thread_id.clone(),
                            blob_workspace_uris: info.blob_workspace_uris.clone(),
                        },
                    );
                    cache_dirty = true;
                }
                results.insert(key, info);
            }
        }
    }

    (results, cache_dirty)
}

pub fn read_antigravity_step_hashes(
    store: &AntigravityStore,
    cid: &str,
) -> Result<Vec<String>, String> {
    let db_file = store.root.join("conversations").join(format!("{cid}.db"));
    let con = open_sqlite_ro(&db_file).map_err(|e| e.to_string())?;
    let mut stmt = con
        .prepare("SELECT * FROM steps ORDER BY rowid")
        .map_err(|e| e.to_string())?;
    let col_names: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let ignore_status = col_names.len() > 1;
    let status_idx = if ignore_status {
        col_names.iter().position(|c| c == "status")
    } else {
        None
    };
    let mut hashes = Vec::new();
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut h = Sha256::new();
        for idx in 0..col_names.len() {
            if Some(idx) == status_idx {
                continue;
            }
            let vref = row.get_ref(idx).unwrap_or(ValueRef::Null);
            hash_sqlite_value(&mut h, vref);
        }
        let hex = hex_encode(&h.finalize());
        hashes.push(hex[..24].to_string());
    }
    Ok(hashes)
}

pub fn load_antigravity_workspace_project_map(
    config_root: Option<&Path>,
) -> HashMap<String, String> {
    let projects_dir = config_root.map(|p| p.join("projects")).unwrap_or_else(|| {
        default_home()
            .join(".gemini")
            .join("config")
            .join("projects")
    });
    let mut mapping = HashMap::new();
    let Ok(entries) = fs::read_dir(projects_dir) else {
        return mapping;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    for p in files {
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(obj) = data.as_object() else {
            continue;
        };
        let pid = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if pid.is_empty() || pid == "default-cli-project" {
            continue;
        }
        if let Some(res) = obj.get("projectResources") {
            for uri in extract_folder_uris(res) {
                if let Some(path_str) = file_uri_to_path(&uri) {
                    mapping.insert(realpath_lossy(&path_str), pid.to_string());
                }
            }
        }
    }
    mapping
}

fn resolve_antigravity_project_id(
    records: &[&SummaryRecord],
    workspace_project_map: &HashMap<String, String>,
) -> Option<String> {
    for rec in records {
        if let Some(pid) = rec
            .get("project_id")
            .and_then(SqlCell::as_str)
            .map(str::trim)
            && !pid.is_empty()
            && pid != "default-cli-project"
        {
            return Some(pid.to_string());
        }
    }
    for rec in records {
        let Some(raw) = rec.get("workspace_uris").and_then(SqlCell::as_str) else {
            continue;
        };
        let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        for uri in arr {
            if let Some(path_str) = uri.as_str().and_then(file_uri_to_path) {
                let real = realpath_lossy(&path_str);
                if let Some(pid) = workspace_project_map.get(&real) {
                    return Some(pid.clone());
                }
            }
        }
    }
    None
}

fn read_trajectory_meta(db_path: &Path) -> (Option<String>, Option<String>, Option<i64>) {
    let Ok(con) = open_sqlite_ro(db_path) else {
        return (None, None, None);
    };
    con.query_row(
        "SELECT trajectory_id, cascade_id, source FROM trajectory_meta LIMIT 1",
        [],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        },
    )
    .unwrap_or((None, None, None))
}

fn normalize_antigravity_db_connection(
    con: &Connection,
    cid: &str,
    project_id: Option<&str>,
    set_ide_source: bool,
    trajectory_id: Option<&str>,
) -> Result<bool, String> {
    let mut changed = false;
    let has_meta: bool = con
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='trajectory_meta'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if has_meta {
        let mut stmt = con
            .prepare("SELECT * FROM trajectory_meta LIMIT 1")
            .map_err(|e| e.to_string())?;
        let meta_cols: Vec<String> = stmt
            .column_names()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        let mut qrows = stmt.query([]).map_err(|e| e.to_string())?;
        if let Some(row) = qrows.next().map_err(|e| e.to_string())? {
            let mut meta_map: HashMap<String, SqlCell> = HashMap::new();
            for (idx, name) in meta_cols.iter().enumerate() {
                let cell = row
                    .get_ref(idx)
                    .map(SqlCell::from_ref)
                    .unwrap_or(SqlCell::Null);
                meta_map.insert(name.clone(), cell);
            }
            drop(qrows);
            drop(stmt);

            let mut updates: Vec<&str> = Vec::new();
            let mut params: Vec<rusqlite::types::Value> = Vec::new();
            if meta_map.contains_key("cascade_id")
                && meta_map.get("cascade_id").and_then(SqlCell::as_str) != Some(cid)
            {
                updates.push("cascade_id = ?");
                params.push(rusqlite::types::Value::Text(cid.to_string()));
            }
            if let Some(tid) = trajectory_id.filter(|s| !s.is_empty())
                && meta_map.contains_key("trajectory_id")
                && meta_map.get("trajectory_id").and_then(SqlCell::as_str) != Some(tid)
            {
                updates.push("trajectory_id = ?");
                params.push(rusqlite::types::Value::Text(tid.to_string()));
            }
            if set_ide_source
                && meta_map.contains_key("source")
                && meta_map.get("source").and_then(SqlCell::as_i64) != Some(1)
            {
                updates.push("source = 1");
            }
            if !updates.is_empty() {
                let sql = format!("UPDATE trajectory_meta SET {}", updates.join(", "));
                con.execute(&sql, params_from_iter(params.iter()))
                    .map_err(|e| e.to_string())?;
                changed = true;
            }
        }
    }

    let has_blob: bool = con
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='trajectory_metadata_blob'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if has_blob
        && let Ok(blob) = con.query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        )
        && !blob.is_empty()
        && let Ok(new_blob) = set_trajectory_metadata_fields(&blob, project_id, Some(cid))
        && new_blob != blob
    {
        con.execute(
            "UPDATE trajectory_metadata_blob SET data = ?1 WHERE id = 'main'",
            [&new_blob],
        )
        .map_err(|e| e.to_string())?;
        changed = true;
    }

    Ok(changed)
}

fn normalize_antigravity_conversation_db(
    db_path: &Path,
    cid: &str,
    project_id: Option<&str>,
    set_ide_source: bool,
    trajectory_id: Option<&str>,
) -> Result<(), String> {
    if !db_path.is_file() {
        return Ok(());
    }
    let orig_meta = fs::metadata(db_path).ok();
    let con = open_sqlite_rw(db_path, 10).map_err(|e| e.to_string())?;
    con.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let changed = match normalize_antigravity_db_connection(
        &con,
        cid,
        project_id,
        set_ide_source,
        trajectory_id,
    ) {
        Ok(c) => {
            if c {
                con.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            } else {
                let _ = con.execute_batch("ROLLBACK");
            }
            c
        }
        Err(e) => {
            let _ = con.execute_batch("ROLLBACK");
            return Err(e);
        }
    };
    drop(con);
    if changed && let Some(st) = orig_meta {
        set_path_times_ns(
            db_path,
            st.atime(),
            st.atime_nsec(),
            st.mtime(),
            st.mtime_nsec(),
        );
    }
    Ok(())
}

fn copy_trimmed_and_normalize_antigravity_db(
    src_db: &Path,
    dst_db: &Path,
    cid: &str,
    project_id: Option<&str>,
    set_ide_source: bool,
    trajectory_id: Option<&str>,
    max_step_count: Option<usize>,
) -> Result<(), String> {
    if let Some(parent) = dst_db.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let fname = dst_db
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "db".to_string());
    let tmp_db = dst_db
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{fname}.stage.{}", std::process::id()));

    let res = (|| -> Result<(), String> {
        let src_con = open_sqlite_ro(src_db).map_err(|e| e.to_string())?;
        let mut tmp_con = open_sqlite_rw(&tmp_db, 10).map_err(|e| e.to_string())?;
        sqlite_backup_conn(&src_con, &mut tmp_con)?;
        if let Some(keep_n) = max_step_count {
            let step_cols: Vec<String> = tmp_con
                .prepare("PRAGMA table_info(steps)")
                .ok()
                .and_then(|mut st| {
                    st.query_map([], |r| r.get::<_, String>(1))
                        .ok()
                        .map(|rows| rows.flatten().collect())
                })
                .unwrap_or_default();
            let has_idx = step_cols.iter().any(|c| c.eq_ignore_ascii_case("idx"));
            if has_idx {
                tmp_con
                    .execute("DELETE FROM steps WHERE idx >= ?1", [keep_n as i64])
                    .map_err(|e| e.to_string())?;
            } else {
                tmp_con
                    .execute(
                        "DELETE FROM steps WHERE rowid NOT IN (SELECT rowid FROM steps ORDER BY rowid LIMIT ?1)",
                        [keep_n as i64],
                    )
                    .map_err(|e| e.to_string())?;
            }
            if step_cols.iter().any(|c| c.eq_ignore_ascii_case("status")) {
                let _ = tmp_con.execute("UPDATE steps SET status = 3 WHERE status = 2", []);
            }
            for aux_table in [
                "gen_metadata",
                "executor_metadata",
                "parent_references",
                "battle_mode_infos",
            ] {
                let has_aux_idx: bool = tmp_con
                    .prepare(&format!("PRAGMA table_info({aux_table})"))
                    .ok()
                    .and_then(|mut st| {
                        st.query_map([], |r| r.get::<_, String>(1))
                            .ok()
                            .map(|rows| rows.flatten().any(|c| c.eq_ignore_ascii_case("idx")))
                    })
                    .unwrap_or(false);
                if has_aux_idx {
                    let _ = tmp_con.execute(
                        &format!("DELETE FROM {aux_table} WHERE idx >= ?1"),
                        [keep_n as i64],
                    );
                }
            }
        }
        let _ = normalize_antigravity_db_connection(
            &tmp_con,
            cid,
            project_id,
            set_ide_source,
            trajectory_id,
        )?;
        if dst_db.exists() && !is_symlink(dst_db) {
            let mut dst_con = open_sqlite_rw(dst_db, 10).map_err(|e| e.to_string())?;
            sqlite_backup_conn(&tmp_con, &mut dst_con)?;
            let _ = dst_con.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
            drop(dst_con);
            drop(tmp_con);
            drop(src_con);
            let _ = fs::remove_file(&tmp_db);
            let _ = fs::set_permissions(dst_db, fs::Permissions::from_mode(0o600));
            preserve_db_mtime(src_db, dst_db);
            return Ok(());
        }
        drop(tmp_con);
        drop(src_con);
        let _ = fs::set_permissions(&tmp_db, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp_db, dst_db).map_err(|e| e.to_string())?;
        preserve_db_mtime(src_db, dst_db);
        Ok(())
    })();

    if res.is_err() {
        let _ = fs::remove_file(&tmp_db);
    }
    res
}

fn copy_and_normalize_antigravity_db(
    src_db: &Path,
    dst_db: &Path,
    cid: &str,
    project_id: Option<&str>,
    set_ide_source: bool,
    trajectory_id: Option<&str>,
) -> Result<(), String> {
    copy_trimmed_and_normalize_antigravity_db(
        src_db,
        dst_db,
        cid,
        project_id,
        set_ide_source,
        trajectory_id,
        None,
    )
}

fn escape_pbtxt_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for ch in title.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn rewrite_pbtxt_title(existing: &str, new_title: &str) -> String {
    let escaped = escape_pbtxt_title(new_title);
    let replacement = format!("title:\"{escaped}\"");
    let bytes = existing.as_bytes();
    let mut i = 0usize;
    while i + 5 <= bytes.len() {
        if &bytes[i..i + 5] == b"title" {
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if prev_ok {
                let mut j = i + 5;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'"' {
                        j += 1;
                        let mut esc = false;
                        while j < bytes.len() {
                            let b = bytes[j];
                            j += 1;
                            if esc {
                                esc = false;
                            } else if b == b'\\' {
                                esc = true;
                            } else if b == b'"' {
                                let mut out =
                                    String::with_capacity(existing.len() + replacement.len());
                                out.push_str(&existing[..i]);
                                out.push_str(&replacement);
                                out.push_str(&existing[j..]);
                                return out;
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    if existing.trim().is_empty() {
        format!("{replacement}\n")
    } else {
        format!("{replacement}  {}", existing.trim_start())
    }
}

fn write_annotation_file(
    src: Option<(&AntigravityStore, &str)>,
    dst_store: &AntigravityStore,
    dst_cid: &str,
    title_override: Option<&str>,
) -> bool {
    let dst_ann = dst_store
        .root
        .join("annotations")
        .join(format!("{dst_cid}.pbtxt"));
    if is_symlink(&dst_ann) {
        return false;
    }
    if let Some(new_title) = title_override.map(str::trim).filter(|s| !s.is_empty()) {
        let base_text = if dst_ann.is_file() {
            fs::read_to_string(&dst_ann).unwrap_or_default()
        } else if let Some((s_store, s_cid)) = src {
            let s_ann = s_store
                .root
                .join("annotations")
                .join(format!("{s_cid}.pbtxt"));
            if s_ann.is_file() && !is_symlink(&s_ann) {
                fs::read_to_string(&s_ann).unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let updated = rewrite_pbtxt_title(&base_text, new_title);
        if atomic_write_file(&dst_ann, updated.as_bytes(), 0o600).is_ok() {
            return true;
        }
        return false;
    }
    let Some((src_store, src_cid)) = src else {
        return false;
    };
    let src_ann = src_store
        .root
        .join("annotations")
        .join(format!("{src_cid}.pbtxt"));
    if !src_ann.is_file() || is_symlink(&src_ann) {
        return false;
    }
    if dst_ann.is_file() && fs::metadata(&dst_ann).is_ok_and(|m| m.size() > 0) {
        return false;
    }
    if let Some(parent) = dst_ann.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if fs::copy(&src_ann, &dst_ann).is_ok() {
        preserve_db_mtime(&src_ann, &dst_ann);
        return true;
    }
    false
}

pub fn write_antigravity_annotation(
    dst_store: &AntigravityStore,
    dst_cid: &str,
    title: &str,
    _updated_iso: &str,
) -> bool {
    write_annotation_file(None, dst_store, dst_cid, Some(title))
}

fn copy_annotation_file(
    src_store: &AntigravityStore,
    src_cid: &str,
    dst_store: &AntigravityStore,
    dst_cid: &str,
) -> bool {
    write_annotation_file(Some((src_store, src_cid)), dst_store, dst_cid, None)
}

#[derive(Debug, Clone)]
struct FusedIdeDivergence {
    /// Exclusive `idx` upper bound (when `steps` has an `idx` column) or row count limit.
    trim_threshold: usize,
    /// Actual number of steps in the extracted IDE branch prefix.
    step_count: usize,
    last_foreign_user_idx: usize,
    prefix_sha: String,
    /// Compaction-invariant fingerprint over `(trim_threshold, [(idx, step_cid, ts_secs)])`
    /// for all `USER_INPUT` steps `< trim_threshold`. Survives Antigravity context compaction
    /// (`status: 3 -> 5` CLEARED and trimmed payloads) so already-recovered forks are never
    /// duplicated after compaction.
    branch_fingerprint: String,
    last_step_mtime: Option<f64>,
}

fn compute_antigravity_user_branch_fingerprint(
    con: &Connection,
    has_idx: bool,
    has_meta: bool,
    has_payload: bool,
    trim_threshold: usize,
) -> Option<String> {
    if (!has_meta && !has_payload) || trim_threshold == 0 {
        return None;
    }
    let idx_expr = if has_idx { "idx" } else { "rowid" };
    let meta_expr = if has_meta { "metadata" } else { "NULL" };
    let payload_expr = if has_payload { "step_payload" } else { "NULL" };
    let sql = if has_idx {
        format!(
            "SELECT {idx_expr}, {meta_expr}, {payload_expr} \
             FROM steps WHERE step_type = 14 AND idx < ?1 ORDER BY idx"
        )
    } else {
        format!(
            "SELECT rowid, {meta_expr}, {payload_expr} \
             FROM (SELECT rowid, step_type, {meta_expr}, {payload_expr} FROM steps ORDER BY rowid LIMIT ?1) \
             WHERE step_type = 14 ORDER BY rowid"
        )
    };
    let mut stmt = con.prepare(&sql).ok()?;
    let mut rows = stmt.query([trim_threshold as i64]).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(b"ag-fused-branch-v1\0");
    hasher.update((trim_threshold as u64).to_le_bytes());
    let mut count = 0usize;
    while let Some(row) = rows.next().ok()? {
        let step_idx = row.get::<_, i64>(0).ok()?.max(0) as u64;
        let meta_bytes: Vec<u8> = match row.get_ref(1).ok()? {
            ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(),
            _ => Vec::new(),
        };
        let payload_bytes: Vec<u8> = match row.get_ref(2).ok()? {
            ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(),
            _ => Vec::new(),
        };
        let step_cid = extract_step_cascade_id(&meta_bytes, &payload_bytes).unwrap_or_default();
        let ts_secs = extract_step_timestamp_secs(&meta_bytes)
            .map(|t| t.floor() as i64)
            .unwrap_or(0);
        hasher.update(step_idx.to_le_bytes());
        hasher.update(b"\0");
        hasher.update(step_cid.as_bytes());
        hasher.update(b"\0");
        hasher.update(ts_secs.to_le_bytes());
        hasher.update(b"\n");
        count += 1;
    }
    if count == 0 {
        return None;
    }
    Some(hex_encode(&hasher.finalize())[..32].to_string())
}

fn db_matches_fused_branch_fingerprint(
    db_path: &Path,
    trim_threshold: usize,
    min_step_count: usize,
    expected_fp: &str,
) -> bool {
    if !db_path.is_file() || expected_fp.is_empty() {
        return false;
    }
    let Ok(con) = open_sqlite_ro(db_path) else {
        return false;
    };
    let total_steps: usize = con
        .query_row("SELECT COUNT(*) FROM steps", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as usize;
    if total_steps < min_step_count {
        return false;
    }
    let step_cols: Vec<String> = con
        .prepare("PRAGMA table_info(steps)")
        .ok()
        .and_then(|mut st| {
            st.query_map([], |r| r.get::<_, String>(1))
                .ok()
                .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default();
    let has_idx = step_cols.iter().any(|c| c.eq_ignore_ascii_case("idx"));
    let has_meta = step_cols.iter().any(|c| c.eq_ignore_ascii_case("metadata"));
    let has_payload = step_cols
        .iter()
        .any(|c| c.eq_ignore_ascii_case("step_payload"));
    compute_antigravity_user_branch_fingerprint(
        &con,
        has_idx,
        has_meta,
        has_payload,
        trim_threshold,
    )
    .as_deref()
        == Some(expected_fp)
}

/// Detect when a T3-backed Antigravity CLI `.db` already had diverged Antigravity IDE turns
/// merged into it by an earlier sync (so T3's `statev2.sqlite` event log never recorded those
/// IDE turns).
///
/// Detection requires:
/// 1. At least one `USER_INPUT` step (`step_type == 14`) originating from `cli_cid` itself
///    (`metadata.f20.f4 == cli_cid` — NEVER triggered by foreign CIDs so a recovered fork that
///    later gets T3 turns never re-triggers as a duplicate-of-duplicate).
/// 2. At least one subsequent `USER_INPUT` step originating from a DIFFERENT `cascade_id`
///    without `<t3_code_instructions>`.
///
/// Returns the exact prefix `[0..ide_branch_end_idx)` ending right before the next `cli_cid`
/// turn (or end of DB), together with its exact `steps_sha256` prefix hash for deterministic,
/// state-reset-safe fork UUIDs.
fn detect_fused_ide_divergence(db_path: &Path, cli_cid: &str) -> Option<FusedIdeDivergence> {
    if !db_path.is_file() || cli_cid.is_empty() {
        return None;
    }
    let con = open_sqlite_ro(db_path).ok()?;
    let step_cols: Vec<String> = con
        .prepare("PRAGMA table_info(steps)")
        .ok()?
        .query_map([], |r| r.get::<_, String>(1))
        .ok()?
        .flatten()
        .collect();
    let has_idx = step_cols.iter().any(|c| c.eq_ignore_ascii_case("idx"));
    let has_meta = step_cols.iter().any(|c| c.eq_ignore_ascii_case("metadata"));
    let has_payload = step_cols
        .iter()
        .any(|c| c.eq_ignore_ascii_case("step_payload"));
    if !has_meta && !has_payload {
        return None;
    }

    let idx_expr = if has_idx { "idx" } else { "rowid" };
    let meta_expr = if has_meta { "metadata" } else { "NULL" };
    let payload_expr = if has_payload { "step_payload" } else { "NULL" };
    let total_steps: usize = con
        .query_row("SELECT COUNT(*) FROM steps", [], |r| r.get::<_, i64>(0))
        .ok()?
        .max(0) as usize;
    if total_steps == 0 {
        return None;
    }

    let user_sql = format!(
        "SELECT {idx_expr}, {meta_expr}, {payload_expr} \
         FROM steps WHERE step_type = 14 ORDER BY {idx_expr}"
    );
    let mut stmt = con.prepare(&user_sql).ok()?;
    let mut rows = stmt.query([]).ok()?;

    let mut seen_own_cli = false;
    let mut last_foreign_user_idx: Option<usize> = None;
    let mut ide_branch_end_idx: Option<usize> = None;

    while let Some(row) = rows.next().ok()? {
        let step_idx = row.get::<_, i64>(0).ok()?.max(0) as usize;
        let meta_bytes: Vec<u8> = match row.get_ref(1).ok()? {
            ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(),
            _ => Vec::new(),
        };
        let payload_bytes: Vec<u8> = match row.get_ref(2).ok()? {
            ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(),
            _ => Vec::new(),
        };
        let step_cid = extract_step_cascade_id(&meta_bytes, &payload_bytes);
        let has_t3_inst = payload_bytes
            .windows(b"<t3_code_instructions>".len())
            .any(|w| w == b"<t3_code_instructions>");
        if step_cid.as_deref() == Some(cli_cid) {
            if last_foreign_user_idx.is_some() && ide_branch_end_idx.is_none() {
                ide_branch_end_idx = Some(step_idx);
            }
            seen_own_cli = true;
        } else if seen_own_cli
            && let Some(ref sc) = step_cid
            && sc != cli_cid
            && !has_t3_inst
        {
            last_foreign_user_idx = Some(step_idx);
            ide_branch_end_idx = None;
        }
    }
    drop(rows);
    drop(stmt);

    let last_foreign = last_foreign_user_idx?;
    let trim_threshold = match ide_branch_end_idx {
        Some(idx) => idx,
        None if has_idx => con
            .query_row("SELECT COALESCE(MAX(idx), -1) + 1 FROM steps", [], |r| {
                r.get::<_, i64>(0)
            })
            .ok()?
            .max(0) as usize,
        None => total_steps,
    };
    if trim_threshold == 0 {
        return None;
    }

    // Compute exact `steps_sha256` over the trimmed prefix matching
    // `inspect_antigravity_db_uncached` byte-for-byte.
    let hash_sql = if has_idx {
        "SELECT * FROM steps WHERE idx < ?1 ORDER BY rowid"
    } else {
        "SELECT * FROM steps ORDER BY rowid LIMIT ?1"
    };
    let mut hstmt = con.prepare(hash_sql).ok()?;
    let col_count = hstmt.column_count();
    let meta_col_pos = hstmt
        .column_names()
        .iter()
        .position(|c| c.eq_ignore_ascii_case("metadata"));
    let mut hasher = Sha256::new();
    let mut last_step_mtime: Option<f64> = None;
    let mut hrows = hstmt.query([trim_threshold as i64]).ok()?;
    let mut counted = 0usize;
    while let Some(row) = hrows.next().ok()? {
        counted += 1;
        for c_idx in 0..col_count {
            let vref = row.get_ref(c_idx).unwrap_or(ValueRef::Null);
            hash_sqlite_value(&mut hasher, vref);
            if Some(c_idx) == meta_col_pos
                && let ValueRef::Blob(b) = vref
                && let Some(ts) = extract_step_timestamp_secs(b)
            {
                last_step_mtime = Some(ts);
            }
        }
    }
    if counted == 0 {
        return None;
    }
    let prefix_sha = hex_encode(&hasher.finalize())[..32].to_string();
    drop(hrows);
    drop(hstmt);
    let branch_fingerprint = compute_antigravity_user_branch_fingerprint(
        &con,
        has_idx,
        has_meta,
        has_payload,
        trim_threshold,
    )
    .unwrap_or_else(|| prefix_sha.clone());

    Some(FusedIdeDivergence {
        trim_threshold,
        step_count: counted,
        last_foreign_user_idx: last_foreign,
        prefix_sha,
        branch_fingerprint,
        last_step_mtime,
    })
}

fn remove_antigravity_conversation(store: &AntigravityStore, cid: &str) {
    let db_path = store.root.join("conversations").join(format!("{cid}.db"));
    for suffix in ["", "-wal", "-shm"] {
        let p = if suffix.is_empty() {
            db_path.clone()
        } else {
            append_suffix(&db_path, suffix)
        };
        if p.exists() && !is_symlink(&p) {
            let _ = fs::remove_file(&p);
        }
    }
    let ann = store.root.join("annotations").join(format!("{cid}.pbtxt"));
    if ann.is_file() && !is_symlink(&ann) {
        let _ = fs::remove_file(&ann);
    }
    let sum_db = store.root.join("conversation_summaries.db");
    if sum_db.is_file()
        && let Ok(con) = open_sqlite_rw(&sum_db, 5)
    {
        let _ = con.execute(
            "DELETE FROM conversation_summaries WHERE conversation_id = ?1",
            [cid],
        );
    }
}

pub fn update_agyhub_summaries_pb(
    store: &AntigravityStore,
    updated_raw_by_cid: &HashMap<String, Vec<u8>>,
) -> Result<(), String> {
    update_agyhub_summaries_proto(store, updated_raw_by_cid, None)
}

fn update_agyhub_summaries_proto(
    store: &AntigravityStore,
    updated_raw_by_cid: &HashMap<String, Vec<u8>>,
    delete_cids: Option<&HashSet<String>>,
) -> Result<(), String> {
    let empty_del = HashSet::new();
    let del_set = delete_cids.unwrap_or(&empty_del);
    if updated_raw_by_cid.is_empty() && del_set.is_empty() {
        return Ok(());
    }
    let pb_path = store.root.join("agyhub_summaries_proto.pb");
    if is_symlink(&pb_path) {
        return Ok(());
    }
    let top_fields = if pb_path.is_file() {
        match fs::read(&pb_path).ok().and_then(|b| decode_fields(&b).ok()) {
            Some(f) => f,
            None => return Ok(()),
        }
    } else if updated_raw_by_cid.is_empty() {
        return Ok(());
    } else {
        Vec::new()
    };

    let mut out_top = Vec::with_capacity(top_fields.len() + updated_raw_by_cid.len());
    let mut seen_cids = HashSet::new();
    for f in top_fields {
        if f.field_num == 1
            && f.wire_type == 2
            && let Ok(sub) = decode_fields(&f.raw)
            && let Some(cid_field) = sub.iter().find(|sf| sf.field_num == 1 && sf.wire_type == 2)
        {
            let cid_s = String::from_utf8_lossy(&cid_field.raw).into_owned();
            if del_set.contains(&cid_s) && !updated_raw_by_cid.contains_key(&cid_s) {
                continue;
            }
            if let Some(new_raw) = updated_raw_by_cid.get(&cid_s) {
                seen_cids.insert(cid_s);
                let encoded = encode_fields(&[
                    PbField {
                        field_num: 1,
                        wire_type: 2,
                        raw: cid_field.raw.clone(),
                    },
                    PbField {
                        field_num: 2,
                        wire_type: 2,
                        raw: new_raw.clone(),
                    },
                ]);
                out_top.push(PbField {
                    field_num: 1,
                    wire_type: 2,
                    raw: encoded,
                });
                continue;
            }
        }
        out_top.push(f);
    }
    for (cid_s, new_raw) in updated_raw_by_cid {
        if !seen_cids.contains(cid_s) {
            let encoded = encode_fields(&[
                PbField {
                    field_num: 1,
                    wire_type: 2,
                    raw: cid_s.as_bytes().to_vec(),
                },
                PbField {
                    field_num: 2,
                    wire_type: 2,
                    raw: new_raw.clone(),
                },
            ]);
            out_top.push(PbField {
                field_num: 1,
                wire_type: 2,
                raw: encoded,
            });
        }
    }
    let bytes = encode_fields(&out_top);
    atomic_write_file(&pb_path, &bytes, 0o600)
}

fn copy_brain_dir(src_brain: &Path, dst_brain: &Path) {
    if !src_brain.is_dir() {
        return;
    }
    fn walk_copy(src: &Path, dst: &Path) {
        let Ok(entries) = fs::read_dir(src) else {
            return;
        };
        let _ = fs::create_dir_all(dst);
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if name_s.ends_with(".lock") || is_symlink(&p) {
                continue;
            }
            let target = dst.join(&name);
            if p.is_dir() {
                walk_copy(&p, &target);
            } else if p.is_file() && fs::copy(&p, &target).is_ok() {
                preserve_db_mtime(&p, &target);
            }
        }
    }
    walk_copy(src_brain, dst_brain);
}

#[derive(Debug, Default, Clone, Copy)]
struct SummaryUpsertMeta {
    last_user_step_idx: Option<usize>,
    set_idle_status: bool,
}

#[allow(clippy::too_many_arguments)]
fn upsert_antigravity_summary_with_meta(
    dst_store: &AntigravityStore,
    src_cols: &[String],
    src_schema: &[String],
    record: &SummaryRecord,
    target_cid: Option<&str>,
    project_id: Option<&str>,
    trajectory_id: Option<&str>,
    meta: SummaryUpsertMeta,
) -> Result<Option<Vec<u8>>, String> {
    let db_path = dst_store.root.join("conversation_summaries.db");
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let is_ide = is_antigravity_ide_store(dst_store);
    let con = open_sqlite_rw(&db_path, 5).map_err(|e| e.to_string())?;
    let has_table: bool = con
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_summaries'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if !has_table {
        for stmt in src_schema {
            let _ = con.execute(stmt, []);
        }
    }
    let dst_cols: Vec<String> = {
        let stmt = con
            .prepare("SELECT * FROM conversation_summaries LIMIT 0")
            .map_err(|e| e.to_string())?;
        stmt.column_names()
            .into_iter()
            .map(ToString::to_string)
            .collect()
    };
    let src_col_set: HashSet<&str> = src_cols.iter().map(String::as_str).collect();
    let common_cols: Vec<String> = dst_cols
        .into_iter()
        .filter(|c| src_col_set.contains(c.as_str()))
        .collect();
    if common_cols.is_empty() {
        return Ok(None);
    }

    let mut out_record = record.clone();
    let effective_cid = target_cid
        .map(ToString::to_string)
        .or_else(|| {
            out_record
                .get("conversation_id")
                .and_then(SqlCell::as_str)
                .map(ToString::to_string)
        })
        .unwrap_or_default();
    if !effective_cid.is_empty() && common_cols.iter().any(|c| c == "conversation_id") {
        out_record.insert(
            "conversation_id".to_string(),
            SqlCell::Text(effective_cid.clone()),
        );
    }
    out_record.insert(
        "app_data_dir".to_string(),
        SqlCell::Text(dst_store.app_data_dir.clone()),
    );
    if let Some(pid) = project_id.filter(|s| !s.is_empty())
        && common_cols.iter().any(|c| c == "project_id")
    {
        out_record.insert("project_id".to_string(), SqlCell::Text(pid.to_string()));
    }
    if is_ide && common_cols.iter().any(|c| c == "source") {
        out_record.insert("source".to_string(), SqlCell::Text(String::new()));
    }
    if meta.set_idle_status {
        if common_cols.iter().any(|c| c == "status") {
            out_record.insert(
                "status".to_string(),
                SqlCell::Text("CASCADE_RUN_STATUS_IDLE".to_string()),
            );
        }
        if common_cols.iter().any(|c| c == "not_fully_idle") {
            out_record.insert("not_fully_idle".to_string(), SqlCell::Int(0));
        }
    }

    let rec_title = out_record
        .get("title")
        .and_then(SqlCell::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let rec_step_count = out_record
        .get("step_count")
        .and_then(SqlCell::as_i64)
        .filter(|&n| n >= 0)
        .map(|n| n as usize);

    let mut new_raw: Option<Vec<u8>> = None;
    if common_cols.iter().any(|c| c == "raw_summary")
        && let Some(raw_bytes) = out_record.get("raw_summary").and_then(SqlCell::as_blob)
        && !raw_bytes.is_empty()
    {
        let rewritten = rewrite_raw_summary_patch(
            raw_bytes,
            &RawSummaryPatch {
                project_id,
                clear_cli_source: is_ide,
                root_conversation_id: if effective_cid.is_empty() {
                    None
                } else {
                    Some(effective_cid.as_str())
                },
                trajectory_id,
                title: rec_title.as_deref(),
                step_count: rec_step_count,
                last_user_step_idx: meta.last_user_step_idx,
                set_idle_status: meta.set_idle_status,
            },
        )
        .unwrap_or_else(|_| raw_bytes.to_vec());
        new_raw = Some(rewritten.clone());
        out_record.insert("raw_summary".to_string(), SqlCell::Blob(rewritten));
    }

    let placeholders: Vec<&str> = vec!["?"; common_cols.len()];
    let sql = format!(
        "INSERT OR REPLACE INTO conversation_summaries ({}) VALUES ({})",
        common_cols.join(","),
        placeholders.join(",")
    );
    let values: Vec<rusqlite::types::Value> = common_cols
        .iter()
        .map(|c| {
            out_record
                .get(c)
                .map(SqlCell::to_rusqlite_value)
                .unwrap_or(rusqlite::types::Value::Null)
        })
        .collect();
    let param_refs: Vec<&dyn ToSql> = values.iter().map(|v| v as &dyn ToSql).collect();
    con.execute(&sql, param_refs.as_slice())
        .map_err(|e| e.to_string())?;
    Ok(new_raw)
}

fn upsert_antigravity_summary(
    dst_store: &AntigravityStore,
    src_cols: &[String],
    src_schema: &[String],
    record: &SummaryRecord,
    target_cid: Option<&str>,
    project_id: Option<&str>,
    trajectory_id: Option<&str>,
) -> Result<Option<Vec<u8>>, String> {
    upsert_antigravity_summary_with_meta(
        dst_store,
        src_cols,
        src_schema,
        record,
        target_cid,
        project_id,
        trajectory_id,
        SummaryUpsertMeta::default(),
    )
}

fn read_annotation_title(store: &AntigravityStore, cid: &str) -> String {
    let ann_path = store.root.join("annotations").join(format!("{cid}.pbtxt"));
    if !ann_path.is_file() || is_symlink(&ann_path) {
        return String::new();
    }
    let Ok(txt) = fs::read_to_string(ann_path) else {
        return String::new();
    };
    // Parse `title: "..."` with escaped quotes/backslashes.
    for line in txt.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("title:") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(after_q) = rest.strip_prefix('"') else {
            continue;
        };
        let mut out = String::new();
        let mut escaped = false;
        for ch in after_q.chars() {
            if escaped {
                match ch {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return out.trim().to_string();
            } else {
                out.push(ch);
            }
        }
    }
    String::new()
}

fn read_first_transcript_user_line(store: &AntigravityStore, cid: &str) -> String {
    let logs_dir = store
        .root
        .join("brain")
        .join(cid)
        .join(".system_generated")
        .join("logs");
    for fname in ["transcript.jsonl", "transcript_full.jsonl"] {
        let p = logs_dir.join(fname);
        if !p.is_file() || is_symlink(&p) {
            continue;
        }
        let Ok(fh) = File::open(&p) else {
            continue;
        };
        let reader = BufReader::new(fh);
        for line in reader.lines().take(40).flatten() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if obj.get("type").and_then(Value::as_str) == Some("USER_INPUT")
                && let Some(content) = obj.get("content").and_then(Value::as_str)
            {
                let cleaned = clean_antigravity_user_text(content);
                for part in cleaned.lines() {
                    let s = part.trim();
                    if !s.is_empty() {
                        return truncate_chars(s, 80);
                    }
                }
            }
        }
    }
    String::new()
}

pub fn resolve_antigravity_title(
    items: &[(&AntigravityStore, &SummaryRecord)],
    cid: &str,
    cid_by_store: Option<&HashMap<String, String>>,
) -> String {
    let cid_for = |st: &AntigravityStore| -> &str {
        cid_by_store
            .and_then(|m| m.get(&st.label))
            .map(String::as_str)
            .unwrap_or(cid)
    };
    for (_, rec) in items {
        if let Some(t) = rec.get("title").and_then(SqlCell::as_str).map(str::trim)
            && !t.is_empty()
        {
            return t.to_string();
        }
    }
    for (store, _) in items {
        let t = read_annotation_title(store, cid_for(store));
        if !t.is_empty() {
            return t;
        }
    }
    for (_, rec) in items {
        if let Some(raw_prev) = rec.get("preview").and_then(SqlCell::as_str).map(str::trim)
            && !raw_prev.is_empty()
        {
            let cleaned = clean_antigravity_user_text(raw_prev);
            for part in cleaned.lines() {
                let s = part.trim();
                if !s.is_empty() {
                    return truncate_chars(s, 80);
                }
            }
        }
    }
    for (store, _) in items {
        let t = read_first_transcript_user_line(store, cid_for(store));
        if !t.is_empty() {
            return t;
        }
    }
    "(untitled)".to_string()
}

fn is_antigravity_conversation_active(
    store: &AntigravityStore,
    cid: &str,
    rec: &SummaryRecord,
    inspected: &InspectedAntigravityDb,
    active_t3_native_ids: &HashSet<String>,
    recent_write_window_s: f64,
) -> Option<String> {
    if active_t3_native_ids.contains(cid) {
        return Some("active run in T3 Code".to_string());
    }
    let status = rec.get("status").and_then(SqlCell::as_str).unwrap_or("");
    let not_idle = rec.get("not_fully_idle").is_some_and(SqlCell::as_bool);
    if status == "CASCADE_RUN_STATUS_RUNNING" || not_idle {
        return Some(format!(
            "conversation is currently running in {}",
            store.label
        ));
    }
    let db_file = store.root.join("conversations").join(format!("{cid}.db"));
    if is_path_recently_modified(&db_file, recent_write_window_s) {
        return Some(format!("database was just modified in {}", store.label));
    }
    if inspected.has_running_step {
        return Some(format!(
            "conversation has an active running step in {}",
            store.label
        ));
    }
    None
}

fn is_synthetic_summary(rec: &SummaryRecord) -> bool {
    rec.get("_synthetic_summary").is_some_and(SqlCell::as_bool)
}

#[derive(Debug, Clone)]
struct LogicalAntigravityConv {
    state_key: String,
    ide_cid: String,
    cli_cid: String,
    legacy_ide_cid: Option<String>,
}

fn build_logical_antigravity_conversations(
    stores: &[AntigravityStore],
    store_data: &HashMap<String, StoreSummaryData>,
    inspected_map: &HashMap<String, InspectedAntigravityDb>,
    ag_links: &mut HashMap<String, String>,
) -> Vec<LogicalAntigravityConv> {
    let ide_stores: Vec<&AntigravityStore> = stores
        .iter()
        .filter(|s| is_antigravity_ide_store(s))
        .collect();
    let cli_stores: Vec<&AntigravityStore> = stores
        .iter()
        .filter(|s| !is_antigravity_ide_store(s))
        .collect();

    let mut ide_cids: BTreeSet<String> = BTreeSet::new();
    let mut ide_sigs: HashMap<String, (usize, String)> = HashMap::new();
    for s in &ide_stores {
        if let Some(data) = store_data.get(&s.label) {
            for cid in data.rows.keys() {
                if s.root
                    .join("conversations")
                    .join(format!("{cid}.db"))
                    .is_file()
                {
                    ide_cids.insert(cid.clone());
                    if let Some(insp) = inspected_map.get(&format!("{}::{cid}", s.label)) {
                        let sig = insp.sig();
                        if ide_sigs.get(cid).is_none_or(|prev| sig.0 > prev.0) {
                            ide_sigs.insert(cid.clone(), sig);
                        }
                    }
                }
            }
        }
    }
    let mut cli_cids: BTreeSet<String> = BTreeSet::new();
    let mut cli_sigs: HashMap<String, (usize, String)> = HashMap::new();
    for s in &cli_stores {
        if let Some(data) = store_data.get(&s.label) {
            for cid in data.rows.keys() {
                if s.root
                    .join("conversations")
                    .join(format!("{cid}.db"))
                    .is_file()
                {
                    cli_cids.insert(cid.clone());
                    if let Some(insp) = inspected_map.get(&format!("{}::{cid}", s.label)) {
                        let sig = insp.sig();
                        if cli_sigs.get(cid).is_none_or(|prev| sig.0 > prev.0) {
                            cli_sigs.insert(cid.clone(), sig);
                        }
                    }
                }
            }
        }
    }

    if ide_stores.is_empty() || cli_stores.is_empty() {
        let union: BTreeSet<String> = ide_cids.union(&cli_cids).cloned().collect();
        return union
            .into_iter()
            .map(|cid| LogicalAntigravityConv {
                state_key: cid.clone(),
                ide_cid: cid.clone(),
                cli_cid: cid,
                legacy_ide_cid: None,
            })
            .collect();
    }

    let mut cli_to_ide: HashMap<String, String> = ag_links
        .iter()
        .filter(|(k, v)| ide_cids.contains(*k) || cli_cids.contains(*v))
        .map(|(k, v)| (v.clone(), k.clone()))
        .collect();

    // Recovery pass A: deterministic fork links (`derive_fork_cid`) take priority over base
    // `derive_cli_cid`/`derive_ide_cid` so resetting the state file after a divergence
    // re-links each branch to its true fork twin instead of re-colliding and spawning duplicates.
    for u in &ide_cids {
        if !ag_links.contains_key(u)
            && let Some((_, sig)) = ide_sigs.get(u)
        {
            let cand_cli = derive_fork_cid("cli", u, sig);
            if cli_cids.contains(&cand_cli) && !cli_to_ide.contains_key(&cand_cli) {
                ag_links.insert(u.clone(), cand_cli.clone());
                cli_to_ide.insert(cand_cli, u.clone());
            }
        }
    }
    for v in &cli_cids {
        if !cli_to_ide.contains_key(v)
            && let Some((_, sig)) = cli_sigs.get(v)
        {
            let cand_ide = derive_fork_cid("ide", v, sig);
            if ide_cids.contains(&cand_ide) && !ag_links.contains_key(&cand_ide) {
                ag_links.insert(cand_ide.clone(), v.clone());
                cli_to_ide.insert(v.clone(), cand_ide);
            }
        }
    }

    // Recovery pass B: unique identical-content non-empty twins across unlinked IDE/CLI chats
    // (protects against duplicates-of-duplicates after state resets even for legacy-migrated forks).
    let mut unlinked_ide_by_sha: HashMap<String, Vec<String>> = HashMap::new();
    for u in &ide_cids {
        if !ag_links.contains_key(u)
            && !cli_cids.contains(u)
            && let Some((steps, sha)) = ide_sigs.get(u)
            && *steps > 0
        {
            unlinked_ide_by_sha
                .entry(sha.clone())
                .or_default()
                .push(u.clone());
        }
    }
    let mut unlinked_cli_by_sha: HashMap<String, Vec<String>> = HashMap::new();
    for v in &cli_cids {
        if !cli_to_ide.contains_key(v)
            && !ide_cids.contains(v)
            && let Some((steps, sha)) = cli_sigs.get(v)
            && *steps > 0
        {
            unlinked_cli_by_sha
                .entry(sha.clone())
                .or_default()
                .push(v.clone());
        }
    }
    let mut shas: Vec<String> = unlinked_ide_by_sha.keys().cloned().collect();
    shas.sort();
    for sha in shas {
        if let (Some(ide_list), Some(cli_list)) =
            (unlinked_ide_by_sha.get(&sha), unlinked_cli_by_sha.get(&sha))
            && ide_list.len() == 1
            && cli_list.len() == 1
        {
            let u = &ide_list[0];
            let v = &cli_list[0];
            if !ag_links.contains_key(u) && !cli_to_ide.contains_key(v) {
                ag_links.insert(u.clone(), v.clone());
                cli_to_ide.insert(v.clone(), u.clone());
            }
        }
    }

    // Recovery pass C: deterministic paired UUIDs (`derive_cli_cid` / `derive_ide_cid`).
    for u in &ide_cids {
        if !ag_links.contains_key(u) {
            let cand_cli = derive_cli_cid(u);
            if cli_cids.contains(&cand_cli) && !cli_to_ide.contains_key(&cand_cli) {
                ag_links.insert(u.clone(), cand_cli.clone());
                cli_to_ide.insert(cand_cli, u.clone());
            }
        }
    }
    for v in &cli_cids {
        if !cli_to_ide.contains_key(v) {
            let cand_ide = derive_ide_cid(v);
            if ide_cids.contains(&cand_ide) && !ag_links.contains_key(&cand_ide) {
                ag_links.insert(cand_ide.clone(), v.clone());
                cli_to_ide.insert(v.clone(), cand_ide);
            }
        }
    }

    let mut remaining_ide = ide_cids;
    let mut remaining_cli = cli_cids;
    let mut logical = Vec::new();

    // Pass 1: Legacy same-UUID collisions.
    let collisions: Vec<String> = remaining_ide
        .intersection(&remaining_cli)
        .cloned()
        .collect();
    for x in collisions {
        // If `IDE/x` was already paired with a distinct CLI fork `f_cli` (e.g. from a prior
        // one-way `to-t3` fork on this legacy collision), treat `(IDE/x, CLI/f_cli)` as its own
        // conversation migrating `IDE/x -> derive_ide_cid(f_cli)` and leave `CLI/x` in
        // `remaining_cli` for Pass 4 so two-way resolution converges to exact 2 copies with 0
        // duplicates-of-duplicates.
        if let Some(f_cli) = ag_links.get(&x).cloned()
            && f_cli != x
            && remaining_cli.contains(&f_cli)
        {
            let target_ide = derive_ide_cid(&f_cli);
            logical.push(LogicalAntigravityConv {
                state_key: f_cli.clone(),
                ide_cid: target_ide.clone(),
                cli_cid: f_cli.clone(),
                legacy_ide_cid: Some(x.clone()),
            });
            remaining_ide.remove(&x);
            remaining_ide.remove(&target_ide);
            remaining_cli.remove(&f_cli);
            continue;
        }
        let target_ide = cli_to_ide
            .get(&x)
            .cloned()
            .unwrap_or_else(|| derive_ide_cid(&x));
        logical.push(LogicalAntigravityConv {
            state_key: x.clone(),
            ide_cid: target_ide.clone(),
            cli_cid: x.clone(),
            legacy_ide_cid: Some(x.clone()),
        });
        remaining_ide.remove(&x);
        remaining_ide.remove(&target_ide);
        remaining_cli.remove(&x);
    }

    // Pass 2: Existing linked pairs.
    let mut link_pairs: Vec<(String, String)> = ag_links
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    link_pairs.sort();
    for (i_cid, c_cid) in link_pairs {
        if remaining_ide.contains(&i_cid) || remaining_cli.contains(&c_cid) {
            logical.push(LogicalAntigravityConv {
                state_key: c_cid.clone(),
                ide_cid: i_cid.clone(),
                cli_cid: c_cid.clone(),
                legacy_ide_cid: None,
            });
            remaining_ide.remove(&i_cid);
            remaining_cli.remove(&c_cid);
        }
    }

    // Pass 3: Brand-new IDE-only chats.
    for u in remaining_ide {
        let c_cid = derive_cli_cid(&u);
        logical.push(LogicalAntigravityConv {
            state_key: c_cid.clone(),
            ide_cid: u,
            cli_cid: c_cid,
            legacy_ide_cid: None,
        });
    }

    // Pass 4: Brand-new CLI/T3-only chats.
    for v in remaining_cli {
        let i_cid = derive_ide_cid(&v);
        logical.push(LogicalAntigravityConv {
            state_key: v.clone(),
            ide_cid: i_cid,
            cli_cid: v,
            legacy_ide_cid: None,
        });
    }

    logical
}

fn index_missing_db_files(store: &AntigravityStore, data: &mut StoreSummaryData) {
    let conv_dir = store.root.join("conversations");
    let Ok(entries) = fs::read_dir(&conv_dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()) == Some("db")
                && !p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('.'))
        })
        .collect();
    files.sort();
    for db_p in files {
        let cid = db_p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if cid.is_empty() || data.rows.contains_key(&cid) {
            continue;
        }
        let mtime_iso = file_mtime_secs(&db_p)
            .map(iso_from_mtime)
            .unwrap_or_default();
        let mut rec = HashMap::new();
        rec.insert("conversation_id".to_string(), SqlCell::Text(cid.clone()));
        rec.insert(
            "app_data_dir".to_string(),
            SqlCell::Text(store.app_data_dir.clone()),
        );
        rec.insert("title".to_string(), SqlCell::Text(String::new()));
        rec.insert("step_count".to_string(), SqlCell::Int(0));
        rec.insert("last_modified_time".to_string(), SqlCell::Text(mtime_iso));
        rec.insert("_synthetic_summary".to_string(), SqlCell::Int(1));
        data.rows.insert(cid, rec);
    }
}

fn is_generic_t3_instruction_title(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower == "(untitled)"
        || lower.starts_with("configure t3 code interaction mode")
        || lower.starts_with("configure t3 interaction mode")
}

fn has_forked_store_title_suffix(title: &str) -> bool {
    let t = title.trim();
    t.ends_with(" (antigravity-ide)")
        || t.ends_with(" (antigravity-cli)")
        || t.contains(" (antigravity-t3:")
}

pub struct AntigravitySyncOptions<'a> {
    pub base_dir: Option<&'a Path>,
    pub direction: &'a str,
    pub workspace_filter: Option<&'a str>,
    pub include_empty: bool,
    pub recent_write_window_s: f64,
    pub dry_run: bool,
}

/// Non-destructive two-way or one-way sync across detected Antigravity native stores.
/// Active/running conversations are skipped untouched. Diverged conversations are kept
/// on both sides by giving the forked branch a distinct conversation UUID.
pub fn sync_antigravity_stores(
    stores_in: &[AntigravityStore],
    state_file: &Path,
    opts: &AntigravitySyncOptions<'_>,
) -> Result<Value, String> {
    let mut warnings: Vec<String> = Vec::new();
    let mut synced: Vec<Value> = Vec::new();
    let mut forked: Vec<Value> = Vec::new();
    let mut migrated_collisions: usize = 0;
    let mut metadata_normalized: usize = 0;
    let mut up_to_date: usize = 0;
    let mut skipped_empty: usize = 0;
    let mut skipped_internal: usize = 0;
    let mut skipped_active: usize = 0;

    let stores_json: Vec<Value> = stores_in
        .iter()
        .map(|s| {
            json!({
                "label": s.label,
                "path": s.root.to_string_lossy(),
                "app_data_dir": s.app_data_dir,
            })
        })
        .collect();

    if stores_in.len() < 2 {
        warnings.push(format!(
            "Found {} Antigravity store(s); need at least 2 stores to sync between them.",
            stores_in.len()
        ));
        return Ok(json!({
            "status": "skipped",
            "direction": opts.direction,
            "stores": stores_json,
            "synced": synced,
            "forked": forked,
            "migrated_collisions": 0,
            "metadata_normalized": 0,
            "up_to_date": 0,
            "skipped_empty": 0,
            "skipped_internal": 0,
            "skipped_active": 0,
            "warnings": warnings,
        }));
    }

    if !matches!(opts.direction, "two-way" | "to-t3" | "from-t3") {
        return Err(format!("Unsupported sync direction: {}", opts.direction));
    }

    let bridge_only_cli_cids: HashSet<String> = if state_file.is_file()
        && crate::hub_db::HubDb::open_readonly(state_file).is_ok()
        && let Ok(hub) = crate::hub_db::HubDb::open_readonly(state_file)
    {
        hub.list_all_copies()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| {
                c.provider_family == "antigravity" && c.metadata_json.contains("t3_bridge_only")
            })
            .map(|c| c.native_id)
            .collect()
    } else {
        HashSet::new()
    };

    let mut store_data: HashMap<String, StoreSummaryData> = HashMap::new();
    let mut unreadable_labels: HashSet<String> = HashSet::new();
    for store in stores_in {
        match read_antigravity_summaries(store) {
            Ok(mut data) => {
                index_missing_db_files(store, &mut data);
                store_data.insert(store.label.clone(), data);
            }
            Err(e) => {
                warnings.push(format!(
                    "Could not read summary database for {} ({}); excluding store from this sync: {e}",
                    store.label,
                    store.root.display()
                ));
                unreadable_labels.insert(store.label.clone());
            }
        }
    }

    let stores: Vec<AntigravityStore> = stores_in
        .iter()
        .filter(|s| !unreadable_labels.contains(&s.label))
        .cloned()
        .collect();
    if stores.len() < 2 {
        warnings.push(format!(
            "Only {} readable Antigravity store(s) available; skipping sync to avoid overwriting unread chats.",
            stores.len()
        ));
        return Ok(json!({
            "status": "skipped",
            "direction": opts.direction,
            "stores": stores_json,
            "synced": synced,
            "forked": forked,
            "migrated_collisions": 0,
            "metadata_normalized": 0,
            "up_to_date": 0,
            "skipped_empty": 0,
            "skipped_internal": 0,
            "skipped_active": 0,
            "warnings": warnings,
        }));
    }

    let (source_stores, dest_stores): (Vec<AntigravityStore>, Vec<AntigravityStore>) =
        match opts.direction {
            "two-way" => (stores.clone(), stores.clone()),
            "to-t3" => (
                stores
                    .iter()
                    .filter(|s| is_antigravity_ide_store(s))
                    .cloned()
                    .collect(),
                stores
                    .iter()
                    .filter(|s| !is_antigravity_ide_store(s))
                    .cloned()
                    .collect(),
            ),
            _ => (
                stores
                    .iter()
                    .filter(|s| !is_antigravity_ide_store(s))
                    .cloned()
                    .collect(),
                stores
                    .iter()
                    .filter(|s| is_antigravity_ide_store(s))
                    .cloned()
                    .collect(),
            ),
        };

    if source_stores.is_empty() || dest_stores.is_empty() {
        warnings.push(format!(
            "Direction {:?} requires readable Antigravity IDE and Antigravity CLI/T3 stores.",
            opts.direction
        ));
        return Ok(json!({
            "status": "skipped",
            "direction": opts.direction,
            "stores": stores_json,
            "synced": synced,
            "forked": forked,
            "migrated_collisions": 0,
            "metadata_normalized": 0,
            "up_to_date": 0,
            "skipped_empty": 0,
            "skipped_internal": 0,
            "skipped_active": 0,
            "warnings": warnings,
        }));
    }

    let source_labels: HashSet<String> = source_stores.iter().map(|s| s.label.clone()).collect();
    let dest_labels: HashSet<String> = dest_stores.iter().map(|s| s.label.clone()).collect();
    let store_by_label: HashMap<String, AntigravityStore> = stores
        .iter()
        .map(|s| (s.label.clone(), s.clone()))
        .collect();
    let workspace_project_map = load_antigravity_workspace_project_map(None);
    let (_, active_t3_native_ids) = opts.base_dir.map(read_active_t3_runs).unwrap_or_default();
    let (_, t3_by_native) = opts
        .base_dir
        .map(read_t3_provider_thread_info)
        .unwrap_or_default();
    let mut t3_run_backed_cids: HashSet<String> = HashSet::new();
    let mut t3_native_titles: HashMap<String, String> = HashMap::new();
    for ((_, native_id), info) in &t3_by_native {
        if info.total_runs > 0 || !info.is_current_native {
            t3_run_backed_cids.insert(native_id.clone());
        }
        if info.is_current_native && !info.title.is_empty() && info.title != "(untitled)" {
            t3_native_titles
                .entry(native_id.clone())
                .or_insert_with(|| info.title.clone());
        }
    }
    for ((_, native_id), info) in &t3_by_native {
        if !info.is_current_native && !info.title.is_empty() && info.title != "(untitled)" {
            t3_native_titles
                .entry(native_id.clone())
                .or_insert_with(|| info.title.clone());
        }
    }

    let mut state = SyncState::load(state_file)?;
    let mut sig_cache = state.load_ag_sig_cache();
    let mut ag_links: HashMap<String, String> = state
        .object_section("antigravity_links")
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut ag_forked_cli: Map<String, Value> = state
        .object_section("antigravity_forked_cli_cids")
        .cloned()
        .unwrap_or_default();
    let mut ag_recovered_forks: Map<String, Value> = state
        .object_section("antigravity_recovered_forks")
        .cloned()
        .unwrap_or_default();
    let mut ag_fused_checked: Map<String, Value> = state
        .object_section("antigravity_fused_checked")
        .cloned()
        .unwrap_or_default();

    // Pre-inspect ALL relevant Antigravity DBs across all stores in ONE parallel stat-cached pass
    // BEFORE pairing logical conversations so fork/exact-content twin recovery works even after a state reset.
    let mut inspect_jobs = Vec::new();
    let mut seen_inspect_keys = HashSet::new();
    for store in &stores {
        if let Some(data) = store_data.get(&store.label) {
            for (cid, rec) in &data.rows {
                let db_path = store.root.join("conversations").join(format!("{cid}.db"));
                if !db_path.is_file() {
                    continue;
                }
                let job_key = format!("{}::{cid}", store.label);
                if seen_inspect_keys.insert(job_key.clone()) {
                    let ws_uris = rec
                        .get("workspace_uris")
                        .and_then(SqlCell::as_str)
                        .map(ToString::to_string);
                    let need_blob = is_synthetic_summary(rec) || ws_uris.is_none();
                    inspect_jobs.push((job_key, db_path, ws_uris, need_blob));
                }
            }
        }
    }
    let (inspected_map, sig_cache_dirty) =
        inspect_antigravity_dbs_batch(inspect_jobs, &mut sig_cache, opts.recent_write_window_s);

    let logical_convs = build_logical_antigravity_conversations(
        &stores,
        &store_data,
        &inspected_map,
        &mut ag_links,
    );

    let mut hub_updates_by_store: HashMap<String, HashMap<String, Vec<u8>>> = HashMap::new();
    let mut hub_deletes_by_store: HashMap<String, HashSet<String>> = HashMap::new();

    let target_cid_for = |store: &AntigravityStore, lc: &LogicalAntigravityConv| -> String {
        if is_antigravity_ide_store(store) {
            lc.ide_cid.clone()
        } else {
            lc.cli_cid.clone()
        }
    };

    // Clone mutable antigravity watermark section for editing, then write back on cleanup.
    let mut ag_state: Map<String, Value> = state
        .object_section("antigravity")
        .cloned()
        .unwrap_or_default();

    #[derive(Clone)]
    struct PresentEntry {
        store: AntigravityStore,
        cid: String,
        rec: SummaryRecord,
        inspected: InspectedAntigravityDb,
        sig: (usize, String),
    }

    let select_summary_payload = |src_store: &AntigravityStore,
                                  src_rec: &SummaryRecord,
                                  src_sig: &(usize, String),
                                  all_present: &[PresentEntry]|
     -> (Vec<String>, Vec<String>, SummaryRecord) {
        let s_data = &store_data[&src_store.label];
        if !is_synthetic_summary(src_rec) && !s_data.cols.is_empty() {
            return (
                s_data.cols.clone(),
                s_data.schema_sql.clone(),
                src_rec.clone(),
            );
        }
        for p in all_present {
            let p_data = &store_data[&p.store.label];
            if !is_synthetic_summary(&p.rec) && !p_data.cols.is_empty() {
                let mut merged = p.rec.clone();
                merged.insert("step_count".to_string(), SqlCell::Int(src_sig.0 as i64));
                if let Some(lm) = src_rec
                    .get("last_modified_time")
                    .and_then(SqlCell::as_str)
                    .filter(|s| !s.is_empty())
                {
                    merged.insert(
                        "last_modified_time".to_string(),
                        SqlCell::Text(lm.to_string()),
                    );
                }
                return (p_data.cols.clone(), p_data.schema_sql.clone(), merged);
            }
        }
        (
            s_data.cols.clone(),
            s_data.schema_sql.clone(),
            src_rec.clone(),
        )
    };

    for lc in &logical_convs {
        let mut present: Vec<PresentEntry> = Vec::new();
        let mut stale_legacy_cleanup_stores: BTreeSet<String> = BTreeSet::new();
        let mut diverged_legacy_copies: Vec<PresentEntry> = Vec::new();
        let mut conv_error: Option<String> = None;

        for store in &stores {
            let target_cid = target_cid_for(store, lc);
            let mut s_cid = target_cid.clone();
            if is_antigravity_ide_store(store)
                && let Some(ref leg_cid) = lc.legacy_ide_cid
                && leg_cid != &target_cid
            {
                let legacy_db = store
                    .root
                    .join("conversations")
                    .join(format!("{leg_cid}.db"));
                let target_db = store
                    .root
                    .join("conversations")
                    .join(format!("{target_cid}.db"));
                let has_legacy = legacy_db.is_file();
                let has_target = target_db.is_file();
                if has_legacy && has_target {
                    match (
                        read_antigravity_step_hashes(store, leg_cid),
                        read_antigravity_step_hashes(store, &target_cid),
                    ) {
                        (Ok(leg_h), Ok(tgt_h)) => {
                            if tgt_h.len() >= leg_h.len() && tgt_h[..leg_h.len()] == leg_h[..] {
                                s_cid = target_cid.clone();
                                stale_legacy_cleanup_stores.insert(store.label.clone());
                            } else if leg_h.len() >= tgt_h.len()
                                && leg_h[..tgt_h.len()] == tgt_h[..]
                            {
                                s_cid = leg_cid.clone();
                            } else {
                                s_cid = target_cid.clone();
                                if let Some(leg_rec) = store_data[&store.label].rows.get(leg_cid)
                                    && let Some(leg_insp) =
                                        inspected_map.get(&format!("{}::{leg_cid}", store.label))
                                {
                                    diverged_legacy_copies.push(PresentEntry {
                                        store: store.clone(),
                                        cid: leg_cid.clone(),
                                        rec: leg_rec.clone(),
                                        sig: leg_insp.sig(),
                                        inspected: leg_insp.clone(),
                                    });
                                }
                            }
                        }
                        (Err(e), _) | (_, Err(e)) => {
                            conv_error = Some(e);
                            break;
                        }
                    }
                } else if has_legacy {
                    s_cid = leg_cid.clone();
                }
            }

            let Some(rec) = store_data[&store.label].rows.get(&s_cid) else {
                continue;
            };
            let Some(insp) = inspected_map.get(&format!("{}::{s_cid}", store.label)) else {
                continue;
            };
            present.push(PresentEntry {
                store: store.clone(),
                cid: s_cid,
                rec: rec.clone(),
                sig: insp.sig(),
                inspected: insp.clone(),
            });
        }

        if let Some(err) = conv_error {
            warnings.push(format!(
                "Skipping Antigravity conversation {}: {err}",
                lc.cli_cid
            ));
            continue;
        }
        if present.is_empty() {
            continue;
        }
        // Skip mirroring bridge-only converted copies (created solely for `<src> -> t3` when
        // `<src> -> antigravity` is disabled in `sync-targets.yaml`) into Antigravity IDE stores.
        if bridge_only_cli_cids.contains(&lc.cli_cid)
            && !present.iter().any(|p| is_antigravity_ide_store(&p.store))
        {
            continue;
        }

        let ws_match = present.iter().any(|p| {
            matches_workspace_uris(
                p.rec.get("workspace_uris").and_then(SqlCell::as_str),
                opts.workspace_filter,
            ) || (opts.workspace_filter.is_some()
                && p.inspected.blob_workspace_uris.iter().any(|u| {
                    file_uri_to_path(u).is_some_and(|path| {
                        realpath_lossy(&path) == realpath_lossy(opts.workspace_filter.unwrap())
                    })
                }))
        });
        if !ws_match {
            continue;
        }

        let max_steps = present.iter().map(|p| p.sig.0).max().unwrap_or(0);
        let any_title = present.iter().any(|p| {
            p.rec
                .get("title")
                .and_then(SqlCell::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        });
        if !opts.include_empty && max_steps == 0 && !any_title {
            skipped_empty += 1;
            continue;
        }

        let is_t3_internal = present
            .iter()
            .any(|p| p.inspected.is_ephemeral_t3 || p.inspected.is_aborted_handoff);
        if is_t3_internal {
            skipped_internal += 1;
            continue;
        }

        let cid_by_store: HashMap<String, String> = present
            .iter()
            .map(|p| (p.store.label.clone(), p.cid.clone()))
            .collect();
        let title_items: Vec<(&AntigravityStore, &SummaryRecord)> =
            present.iter().map(|p| (&p.store, &p.rec)).collect();
        let display_title =
            resolve_antigravity_title(&title_items, &lc.cli_cid, Some(&cid_by_store));

        // Active-conversation guard.
        let mut active_reason: Option<String> = None;
        let mut active_cid = lc.cli_cid.clone();
        for p in present.iter().chain(diverged_legacy_copies.iter()) {
            if let Some(reason) = is_antigravity_conversation_active(
                &p.store,
                &p.cid,
                &p.rec,
                &p.inspected,
                &active_t3_native_ids,
                opts.recent_write_window_s,
            ) {
                active_reason = Some(reason);
                active_cid = p.cid.clone();
                break;
            }
        }
        if let Some(reason) = active_reason {
            skipped_active += 1;
            warnings.push(format!(
                "Skipping active Antigravity conversation {active_cid} ({display_title}): {reason}."
            ));
            continue;
        }

        // Preserve any diverged legacy IDE copy under its own fresh forked UUID (only in two-way
        // mode so one-way `to-t3` stays read-only on IDE and one-way `from-t3` stays idempotent).
        if opts.direction == "two-way" {
            for leg in &diverged_legacy_copies {
                if !dest_labels.contains(&leg.store.label) {
                    continue;
                }
                let fork_ide = derive_fork_cid("ide-legacy", &leg.cid, &leg.sig.1);
                let fork_cli = derive_cli_cid(&fork_ide);
                let (l_cols, l_schema, mut f_rec) =
                    select_summary_payload(&leg.store, &leg.rec, &leg.sig, &present);
                let base_t = f_rec
                    .get("title")
                    .and_then(SqlCell::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&display_title)
                    .to_string();
                let legacy_title =
                    if !base_t.is_empty() && !base_t.contains(&format!("({})", leg.store.label)) {
                        format!("{base_t} ({} legacy)", leg.store.label)
                    } else {
                        base_t
                    };
                if !legacy_title.is_empty() {
                    f_rec.insert("title".to_string(), SqlCell::Text(legacy_title.clone()));
                }
                let mut fork_targets: Vec<String> = vec![leg.store.label.clone()];

                if !opts.dry_run {
                    let t_pid = resolve_antigravity_project_id(&[&leg.rec], &workspace_project_map);
                    let fork_db = leg
                        .store
                        .root
                        .join("conversations")
                        .join(format!("{fork_ide}.db"));
                    let fork_traj = derive_traj_id(&fork_ide);
                    let _ = copy_and_normalize_antigravity_db(
                        &leg.store
                            .root
                            .join("conversations")
                            .join(format!("{}.db", leg.cid)),
                        &fork_db,
                        &fork_ide,
                        t_pid.as_deref(),
                        true,
                        Some(&fork_traj),
                    );
                    copy_brain_dir(
                        &leg.store.root.join("brain").join(&leg.cid),
                        &leg.store.root.join("brain").join(&fork_ide),
                    );
                    copy_annotation_file(&leg.store, &leg.cid, &leg.store, &fork_ide);
                    if !l_cols.is_empty()
                        && !is_synthetic_summary(&f_rec)
                        && let Ok(Some(new_raw)) = upsert_antigravity_summary(
                            &leg.store,
                            &l_cols,
                            &l_schema,
                            &f_rec,
                            Some(&fork_ide),
                            t_pid.as_deref(),
                            Some(&fork_traj),
                        )
                    {
                        hub_updates_by_store
                            .entry(leg.store.label.clone())
                            .or_default()
                            .insert(fork_ide.clone(), new_raw);
                    }
                    let ide_written_sig = inspect_antigravity_db_uncached(&fork_db, None, false)
                        .map(|d| d.sig())
                        .unwrap_or_else(|_| leg.sig.clone());
                    let mut saved_by_root: HashMap<String, (String, (usize, String))> =
                        HashMap::new();
                    saved_by_root.insert(
                        leg.store.root.to_string_lossy().into_owned(),
                        (fork_ide.clone(), ide_written_sig),
                    );

                    // Immediately propagate the evacuated legacy branch to all other destination
                    // stores so two-way resolution converges in a single pass.
                    for dst_store in &dest_stores {
                        if dst_store.label == leg.store.label {
                            continue;
                        }
                        let dst_is_ide = is_antigravity_ide_store(dst_store);
                        let dst_cid = if dst_is_ide { &fork_ide } else { &fork_cli };
                        let dst_db = dst_store
                            .root
                            .join("conversations")
                            .join(format!("{dst_cid}.db"));
                        let dst_traj = derive_traj_id(dst_cid);
                        if copy_and_normalize_antigravity_db(
                            &fork_db,
                            &dst_db,
                            dst_cid,
                            t_pid.as_deref(),
                            dst_is_ide,
                            Some(&dst_traj),
                        )
                        .is_ok()
                        {
                            let wsig = inspect_antigravity_db_uncached(&dst_db, None, false)
                                .map(|d| d.sig())
                                .unwrap_or_else(|_| leg.sig.clone());
                            copy_brain_dir(
                                &leg.store.root.join("brain").join(&fork_ide),
                                &dst_store.root.join("brain").join(dst_cid),
                            );
                            copy_annotation_file(&leg.store, &fork_ide, dst_store, dst_cid);
                            if !l_cols.is_empty()
                                && !is_synthetic_summary(&f_rec)
                                && let Ok(Some(new_raw)) = upsert_antigravity_summary(
                                    dst_store,
                                    &l_cols,
                                    &l_schema,
                                    &f_rec,
                                    Some(dst_cid),
                                    t_pid.as_deref(),
                                    Some(&dst_traj),
                                )
                                && dst_is_ide
                            {
                                hub_updates_by_store
                                    .entry(dst_store.label.clone())
                                    .or_default()
                                    .insert(dst_cid.clone(), new_raw);
                            }
                            saved_by_root.insert(
                                dst_store.root.to_string_lossy().into_owned(),
                                (dst_cid.clone(), wsig),
                            );
                            fork_targets.push(dst_store.label.clone());
                        }
                    }

                    remove_antigravity_conversation(&leg.store, &leg.cid);
                    hub_deletes_by_store
                        .entry(leg.store.label.clone())
                        .or_default()
                        .insert(leg.cid.clone());
                    ag_links.insert(fork_ide.clone(), fork_cli.clone());
                    let b_entry = ag_state
                        .entry(fork_cli.clone())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(map) = b_entry.as_object_mut() {
                        let lm = leg
                            .rec
                            .get("last_modified_time")
                            .and_then(SqlCell::as_str)
                            .unwrap_or("");
                        for (root_str, (saved_cid, saved_sig)) in &saved_by_root {
                            map.insert(
                                root_str.clone(),
                                json!({
                                    "cid": saved_cid,
                                    "step_count": saved_sig.0,
                                    "steps_sha256": saved_sig.1,
                                    "last_modified_time": lm,
                                }),
                            );
                        }
                    }
                } else {
                    for dst_store in &dest_stores {
                        if dst_store.label != leg.store.label {
                            fork_targets.push(dst_store.label.clone());
                        }
                    }
                }
                forked.push(json!({
                    "original_conversation_id": leg.cid,
                    "ide_conversation_id": fork_ide,
                    "cli_conversation_id": fork_cli,
                    "new_conversation_id": fork_ide,
                    "title": format!("{display_title} ({} legacy)", leg.store.label),
                    "from": leg.store.label,
                    "to": fork_targets,
                    "step_count": leg.sig.0,
                }));
            }
        }

        let prev_watermarks = ag_state
            .get(&lc.state_key)
            .or_else(|| ag_state.get(&lc.ide_cid))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        let mut changed_indices: Vec<usize> = Vec::new();
        let mut changed_labels: HashSet<String> = HashSet::new();
        let mut all_watermarked = true;

        for (idx, p) in present.iter().enumerate() {
            let root_key = p.store.root.to_string_lossy();
            let wm_opt = prev_watermarks
                .get(root_key.as_ref())
                .and_then(Value::as_object);
            match wm_opt {
                None => {
                    all_watermarked = false;
                    changed_indices.push(idx);
                    changed_labels.insert(p.store.label.clone());
                }
                Some(wm) => {
                    let prev_steps =
                        wm.get("step_count").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let prev_digest = wm.get("steps_sha256").and_then(Value::as_str);
                    let changed = match prev_digest {
                        None => prev_steps != p.sig.0,
                        Some(d) => prev_steps != p.sig.0 || d != p.sig.1,
                    };
                    if changed {
                        changed_indices.push(idx);
                        changed_labels.insert(p.store.label.clone());
                    }
                }
            }
        }

        let present_source_indices: Vec<usize> = present
            .iter()
            .enumerate()
            .filter(|(_, p)| source_labels.contains(&p.store.label))
            .map(|(i, _)| i)
            .collect();
        if opts.direction != "two-way" && present_source_indices.is_empty() {
            continue;
        }

        let distinct_present_sigs: HashSet<&(usize, String)> =
            present.iter().map(|p| &p.sig).collect();
        let distinct_changed_sigs: HashSet<&(usize, String)> =
            changed_indices.iter().map(|&i| &present[i].sig).collect();

        let winner_idx: Option<usize> = if present.len() == 1 {
            Some(0)
        } else if distinct_present_sigs.len() == 1 {
            if opts.direction != "two-way" && !present_source_indices.is_empty() {
                Some(present_source_indices[0])
            } else {
                Some(0)
            }
        } else if all_watermarked && changed_indices.len() == 1 {
            Some(changed_indices[0])
        } else if all_watermarked && changed_indices.len() > 1 && distinct_changed_sigs.len() == 1 {
            changed_indices
                .iter()
                .copied()
                .find(|&i| source_labels.contains(&present[i].store.label))
                .or_else(|| Some(changed_indices[0]))
        } else {
            let mut items_with_hashes: Vec<(usize, Vec<String>)> = Vec::new();
            let mut hash_err = None;
            for (i, p) in present.iter().enumerate() {
                match read_antigravity_step_hashes(&p.store, &p.cid) {
                    Ok(h) => items_with_hashes.push((i, h)),
                    Err(e) => {
                        hash_err = Some(e);
                        break;
                    }
                }
            }
            if let Some(err) = hash_err {
                warnings.push(format!(
                    "Skipping Antigravity conversation {}: {err}",
                    lc.cli_cid
                ));
                continue;
            }
            find_unique_prefix_superset(&items_with_hashes).map(|pos| items_with_hashes[pos].0)
        };

        // If the winning copy would overwrite a CLI/ACP store DB owned by a live T3 thread
        // that already has T3 runs (`total_runs > 0`), do NOT overwrite that DB underneath T3:
        // T3 Code's `statev2.sqlite` event log cannot append external IDE turns in-place, so
        // overwriting the backing DB causes split-brain between T3's UI and the model context.
        // Instead, treat them as diverged so T3's thread keeps its consistent DB untouched while
        // the progressed IDE/other branch forks into its own CLI UUID and imports as a second T3 thread.
        let winner_overwrites_t3_backed_cli = winner_idx.is_some_and(|wi| {
            let win = &present[wi];
            present.iter().enumerate().any(|(idx, p)| {
                idx != wi
                    && p.sig != win.sig
                    && !is_antigravity_ide_store(&p.store)
                    && dest_labels.contains(&p.store.label)
                    && t3_run_backed_cids.contains(&p.cid)
            })
        });
        let winner_idx = if winner_overwrites_t3_backed_cli {
            None
        } else {
            winner_idx
        };

        // Diverged conversation: keep every distinct branch intact under its own globally unique
        // (ide_cid, cli_cid) pair across all stores, evacuating any colliding copies before writing.
        if winner_idx.is_none() {
            let non_synth_recs: Vec<&SummaryRecord> = present
                .iter()
                .filter(|p| !is_synthetic_summary(&p.rec))
                .map(|p| &p.rec)
                .collect();
            let target_project_id =
                resolve_antigravity_project_id(&non_synth_recs, &workspace_project_map);

            let mut branch_order: Vec<(usize, String)> = Vec::new();
            let mut branches_by_sig: HashMap<(usize, String), Vec<usize>> = HashMap::new();
            for (idx, p) in present.iter().enumerate() {
                if !branches_by_sig.contains_key(&p.sig) {
                    branch_order.push(p.sig.clone());
                }
                branches_by_sig.entry(p.sig.clone()).or_default().push(idx);
            }

            if !opts.dry_run {
                ag_state.remove(&lc.state_key);
                if lc.ide_cid != lc.state_key {
                    ag_state.remove(&lc.ide_cid);
                }
                if ag_links.get(&lc.ide_cid).map(String::as_str) == Some(lc.cli_cid.as_str()) {
                    ag_links.remove(&lc.ide_cid);
                }
            }

            struct PlannedForkBranch {
                sig: (usize, String),
                indices: Vec<usize>,
                src_idx: usize,
                fork_title: String,
                b_cols: Vec<String>,
                b_schema: Vec<String>,
                b_rec: SummaryRecord,
                effective_src_cid: String,
                evacuate_indices: Vec<usize>,
                is_legacy_evacuation: bool,
                branch_ide_cid: Option<String>,
                branch_cli_cid: Option<String>,
                branch_cids_by_root: HashMap<String, (String, (usize, String))>,
            }

            let mut claimed_ide_cids: HashSet<String> = HashSet::new();
            let mut claimed_cli_cids: HashSet<String> = HashSet::new();
            let mut planned_branches: Vec<PlannedForkBranch> = Vec::new();

            for branch_sig in branch_order {
                let branch_indices = branches_by_sig[&branch_sig].clone();
                let src_idx = branch_indices
                    .iter()
                    .copied()
                    .find(|&i| source_labels.contains(&present[i].store.label))
                    .unwrap_or(branch_indices[0]);
                let src = &present[src_idx];
                if opts.direction != "two-way" && !source_labels.contains(&src.store.label) {
                    continue;
                }
                let mut src_title =
                    resolve_antigravity_title(&[(&src.store, &src.rec)], &src.cid, None);
                if is_generic_t3_instruction_title(&src_title)
                    && let Some(t3_t) = present.iter().find_map(|p| t3_native_titles.get(&p.cid))
                {
                    src_title = t3_t.clone();
                }
                let fork_title = if src_title.contains(&format!("({})", src.store.label)) {
                    src_title
                } else {
                    format!("{src_title} ({})", src.store.label)
                };
                let (b_cols, b_schema, b_rec) =
                    select_summary_payload(&src.store, &src.rec, &branch_sig, &present);

                let src_is_ide = is_antigravity_ide_store(&src.store);
                let mut effective_src_cid = src.cid.clone();
                let mut evacuate_indices: Vec<usize> = Vec::new();
                let mut is_legacy_evacuation = false;

                if src_is_ide
                    && dest_labels.contains(&src.store.label)
                    && lc.legacy_ide_cid.as_deref() == Some(src.cid.as_str())
                    && src.cid == lc.cli_cid
                {
                    effective_src_cid = derive_fork_cid("ide", &src.cid, &branch_sig.1);
                    is_legacy_evacuation = true;
                    for &i in &branch_indices {
                        if is_antigravity_ide_store(&present[i].store)
                            && dest_labels.contains(&present[i].store.label)
                        {
                            evacuate_indices.push(i);
                        }
                    }
                } else if src_is_ide && claimed_ide_cids.contains(&src.cid) {
                    effective_src_cid = derive_fork_cid("ide", &src.cid, &branch_sig.1);
                    for &i in &branch_indices {
                        if is_antigravity_ide_store(&present[i].store)
                            && dest_labels.contains(&present[i].store.label)
                        {
                            evacuate_indices.push(i);
                        }
                    }
                } else if !src_is_ide && claimed_cli_cids.contains(&src.cid) {
                    effective_src_cid = derive_fork_cid("cli", &src.cid, &branch_sig.1);
                    for &i in &branch_indices {
                        if !is_antigravity_ide_store(&present[i].store)
                            && dest_labels.contains(&present[i].store.label)
                        {
                            evacuate_indices.push(i);
                        }
                    }
                }

                let branch_ide_cid = if src_is_ide {
                    claimed_ide_cids.insert(effective_src_cid.clone());
                    Some(effective_src_cid.clone())
                } else {
                    None
                };
                let branch_cli_cid = if !src_is_ide {
                    claimed_cli_cids.insert(effective_src_cid.clone());
                    Some(effective_src_cid.clone())
                } else {
                    None
                };

                let mut branch_cids_by_root: HashMap<String, (String, (usize, String))> =
                    HashMap::new();
                for &i in &branch_indices {
                    let p = &present[i];
                    let saved = if evacuate_indices.contains(&i) {
                        effective_src_cid.clone()
                    } else {
                        p.cid.clone()
                    };
                    branch_cids_by_root.insert(
                        p.store.root.to_string_lossy().into_owned(),
                        (saved, p.sig.clone()),
                    );
                }

                planned_branches.push(PlannedForkBranch {
                    sig: branch_sig,
                    indices: branch_indices,
                    src_idx,
                    fork_title,
                    b_cols,
                    b_schema,
                    b_rec,
                    effective_src_cid,
                    evacuate_indices,
                    is_legacy_evacuation,
                    branch_ide_cid,
                    branch_cli_cid,
                    branch_cids_by_root,
                });
            }

            // Phase 1: Evacuate any colliding secondary same-side or legacy-colliding copies
            // to their non-colliding fork UUIDs BEFORE Phase 2 writes any keeper branches.
            for pb in &planned_branches {
                if pb.evacuate_indices.is_empty() || opts.dry_run {
                    continue;
                }
                for &i in &pb.evacuate_indices {
                    let p = &present[i];
                    let p_is_ide = is_antigravity_ide_store(&p.store);
                    let new_db = p
                        .store
                        .root
                        .join("conversations")
                        .join(format!("{}.db", pb.effective_src_cid));
                    let new_traj = derive_traj_id(&pb.effective_src_cid);
                    let _ = copy_and_normalize_antigravity_db(
                        &p.store
                            .root
                            .join("conversations")
                            .join(format!("{}.db", p.cid)),
                        &new_db,
                        &pb.effective_src_cid,
                        target_project_id.as_deref(),
                        p_is_ide,
                        Some(&new_traj),
                    );
                    copy_brain_dir(
                        &p.store.root.join("brain").join(&p.cid),
                        &p.store.root.join("brain").join(&pb.effective_src_cid),
                    );
                    write_annotation_file(
                        Some((&p.store, &p.cid)),
                        &p.store,
                        &pb.effective_src_cid,
                        if pb.is_legacy_evacuation {
                            None
                        } else {
                            Some(&pb.fork_title)
                        },
                    );
                    if !pb.b_cols.is_empty() && !is_synthetic_summary(&pb.b_rec) {
                        let mut ev_rec = pb.b_rec.clone();
                        ev_rec.insert("step_count".to_string(), SqlCell::Int(pb.sig.0 as i64));
                        if !pb.is_legacy_evacuation {
                            ev_rec
                                .insert("title".to_string(), SqlCell::Text(pb.fork_title.clone()));
                        }
                        if let Ok(Some(new_raw)) = upsert_antigravity_summary_with_meta(
                            &p.store,
                            &pb.b_cols,
                            &pb.b_schema,
                            &ev_rec,
                            Some(&pb.effective_src_cid),
                            target_project_id.as_deref(),
                            Some(&new_traj),
                            SummaryUpsertMeta {
                                last_user_step_idx: None,
                                set_idle_status: true,
                            },
                        ) && p_is_ide
                        {
                            hub_updates_by_store
                                .entry(p.store.label.clone())
                                .or_default()
                                .insert(pb.effective_src_cid.clone(), new_raw);
                        }
                    }
                    remove_antigravity_conversation(&p.store, &p.cid);
                    hub_deletes_by_store
                        .entry(p.store.label.clone())
                        .or_default()
                        .insert(p.cid.clone());
                }
                if pb.is_legacy_evacuation {
                    migrated_collisions += 1;
                }
            }

            // Phase 2: Copy each planned branch to every remaining allowed destination store.
            for pb in &mut planned_branches {
                let src = &present[pb.src_idx];
                let branch_store_labels: HashSet<&str> = pb
                    .indices
                    .iter()
                    .map(|&i| present[i].store.label.as_str())
                    .collect();
                let mut fork_targets: Vec<String> = Vec::new();

                for dst_store in &dest_stores {
                    if branch_store_labels.contains(dst_store.label.as_str()) {
                        continue;
                    }
                    let dst_is_ide = is_antigravity_ide_store(dst_store);
                    let dst_fork_cid = if dst_is_ide {
                        let id = pb.branch_ide_cid.clone().unwrap_or_else(|| {
                            derive_fork_cid("ide", &pb.effective_src_cid, &pb.sig.1)
                        });
                        pb.branch_ide_cid = Some(id.clone());
                        id
                    } else {
                        let id = pb.branch_cli_cid.clone().unwrap_or_else(|| {
                            derive_fork_cid("cli", &pb.effective_src_cid, &pb.sig.1)
                        });
                        pb.branch_cli_cid = Some(id.clone());
                        id
                    };

                    if let Some(existing_insp) =
                        inspected_map.get(&format!("{}::{dst_fork_cid}", dst_store.label))
                        && existing_insp.sig() == pb.sig
                    {
                        pb.branch_cids_by_root.insert(
                            dst_store.root.to_string_lossy().into_owned(),
                            (dst_fork_cid, pb.sig.clone()),
                        );
                        continue;
                    }

                    if !opts.dry_run {
                        let dst_db = dst_store
                            .root
                            .join("conversations")
                            .join(format!("{dst_fork_cid}.db"));
                        let dst_traj = derive_traj_id(&dst_fork_cid);
                        let src_db_path = src
                            .store
                            .root
                            .join("conversations")
                            .join(format!("{}.db", pb.effective_src_cid));
                        if let Err(e) = copy_and_normalize_antigravity_db(
                            &src_db_path,
                            &dst_db,
                            &dst_fork_cid,
                            target_project_id.as_deref(),
                            dst_is_ide,
                            Some(&dst_traj),
                        ) {
                            warnings.push(format!(
                                "Failed forking {} -> {dst_fork_cid} ({}): {e}",
                                pb.effective_src_cid, dst_store.label
                            ));
                            continue;
                        }
                        let written_sig = inspect_antigravity_db_uncached(&dst_db, None, false)
                            .map(|d| d.sig())
                            .unwrap_or_else(|_| pb.sig.clone());
                        copy_brain_dir(
                            &src.store.root.join("brain").join(&pb.effective_src_cid),
                            &dst_store.root.join("brain").join(&dst_fork_cid),
                        );
                        write_annotation_file(
                            Some((&src.store, &pb.effective_src_cid)),
                            dst_store,
                            &dst_fork_cid,
                            Some(&pb.fork_title),
                        );
                        if !pb.b_cols.is_empty() && !is_synthetic_summary(&pb.b_rec) {
                            let mut fork_rec = pb.b_rec.clone();
                            fork_rec
                                .insert("title".to_string(), SqlCell::Text(pb.fork_title.clone()));
                            fork_rec.insert(
                                "step_count".to_string(),
                                SqlCell::Int(written_sig.0 as i64),
                            );
                            if let Ok(Some(new_raw)) = upsert_antigravity_summary_with_meta(
                                dst_store,
                                &pb.b_cols,
                                &pb.b_schema,
                                &fork_rec,
                                Some(&dst_fork_cid),
                                target_project_id.as_deref(),
                                Some(&dst_traj),
                                SummaryUpsertMeta {
                                    last_user_step_idx: None,
                                    set_idle_status: true,
                                },
                            ) && dst_is_ide
                            {
                                hub_updates_by_store
                                    .entry(dst_store.label.clone())
                                    .or_default()
                                    .insert(dst_fork_cid.clone(), new_raw);
                            }
                        }
                        pb.branch_cids_by_root.insert(
                            dst_store.root.to_string_lossy().into_owned(),
                            (dst_fork_cid, written_sig),
                        );
                    }
                    fork_targets.push(dst_store.label.clone());
                }

                if !fork_targets.is_empty() {
                    if !opts.dry_run {
                        // Also label the surviving IDE-side source copy (SQL + raw_summary +
                        // agyhub proto + annotation) so Antigravity IDE clearly distinguishes
                        // both forked branches instead of showing generic T3 instruction titles.
                        for &i in &pb.indices {
                            if pb.evacuate_indices.contains(&i) {
                                continue;
                            }
                            let p = &present[i];
                            if !is_antigravity_ide_store(&p.store)
                                || !dest_labels.contains(&p.store.label)
                            {
                                continue;
                            }
                            write_annotation_file(
                                Some((&p.store, &p.cid)),
                                &p.store,
                                &p.cid,
                                Some(&pb.fork_title),
                            );
                            if !pb.b_cols.is_empty() && !is_synthetic_summary(&pb.b_rec) {
                                let mut src_fork_rec = pb.b_rec.clone();
                                src_fork_rec.insert(
                                    "title".to_string(),
                                    SqlCell::Text(pb.fork_title.clone()),
                                );
                                src_fork_rec
                                    .insert("step_count".to_string(), SqlCell::Int(p.sig.0 as i64));
                                let p_traj = read_trajectory_meta(
                                    &p.store
                                        .root
                                        .join("conversations")
                                        .join(format!("{}.db", p.cid)),
                                )
                                .0;
                                if let Ok(Some(new_raw)) = upsert_antigravity_summary_with_meta(
                                    &p.store,
                                    &pb.b_cols,
                                    &pb.b_schema,
                                    &src_fork_rec,
                                    Some(&p.cid),
                                    target_project_id.as_deref(),
                                    p_traj.as_deref(),
                                    SummaryUpsertMeta {
                                        last_user_step_idx: None,
                                        set_idle_status: true,
                                    },
                                ) {
                                    hub_updates_by_store
                                        .entry(p.store.label.clone())
                                        .or_default()
                                        .insert(p.cid.clone(), new_raw);
                                }
                            }
                        }
                        if let (Some(ide_id), Some(cli_id)) =
                            (&pb.branch_ide_cid, &pb.branch_cli_cid)
                        {
                            ag_links.insert(ide_id.clone(), cli_id.clone());
                        }
                        if let Some(ref cli_id) = pb.branch_cli_cid
                            && *cli_id != lc.cli_cid
                        {
                            ag_forked_cli.insert(
                                cli_id.clone(),
                                json!({
                                    "origin_cid": pb.effective_src_cid,
                                    "origin_cli_cid": lc.cli_cid,
                                    "title": pb.fork_title,
                                }),
                            );
                        }
                        let state_k = pb
                            .branch_cli_cid
                            .clone()
                            .unwrap_or_else(|| pb.effective_src_cid.clone());
                        let b_entry = ag_state
                            .entry(state_k)
                            .or_insert_with(|| Value::Object(Map::new()));
                        if let Some(map) = b_entry.as_object_mut() {
                            let lm = src
                                .rec
                                .get("last_modified_time")
                                .and_then(SqlCell::as_str)
                                .unwrap_or("");
                            for (root_str, (saved_cid, saved_sig)) in &pb.branch_cids_by_root {
                                map.insert(
                                    root_str.clone(),
                                    json!({
                                        "cid": saved_cid,
                                        "step_count": saved_sig.0,
                                        "steps_sha256": saved_sig.1,
                                        "last_modified_time": lm,
                                    }),
                                );
                            }
                        }
                    }
                    let new_id = if is_antigravity_ide_store(&src.store) {
                        pb.branch_cli_cid
                            .clone()
                            .unwrap_or_else(|| pb.effective_src_cid.clone())
                    } else {
                        pb.branch_ide_cid
                            .clone()
                            .or_else(|| pb.branch_cli_cid.clone())
                            .unwrap_or_else(|| pb.effective_src_cid.clone())
                    };
                    forked.push(json!({
                        "original_conversation_id": pb.effective_src_cid,
                        "cli_conversation_id": pb.branch_cli_cid.clone().unwrap_or_else(|| pb.effective_src_cid.clone()),
                        "ide_conversation_id": pb.branch_ide_cid.clone().unwrap_or_else(|| pb.effective_src_cid.clone()),
                        "new_conversation_id": new_id,
                        "title": pb.fork_title,
                        "from": src.store.label,
                        "to": fork_targets,
                        "step_count": pb.sig.0,
                    }));
                }
            }
            continue;
        }

        let win = &present[winner_idx.unwrap()];
        if opts.direction != "two-way" && !source_labels.contains(&win.store.label) {
            up_to_date += 1;
            continue;
        }

        let (summary_cols, summary_schema, summary_rec) =
            select_summary_payload(&win.store, &win.rec, &win.sig, &present);

        let present_sig_by_label: HashMap<&str, &(usize, String)> = present
            .iter()
            .map(|p| (p.store.label.as_str(), &p.sig))
            .collect();
        let present_rec_by_label: HashMap<&str, &SummaryRecord> = present
            .iter()
            .map(|p| (p.store.label.as_str(), &p.rec))
            .collect();
        let mut final_cid_by_label: HashMap<String, String> = present
            .iter()
            .map(|p| (p.store.label.clone(), p.cid.clone()))
            .collect();
        let non_synth_recs: Vec<&SummaryRecord> = present
            .iter()
            .filter(|p| !is_synthetic_summary(&p.rec))
            .map(|p| &p.rec)
            .collect();
        let target_project_id =
            resolve_antigravity_project_id(&non_synth_recs, &workspace_project_map);
        let ann_source: Option<(&AntigravityStore, &str)> = present.iter().find_map(|p| {
            let ann = p
                .store
                .root
                .join("annotations")
                .join(format!("{}.pbtxt", p.cid));
            if ann.is_file() && fs::metadata(&ann).is_ok_and(|m| m.size() > 0) {
                Some((&p.store, p.cid.as_str()))
            } else {
                None
            }
        });

        let mut synced_targets: Vec<String> = Vec::new();
        let mut migrated_targets: Vec<String> = Vec::new();
        let mut skipped_ahead_targets: HashSet<String> = HashSet::new();
        let mut written_sigs: HashMap<String, (usize, String)> = HashMap::new();

        for dst_store in &dest_stores {
            let dst_target_cid = target_cid_for(dst_store, lc);
            let dst_cur_cid = final_cid_by_label.get(&dst_store.label).cloned();
            let dst_sig = present_sig_by_label.get(dst_store.label.as_str()).copied();
            let is_legacy_collision_here = is_antigravity_ide_store(dst_store)
                && lc.legacy_ide_cid.is_some()
                && dst_cur_cid.as_deref() == lc.legacy_ide_cid.as_deref()
                && dst_target_cid != lc.legacy_ide_cid.as_deref().unwrap_or("");

            if dst_store.label == win.store.label && !is_legacy_collision_here {
                continue;
            }
            if dst_sig == Some(&win.sig) && !is_legacy_collision_here {
                continue;
            }
            if opts.direction != "two-way"
                && !is_legacy_collision_here
                && let Some(ds) = dst_sig
                && (ds.0 > win.sig.0
                    || (changed_labels.contains(&dst_store.label)
                        && !changed_labels.contains(&win.store.label)))
            {
                skipped_ahead_targets.insert(dst_store.label.clone());
                continue;
            }

            if !opts.dry_run {
                let dst_db = dst_store
                    .root
                    .join("conversations")
                    .join(format!("{dst_target_cid}.db"));
                let existing_dst_traj = if dst_db.is_file() && !is_legacy_collision_here {
                    read_trajectory_meta(&dst_db).0
                } else {
                    None
                };
                let dst_traj_id = existing_dst_traj.or_else(|| {
                    if dst_target_cid != win.cid {
                        Some(derive_traj_id(&dst_target_cid))
                    } else {
                        None
                    }
                });
                let src_db = win
                    .store
                    .root
                    .join("conversations")
                    .join(format!("{}.db", win.cid));
                if let Err(e) = copy_and_normalize_antigravity_db(
                    &src_db,
                    &dst_db,
                    &dst_target_cid,
                    target_project_id.as_deref(),
                    is_antigravity_ide_store(dst_store),
                    dst_traj_id.as_deref(),
                ) {
                    warnings.push(format!(
                        "Failed syncing {} ({}) -> {dst_target_cid} ({}): {e}",
                        win.cid, win.store.label, dst_store.label
                    ));
                    continue;
                }
                let wsig = inspect_antigravity_db_uncached(&dst_db, None, false)
                    .map(|d| d.sig())
                    .unwrap_or_else(|_| win.sig.clone());
                written_sigs.insert(dst_store.label.clone(), wsig.clone());
                copy_brain_dir(
                    &win.store.root.join("brain").join(&win.cid),
                    &dst_store.root.join("brain").join(&dst_target_cid),
                );
                let dst_is_ide = is_antigravity_ide_store(dst_store);
                let preferred_t3_title = t3_native_titles
                    .get(&lc.cli_cid)
                    .filter(|t| !is_generic_t3_instruction_title(t))
                    .map(String::as_str);
                let sum_title = summary_rec
                    .get("title")
                    .and_then(SqlCell::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                let ide_title_override = if dst_is_ide
                    && (sum_title.is_empty() || is_generic_t3_instruction_title(sum_title))
                {
                    preferred_t3_title
                } else {
                    None
                };
                if ann_source.is_some() || ide_title_override.is_some() {
                    write_annotation_file(
                        ann_source,
                        dst_store,
                        &dst_target_cid,
                        ide_title_override,
                    );
                }
                if !summary_cols.is_empty() && !is_synthetic_summary(&summary_rec) {
                    let mut dst_summary_rec = summary_rec.clone();
                    dst_summary_rec.insert("step_count".to_string(), SqlCell::Int(wsig.0 as i64));
                    if let Some(t_ov) = ide_title_override {
                        dst_summary_rec
                            .insert("title".to_string(), SqlCell::Text(t_ov.to_string()));
                    }
                    match upsert_antigravity_summary_with_meta(
                        dst_store,
                        &summary_cols,
                        &summary_schema,
                        &dst_summary_rec,
                        Some(&dst_target_cid),
                        target_project_id.as_deref(),
                        dst_traj_id.as_deref(),
                        SummaryUpsertMeta {
                            last_user_step_idx: None,
                            set_idle_status: true,
                        },
                    ) {
                        Ok(Some(new_raw)) if dst_is_ide => {
                            hub_updates_by_store
                                .entry(dst_store.label.clone())
                                .or_default()
                                .insert(dst_target_cid.clone(), new_raw);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            warnings.push(format!(
                                "Failed updating summary for {dst_target_cid} in {}: {e}",
                                dst_store.label
                            ));
                        }
                    }
                }
                if is_legacy_collision_here && let Some(ref leg_cid) = lc.legacy_ide_cid {
                    remove_antigravity_conversation(dst_store, leg_cid);
                    hub_deletes_by_store
                        .entry(dst_store.label.clone())
                        .or_default()
                        .insert(leg_cid.clone());
                }
            }
            final_cid_by_label.insert(dst_store.label.clone(), dst_target_cid);
            if is_legacy_collision_here && dst_sig == Some(&win.sig) {
                migrated_targets.push(dst_store.label.clone());
            } else {
                synced_targets.push(dst_store.label.clone());
                if is_legacy_collision_here {
                    migrated_targets.push(dst_store.label.clone());
                }
            }
        }

        // Clean up obsolete legacy collision copies.
        for cleanup_label in &stale_legacy_cleanup_stores {
            let Some(ref leg_cid) = lc.legacy_ide_cid else {
                continue;
            };
            if !dest_labels.contains(cleanup_label) {
                continue;
            }
            if !opts.dry_run {
                remove_antigravity_conversation(&store_by_label[cleanup_label], leg_cid);
                hub_deletes_by_store
                    .entry(cleanup_label.clone())
                    .or_default()
                    .insert(leg_cid.clone());
            }
            if !migrated_targets.contains(cleanup_label) {
                migrated_targets.push(cleanup_label.clone());
            }
        }

        // Normalize IDE project_id / source / annotations on stores that already had matching steps.
        let norm_stores: &[AntigravityStore] = if opts.direction == "two-way" {
            &stores
        } else {
            &dest_stores
        };
        let mut normalized_this_cid = false;
        for store in norm_stores {
            if synced_targets.contains(&store.label)
                || migrated_targets.contains(&store.label)
                || skipped_ahead_targets.contains(&store.label)
            {
                continue;
            }
            let Some(&cur_rec) = present_rec_by_label.get(store.label.as_str()) else {
                continue;
            };
            if is_synthetic_summary(cur_rec) {
                continue;
            }
            let s_cid = final_cid_by_label
                .get(&store.label)
                .cloned()
                .unwrap_or_else(|| target_cid_for(store, lc));
            let cur_data = &store_data[&store.label];
            let is_ide = is_antigravity_ide_store(store);
            let cur_pid = cur_rec
                .get("project_id")
                .and_then(SqlCell::as_str)
                .map(str::trim)
                .unwrap_or("");
            let needs_project_fix = target_project_id.is_some()
                && (cur_pid.is_empty() || cur_pid == "default-cli-project");
            let cur_db = store.root.join("conversations").join(format!("{s_cid}.db"));
            let needs_ide_source_fix = is_ide
                && (read_trajectory_meta(&cur_db).2.is_some_and(|src| src != 1)
                    || !cur_rec
                        .get("source")
                        .and_then(SqlCell::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    || cur_rec
                        .get("app_data_dir")
                        .and_then(SqlCell::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        != store.app_data_dir);
            let preferred_t3_title = t3_native_titles
                .get(&lc.cli_cid)
                .filter(|t| !is_generic_t3_instruction_title(t))
                .map(String::as_str);
            let cur_title = cur_rec
                .get("title")
                .and_then(SqlCell::as_str)
                .map(str::trim)
                .unwrap_or("");
            let cur_ann_title = if is_ide {
                read_annotation_title(store, &s_cid)
            } else {
                String::new()
            };
            let needs_title_fix = is_ide
                && preferred_t3_title.is_some()
                && (cur_title.is_empty()
                    || is_generic_t3_instruction_title(cur_title)
                    || (!cur_ann_title.is_empty()
                        && is_generic_t3_instruction_title(&cur_ann_title)));
            let needs_annotation = ann_source.is_some_and(|(a_store, _)| {
                a_store.label != store.label && {
                    let ann = store
                        .root
                        .join("annotations")
                        .join(format!("{s_cid}.pbtxt"));
                    !(ann.is_file() && fs::metadata(&ann).is_ok_and(|m| m.size() > 0))
                }
            });
            if !(needs_project_fix || needs_ide_source_fix || needs_title_fix || needs_annotation) {
                continue;
            }
            normalized_this_cid = true;
            if !opts.dry_run {
                if needs_project_fix || needs_ide_source_fix || needs_title_fix {
                    let pid_arg = if needs_project_fix {
                        target_project_id.as_deref()
                    } else {
                        None
                    };
                    if (needs_project_fix || needs_ide_source_fix)
                        && let Err(e) = normalize_antigravity_conversation_db(
                            &cur_db,
                            &s_cid,
                            pid_arg,
                            needs_ide_source_fix,
                            None,
                        )
                    {
                        warnings.push(format!(
                            "Failed normalizing metadata for {s_cid} in {}: {e}",
                            store.label
                        ));
                        continue;
                    }
                    let mut norm_rec = cur_rec.clone();
                    if let Some(p_sig) = present_sig_by_label.get(store.label.as_str()) {
                        norm_rec.insert("step_count".to_string(), SqlCell::Int(p_sig.0 as i64));
                    }
                    if needs_title_fix && let Some(t3_t) = preferred_t3_title {
                        norm_rec.insert("title".to_string(), SqlCell::Text(t3_t.to_string()));
                    }
                    if let Ok(Some(new_raw)) = upsert_antigravity_summary_with_meta(
                        store,
                        &cur_data.cols,
                        &cur_data.schema_sql,
                        &norm_rec,
                        Some(&s_cid),
                        pid_arg,
                        None,
                        SummaryUpsertMeta {
                            last_user_step_idx: None,
                            set_idle_status: true,
                        },
                    ) && is_ide
                    {
                        hub_updates_by_store
                            .entry(store.label.clone())
                            .or_default()
                            .insert(s_cid.clone(), new_raw);
                    }
                }
                if needs_title_fix {
                    write_annotation_file(Some((store, &s_cid)), store, &s_cid, preferred_t3_title);
                } else if needs_annotation && let Some((a_store, a_cid)) = ann_source {
                    copy_annotation_file(a_store, a_cid, store, &s_cid);
                }
            }
        }
        if normalized_this_cid {
            metadata_normalized += 1;
        }
        if !migrated_targets.is_empty() {
            migrated_collisions += 1;
        }

        if !synced_targets.is_empty() {
            synced.push(json!({
                "conversation_id": lc.cli_cid,
                "ide_conversation_id": lc.ide_cid,
                "title": display_title,
                "step_count": win.sig.0,
                "from": win.store.label,
                "to": synced_targets,
            }));
        } else {
            up_to_date += 1;
        }

        if !opts.dry_run {
            let has_ide = present.iter().any(|p| is_antigravity_ide_store(&p.store));
            let has_cli = present.iter().any(|p| !is_antigravity_ide_store(&p.store));
            if let Some(ref leg_cid) = lc.legacy_ide_cid
                && !migrated_targets.is_empty()
                && ag_links.get(leg_cid).map(String::as_str) == Some(lc.cli_cid.as_str())
            {
                ag_links.remove(leg_cid);
            }
            let legacy_still_unmigrated = lc.legacy_ide_cid.is_some()
                && migrated_targets.is_empty()
                && present.iter().any(|p| {
                    is_antigravity_ide_store(&p.store)
                        && Some(p.cid.as_str()) == lc.legacy_ide_cid.as_deref()
                });
            if !legacy_still_unmigrated
                && lc.ide_cid != lc.cli_cid
                && (!synced_targets.is_empty()
                    || !migrated_targets.is_empty()
                    || (has_ide && has_cli))
            {
                ag_links.insert(lc.ide_cid.clone(), lc.cli_cid.clone());
            }

            if !synced_targets.is_empty() || !migrated_targets.is_empty() {
                let entry = ag_state
                    .entry(lc.state_key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(map) = entry.as_object_mut() {
                    let lm = win
                        .rec
                        .get("last_modified_time")
                        .and_then(SqlCell::as_str)
                        .unwrap_or("");
                    for s in &stores {
                        if s.label == win.store.label
                            || synced_targets.contains(&s.label)
                            || migrated_targets.contains(&s.label)
                        {
                            let saved_sig = written_sigs.get(&s.label).unwrap_or(&win.sig);
                            let saved_cid = final_cid_by_label
                                .get(&s.label)
                                .cloned()
                                .unwrap_or_else(|| target_cid_for(s, lc));
                            map.insert(
                                s.root.to_string_lossy().into_owned(),
                                json!({
                                    "cid": saved_cid,
                                    "step_count": saved_sig.0,
                                    "steps_sha256": saved_sig.1,
                                    "last_modified_time": lm,
                                }),
                            );
                        }
                    }
                }
            } else if skipped_ahead_targets.is_empty() {
                let entry = ag_state
                    .entry(lc.state_key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(map) = entry.as_object_mut() {
                    for p in &present {
                        if opts.direction == "two-way"
                            || dest_labels.contains(&p.store.label)
                            || p.store.label == win.store.label
                        {
                            let saved_cid = final_cid_by_label
                                .get(&p.store.label)
                                .cloned()
                                .unwrap_or_else(|| p.cid.clone());
                            let lm = p
                                .rec
                                .get("last_modified_time")
                                .and_then(SqlCell::as_str)
                                .unwrap_or("");
                            map.insert(
                                p.store.root.to_string_lossy().into_owned(),
                                json!({
                                    "cid": saved_cid,
                                    "step_count": p.sig.0,
                                    "steps_sha256": p.sig.1,
                                    "last_modified_time": lm,
                                }),
                            );
                        }
                    }
                }
            }
        }
        // Recover already-fused IDE divergence inside a T3-backed CLI DB:
        // If an earlier sync (before `winner_overwrites_t3_backed_cli`) merged Antigravity IDE
        // turns into a T3-owned CLI session after T3 had already started running on it, T3 Code's
        // `statev2.sqlite` event log never recorded those IDE turns. Extract the exact IDE branch
        // prefix into a deterministic forked `(rec_ide_cid, rec_cli_cid)` pair so BOTH T3 Code
        // and Antigravity IDE show the forked IDE branch without duplicating future syncs.
        if let Some(cli_p) = present.iter().find(|p| !is_antigravity_ide_store(&p.store))
            && t3_run_backed_cids.contains(&cli_p.cid)
            && lc.ide_cid != lc.cli_cid
        {
            let already_checked_sha = ag_fused_checked.get(&cli_p.cid).and_then(Value::as_str);
            if already_checked_sha != Some(cli_p.sig.1.as_str()) {
                let cli_db = cli_p
                    .store
                    .root
                    .join("conversations")
                    .join(format!("{}.db", cli_p.cid));
                if let Some(fused) = detect_fused_ide_divergence(&cli_db, &cli_p.cid) {
                    let rec_cli_cid =
                        derive_fork_cid("cli-fused", &cli_p.cid, &fused.branch_fingerprint);
                    let rec_ide_cid = derive_ide_cid(&rec_cli_cid);
                    let recovery_key =
                        format!("{}::branch::{}", cli_p.cid, fused.branch_fingerprint);

                    // Check saved state by compaction-invariant `branch_fingerprint`.
                    let existing_saved_pair: Option<(String, String)> =
                        ag_recovered_forks.get(&recovery_key).and_then(|v| {
                            let c = v.get("cli_cid").and_then(Value::as_str)?;
                            let i = v
                                .get("ide_cid")
                                .and_then(Value::as_str)
                                .map(ToString::to_string)
                                .unwrap_or_else(|| derive_ide_cid(c));
                            Some((c.to_string(), i))
                        });

                    // State-reset-proof scan: detect any already-recovered DB across all
                    // Antigravity stores whose `USER_INPUT` prefix matches the compaction-invariant
                    // `branch_fingerprint` (even after a hub DB wipe or later continuation).
                    let existing_disk_pair: Option<(String, String)> = if existing_saved_pair
                        .is_some()
                    {
                        None
                    } else if t3_by_native.keys().any(|(_, nid)| nid == &rec_cli_cid)
                        || stores.iter().any(|s| {
                            let c = if is_antigravity_ide_store(s) {
                                &rec_ide_cid
                            } else {
                                &rec_cli_cid
                            };
                            s.root
                                .join("conversations")
                                .join(format!("{c}.db"))
                                .is_file()
                        })
                    {
                        Some((rec_cli_cid.clone(), rec_ide_cid.clone()))
                    } else {
                        let own_cids: HashSet<&str> = present
                            .iter()
                            .map(|p| p.cid.as_str())
                            .chain([cli_p.cid.as_str(), lc.ide_cid.as_str()])
                            .collect();
                        let mut matched: Option<(String, String)> = None;
                        'scan_stores: for st in &stores {
                            let st_is_ide = is_antigravity_ide_store(st);
                            let cdir = st.root.join("conversations");
                            let Ok(entries) = fs::read_dir(&cdir) else {
                                continue;
                            };
                            let mut paths: Vec<PathBuf> = entries
                                .flatten()
                                .map(|e| e.path())
                                .filter(|p| {
                                    p.is_file()
                                        && p.extension().and_then(|ex| ex.to_str()) == Some("db")
                                })
                                .collect();
                            paths.sort();
                            for dbp in paths {
                                let Some(stem) = dbp.file_stem().and_then(|s| s.to_str()) else {
                                    continue;
                                };
                                if own_cids.contains(stem) {
                                    continue;
                                }
                                if db_matches_fused_branch_fingerprint(
                                    &dbp,
                                    fused.trim_threshold,
                                    fused.step_count,
                                    &fused.branch_fingerprint,
                                ) {
                                    let (m_cli, m_ide) = if st_is_ide {
                                        let linked = ag_links
                                            .get(stem)
                                            .cloned()
                                            .unwrap_or_else(|| derive_cli_cid(stem));
                                        (linked, stem.to_string())
                                    } else {
                                        (stem.to_string(), derive_ide_cid(stem))
                                    };
                                    matched = Some((m_cli, m_ide));
                                    break 'scan_stores;
                                }
                            }
                        }
                        matched
                    };

                    if let Some((found_cli, found_ide)) = existing_saved_pair.or(existing_disk_pair)
                    {
                        if !opts.dry_run {
                            ag_recovered_forks.entry(recovery_key).or_insert_with(|| {
                                json!({
                                    "cli_cid": found_cli,
                                    "ide_cid": found_ide,
                                    "step_count": fused.step_count,
                                    "trim_threshold": fused.trim_threshold,
                                    "last_foreign_user_idx": fused.last_foreign_user_idx,
                                    "branch_fingerprint": fused.branch_fingerprint,
                                })
                            });
                            ag_fused_checked
                                .insert(cli_p.cid.clone(), Value::String(cli_p.sig.1.clone()));
                        }
                    } else {
                        let base_title = t3_native_titles
                            .get(&cli_p.cid)
                            .filter(|t| !is_generic_t3_instruction_title(t))
                            .cloned()
                            .unwrap_or_else(|| {
                                if is_generic_t3_instruction_title(&display_title) {
                                    "(untitled)".to_string()
                                } else {
                                    display_title.clone()
                                }
                            });
                        let fork_title = if base_title.contains("(antigravity-ide)") {
                            base_title
                        } else {
                            format!("{base_title} (antigravity-ide)")
                        };
                        let (r_cols, r_schema, mut rec_summary) = select_summary_payload(
                            &cli_p.store,
                            &cli_p.rec,
                            &(fused.step_count, fused.prefix_sha.clone()),
                            &present,
                        );
                        rec_summary.insert("title".to_string(), SqlCell::Text(fork_title.clone()));
                        rec_summary.insert(
                            "step_count".to_string(),
                            SqlCell::Int(fused.step_count as i64),
                        );
                        if let Some(ts) = fused.last_step_mtime {
                            rec_summary.insert(
                                "last_modified_time".to_string(),
                                SqlCell::Text(iso_from_mtime(ts)),
                            );
                        }
                        let mut rec_targets: Vec<String> = Vec::new();
                        let mut rec_saved_by_root: HashMap<String, (String, (usize, String))> =
                            HashMap::new();
                        for dst_store in &dest_stores {
                            let dst_is_ide = is_antigravity_ide_store(dst_store);
                            let dst_cid = if dst_is_ide {
                                &rec_ide_cid
                            } else {
                                &rec_cli_cid
                            };
                            if !opts.dry_run {
                                let dst_db = dst_store
                                    .root
                                    .join("conversations")
                                    .join(format!("{dst_cid}.db"));
                                let dst_traj = derive_traj_id(dst_cid);
                                if let Err(e) = copy_trimmed_and_normalize_antigravity_db(
                                    &cli_db,
                                    &dst_db,
                                    dst_cid,
                                    target_project_id.as_deref(),
                                    dst_is_ide,
                                    Some(&dst_traj),
                                    Some(fused.trim_threshold),
                                ) {
                                    warnings.push(format!(
                                        "Failed recovering fused IDE fork {} -> {dst_cid} ({}): {e}",
                                        cli_p.cid, dst_store.label
                                    ));
                                    continue;
                                }
                                let written_sig =
                                    inspect_antigravity_db_uncached(&dst_db, None, false)
                                        .map(|d| d.sig())
                                        .unwrap_or_else(|_| {
                                            (fused.step_count, fused.prefix_sha.clone())
                                        });
                                copy_brain_dir(
                                    &cli_p.store.root.join("brain").join(&cli_p.cid),
                                    &dst_store.root.join("brain").join(dst_cid),
                                );
                                write_annotation_file(
                                    ann_source,
                                    dst_store,
                                    dst_cid,
                                    Some(&fork_title),
                                );
                                if !r_cols.is_empty() && !is_synthetic_summary(&rec_summary) {
                                    let mut dst_rec = rec_summary.clone();
                                    dst_rec.insert(
                                        "step_count".to_string(),
                                        SqlCell::Int(written_sig.0 as i64),
                                    );
                                    if let Ok(Some(new_raw)) = upsert_antigravity_summary_with_meta(
                                        dst_store,
                                        &r_cols,
                                        &r_schema,
                                        &dst_rec,
                                        Some(dst_cid),
                                        target_project_id.as_deref(),
                                        Some(&dst_traj),
                                        SummaryUpsertMeta {
                                            last_user_step_idx: Some(fused.last_foreign_user_idx),
                                            set_idle_status: true,
                                        },
                                    ) && dst_is_ide
                                    {
                                        hub_updates_by_store
                                            .entry(dst_store.label.clone())
                                            .or_default()
                                            .insert(dst_cid.clone(), new_raw);
                                    }
                                }
                                rec_saved_by_root.insert(
                                    dst_store.root.to_string_lossy().into_owned(),
                                    (dst_cid.clone(), written_sig),
                                );
                            }
                            rec_targets.push(dst_store.label.clone());
                        }
                        if !rec_targets.is_empty() {
                            if !opts.dry_run {
                                ag_links.insert(rec_ide_cid.clone(), rec_cli_cid.clone());
                                ag_forked_cli.insert(
                                    rec_cli_cid.clone(),
                                    json!({
                                        "origin_cid": lc.ide_cid,
                                        "origin_cli_cid": cli_p.cid,
                                        "title": fork_title,
                                        "recovered_fused": true,
                                    }),
                                );
                                ag_recovered_forks.insert(
                                    recovery_key,
                                    json!({
                                        "cli_cid": rec_cli_cid,
                                        "ide_cid": rec_ide_cid,
                                        "step_count": fused.step_count,
                                        "trim_threshold": fused.trim_threshold,
                                        "last_foreign_user_idx": fused.last_foreign_user_idx,
                                        "branch_fingerprint": fused.branch_fingerprint,
                                        "title": fork_title,
                                    }),
                                );
                                let b_entry = ag_state
                                    .entry(rec_cli_cid.clone())
                                    .or_insert_with(|| Value::Object(Map::new()));
                                if let Some(map) = b_entry.as_object_mut() {
                                    let lm = rec_summary
                                        .get("last_modified_time")
                                        .and_then(SqlCell::as_str)
                                        .unwrap_or("");
                                    for (root_str, (saved_cid, saved_sig)) in &rec_saved_by_root {
                                        map.insert(
                                            root_str.clone(),
                                            json!({
                                                "cid": saved_cid,
                                                "step_count": saved_sig.0,
                                                "steps_sha256": saved_sig.1,
                                                "last_modified_time": lm,
                                            }),
                                        );
                                    }
                                }
                                ag_fused_checked
                                    .insert(cli_p.cid.clone(), Value::String(cli_p.sig.1.clone()));
                            }
                            forked.push(json!({
                                "original_conversation_id": cli_p.cid,
                                "cli_conversation_id": rec_cli_cid,
                                "ide_conversation_id": rec_ide_cid,
                                "new_conversation_id": rec_cli_cid,
                                "title": fork_title,
                                "from": cli_p.store.label,
                                "to": rec_targets,
                                "step_count": fused.step_count,
                                "recovered_fused_divergence": true,
                            }));
                        }
                    }
                } else if !opts.dry_run {
                    ag_fused_checked.insert(cli_p.cid.clone(), Value::String(cli_p.sig.1.clone()));
                }
            }
        }
    }

    // Flush hub summaries and sync state (including updated sig_cache!).
    if !opts.dry_run {
        let mut hub_stores: BTreeSet<String> = hub_updates_by_store.keys().cloned().collect();
        hub_stores.extend(hub_deletes_by_store.keys().cloned());
        for label in hub_stores {
            if let Some(st) = store_by_label.get(&label) {
                let empty_u = HashMap::new();
                let ups = hub_updates_by_store.get(&label).unwrap_or(&empty_u);
                let dels = hub_deletes_by_store.get(&label);
                if let Err(e) = update_agyhub_summaries_proto(st, ups, dels) {
                    warnings.push(format!("Could not update hub summaries for {label}: {e}"));
                }
            }
        }
        state
            .root
            .insert("antigravity".to_string(), Value::Object(ag_state));
        let links_map: Map<String, Value> = ag_links
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        state
            .root
            .insert("antigravity_links".to_string(), Value::Object(links_map));
        if !ag_forked_cli.is_empty() || state.root.contains_key("antigravity_forked_cli_cids") {
            state.root.insert(
                "antigravity_forked_cli_cids".to_string(),
                Value::Object(ag_forked_cli),
            );
        }
        if !ag_recovered_forks.is_empty() || state.root.contains_key("antigravity_recovered_forks")
        {
            state.root.insert(
                "antigravity_recovered_forks".to_string(),
                Value::Object(ag_recovered_forks),
            );
        }
        if !ag_fused_checked.is_empty() || state.root.contains_key("antigravity_fused_checked") {
            state.root.insert(
                "antigravity_fused_checked".to_string(),
                Value::Object(ag_fused_checked),
            );
        }
        state.save_ag_sig_cache(&sig_cache);
        let _ = state.save(state_file);
    } else if sig_cache_dirty {
        // Dry-run does not modify state file (keeps dry-run strictly read-only).
    }

    Ok(json!({
        "status": if opts.dry_run { "dry-run" } else { "ok" },
        "direction": opts.direction,
        "stores": stores_json,
        "synced": synced,
        "forked": forked,
        "migrated_collisions": migrated_collisions,
        "metadata_normalized": metadata_normalized,
        "up_to_date": up_to_date,
        "skipped_empty": skipped_empty,
        "skipped_internal": skipped_internal,
        "skipped_active": skipped_active,
        "warnings": warnings,
    }))
}

pub fn refresh_antigravity_watermarks_after_acp(
    stores: &[AntigravityStore],
    state_file: &Path,
    state_keys: &HashSet<String>,
) {
    if state_keys.is_empty() || !state_file.is_file() {
        return;
    }
    let non_ide: Vec<&AntigravityStore> = stores
        .iter()
        .filter(|s| !is_antigravity_ide_store(s))
        .collect();
    if non_ide.is_empty() {
        return;
    }
    let Ok(mut state) = SyncState::load(state_file) else {
        return;
    };
    let mut ag_state = match state.object_section("antigravity") {
        Some(m) => m.clone(),
        None => return,
    };
    let mut changed = false;

    for store in non_ide {
        let Ok(sum_data) = read_antigravity_summaries(store) else {
            continue;
        };
        let root_key = store.root.to_string_lossy().into_owned();
        for key in state_keys {
            let Some(entry_obj) = ag_state.get_mut(key).and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(wm) = entry_obj.get_mut(&root_key).and_then(Value::as_object_mut) else {
                continue;
            };
            let store_cid = wm
                .get("cid")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(key)
                .to_string();
            let db_p = store
                .root
                .join("conversations")
                .join(format!("{store_cid}.db"));
            if !sum_data.rows.contains_key(&store_cid) || !db_p.is_file() {
                continue;
            }
            let Ok(insp) = inspect_antigravity_db_uncached(&db_p, None, false) else {
                continue;
            };
            let wm_steps = wm.get("step_count").and_then(Value::as_u64).unwrap_or(0) as usize;
            let wm_sha = wm.get("steps_sha256").and_then(Value::as_str).unwrap_or("");
            if wm_steps == insp.step_count && wm_sha != insp.steps_sha256 {
                wm.insert("steps_sha256".to_string(), Value::String(insp.steps_sha256));
                changed = true;
            }
        }
    }
    if changed {
        state
            .root
            .insert("antigravity".to_string(), Value::Object(ag_state));
        let _ = state.save(state_file);
    }
}

fn collect_antigravity_workspace_paths(stores: &[AntigravityStore]) -> Vec<String> {
    let home = default_home();
    let excluded: HashSet<String> = [
        realpath_lossy("/"),
        realpath_lossy("/tmp"),
        realpath_lossy("/var/tmp"),
        realpath_lossy(&home.to_string_lossy()),
    ]
    .into_iter()
    .collect();
    let mut paths = Vec::new();
    let mut seen = HashSet::new();

    for store in stores {
        let Ok(sum_data) = read_antigravity_summaries(store) else {
            continue;
        };
        for rec in sum_data.rows.values() {
            let Some(raw) = rec.get("workspace_uris").and_then(SqlCell::as_str) else {
                continue;
            };
            let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
                continue;
            };
            for uri in arr {
                let Some(p) = uri.as_str().and_then(file_uri_to_path) else {
                    continue;
                };
                if !Path::new(&p).is_dir() {
                    continue;
                }
                let real = realpath_lossy(&p);
                if excluded.contains(&real) || !seen.insert(real) {
                    continue;
                }
                paths.push(p);
            }
        }
    }
    paths
}

pub fn is_antigravity_acp_instance(instance_id: &str, cfg: &Map<String, Value>) -> bool {
    if cfg.get("driver").and_then(Value::as_str) != Some("acpRegistry")
        || !cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false)
    {
        return false;
    }
    let inner = cfg.get("config").and_then(Value::as_object);
    let cmd_path = inner
        .and_then(|m| m.get("commandPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let cmd_base = if cmd_path.is_empty() {
        String::new()
    } else {
        Path::new(cmd_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let agent_id = inner
        .and_then(|m| m.get("agentId"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let display = cfg
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let inst_lower = instance_id.to_ascii_lowercase();
    matches!(cmd_base.as_str(), "agy" | "antigravity")
        || matches!(agent_id.as_str(), "antigravity" | "antigravity-acp")
        || inst_lower.contains("antigravity")
        || display.contains("antigravity")
}

pub struct AntigravityT3ImportOptions<'a> {
    pub updated_cli_cids: &'a HashSet<String>,
    pub forked_cli_cids: &'a HashSet<String>,
    pub refresh_acp_threads: bool,
    pub create_projects: bool,
    pub include_empty: bool,
    pub workspace_filter: Option<&'a str>,
    pub dry_run: bool,
    pub limit: usize,
    pub direct_t3_families: &'a HashSet<&'a str>,
    pub matrix: Option<&'a crate::config::SyncTargetMatrix>,
}

#[derive(Debug, Clone)]
struct LocalCliSessionInfo {
    cid: String,
    step_count: usize,
    steps_sha256: String,
    mtime_epoch: Option<f64>,
    updated_at: String,
    title: String,
    workspace_paths: Vec<String>,
    is_ephemeral_t3: bool,
    is_aborted_handoff: bool,
    handoff_thread_id: Option<String>,
}

#[derive(Debug, Clone)]
struct AcpImportWorkItem {
    inst_id: String,
    project_id: String,
    project_path: String,
    session_id: String,
    title: String,
    updated_at: String,
    pending_history: bool,
    needs_refresh: bool,
    existing_tid: Option<String>,
    cli_steps: Option<usize>,
    cli_sha: Option<String>,
}

/// Import new Antigravity CLI/IDE chats into T3 Code's sidebar via official RPCs.
///
/// Key improvements over the original Python script:
/// 1. Local pre-filtering against `settings.json` + `statev2.sqlite` + stat-cached CLI DBs skips
///    `server.listAcpRegistrySessions` (and auth/WS completely!) when nothing needs importing.
/// 2. Scans `conversations/*.db` files even when missing from `conversation_summaries.db`.
/// 3. Skips 0-step empty sessions by default (`--include-empty` to include).
/// 4. Prioritizes `nativeHistoryPending` (0-item stranded shells) before starting new imports.
/// 5. Enforces `--time-budget` and `SIGTERM`/`SIGINT` BEFORE launching each `importAcpRegistrySession`,
///    never aborting mid-RPC, and always saves watermarks on cleanup.
pub fn sync_t3_antigravity_acp_sessions(
    base_dir: &Path,
    ag_stores: &[AntigravityStore],
    state_file: &Path,
    rpc: &mut LazyT3Rpc,
    budget: &TimeBudget,
    opts: &AntigravityT3ImportOptions<'_>,
) -> Result<Value, String> {
    let mut instances_out: Vec<String> = Vec::new();
    let mut projects_out: Vec<String> = Vec::new();
    let mut projects_added: Vec<String> = Vec::new();
    let mut candidates_out: Vec<Value> = Vec::new();
    let mut imported_threads: Vec<Value> = Vec::new();
    let mut refreshed_threads: Vec<Value> = Vec::new();
    let mut out_of_date_threads: Vec<Value> = Vec::new();
    let mut imported: usize = 0;
    let mut refreshed: usize = 0;
    let mut out_of_date: usize = 0;
    let mut already_imported: usize = 0;
    let mut failed: usize = 0;
    let mut warnings: Vec<String> = Vec::new();

    let make_report = |status: &str,
                       instances: Vec<String>,
                       projects: Vec<String>,
                       projects_added: Vec<String>,
                       candidates: Vec<Value>,
                       imported_threads: Vec<Value>,
                       refreshed_threads: Vec<Value>,
                       out_of_date_threads: Vec<Value>,
                       imported: usize,
                       refreshed: usize,
                       out_of_date: usize,
                       already_imported: usize,
                       failed: usize,
                       warnings: Vec<String>| {
        json!({
            "status": status,
            "instances": instances,
            "projects": projects,
            "projects_added": projects_added,
            "candidates": candidates,
            "imported_threads": imported_threads,
            "refreshed_threads": refreshed_threads,
            "out_of_date_threads": out_of_date_threads,
            "imported": imported,
            "refreshed": refreshed,
            "out_of_date": out_of_date,
            "already_imported": already_imported,
            "failed": failed,
            "warnings": warnings,
        })
    };

    if !which("t3") {
        warnings.push("`t3` CLI is not installed on PATH.".to_string());
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }
    if !rpc.is_reachable() {
        warnings.push(
            "T3 Code server is not running locally; skipping Antigravity -> T3 sidebar import."
                .to_string(),
        );
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }

    let filter_real = opts.workspace_filter.map(realpath_lossy);
    let matches_filter = |path_str: &str| -> bool {
        match filter_real.as_deref() {
            None => true,
            Some(target) => realpath_lossy(path_str) == target,
        }
    };

    let mut projects = read_t3_projects(base_dir);
    let mut known_roots: HashSet<String> = projects
        .iter()
        .map(|p| realpath_lossy(&p.workspace_root))
        .collect();

    if opts.create_projects && !opts.dry_run {
        let mut added_any = false;
        for ws_path in collect_antigravity_workspace_paths(ag_stores) {
            if !matches_filter(&ws_path) {
                continue;
            }
            let real = realpath_lossy(&ws_path);
            if known_roots.contains(&real) {
                continue;
            }
            match Command::new("t3")
                .args([
                    "project",
                    "add",
                    "--base-dir",
                    &base_dir.to_string_lossy(),
                    &ws_path,
                ])
                .output()
            {
                Ok(o) if o.status.success() => {
                    projects_added.push(ws_path);
                    known_roots.insert(real);
                    added_any = true;
                }
                Ok(o) => {
                    let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    let msg = if msg.is_empty() {
                        String::from_utf8_lossy(&o.stdout).trim().to_string()
                    } else {
                        msg
                    };
                    warnings.push(format!("Could not register project {ws_path}: {msg}"));
                }
                Err(e) => warnings.push(format!("Could not register project {ws_path}: {e}")),
            }
        }
        if added_any {
            projects = read_t3_projects(base_dir);
        }
    }

    let matching_projects: Vec<_> = projects
        .into_iter()
        .filter(|p| matches_filter(&p.workspace_root) && Path::new(&p.workspace_root).is_dir())
        .collect();
    projects_out = matching_projects
        .iter()
        .map(|p| p.workspace_root.clone())
        .collect();
    if matching_projects.is_empty() {
        warnings.push(
            "No matching T3 Code project is registered yet (re-run with --create-projects or `t3 project add <path>`)."
                .to_string(),
        );
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }

    // Load sync state & stat-cached signatures for all non-IDE Antigravity stores,
    // including `conversations/*.db` files missing from `conversation_summaries.db`.
    let mut state = SyncState::load(state_file)?;
    let mut sig_cache = state.load_ag_sig_cache();
    let cli_stores: Vec<&AntigravityStore> = ag_stores
        .iter()
        .filter(|s| !is_antigravity_ide_store(s))
        .collect();

    let mut store_summaries: Vec<(&AntigravityStore, StoreSummaryData)> = Vec::new();
    let mut inspect_jobs = Vec::new();
    for &s in &cli_stores {
        let mut data = read_antigravity_summaries(s).unwrap_or_else(|_| StoreSummaryData {
            cols: Vec::new(),
            schema_sql: Vec::new(),
            rows: HashMap::new(),
        });
        index_missing_db_files(s, &mut data);
        for (cid, rec) in &data.rows {
            let db_p = s.root.join("conversations").join(format!("{cid}.db"));
            if !db_p.is_file() {
                continue;
            }
            let ws_uris = rec
                .get("workspace_uris")
                .and_then(SqlCell::as_str)
                .map(ToString::to_string);
            let need_blob = is_synthetic_summary(rec) || ws_uris.is_none();
            inspect_jobs.push((format!("{}::{cid}", s.label), db_p, ws_uris, need_blob));
        }
        store_summaries.push((s, data));
    }
    let (inspected_map, sig_cache_dirty) =
        inspect_antigravity_dbs_batch(inspect_jobs, &mut sig_cache, 5.0);

    let mut cli_info_by_cid: HashMap<String, LocalCliSessionInfo> = HashMap::new();
    for (s, data) in &store_summaries {
        for (cid, rec) in &data.rows {
            let Some(insp) = inspected_map.get(&format!("{}::{cid}", s.label)) else {
                continue;
            };
            let lm_str = rec
                .get("last_modified_time")
                .and_then(SqlCell::as_str)
                .unwrap_or("")
                .to_string();
            let mtime_epoch = parse_iso_epoch(Some(&lm_str));
            let resolved_t = resolve_antigravity_title(&[(s, rec)], cid, None);
            let ws_paths = extract_workspace_paths_from_uris(
                rec.get("workspace_uris").and_then(SqlCell::as_str),
                &insp.blob_workspace_uris,
            );
            let replace = cli_info_by_cid
                .get(cid)
                .is_none_or(|prev| insp.step_count > prev.step_count);
            if replace {
                cli_info_by_cid.insert(
                    cid.clone(),
                    LocalCliSessionInfo {
                        cid: cid.clone(),
                        step_count: insp.step_count,
                        steps_sha256: insp.steps_sha256.clone(),
                        mtime_epoch,
                        updated_at: lm_str,
                        title: resolved_t,
                        workspace_paths: ws_paths,
                        is_ephemeral_t3: insp.is_ephemeral_t3,
                        is_aborted_handoff: insp.is_aborted_handoff,
                        handoff_thread_id: insp.handoff_thread_id.clone(),
                    },
                );
            }
        }
    }

    let (t3_by_tid, t3_by_native) = read_t3_provider_thread_info(base_dir);
    let mut t3_acp_state: Map<String, Value> =
        state.object_section("t3_acp").cloned().unwrap_or_default();
    let ag_forked_cli_state: Map<String, Value> = state
        .object_section("antigravity_forked_cli_cids")
        .cloned()
        .unwrap_or_default();
    let mut state_dirty = false;

    // Step 1: Discover enabled Antigravity ACP instances locally from settings.json if available.
    let local_provider_instances = read_t3_local_provider_instances(base_dir);
    let ag_instances: Vec<String> = if let Some(ref pi) = local_provider_instances {
        let mut list: Vec<String> = pi
            .iter()
            .filter_map(|(inst_id, cfg)| {
                cfg.as_object()
                    .filter(|obj| is_antigravity_acp_instance(inst_id, obj))
                    .map(|_| inst_id.clone())
            })
            .collect();
        list.sort();
        list
    } else {
        // Fallback: ask T3 server via RPC if settings.json isn't readable locally.
        match rpc.get_or_open().and_then(|s| s.get_settings_cached()) {
            Ok(settings) => {
                let mut list: Vec<String> = settings
                    .get("providerInstances")
                    .and_then(Value::as_object)
                    .map(|pi| {
                        pi.iter()
                            .filter_map(|(inst_id, cfg)| {
                                cfg.as_object()
                                    .filter(|obj| is_antigravity_acp_instance(inst_id, obj))
                                    .map(|_| inst_id.clone())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                list.sort();
                list
            }
            Err(e) => {
                warnings.push(format!(
                    "Could not read T3 settings for Antigravity ACP: {e}"
                ));
                return Ok(make_report(
                    "skipped",
                    instances_out,
                    projects_out,
                    projects_added,
                    candidates_out,
                    imported_threads,
                    refreshed_threads,
                    out_of_date_threads,
                    0,
                    0,
                    0,
                    0,
                    0,
                    warnings,
                ));
            }
        }
    };

    instances_out = ag_instances.clone();
    if ag_instances.is_empty() {
        warnings.push(
            "No enabled Antigravity ACP provider (for example `agy acp`) is configured in T3 Code settings; \
             enable Antigravity CLI (ACP) in T3 Code Settings -> Providers so Antigravity chats can be imported natively into T3 Code's sidebar."
                .to_string(),
        );
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }

    // Step 2: Classify ALL local Antigravity CLI sessions against T3 SQLite DB locally!
    // Check if any non-empty unowned local DB has unknown workspace URIs (only then do we need `listAcpRegistrySessions`).
    let mut work_queue: Vec<AcpImportWorkItem> = Vec::new();
    let mut unknown_ws_unowned_count = 0usize;
    let proj_by_real: HashMap<String, (&str, &str)> = matching_projects
        .iter()
        .map(|p| {
            (
                realpath_lossy(&p.workspace_root),
                (p.id.as_str(), p.workspace_root.as_str()),
            )
        })
        .collect();

    for inst_id in &ag_instances {
        for cli_info in cli_info_by_cid.values() {
            let sid = &cli_info.cid;
            if cli_info.is_ephemeral_t3 {
                continue;
            }
            if !opts.include_empty && cli_info.step_count == 0 {
                continue;
            }
            let db_owner = t3_by_native.get(&(inst_id.clone(), sid.clone()));
            let wm_existing = t3_acp_state.get(sid).and_then(Value::as_object);
            let wm_tid = wm_existing
                .and_then(|m| m.get("thread_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let wm_owner = if !wm_tid.is_empty() {
                t3_by_tid.get(wm_tid)
            } else {
                None
            };
            let handoff_owner = cli_info
                .handoff_thread_id
                .as_deref()
                .and_then(|htid| t3_by_tid.get(htid));

            // Resolve which registered T3 project this session belongs to.
            let matched_proj: Option<(&str, &str)> = cli_info
                .workspace_paths
                .iter()
                .find_map(|wp| proj_by_real.get(&realpath_lossy(wp)).copied())
                .or_else(|| {
                    db_owner.and_then(|o| {
                        matching_projects
                            .iter()
                            .find(|p| p.id == o.project_id)
                            .map(|p| (p.id.as_str(), p.workspace_root.as_str()))
                    })
                });

            let Some((proj_id, proj_path)) = matched_proj else {
                // If workspace is completely unknown AND session isn't already owned by any live thread,
                // mark that a remote listAcpRegistrySessions check may be warranted.
                if cli_info.workspace_paths.is_empty()
                    && db_owner.is_none()
                    && wm_owner.is_none()
                    && handoff_owner.is_none()
                    && !cli_info.is_aborted_handoff
                {
                    unknown_ws_unowned_count += 1;
                }
                continue;
            };

            // 1. Historical/superseded or rolled-back session owned by a live T3 thread.
            if let Some(owner) = db_owner
                && !owner.is_current_native
            {
                already_imported += 1;
                continue;
            }

            // 2. Context handoff targeting an existing live T3 thread (or aborted handoff).
            // Forked diverged branches legitimately inherit step 0 from a handoff-originated
            // thread and MUST still import as a second T3 thread rather than being suppressed.
            let is_forked_branch = opts.forked_cli_cids.contains(sid)
                || ag_forked_cli_state.contains_key(sid)
                || has_forked_store_title_suffix(&cli_info.title);
            let current_owner_tid = db_owner
                .filter(|o| o.is_current_native)
                .map(|o| o.thread_id.as_str());
            if !is_forked_branch && cli_info.handoff_thread_id.is_some() {
                if let Some(h_own) = handoff_owner
                    && Some(h_own.thread_id.as_str()) != current_owner_tid
                {
                    already_imported += 1;
                    continue;
                }
                if current_owner_tid.is_none() && cli_info.is_aborted_handoff {
                    continue;
                }
            }

            // 3. Watermark points to a live thread even if nativeThreadRef moved.
            if current_owner_tid.is_none() && wm_owner.is_some() {
                already_imported += 1;
                continue;
            }

            let existing_tid = current_owner_tid.map(ToString::to_string);
            let t3_info = existing_tid.as_deref().and_then(|t| t3_by_tid.get(t));
            let pending_history = t3_info.is_some_and(|info| info.is_native_history_pending());

            let mut needs_refresh = false;
            if let Some(ref ex_tid) = existing_tid
                && !pending_history
            {
                if let Some(info) = t3_info
                    && info.running_runs == 0
                    && info.archived_at.is_none()
                {
                    let t3_epoch = info.updated_epoch;
                    if opts.updated_cli_cids.contains(sid) {
                        needs_refresh = true;
                    } else if let Some(wm) = wm_existing {
                        let wm_steps =
                            wm.get("step_count").and_then(Value::as_u64).unwrap_or(0) as usize;
                        if cli_info.step_count > wm_steps
                            && (cli_info.mtime_epoch.is_none()
                                || t3_epoch.is_none()
                                || cli_info.mtime_epoch.unwrap() > t3_epoch.unwrap() + 2.0)
                        {
                            needs_refresh = true;
                        }
                    } else if let (Some(cm), Some(te)) = (cli_info.mtime_epoch, t3_epoch)
                        && cm > te + 5.0
                    {
                        needs_refresh = true;
                    }
                }

                if !needs_refresh {
                    if !opts.dry_run && t3_info.is_none_or(|info| info.running_runs == 0) {
                        let wm_matches = wm_existing.is_some_and(|wm| {
                            wm.get("step_count").and_then(Value::as_u64)
                                == Some(cli_info.step_count as u64)
                                && wm.get("thread_id").and_then(Value::as_str)
                                    == Some(ex_tid.as_str())
                        });
                        if !wm_matches {
                            t3_acp_state.insert(
                                sid.clone(),
                                json!({
                                    "thread_id": ex_tid,
                                    "step_count": cli_info.step_count,
                                    "steps_sha256": cli_info.steps_sha256,
                                }),
                            );
                            state_dirty = true;
                        }
                    }
                    already_imported += 1;
                    continue;
                }
            }

            let mut title = String::new();
            if needs_refresh
                && let Some(info) = t3_info
                && info.title != "(untitled)"
            {
                title = info.title.clone();
            }
            if title.is_empty() && cli_info.title != "(untitled)" {
                title = cli_info.title.clone();
            }

            if needs_refresh && !opts.refresh_acp_threads {
                out_of_date += 1;
                out_of_date_threads.push(json!({
                    "sessionId": sid,
                    "threadId": existing_tid,
                    "title": if title.is_empty() { "(untitled)" } else { &title },
                    "projectPath": proj_path,
                    "instanceId": inst_id,
                }));
                continue;
            }

            work_queue.push(AcpImportWorkItem {
                inst_id: inst_id.clone(),
                project_id: proj_id.to_string(),
                project_path: proj_path.to_string(),
                session_id: sid.clone(),
                title,
                updated_at: cli_info.updated_at.clone(),
                pending_history,
                needs_refresh,
                existing_tid,
                cli_steps: Some(cli_info.step_count),
                cli_sha: Some(cli_info.steps_sha256.clone()),
            });
        }
    }

    // Prioritize: (1) nativeHistoryPending stranded shells first, (2) new imports newest-first, (3) refreshes.
    work_queue.sort_by(|a, b| {
        let rank = |x: &AcpImportWorkItem| -> u8 {
            if x.pending_history {
                0
            } else if !x.needs_refresh {
                1
            } else {
                2
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    // Filter work_queue by hub dedup + SyncTargetMatrix BEFORE the fast-path / dry-run check so
    // dry-run and live-run match and unnecessary RPC sessions are skipped.
    let hub_ro_pre = if state_file.is_file() {
        crate::hub_db::HubDb::open_readonly(state_file).ok()
    } else {
        None
    };
    let should_skip_ag_t3 = |sid: &str, hub_opt: Option<&crate::hub_db::HubDb>| -> bool {
        if let Some(hub) = hub_opt {
            ag_stores.iter().any(|s| {
                hub.should_skip_t3_import_for_copy_with_policy(
                    &s.label,
                    sid,
                    opts.direct_t3_families,
                    opts.matrix,
                )
            }) || hub.should_skip_t3_import_for_copy_with_policy(
                "antigravity-cli",
                sid,
                opts.direct_t3_families,
                opts.matrix,
            )
        } else {
            opts.matrix.is_some_and(|m| {
                !m.allows("antigravity-cli", "t3") && !m.allows("antigravity-ide", "t3")
            })
        }
    };
    work_queue.retain(|item| {
        if should_skip_ag_t3(&item.session_id, hub_ro_pre.as_ref()) {
            already_imported += 1;
            false
        } else {
            true
        }
    });
    drop(hub_ro_pre);

    // Step 3: FAST PATH — if nothing to import/finish/refresh and no ambiguous local DBs, skip RPC completely!
    let need_rpc = (!work_queue.is_empty() && !opts.dry_run) || unknown_ws_unowned_count > 0;

    if !need_rpc {
        for item in &work_queue {
            let mut cand = json!({
                "instanceId": item.inst_id,
                "projectId": item.project_id,
                "projectPath": item.project_path,
                "sessionId": item.session_id,
                "title": if item.title.is_empty() { "(untitled)" } else { &item.title },
                "updatedAt": if item.updated_at.is_empty() { Value::Null } else { Value::String(item.updated_at.clone()) },
                "action": if item.needs_refresh { "refresh" } else { "import" },
            });
            if item.needs_refresh
                && let Some(ref prev) = item.existing_tid
                && let Some(obj) = cand.as_object_mut()
            {
                obj.insert("previousThreadId".to_string(), Value::String(prev.clone()));
            }
            candidates_out.push(cand);
        }
        if out_of_date > 0 {
            warnings.push(format!(
                "{out_of_date} existing Antigravity ACP thread(s) in T3 Code have newer local steps. \
                 Refreshing ACP threads requires deleting and re-importing them (which resets T3-only metadata like custom titles or pins), \
                 so they were left untouched. Re-run with --refresh-acp-threads to replace them."
            ));
        }
        if !opts.dry_run && (state_dirty || sig_cache_dirty) {
            state
                .root
                .insert("t3_acp".to_string(), Value::Object(t3_acp_state));
            state.save_ag_sig_cache(&sig_cache);
            let _ = state.save(state_file);
        }
        return Ok(make_report(
            if opts.dry_run { "dry-run" } else { "ok" },
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            imported,
            refreshed,
            out_of_date,
            already_imported,
            failed,
            warnings,
        ));
    }

    // Step 4: Active RPC path (opens/reuses the single shared LazyT3Rpc).
    let rpc_session = match rpc.get_or_open() {
        Ok(s) => s,
        Err(e) => {
            warnings.push(format!(
                "Could not connect to T3 Code RPC for Antigravity ACP import: {e}"
            ));
            return Ok(make_report(
                "skipped",
                instances_out,
                projects_out,
                projects_added,
                candidates_out,
                imported_threads,
                refreshed_threads,
                out_of_date_threads,
                imported,
                refreshed,
                out_of_date,
                already_imported,
                failed,
                warnings,
            ));
        }
    };

    let server_cfg = rpc_session.get_config_cached();
    let provider_status_by_id: HashMap<String, Value> = server_cfg
        .get("providers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    p.get("instanceId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|id| (id.to_string(), p.clone()))
                })
                .collect()
        })
        .unwrap_or_default();

    // Filter out unauthenticated or uninstalled instances.
    let mut usable_instances = HashSet::new();
    for inst_id in &ag_instances {
        let p_status = provider_status_by_id.get(inst_id);
        let auth_status = p_status
            .and_then(|p| p.get("auth"))
            .and_then(|a| a.get("status"))
            .and_then(Value::as_str);
        if auth_status == Some("unauthenticated") {
            warnings.push(format!(
                "Antigravity ACP provider {inst_id} is not signed in yet; \
                 sign in via `agy` or T3 Code Settings -> Providers to list and import Antigravity ACP sessions."
            ));
            continue;
        }
        if p_status
            .and_then(|p| p.get("installed"))
            .and_then(Value::as_bool)
            == Some(false)
        {
            warnings.push(format!(
                "Antigravity ACP provider {inst_id} binary is not installed; skipping T3 sidebar import."
            ));
            continue;
        }
        usable_instances.insert(inst_id.clone());
    }

    // Optional fallback: if any non-empty unowned local DB had unknown workspace URIs,
    // query `server.listAcpRegistrySessions` once to discover any matching sessions.
    if unknown_ws_unowned_count > 0 {
        let mut queued_keys: HashSet<(String, String)> = work_queue
            .iter()
            .map(|w| (w.inst_id.clone(), w.session_id.clone()))
            .collect();
        for inst_id in &ag_instances {
            if !usable_instances.contains(inst_id) {
                continue;
            }
            for proj in &matching_projects {
                if budget.stop_reason(5.0).is_some() {
                    break;
                }
                let Ok(page) = rpc_session.call(
                    "server.listAcpRegistrySessions",
                    json!({ "instanceId": inst_id, "projectId": proj.id }),
                ) else {
                    continue;
                };
                let can_load = page
                    .get("canLoad")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || page
                        .get("canResume")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                if !can_load {
                    continue;
                }
                if let Some(sessions) = page.get("sessions").and_then(Value::as_array) {
                    for sess in sessions {
                        let sid = sess
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        if sid.is_empty()
                            || queued_keys.contains(&(inst_id.clone(), sid.to_string()))
                        {
                            continue;
                        }
                        if is_t3_ephemeral_workspace_uris(sess.get("cwd").and_then(Value::as_str)) {
                            continue;
                        }
                        let local = cli_info_by_cid.get(sid);
                        if !opts.include_empty
                            && local.is_some_and(|l| {
                                l.step_count == 0 || l.is_ephemeral_t3 || l.is_aborted_handoff
                            })
                        {
                            continue;
                        }
                        let rpc_tid = sess
                            .get("importedThreadId")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty());
                        let mut pending = sess
                            .get("nativeHistoryPending")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let db_owner = t3_by_native.get(&(inst_id.clone(), sid.to_string()));
                        if let Some(owner) = db_owner
                            && !owner.is_current_native
                        {
                            continue;
                        }
                        let is_forked_branch = opts.forked_cli_cids.contains(sid)
                            || ag_forked_cli_state.contains_key(sid)
                            || local.is_some_and(|l| has_forked_store_title_suffix(&l.title))
                            || sess
                                .get("title")
                                .and_then(Value::as_str)
                                .is_some_and(has_forked_store_title_suffix);
                        if !is_forked_branch
                            && let Some(loc) = local
                            && let Some(ref htid) = loc.handoff_thread_id
                            && let Some(h_own) = t3_by_tid.get(htid)
                            && Some(h_own.thread_id.as_str()) != rpc_tid
                        {
                            continue;
                        }
                        let wm_tid = t3_acp_state
                            .get(sid)
                            .and_then(Value::as_object)
                            .and_then(|m| m.get("thread_id"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        if rpc_tid.is_none()
                            && (db_owner.is_some()
                                || (!wm_tid.is_empty() && t3_by_tid.contains_key(wm_tid)))
                        {
                            continue;
                        }
                        if let Some(tid) = rpc_tid
                            && pending
                            && t3_by_tid
                                .get(tid)
                                .is_some_and(|i| i.msg_count > 0 || i.total_runs > 0)
                        {
                            pending = false;
                        }
                        if rpc_tid.is_some() && !pending {
                            continue;
                        }
                        if db_owner.is_some() && !pending {
                            continue;
                        }
                        queued_keys.insert((inst_id.clone(), sid.to_string()));
                        work_queue.push(AcpImportWorkItem {
                            inst_id: inst_id.clone(),
                            project_id: proj.id.clone(),
                            project_path: proj.workspace_root.clone(),
                            session_id: sid.to_string(),
                            title: sess
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_string(),
                            updated_at: sess
                                .get("updatedAt")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_string(),
                            pending_history: pending,
                            needs_refresh: false,
                            existing_tid: rpc_tid.map(ToString::to_string),
                            cli_steps: local.map(|l| l.step_count),
                            cli_sha: local.map(|l| l.steps_sha256.clone()),
                        });
                    }
                }
            }
        }
        // Re-sort after merging fallback sessions.
        work_queue.sort_by(|a, b| {
            let rank = |x: &AcpImportWorkItem| -> u8 {
                if x.pending_history {
                    0
                } else if !x.needs_refresh {
                    1
                } else {
                    2
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
    }

    // Record candidates & execute imports safely with time budget and SIGTERM checks BEFORE each RPC.
    let mut imported_so_far = 0usize;
    let mut deferred_count = 0usize;
    let mut stop_msg: Option<String> = None;
    let hub_ro = if state_file.is_file() {
        crate::hub_db::HubDb::open_readonly(state_file).ok()
    } else {
        None
    };

    for (idx, item) in work_queue.iter().enumerate() {
        if !usable_instances.contains(&item.inst_id) {
            continue;
        }
        // Single-T3-thread dedupe + policy filter (also covers items discovered via listAcpRegistrySessions).
        if should_skip_ag_t3(&item.session_id, hub_ro.as_ref()) {
            already_imported += 1;
            continue;
        }
        let mut cand = json!({
            "instanceId": item.inst_id,
            "projectId": item.project_id,
            "projectPath": item.project_path,
            "sessionId": item.session_id,
            "title": if item.title.is_empty() { "(untitled)" } else { &item.title },
            "updatedAt": if item.updated_at.is_empty() { Value::Null } else { Value::String(item.updated_at.clone()) },
            "action": if item.needs_refresh { "refresh" } else { "import" },
        });
        if item.needs_refresh
            && let Some(ref prev) = item.existing_tid
            && let Some(obj) = cand.as_object_mut()
        {
            obj.insert("previousThreadId".to_string(), Value::String(prev.clone()));
        }
        candidates_out.push(cand);

        if opts.dry_run {
            continue;
        }
        if opts.limit > 0 && imported_so_far >= opts.limit {
            continue;
        }

        // Check signal / time budget BEFORE starting any new import RPC (never abort mid-import!).
        let reserve = budget.acp_import_reserve_secs(imported_so_far);
        if let Some(reason) = budget.stop_reason(reserve) {
            deferred_count = work_queue.len() - idx;
            stop_msg = Some(reason);
            break;
        }

        if item.needs_refresh
            && let Some(ref ex_tid) = item.existing_tid
            && opts.refresh_acp_threads
        {
            if is_t3_thread_currently_running(base_dir, ex_tid) {
                warnings.push(format!(
                    "Refusing to refresh Antigravity thread {ex_tid} ({}): thread currently has an active run in T3 Code.",
                    if item.title.is_empty() { "untitled" } else { &item.title }
                ));
                continue;
            }
            if let Err(e) = rpc_session.call(
                "orchestration.dispatchCommand",
                json!({
                    "type": "thread.delete",
                    "commandId": Uuid::new_v4().to_string(),
                    "threadId": ex_tid,
                }),
            ) {
                failed += 1;
                warnings.push(format!(
                    "Failed removing stale T3 thread {ex_tid} before refreshing session {} ({}): {e}",
                    item.session_id,
                    if item.title.is_empty() { "untitled" } else { &item.title }
                ));
                continue;
            }
        }

        let mut imp_payload = Map::new();
        imp_payload.insert(
            "instanceId".to_string(),
            Value::String(item.inst_id.clone()),
        );
        imp_payload.insert(
            "projectId".to_string(),
            Value::String(item.project_id.clone()),
        );
        imp_payload.insert(
            "sessionId".to_string(),
            Value::String(item.session_id.clone()),
        );
        if !item.title.is_empty() {
            imp_payload.insert(
                "title".to_string(),
                Value::String(truncate_chars(&item.title, 1024)),
            );
        }
        if !item.updated_at.is_empty() {
            imp_payload.insert(
                "updatedAt".to_string(),
                Value::String(truncate_chars(&item.updated_at, 128)),
            );
        }

        // Transient startup retry if T3 Code is still completing its initial ACP probe right after boot.
        let mut last_err: Option<String> = None;
        let mut imp_res: Option<Value> = None;
        for attempt in 0..4 {
            match rpc_session.call(
                "server.importAcpRegistrySession",
                Value::Object(imp_payload.clone()),
            ) {
                Ok(v) => {
                    imp_res = Some(v);
                    break;
                }
                Err(e) => {
                    let transient = e.contains("session_resume_unsupported")
                        || e.contains("runner_unavailable")
                        || e.contains("instance_not_found");
                    if attempt < 3 && transient && budget.stop_reason(reserve + 2.5).is_none() {
                        std::thread::sleep(Duration::from_millis(2000));
                        continue;
                    }
                    last_err = Some(e);
                    break;
                }
            }
        }

        match imp_res {
            Some(res) => {
                let tid = res
                    .get("threadId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let did_imp = res
                    .get("imported")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if did_imp {
                    imported_so_far += 1;
                    let mut entry = json!({
                        "sessionId": item.session_id,
                        "threadId": tid,
                        "title": if item.title.is_empty() { "(untitled)" } else { &item.title },
                        "projectPath": item.project_path,
                        "instanceId": item.inst_id,
                    });
                    if item.needs_refresh {
                        if let Some(obj) = entry.as_object_mut() {
                            obj.insert(
                                "previousThreadId".to_string(),
                                item.existing_tid
                                    .clone()
                                    .map(Value::String)
                                    .unwrap_or(Value::Null),
                            );
                        }
                        refreshed += 1;
                        refreshed_threads.push(entry);
                    } else {
                        imported += 1;
                        imported_threads.push(entry);
                    }
                    if let (Some(steps), Some(sha)) = (item.cli_steps, &item.cli_sha) {
                        t3_acp_state.insert(
                            item.session_id.clone(),
                            json!({
                                "thread_id": tid,
                                "step_count": steps,
                                "steps_sha256": sha,
                            }),
                        );
                        state_dirty = true;
                    }
                    if let Ok(hub_rw) = crate::hub_db::HubDb::open(state_file)
                        && let Ok(Some(copy)) = hub_rw
                            .find_copy_by_store_native("antigravity-cli", &item.session_id)
                            .or_else(|_| {
                                hub_rw
                                    .find_copy_by_store_native("antigravity-ide", &item.session_id)
                            })
                    {
                        let _ = hub_rw.record_t3_dedup(&crate::hub_db::T3DedupDecision {
                            logical_id: copy.logical_id,
                            preferred_store_id: copy.store_id,
                            preferred_native_id: copy.native_id,
                            t3_thread_id: tid.clone(),
                            updated_at: crate::hub_db::HubDb::now_iso(),
                        });
                    }
                } else {
                    already_imported += 1;
                }
            }
            None => {
                failed += 1;
                warnings.push(format!(
                    "Failed importing Antigravity session {} ({}) into T3 Code: {}",
                    item.session_id,
                    if item.title.is_empty() {
                        "untitled"
                    } else {
                        &item.title
                    },
                    last_err.unwrap_or_else(|| "unknown error".to_string())
                ));
            }
        }
    }

    if let Some(reason) = stop_msg {
        warnings.push(format!(
            "Deferred {deferred_count} remaining Antigravity ACP session(s) ({reason})."
        ));
    }
    if out_of_date > 0 {
        warnings.push(format!(
            "{out_of_date} existing Antigravity ACP thread(s) in T3 Code have newer local steps. \
             Refreshing ACP threads requires deleting and re-importing them (which resets T3-only metadata like custom titles or pins), \
             so they were left untouched. Re-run with --refresh-acp-threads to replace them."
        ));
    }

    // Always save updated state & sig_cache in cleanup (even on graceful stop!).
    if !opts.dry_run && (state_dirty || sig_cache_dirty) {
        state
            .root
            .insert("t3_acp".to_string(), Value::Object(t3_acp_state));
        state.save_ag_sig_cache(&sig_cache);
        let _ = state.save(state_file);
    }

    Ok(make_report(
        if opts.dry_run { "dry-run" } else { "ok" },
        instances_out,
        projects_out,
        projects_added,
        candidates_out,
        imported_threads,
        refreshed_threads,
        out_of_date_threads,
        imported,
        refreshed,
        out_of_date,
        already_imported,
        failed,
        warnings,
    ))
}
