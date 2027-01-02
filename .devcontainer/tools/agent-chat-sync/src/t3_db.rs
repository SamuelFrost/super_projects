use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::util::{open_sqlite_ro, parse_iso_epoch, percent_decode};

pub const ACTIVE_RUN_SQL_COND: &str = "(r.completed_at IS NULL OR lower(r.status) IN ('running', 'queued', 'pending', 'starting', 'in_progress'))";

pub const T3_EPHEMERAL_TEXTGEN_MARKERS: [&str; 2] =
    ["/tmp/t3-acp-text-", "file:///tmp/t3-acp-text-"];
pub const T3_TITLE_GEN_MARKER: &str = "Regenerate the title for an existing T3 Code thread";

#[derive(Debug, Clone)]
pub struct T3Project {
    pub id: String,
    pub workspace_root: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct T3ThreadSnapshot {
    pub thread_id: String,
    pub title: String,
    pub provider: String,
    pub project_path: String,
}

#[derive(Debug, Clone)]
pub struct T3ProviderThreadInfo {
    pub thread_id: String,
    pub provider_thread_id: String,
    pub driver: String,
    pub provider_instance_id: String,
    pub native_id: String,
    pub project_id: String,
    pub project_path: String,
    pub title: String,
    pub updated_at: String,
    pub updated_epoch: Option<f64>,
    pub archived_at: Option<String>,
    pub history_origin: Option<String>,
    pub msg_count: usize,
    pub running_runs: usize,
    pub total_runs: usize,
    pub is_current_native: bool,
}

impl T3ProviderThreadInfo {
    /// True when T3 Code launched a thread shell for an imported native session
    /// whose `importNativeHistory` never completed (`historyOrigin == null`, 0 runs, 0 messages).
    pub fn is_native_history_pending(&self) -> bool {
        self.history_origin.is_none() && self.total_runs == 0 && self.msg_count == 0
    }
}

pub fn is_t3_ephemeral_workspace_uris(workspace_uris: Option<&str>) -> bool {
    let Some(text) = workspace_uris else {
        return false;
    };
    T3_EPHEMERAL_TEXTGEN_MARKERS
        .iter()
        .any(|marker| text.contains(marker))
}

pub fn extract_native_id_from_provider_thread_id(provider_thread_id: &str) -> Option<String> {
    if provider_thread_id.is_empty() || !provider_thread_id.contains("native-thread") {
        return None;
    }
    let mut unquoted = provider_thread_id.to_string();
    for _ in 0..2 {
        let nxt = percent_decode(&unquoted);
        if nxt == unquoted {
            break;
        }
        unquoted = nxt;
    }
    let (_, tail) = unquoted.rsplit_once(":native-thread:")?;
    let trimmed = tail.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn extract_acp_turn_native_ref(provider_turn_id: &str) -> Option<(String, String)> {
    const PREFIX: &str = "provider-turn:provider:acpRegistry:native-turn:";
    let rest = provider_turn_id.strip_prefix(PREFIX)?;
    let decoded = percent_decode(rest);
    let after_inst = decoded.strip_prefix("provider-instance:")?;
    let trimmed = match after_inst.rsplit_once(":turn:") {
        Some((before, _)) => before,
        None => after_inst,
    };
    let (inst_id, native_id) = trimmed.split_once(':')?;
    let inst_id = inst_id.trim();
    let native_id = native_id.trim();
    if inst_id.is_empty() || native_id.is_empty() {
        return None;
    }
    Some((inst_id.to_string(), native_id.to_string()))
}

/// Extract thread ID from `Provider context handoff. Thread: <threadId>. ...`.
pub fn extract_t3_handoff_thread_id_from_text(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let marker = "Provider context handoff.";
    let idx = text.find(marker)?;
    let after = text[idx + marker.len()..].trim_start();
    let after_thread = after.strip_prefix("Thread:")?.trim_start();
    let mut end = 0usize;
    for (i, ch) in after_thread.char_indices() {
        if ch.is_ascii_alphanumeric() || matches!(ch, ':' | '.' | '_' | '-') {
            end = i + ch.len_utf8();
        } else {
            break;
        }
    }
    let mut candidate = &after_thread[..end];
    if let Some(stripped) = candidate.strip_suffix('.') {
        candidate = stripped;
    }
    let candidate = candidate.trim();
    if candidate.is_empty() {
        None
    } else {
        Some(candidate.to_string())
    }
}

pub fn t3_owner_rank(info: &T3ProviderThreadInfo) -> (u8, u8, u8, usize, usize, i64) {
    let is_reimport = u8::from(info.provider_thread_id.contains(":reimport:"));
    let updated_ms = info.updated_epoch.map(|e| (e * 1000.0) as i64).unwrap_or(0);
    (
        u8::from(info.total_runs > 0),
        u8::from(info.msg_count > 0),
        1 - is_reimport,
        info.total_runs,
        info.msg_count,
        updated_ms,
    )
}

pub fn read_t3_projects(base_dir: &Path) -> Vec<T3Project> {
    let db_path = base_dir.join("userdata").join("statev2.sqlite");
    if !db_path.is_file() {
        return Vec::new();
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return Vec::new();
    };
    let Ok(mut stmt) = con.prepare(
        "SELECT project_id, workspace_root, title \
         FROM projection_projects \
         WHERE deleted_at IS NULL \
         ORDER BY updated_at DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        let id: Option<String> = row.get(0)?;
        let ws: Option<String> = row.get(1)?;
        let title: Option<String> = row.get(2)?;
        Ok((id, ws, title))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in rows.flatten() {
        if let (Some(id), Some(ws)) = (r.0, r.1)
            && !id.is_empty()
            && !ws.is_empty()
        {
            out.push(T3Project {
                id,
                workspace_root: ws,
                title: r.2.unwrap_or_default(),
            });
        }
    }
    out
}

pub fn read_t3_threads_snapshot(base_dir: &Path) -> HashMap<String, T3ThreadSnapshot> {
    let mut out = HashMap::new();
    let db_path = base_dir.join("userdata").join("statev2.sqlite");
    if !db_path.is_file() {
        return out;
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return out;
    };
    let Ok(mut stmt) = con.prepare(
        "SELECT t.thread_id, t.title, t.default_provider, p.workspace_root \
         FROM orchestration_v2_projection_threads t \
         LEFT JOIN projection_projects p ON p.project_id = t.project_id \
         WHERE t.deleted_at IS NULL",
    ) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    }) else {
        return out;
    };
    for r in rows.flatten() {
        let Some(tid) = r.0.filter(|s| !s.is_empty()) else {
            continue;
        };
        let title =
            r.1.map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(untitled)".to_string());
        out.insert(
            tid.clone(),
            T3ThreadSnapshot {
                thread_id: tid,
                title,
                provider: r.2.unwrap_or_default(),
                project_path: r.3.unwrap_or_default(),
            },
        );
    }
    out
}

pub fn read_active_t3_runs(base_dir: &Path) -> (HashSet<String>, HashSet<String>) {
    let mut active_tids = HashSet::new();
    let mut active_native_ids = HashSet::new();
    let db_path = base_dir.join("userdata").join("statev2.sqlite");
    if !db_path.is_file() {
        return (active_tids, active_native_ids);
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return (active_tids, active_native_ids);
    };
    let sql = format!(
        "SELECT DISTINCT r.thread_id FROM orchestration_v2_projection_runs r WHERE {ACTIVE_RUN_SQL_COND}"
    );
    if let Ok(mut stmt) = con.prepare(&sql)
        && let Ok(rows) = stmt.query_map([], |row| row.get::<_, Option<String>>(0))
    {
        for tid in rows.flatten().flatten() {
            if !tid.is_empty() {
                active_tids.insert(tid);
            }
        }
    }
    if !active_tids.is_empty()
        && let Ok(mut stmt) = con.prepare(
            "SELECT p.thread_id, p.provider_thread_id, \
               json_extract(p.payload_json, '$.nativeThreadRef.nativeId') \
             FROM orchestration_v2_projection_provider_threads p",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
    {
        for (tid, ptid, native_id) in rows.flatten() {
            let Some(tid) = tid.filter(|s| active_tids.contains(s)) else {
                continue;
            };
            let _ = tid;
            if let Some(nid) = native_id.filter(|s| !s.is_empty()) {
                active_native_ids.insert(nid);
            }
            if let Some(hist) = ptid
                .as_deref()
                .and_then(extract_native_id_from_provider_thread_id)
            {
                active_native_ids.insert(hist);
            }
        }
    }
    (active_tids, active_native_ids)
}

pub fn is_t3_thread_currently_running(base_dir: &Path, thread_id: &str) -> bool {
    let (active_tids, _) = read_active_t3_runs(base_dir);
    active_tids.contains(thread_id)
}

pub fn read_t3_provider_thread_info(
    base_dir: &Path,
) -> (
    HashMap<String, T3ProviderThreadInfo>,
    HashMap<(String, String), T3ProviderThreadInfo>,
) {
    let mut by_tid: HashMap<String, T3ProviderThreadInfo> = HashMap::new();
    let mut by_tid_inst: HashMap<(String, String), T3ProviderThreadInfo> = HashMap::new();
    let mut by_native: HashMap<(String, String), T3ProviderThreadInfo> = HashMap::new();

    let db_path = base_dir.join("userdata").join("statev2.sqlite");
    if !db_path.is_file() {
        return (by_tid, by_native);
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return (by_tid, by_native);
    };

    let register_native = |by_native: &mut HashMap<(String, String), T3ProviderThreadInfo>,
                           inst_id: &str,
                           native_id: &str,
                           candidate: &T3ProviderThreadInfo,
                           is_current: bool| {
        if inst_id.is_empty() || native_id.is_empty() {
            return;
        }
        let key = (inst_id.to_string(), native_id.to_string());
        let mut entry = candidate.clone();
        entry.is_current_native = is_current;
        let replace = match by_native.get(&key) {
            None => true,
            Some(prev) => {
                (t3_owner_rank(&entry), u8::from(is_current))
                    > (t3_owner_rank(prev), u8::from(prev.is_current_native))
            }
        };
        if replace {
            by_native.insert(key, entry);
        }
    };

    let has_active_ptid_col: bool = con
        .prepare("PRAGMA table_info(orchestration_v2_projection_threads)")
        .ok()
        .and_then(|mut st| {
            st.query_map([], |r| r.get::<_, String>(1))
                .ok()
                .map(|rows| {
                    rows.flatten()
                        .any(|c| c.eq_ignore_ascii_case("active_provider_thread_id"))
                })
        })
        .unwrap_or(false);

    let active_ptid_expr = if has_active_ptid_col {
        "t.active_provider_thread_id"
    } else {
        "NULL"
    };

    let sql = format!(
        "SELECT p.thread_id, p.provider_thread_id, p.driver, p.provider_instance_id, \
           json_extract(p.payload_json, '$.nativeThreadRef.nativeId'), \
           t.project_id, pr.workspace_root, t.title, t.updated_at, t.archived_at, \
           json_extract(t.payload_json, '$.historyOrigin'), \
           (SELECT count(*) FROM orchestration_v2_projection_messages m WHERE m.thread_id = p.thread_id), \
           (SELECT count(*) FROM orchestration_v2_projection_runs r WHERE r.thread_id = p.thread_id AND {ACTIVE_RUN_SQL_COND}), \
           (SELECT count(*) FROM orchestration_v2_projection_runs r WHERE r.thread_id = p.thread_id), \
           {active_ptid_expr} \
         FROM orchestration_v2_projection_provider_threads p \
         JOIN orchestration_v2_projection_threads t ON t.thread_id = p.thread_id \
         LEFT JOIN projection_projects pr ON pr.project_id = t.project_id \
         WHERE t.deleted_at IS NULL \
         ORDER BY t.updated_at DESC"
    );

    if let Ok(mut stmt) = con.prepare(&sql)
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
                row.get::<_, i64>(13)?,
                row.get::<_, Option<String>>(14)?,
            ))
        })
    {
        for r in rows.flatten() {
            let Some(tid) = r.0.filter(|s| !s.is_empty()) else {
                continue;
            };
            let title =
                r.7.map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "(untitled)".to_string());
            let updated_at = r.8.unwrap_or_default();
            let updated_epoch = parse_iso_epoch(Some(&updated_at));
            let ptid = r.1.unwrap_or_default();
            let active_ptid = r.14.filter(|s| !s.is_empty());
            let row_is_current = active_ptid
                .as_deref()
                .is_none_or(|act| ptid.is_empty() || act == ptid);
            let info = T3ProviderThreadInfo {
                thread_id: tid.clone(),
                provider_thread_id: ptid,
                driver: r.2.unwrap_or_default(),
                provider_instance_id: r.3.unwrap_or_default(),
                native_id: r.4.unwrap_or_default(),
                project_id: r.5.unwrap_or_default(),
                project_path: r.6.unwrap_or_default(),
                title,
                updated_at,
                updated_epoch,
                archived_at: r.9,
                history_origin: r.10,
                msg_count: r.11.max(0) as usize,
                running_runs: r.12.max(0) as usize,
                total_runs: r.13.max(0) as usize,
                is_current_native: row_is_current,
            };

            let replace_tid = by_tid.get(&tid).is_none_or(|prev| {
                (u8::from(row_is_current), t3_owner_rank(&info))
                    > (u8::from(prev.is_current_native), t3_owner_rank(prev))
            });
            if replace_tid {
                by_tid.insert(tid.clone(), info.clone());
            }
            if !info.provider_instance_id.is_empty() {
                let ti_key = (tid.clone(), info.provider_instance_id.clone());
                let replace_ti = by_tid_inst.get(&ti_key).is_none_or(|prev| {
                    (u8::from(row_is_current), t3_owner_rank(&info))
                        > (u8::from(prev.is_current_native), t3_owner_rank(prev))
                });
                if replace_ti {
                    by_tid_inst.insert(ti_key, info.clone());
                }
            }
            if !info.native_id.is_empty() {
                register_native(
                    &mut by_native,
                    &info.provider_instance_id,
                    &info.native_id,
                    &info,
                    row_is_current,
                );
            }
            if let Some(ptid_native) =
                extract_native_id_from_provider_thread_id(&info.provider_thread_id)
                && ptid_native != info.native_id
            {
                register_native(
                    &mut by_native,
                    &info.provider_instance_id,
                    &ptid_native,
                    &info,
                    false,
                );
            }
        }
    }

    // Also index every historical / rolled-back ACP native session recorded in provider_turns
    // so neither superseded sessions nor rolled-back resume-fallback attempts are re-imported.
    if let Ok(mut stmt) = con.prepare(
        "SELECT DISTINCT pt.thread_id, pt.provider_turn_id \
         FROM orchestration_v2_projection_provider_turns pt \
         JOIN orchestration_v2_projection_threads t ON t.thread_id = pt.thread_id \
         WHERE t.deleted_at IS NULL \
           AND pt.provider_turn_id LIKE 'provider-turn:provider:acpRegistry:native-turn:%'",
    ) && let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
        ))
    }) {
        for (tid_opt, pturn_opt) in rows.flatten() {
            let Some(pturn_id) = pturn_opt else {
                continue;
            };
            let Some((inst_key, native_key)) = extract_acp_turn_native_ref(&pturn_id) else {
                continue;
            };
            let tid_str = tid_opt.unwrap_or_default();
            let t_info = by_tid_inst
                .get(&(tid_str.clone(), inst_key.clone()))
                .or_else(|| by_tid.get(&tid_str))
                .cloned();
            if let Some(info) = t_info {
                let is_cur = info.provider_instance_id == inst_key && info.native_id == native_key;
                register_native(&mut by_native, &inst_key, &native_key, &info, is_cur);
            }
        }
    }

    (by_tid, by_native)
}

/// Read `providerInstances` directly from `~/.t3/userdata/settings.json` for fast local pre-filtering
/// without needing to issue a T3 bearer session when nothing requires RPC.
pub fn read_t3_local_provider_instances(base_dir: &Path) -> Option<Map<String, Value>> {
    let settings_path = base_dir.join("userdata").join("settings.json");
    let text = fs::read_to_string(settings_path).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    val.get("providerInstances")?.as_object().cloned()
}
