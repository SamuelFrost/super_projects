use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::antigravity::{
    AntigravityStore, SqlCell, read_antigravity_summaries, resolve_antigravity_title,
};
use crate::cursor::{
    build_cursor_cwd_md5_map, build_cursor_project_slug_map, decode_cursor_store_db,
    discover_cursor_desktop_sessions, read_cursor_acp_meta, read_cursor_desktop_titles,
    read_cursor_jsonl_transcript,
};
use crate::gemini::{discover_gemini_sessions, find_gemini_session_by_id};
use crate::grok::{discover_grok_sessions, find_grok_session_by_id};
use crate::protobuf::{extract_step_planner_text, extract_step_user_text};
use crate::util::{
    clean_antigravity_user_text, extract_text_blocks, file_mtime_secs, iso_from_mtime,
    open_sqlite_ro, parallel_map, truncate_chars,
};
use crate::ws_rpc::http_request;

fn want_source(source_filter: &str, name: &str) -> bool {
    match source_filter {
        "all" => true,
        "antigravity" => name.starts_with("antigravity"),
        "gemini" | "gemini-cli" | "gemini_cli" => name == "gemini",
        "cursor" | "cursor-agent" => name.starts_with("cursor"),
        "cursor-ide" | "cursor-transcripts" => name == "cursor-transcripts" || name == "cursor-ide",
        "grok" | "grok-build" | "grok_build" | "grok-cli" => {
            name == "grok" || name.starts_with("cursor")
        }
        other => name == other,
    }
}

fn collect_jsonl_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for p in children {
        if p.is_dir() {
            collect_jsonl_recursive(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

pub fn collect_all_chats(
    roots: StoreRoots<'_>,
    source_filter: &str,
    include_empty: bool,
) -> Vec<Value> {
    let base_dir = roots.base_dir;
    let claude_dir = roots.claude_dir;
    let codex_dir = roots.codex_dir;
    let cursor_dir = roots.cursor_dir;
    let cursor_desktop_dir = roots.cursor_desktop_dir;
    let grok_dir = roots.grok_dir;
    let gemini_dir = roots.gemini_dir;
    let ag_stores = roots.ag_stores;
    let mut items: Vec<Value> = Vec::new();

    // 1. T3 Code threads (read-only statev2.sqlite)
    if want_source(source_filter, "t3") {
        let t3_db = base_dir.join("userdata").join("statev2.sqlite");
        if t3_db.is_file()
            && let Ok(con) = open_sqlite_ro(&t3_db)
            && let Ok(mut stmt) = con.prepare(
                "SELECT t.thread_id, t.title, t.default_provider, t.updated_at, p.workspace_root, \
                   (SELECT count(*) FROM orchestration_v2_projection_messages m WHERE m.thread_id = t.thread_id) \
                 FROM orchestration_v2_projection_threads t \
                 LEFT JOIN projection_projects p ON p.project_id = t.project_id \
                 WHERE t.deleted_at IS NULL \
                 ORDER BY t.updated_at DESC",
            )
            && let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })
        {
            for r in rows.flatten() {
                let Some(tid) = r.0.filter(|s| !s.is_empty()) else {
                    continue;
                };
                let title = r
                    .1
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "(untitled)".to_string());
                items.push(json!({
                    "source": "t3",
                    "ref": format!("t3:{tid}"),
                    "id": tid,
                    "title": title,
                    "provider": r.2.unwrap_or_default(),
                    "workspace": r.4.unwrap_or_default(),
                    "updated_at": r.3.unwrap_or_default(),
                    "count": r.5.max(0),
                }));
            }
        }
    }

    // 2. Antigravity stores (IDE, CLI, T3 ACP)
    for store in ag_stores {
        if !want_source(source_filter, &store.label) {
            continue;
        }
        let Ok(sum_data) = read_antigravity_summaries(store) else {
            continue;
        };
        for (cid, rec) in &sum_data.rows {
            let steps = rec.get("step_count").and_then(SqlCell::as_i64).unwrap_or(0);
            let raw_title = rec
                .get("title")
                .and_then(SqlCell::as_str)
                .map(str::trim)
                .unwrap_or("");
            if !include_empty && steps <= 0 && raw_title.is_empty() {
                continue;
            }
            let title = if !raw_title.is_empty() {
                raw_title.to_string()
            } else {
                resolve_antigravity_title(&[(store, rec)], cid, None)
            };
            let mut ws = String::new();
            if let Some(raw_ws) = rec.get("workspace_uris").and_then(SqlCell::as_str)
                && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw_ws)
                && let Some(first) = arr.first().and_then(Value::as_str)
            {
                ws = first.strip_prefix("file://").unwrap_or(first).to_string();
            }
            let updated_at = rec
                .get("last_modified_time")
                .and_then(SqlCell::as_str)
                .unwrap_or("")
                .to_string();
            items.push(json!({
                "source": store.label,
                "ref": format!("{}:{cid}", store.label),
                "id": cid,
                "title": title,
                "provider": "antigravity",
                "workspace": ws,
                "updated_at": updated_at,
                "count": steps.max(0),
                "store_root": store.root.to_string_lossy(),
            }));
        }
    }

    // 3. Claude Code (~/.claude/projects/*/*.jsonl)
    if want_source(source_filter, "claude") {
        let projects_dir = claude_dir.join("projects");
        if projects_dir.is_dir() {
            let mut files = Vec::new();
            if let Ok(proj_entries) = fs::read_dir(&projects_dir) {
                for pe in proj_entries.flatten() {
                    if !pe.path().is_dir() {
                        continue;
                    }
                    if let Ok(fe) = fs::read_dir(pe.path()) {
                        for f in fe.flatten() {
                            let p = f.path();
                            if p.is_file()
                                && p.extension().and_then(|e| e.to_str()) == Some("jsonl")
                            {
                                files.push(p);
                            }
                        }
                    }
                }
            }
            let parsed = parallel_map(files, |p| {
                let sid = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let Ok(fh) = File::open(&p) else {
                    return None;
                };
                let reader = BufReader::new(fh);
                let mut title = String::new();
                let mut cwd = String::new();
                let mut msg_count = 0usize;
                for line in reader.lines().map_while(Result::ok) {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if cwd.is_empty()
                        && let Some(c) = obj.get("cwd").and_then(Value::as_str)
                    {
                        cwd = c.to_string();
                    }
                    if let Some(msg) = obj.get("message").and_then(Value::as_object) {
                        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                        if role == "user" || role == "assistant" {
                            let txt = extract_text_blocks(msg.get("content"));
                            if !txt.is_empty() {
                                msg_count += 1;
                                if title.is_empty() && role == "user" {
                                    title = truncate_chars(txt.lines().next().unwrap_or(""), 80);
                                }
                            }
                        }
                    }
                }
                if !include_empty && msg_count == 0 {
                    return None;
                }
                let mtime = file_mtime_secs(&p).unwrap_or(0.0);
                Some(json!({
                    "source": "claude",
                    "ref": format!("claude:{sid}"),
                    "id": sid,
                    "title": if title.is_empty() { "(untitled)" } else { &title },
                    "provider": "claudeAgent",
                    "workspace": cwd,
                    "updated_at": iso_from_mtime(mtime),
                    "count": msg_count,
                    "file_path": p.to_string_lossy(),
                }))
            });
            items.extend(parsed.into_iter().flatten());
        }
    }

    // 4. Codex (~/.codex/sessions/**/*.jsonl)
    if want_source(source_filter, "codex") {
        let sessions_dir = codex_dir.join("sessions");
        if sessions_dir.is_dir() {
            let mut index_titles: HashMap<String, String> = HashMap::new();
            let idx_file = codex_dir.join("session_index.jsonl");
            if let Ok(text) = fs::read_to_string(&idx_file) {
                for line in text.lines() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    if let Ok(obj) = serde_json::from_str::<Value>(line)
                        && let (Some(id), Some(name)) = (
                            obj.get("id").and_then(Value::as_str),
                            obj.get("thread_name").and_then(Value::as_str),
                        )
                        && !id.is_empty()
                        && !name.is_empty()
                    {
                        index_titles.insert(id.to_string(), name.to_string());
                    }
                }
            }
            let mut files = Vec::new();
            collect_jsonl_recursive(&sessions_dir, &mut files);
            let parsed = parallel_map(files, |p| {
                let mut sid = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let Ok(fh) = File::open(&p) else {
                    return None;
                };
                let reader = BufReader::new(fh);
                let mut cwd = String::new();
                let mut title = String::new();
                let mut msg_count = 0usize;
                for line in reader.lines().map_while(Result::ok) {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let t = obj.get("type").and_then(Value::as_str).unwrap_or("");
                    let Some(payload) = obj.get("payload").and_then(Value::as_object) else {
                        continue;
                    };
                    if t == "session_meta" {
                        if let Some(id) = payload
                            .get("id")
                            .or_else(|| payload.get("session_id"))
                            .and_then(Value::as_str)
                            && !id.is_empty()
                        {
                            sid = id.to_string();
                        }
                        if let Some(c) = payload.get("cwd").and_then(Value::as_str)
                            && !c.is_empty()
                        {
                            cwd = c.to_string();
                        }
                    } else if t == "response_item"
                        && payload.get("type").and_then(Value::as_str) == Some("message")
                    {
                        let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                        if role == "user" || role == "assistant" {
                            let txt = extract_text_blocks(payload.get("content"));
                            if !txt.is_empty() {
                                msg_count += 1;
                                if title.is_empty() && role == "user" {
                                    title = truncate_chars(txt.lines().next().unwrap_or(""), 80);
                                }
                            }
                        }
                    }
                }
                if let Some(idx_t) = index_titles.get(&sid) {
                    title = idx_t.clone();
                }
                if !include_empty && msg_count == 0 {
                    return None;
                }
                let mtime = file_mtime_secs(&p).unwrap_or(0.0);
                Some(json!({
                    "source": "codex",
                    "ref": format!("codex:{sid}"),
                    "id": sid,
                    "title": if title.is_empty() { "(untitled)" } else { &title },
                    "provider": "codex",
                    "workspace": cwd,
                    "updated_at": iso_from_mtime(mtime),
                    "count": msg_count,
                    "file_path": p.to_string_lossy(),
                }))
            });
            items.extend(parsed.into_iter().flatten());
        }
    }

    // 5. Grok Build CLI (~/.grok/sessions/*/*/)
    if want_source(source_filter, "grok") {
        for rec in discover_grok_sessions(grok_dir, 0.0) {
            if !include_empty && rec.turns.is_empty() && rec.title == "(untitled)" {
                continue;
            }
            items.push(json!({
                "source": "grok",
                "ref": format!("grok:{}", rec.session_id),
                "id": rec.session_id,
                "title": rec.title,
                "provider": "grok",
                "workspace": rec.cwd,
                "updated_at": rec.updated_at,
                "count": rec.turns.len(),
                "file_path": rec.session_dir.to_string_lossy(),
            }));
        }
    }

    // 5b. Gemini CLI (~/.gemini/tmp/*/chats/*.json[l])
    if want_source(source_filter, "gemini") {
        for rec in discover_gemini_sessions(gemini_dir, 0.0) {
            if rec.is_subagent {
                continue;
            }
            if !include_empty && rec.turns.is_empty() && rec.title == "(untitled)" {
                continue;
            }
            items.push(json!({
                "source": "gemini",
                "ref": format!("gemini:{}", rec.session_id),
                "id": rec.session_id,
                "title": rec.title,
                "provider": "gemini",
                "workspace": rec.cwd,
                "updated_at": rec.updated_at,
                "count": rec.turns.len(),
                "file_path": rec.file_path.to_string_lossy(),
            }));
        }
    }

    // 6. Cursor stores (CLI, ACP, SDK, transcripts, desktop)
    let mut cursor_slug_map: Option<HashMap<String, String>> = None;

    if want_source(source_filter, "cursor-cli") && cursor_dir.join("chats").is_dir() {
        let md5_map = build_cursor_cwd_md5_map(base_dir, cursor_dir, None);
        let mut jobs = Vec::new();
        if let Ok(ws_entries) = fs::read_dir(cursor_dir.join("chats")) {
            let mut ws_dirs: Vec<PathBuf> = ws_entries.flatten().map(|e| e.path()).collect();
            ws_dirs.sort();
            for ws_dir in ws_dirs {
                if !ws_dir.is_dir() {
                    continue;
                }
                let h = ws_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let ws_path = md5_map.get(&h).cloned().unwrap_or_default();
                if let Ok(s_entries) = fs::read_dir(&ws_dir) {
                    let mut s_dirs: Vec<PathBuf> = s_entries.flatten().map(|e| e.path()).collect();
                    s_dirs.sort();
                    for s_dir in s_dirs {
                        if s_dir.is_dir() {
                            let db = s_dir.join("store.db");
                            if db.is_file() {
                                jobs.push((ws_path.clone(), db));
                            }
                        }
                    }
                }
            }
        }
        let decoded = parallel_map(jobs, |(ws_path, db)| {
            let info = decode_cursor_store_db(&db, false)?;
            if info.is_subagent {
                return None;
            }
            if !include_empty && info.turn_count == 0 && info.title == "(untitled)" {
                return None;
            }
            Some(json!({
                "source": "cursor-cli",
                "ref": format!("cursor-cli:{}", info.id),
                "id": info.id,
                "title": info.title,
                "provider": "cursor",
                "workspace": ws_path,
                "updated_at": info.updated_at,
                "count": info.step_count,
                "file_path": info.db_path.to_string_lossy(),
            }))
        });
        items.extend(decoded.into_iter().flatten());
    }

    if want_source(source_filter, "cursor-acp") && cursor_dir.join("acp-sessions").is_dir() {
        let mut dirs = Vec::new();
        if let Ok(entries) = fs::read_dir(cursor_dir.join("acp-sessions")) {
            dirs = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
        }
        let decoded = parallel_map(dirs, |sess_dir| {
            let info = decode_cursor_store_db(&sess_dir.join("store.db"), false)?;
            if info.is_subagent {
                return None;
            }
            let meta = read_cursor_acp_meta(&sess_dir);
            let meta_title = meta
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let title = if info.title != "(untitled)" {
                info.title
            } else if !meta_title.is_empty() {
                meta_title.to_string()
            } else {
                "(untitled)".to_string()
            };
            if !include_empty && info.turn_count == 0 && title == "(untitled)" {
                return None;
            }
            Some(json!({
                "source": "cursor-acp",
                "ref": format!("cursor-acp:{}", info.id),
                "id": info.id,
                "title": title,
                "provider": "cursor",
                "workspace": meta.get("cwd").and_then(Value::as_str).unwrap_or(""),
                "updated_at": info.updated_at,
                "count": info.step_count,
                "file_path": info.db_path.to_string_lossy(),
            }))
        });
        items.extend(decoded.into_iter().flatten());
    }

    if want_source(source_filter, "cursor-sdk") && cursor_dir.join("projects").is_dir() {
        let slug_map = build_cursor_project_slug_map(base_dir, cursor_dir, None);
        let mut db_paths = Vec::new();
        if let Ok(projs) = fs::read_dir(cursor_dir.join("projects")) {
            for pe in projs.flatten() {
                let slug = pe.file_name().to_string_lossy().into_owned();
                let sdk_root = pe.path().join("sdk-agent-store");
                if let Ok(stores) = fs::read_dir(sdk_root) {
                    for se in stores.flatten() {
                        let agents_dir = se.path().join("agents");
                        if let Ok(agents) = fs::read_dir(agents_dir) {
                            for ae in agents.flatten() {
                                let db = ae.path().join("store.db");
                                if db.is_file() {
                                    db_paths.push((slug.clone(), db));
                                }
                            }
                        }
                    }
                }
            }
        }
        db_paths.sort();
        let decoded = parallel_map(db_paths, |(slug, db_path)| {
            let info = decode_cursor_store_db(&db_path, false)?;
            if info.is_subagent {
                return None;
            }
            if !include_empty && info.turn_count == 0 && info.title == "(untitled)" {
                return None;
            }
            let ws = slug_map.get(&slug).cloned().unwrap_or(slug);
            Some(json!({
                "source": "cursor-sdk",
                "ref": format!("cursor-sdk:{}", info.id),
                "id": info.id,
                "title": info.title,
                "provider": "cursor",
                "workspace": ws,
                "updated_at": info.updated_at,
                "count": info.step_count,
                "file_path": db_path.to_string_lossy(),
            }))
        });
        items.extend(decoded.into_iter().flatten());
        cursor_slug_map = Some(slug_map);
    }

    if want_source(source_filter, "cursor-transcripts") && cursor_dir.join("projects").is_dir() {
        let slug_map = cursor_slug_map
            .unwrap_or_else(|| build_cursor_project_slug_map(base_dir, cursor_dir, None));
        let mut jsonls = Vec::new();
        if let Ok(projs) = fs::read_dir(cursor_dir.join("projects")) {
            for pe in projs.flatten() {
                let slug = pe.file_name().to_string_lossy().into_owned();
                let t_root = pe.path().join("agent-transcripts");
                if let Ok(dirs) = fs::read_dir(t_root) {
                    for de in dirs.flatten() {
                        if let Ok(files) = fs::read_dir(de.path()) {
                            for fe in files.flatten() {
                                let p = fe.path();
                                if p.is_file()
                                    && p.extension().and_then(|e| e.to_str()) == Some("jsonl")
                                {
                                    jsonls.push((slug.clone(), p));
                                }
                            }
                        }
                    }
                }
            }
        }
        jsonls.sort();
        let desktop_titles = read_cursor_desktop_titles(cursor_desktop_dir);
        let decoded = parallel_map(jsonls, |(slug, p)| {
            let sid = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (auto_title, turns) = read_cursor_jsonl_transcript(&p).ok()?;
            if !include_empty && turns.is_empty() {
                return None;
            }
            let title = desktop_titles.get(&sid).cloned().unwrap_or(auto_title);
            let mtime = file_mtime_secs(&p).unwrap_or(0.0);
            let ws = slug_map.get(&slug).cloned().unwrap_or(slug);
            Some(json!({
                "source": "cursor-transcripts",
                "ref": format!("cursor-transcripts:{sid}"),
                "id": sid,
                "title": title,
                "provider": "cursor",
                "workspace": ws,
                "updated_at": iso_from_mtime(mtime),
                "count": turns.len(),
                "file_path": p.to_string_lossy(),
            }))
        });
        items.extend(decoded.into_iter().flatten());
    }

    if want_source(source_filter, "cursor-desktop") {
        for sess in discover_cursor_desktop_sessions(cursor_desktop_dir) {
            if !include_empty && sess.turns.is_empty() {
                continue;
            }
            items.push(json!({
                "source": "cursor-desktop",
                "ref": format!("cursor-desktop:{}", sess.composer_id),
                "id": sess.composer_id,
                "title": sess.title,
                "provider": "cursor",
                "workspace": sess.workspace_path,
                "updated_at": sess.updated_at,
                "count": sess.turns.len(),
            }));
        }
    }

    items.sort_by(|a, b| {
        let ua = a.get("updated_at").and_then(Value::as_str).unwrap_or("");
        let ub = b.get("updated_at").and_then(Value::as_str).unwrap_or("");
        ub.cmp(ua)
    });
    items
}

pub fn parse_chat_ref(
    chat_ref: &str,
    ag_stores: &[AntigravityStore],
) -> Result<(String, String), String> {
    let mut known: Vec<String> = vec![
        "t3".to_string(),
        "claude".to_string(),
        "codex".to_string(),
        "grok".to_string(),
        "gemini".to_string(),
        "cursor-cli".to_string(),
        "cursor-acp".to_string(),
        "cursor-sdk".to_string(),
        "cursor-ide".to_string(),
        "cursor-transcripts".to_string(),
        "cursor-desktop".to_string(),
    ];
    for s in ag_stores {
        known.push(s.label.clone());
    }
    let unique: HashSet<String> = known.into_iter().collect();
    let mut sorted: Vec<String> = unique.into_iter().collect();
    sorted.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

    for source in sorted {
        let prefix = format!("{source}:");
        if let Some(rest) = chat_ref.strip_prefix(&prefix)
            && !rest.is_empty()
        {
            return Ok((source, rest.to_string()));
        }
    }
    let Some((source, chat_id)) = chat_ref.split_once(':') else {
        return Err(format!(
            "Expected <source>:<id> reference (for example antigravity-ide:<uuid> or t3:<id>), got {chat_ref:?}"
        ));
    };
    Ok((source.to_string(), chat_id.to_string()))
}

pub fn load_transcript_turns(
    chat_ref: &str,
    roots: StoreRoots<'_>,
) -> Result<(Value, Vec<(String, String)>), String> {
    let base_dir = roots.base_dir;
    let claude_dir = roots.claude_dir;
    let codex_dir = roots.codex_dir;
    let cursor_dir = roots.cursor_dir;
    let cursor_desktop_dir = roots.cursor_desktop_dir;
    let grok_dir = roots.grok_dir;
    let gemini_dir = roots.gemini_dir;
    let ag_stores = roots.ag_stores;
    let (source, chat_id) = parse_chat_ref(chat_ref, ag_stores)?;

    if source == "gemini" {
        let rec = find_gemini_session_by_id(gemini_dir, &chat_id)
            .ok_or_else(|| format!("Gemini CLI session not found: {chat_id}"))?;
        let turns = rec
            .turns
            .into_iter()
            .map(|t| (t.role, t.text))
            .collect::<Vec<_>>();
        return Ok((
            json!({
                "source": "gemini",
                "id": rec.session_id,
                "title": rec.title,
                "provider": "gemini",
                "workspace": rec.cwd,
                "updated_at": rec.updated_at,
            }),
            turns,
        ));
    }

    if source == "cursor-desktop" {
        let sess = discover_cursor_desktop_sessions(cursor_desktop_dir)
            .into_iter()
            .find(|s| s.composer_id == chat_id)
            .ok_or_else(|| format!("Cursor Desktop session not found: {chat_id}"))?;
        let turns = sess
            .turns
            .into_iter()
            .map(|(r, t, _)| (r, t))
            .collect::<Vec<_>>();
        return Ok((
            json!({
                "source": "cursor-desktop",
                "id": sess.composer_id,
                "title": sess.title,
                "provider": "cursor",
                "workspace": sess.workspace_path,
                "updated_at": sess.updated_at,
            }),
            turns,
        ));
    }

    if source == "grok" {
        let rec = find_grok_session_by_id(grok_dir, &chat_id)
            .ok_or_else(|| format!("Grok Build session not found: {chat_id}"))?;
        let turns = rec
            .turns
            .into_iter()
            .map(|t| (t.role, t.text))
            .collect::<Vec<_>>();
        return Ok((
            json!({
                "source": "grok",
                "id": rec.session_id,
                "title": rec.title,
                "provider": "grok",
                "workspace": rec.cwd,
                "updated_at": rec.updated_at,
            }),
            turns,
        ));
    }

    if source == "t3" {
        let t3_db = base_dir.join("userdata").join("statev2.sqlite");
        if !t3_db.is_file() {
            return Err(format!("T3 Code database not found at {}", t3_db.display()));
        }
        let con = open_sqlite_ro(&t3_db).map_err(|e| e.to_string())?;
        let (title, provider, updated_at): (Option<String>, Option<String>, Option<String>) = con
            .query_row(
                "SELECT title, default_provider, updated_at FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
                [&chat_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| format!("T3 thread not found: {chat_id}"))?;
        let meta = json!({
            "source": "t3",
            "id": chat_id,
            "title": title,
            "provider": provider,
            "updated_at": updated_at,
        });
        let mut turns = Vec::new();
        let mut stmt = con
            .prepare(
                "SELECT role, payload_json FROM orchestration_v2_projection_messages \
                 WHERE thread_id = ?1 ORDER BY created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([&chat_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for (role, payload_json) in rows.flatten() {
            if let Ok(payload) = serde_json::from_str::<Value>(&payload_json) {
                let txt = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !txt.is_empty() {
                    turns.push((role, txt));
                }
            }
        }
        return Ok((meta, turns));
    }

    if source.starts_with("antigravity") {
        let store = ag_stores
            .iter()
            .find(|s| s.label == source)
            .ok_or_else(|| format!("Antigravity store not found: {source}"))?;
        let sum_data = read_antigravity_summaries(store).unwrap_or_else(|_| {
            crate::antigravity::StoreSummaryData {
                cols: Vec::new(),
                schema_sql: Vec::new(),
                rows: HashMap::new(),
            }
        });
        let rec = sum_data.rows.get(&chat_id);
        let title = rec
            .and_then(|r| r.get("title").and_then(SqlCell::as_str))
            .filter(|s| !s.is_empty())
            .unwrap_or("(untitled)");
        let updated_at = rec
            .and_then(|r| r.get("last_modified_time").and_then(SqlCell::as_str))
            .unwrap_or("");
        let meta = json!({
            "source": store.label,
            "id": chat_id,
            "title": title,
            "provider": "antigravity",
            "updated_at": updated_at,
        });
        let logs_dir = store
            .root
            .join("brain")
            .join(&chat_id)
            .join(".system_generated")
            .join("logs");
        let full_path = logs_dir.join("transcript_full.jsonl");
        let transcript = if full_path.is_file() {
            full_path
        } else {
            logs_dir.join("transcript.jsonl")
        };
        let mut turns = Vec::new();
        if transcript.is_file()
            && let Ok(fh) = File::open(&transcript)
        {
            let reader = BufReader::new(fh);
            for line in reader.lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let step_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
                let content = obj
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if step_type == "USER_INPUT" && !content.is_empty() {
                    let cleaned = clean_antigravity_user_text(content);
                    if !cleaned.is_empty() {
                        turns.push(("user".to_string(), cleaned));
                    }
                } else if step_type == "PLANNER_RESPONSE" && !content.is_empty() {
                    turns.push(("assistant".to_string(), content.to_string()));
                }
            }
        }
        if turns.is_empty() {
            let db_path = store
                .root
                .join("conversations")
                .join(format!("{chat_id}.db"));
            if db_path.is_file()
                && let Ok(con) = open_sqlite_ro(&db_path)
                && let Ok(mut stmt) =
                    con.prepare("SELECT step_type, step_payload FROM steps ORDER BY idx ASC")
                && let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
                })
            {
                for (st, pl) in rows.flatten() {
                    let payload = pl.unwrap_or_default();
                    if st == 14
                        && let Some(raw) = extract_step_user_text(&payload)
                    {
                        let cleaned = clean_antigravity_user_text(&raw);
                        if !cleaned.is_empty() {
                            turns.push(("user".to_string(), cleaned));
                        }
                    } else if st == 15
                        && let Some(raw) = extract_step_planner_text(&payload)
                    {
                        let trimmed = raw.trim().to_string();
                        if !trimmed.is_empty() {
                            turns.push(("assistant".to_string(), trimmed));
                        }
                    }
                }
            }
        }
        if turns.is_empty()
            && let Some(prev) = rec
                .and_then(|r| r.get("preview").and_then(SqlCell::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            turns.push(("summary".to_string(), prev.to_string()));
        }
        return Ok((meta, turns));
    }

    if source == "claude" {
        let mut found = None;
        if let Ok(entries) = fs::read_dir(claude_dir.join("projects")) {
            let target = format!("{chat_id}.jsonl");
            for entry in entries.flatten() {
                let cand = entry.path().join(&target);
                if cand.is_file() {
                    found = Some(cand);
                    break;
                }
            }
        }
        let p = found.ok_or_else(|| format!("Claude Code session not found: {chat_id}"))?;
        let fh = File::open(&p).map_err(|e| e.to_string())?;
        let reader = BufReader::new(fh);
        let mut turns = Vec::new();
        let mut title = String::new();
        for line in reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(msg) = obj.get("message").and_then(Value::as_object) {
                let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                if role == "user" || role == "assistant" {
                    let txt = extract_text_blocks(msg.get("content"));
                    if !txt.is_empty() {
                        if title.is_empty() && role == "user" {
                            title = truncate_chars(txt.lines().next().unwrap_or(""), 80);
                        }
                        turns.push((role.to_string(), txt));
                    }
                }
            }
        }
        return Ok((
            json!({
                "source": "claude",
                "id": chat_id,
                "title": if title.is_empty() { "(untitled)" } else { &title },
                "provider": "claudeAgent",
            }),
            turns,
        ));
    }

    if source == "codex" {
        let mut files = Vec::new();
        collect_jsonl_recursive(&codex_dir.join("sessions"), &mut files);
        let p = files
            .into_iter()
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains(&chat_id))
            })
            .ok_or_else(|| format!("Codex session not found: {chat_id}"))?;
        let fh = File::open(&p).map_err(|e| e.to_string())?;
        let reader = BufReader::new(fh);
        let mut turns = Vec::new();
        let mut title = String::new();
        for line in reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if obj.get("type").and_then(Value::as_str) == Some("response_item")
                && let Some(payload) = obj.get("payload").and_then(Value::as_object)
                && payload.get("type").and_then(Value::as_str) == Some("message")
            {
                let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                if role == "user" || role == "assistant" {
                    let txt = extract_text_blocks(payload.get("content"));
                    if !txt.is_empty() {
                        if title.is_empty() && role == "user" {
                            title = truncate_chars(txt.lines().next().unwrap_or(""), 80);
                        }
                        turns.push((role.to_string(), txt));
                    }
                }
            }
        }
        return Ok((
            json!({
                "source": "codex",
                "id": chat_id,
                "title": if title.is_empty() { "(untitled)" } else { &title },
                "provider": "codex",
            }),
            turns,
        ));
    }

    if matches!(source.as_str(), "cursor-cli" | "cursor-acp" | "cursor-sdk") {
        let mut found: Option<PathBuf> = None;
        match source.as_str() {
            "cursor-cli" => {
                if let Ok(ws_entries) = fs::read_dir(cursor_dir.join("chats")) {
                    for we in ws_entries.flatten() {
                        let cand = we.path().join(&chat_id).join("store.db");
                        if cand.is_file() {
                            found = Some(cand);
                            break;
                        }
                    }
                }
            }
            "cursor-acp" => {
                let cand = cursor_dir
                    .join("acp-sessions")
                    .join(&chat_id)
                    .join("store.db");
                if cand.is_file() {
                    found = Some(cand);
                }
            }
            "cursor-sdk" => {
                if let Ok(projs) = fs::read_dir(cursor_dir.join("projects")) {
                    'outer: for pe in projs.flatten() {
                        if let Ok(stores) = fs::read_dir(pe.path().join("sdk-agent-store")) {
                            for se in stores.flatten() {
                                let cand = se.path().join("agents").join(&chat_id).join("store.db");
                                if cand.is_file() {
                                    found = Some(cand);
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        let db_path =
            found.ok_or_else(|| format!("Cursor session not found in {source}: {chat_id}"))?;
        let info = decode_cursor_store_db(&db_path, true)
            .ok_or_else(|| format!("Could not decode Cursor store.db for {source}:{chat_id}"))?;
        let mut title = info.title;
        if source == "cursor-acp" && title == "(untitled)" {
            let acp_meta = read_cursor_acp_meta(db_path.parent().unwrap_or_else(|| Path::new(".")));
            if let Some(mt) = acp_meta
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                title = mt.to_string();
            }
        }
        let mut turns = info.turns;
        if turns.is_empty()
            && let Ok(projs) = fs::read_dir(cursor_dir.join("projects"))
        {
            for pe in projs.flatten() {
                let cand = pe
                    .path()
                    .join("agent-transcripts")
                    .join(&chat_id)
                    .join(format!("{chat_id}.jsonl"));
                if cand.is_file()
                    && let Ok((t_title, t_turns)) = read_cursor_jsonl_transcript(&cand)
                {
                    turns = t_turns;
                    if title == "(untitled)" {
                        title = t_title;
                    }
                    break;
                }
            }
        }
        return Ok((
            json!({
                "source": source,
                "id": chat_id,
                "title": title,
                "provider": "cursor",
                "updated_at": info.updated_at,
            }),
            turns,
        ));
    }

    if source == "cursor-transcripts" || source == "cursor-ide" {
        let mut found = None;
        if let Ok(projs) = fs::read_dir(cursor_dir.join("projects")) {
            let target = format!("{chat_id}.jsonl");
            'outer2: for pe in projs.flatten() {
                if let Ok(dirs) = fs::read_dir(pe.path().join("agent-transcripts")) {
                    for de in dirs.flatten() {
                        let cand = de.path().join(&target);
                        if cand.is_file() {
                            found = Some(cand);
                            break 'outer2;
                        }
                    }
                }
            }
        }
        let p = found.ok_or_else(|| format!("Cursor transcript not found: {chat_id}"))?;
        let (title, turns) = read_cursor_jsonl_transcript(&p)?;
        let mtime = file_mtime_secs(&p).unwrap_or(0.0);
        return Ok((
            json!({
                "source": "cursor-transcripts",
                "id": chat_id,
                "title": title,
                "provider": "cursor",
                "updated_at": iso_from_mtime(mtime),
            }),
            turns,
        ));
    }

    Err(format!("Unsupported chat source: {source}"))
}

#[derive(Clone, Copy)]
pub struct StoreRoots<'a> {
    pub base_dir: &'a Path,
    pub claude_dir: &'a Path,
    pub codex_dir: &'a Path,
    pub cursor_dir: &'a Path,
    pub cursor_desktop_dir: &'a Path,
    pub grok_dir: &'a Path,
    pub gemini_dir: &'a Path,
    pub ag_stores: &'a [AntigravityStore],
}

pub fn search_chats(
    query: &str,
    roots: StoreRoots<'_>,
    source_filter: &str,
    limit: usize,
) -> Vec<Value> {
    let needle = query.to_lowercase();
    let chats = collect_all_chats(roots, source_filter, false);

    // Parallel transcript matching across chats so searching large transcripts stays snappy!
    let checked = parallel_map(chats, |c| {
        let title = c.get("title").and_then(Value::as_str).unwrap_or("");
        let ws = c.get("workspace").and_then(Value::as_str).unwrap_or("");
        let id = c.get("id").and_then(Value::as_str).unwrap_or("");
        let hay = format!("{title} {ws} {id}").to_lowercase();
        let hit_in = if hay.contains(&needle) {
            Some("metadata")
        } else {
            let chat_ref = c.get("ref").and_then(Value::as_str).unwrap_or("");
            match load_transcript_turns(chat_ref, roots) {
                Ok((_, turns))
                    if turns
                        .iter()
                        .any(|(_, txt)| txt.to_lowercase().contains(&needle)) =>
                {
                    Some("transcript")
                }
                _ => None,
            }
        };
        hit_in.map(|matched_in| {
            let mut obj = c.as_object().cloned().unwrap_or_default();
            obj.insert(
                "matched_in".to_string(),
                Value::String(matched_in.to_string()),
            );
            Value::Object(obj)
        })
    });

    let mut matches: Vec<Value> = checked.into_iter().flatten().collect();
    if limit > 0 && matches.len() > limit {
        matches.truncate(limit);
    }
    matches
}

pub fn format_transcript_markdown(
    meta: &Value,
    turns: &[(String, String)],
    max_turns: usize,
    max_chars: usize,
) -> String {
    let selected: &[(String, String)] = if max_turns > 0 && turns.len() > max_turns {
        &turns[turns.len() - max_turns..]
    } else {
        turns
    };
    let title = meta
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("(untitled)");
    let source = meta.get("source").and_then(Value::as_str).unwrap_or("");
    let id = meta.get("id").and_then(Value::as_str).unwrap_or("");

    let mut header = vec![
        format!("# Imported Context: {title}"),
        format!("- Source: `{source}:{id}`"),
    ];
    if let Some(upd) = meta
        .get("updated_at")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        header.push(format!("- Updated: `{upd}`"));
    }
    if turns.len() > selected.len() {
        header.push(format!(
            "- Showing last {} of {} turns",
            selected.len(),
            turns.len()
        ));
    }
    header.push(String::new());

    let mut body_parts = Vec::new();
    let mut remaining = max_chars.max(500);
    for (role, text) in selected {
        let mut role_cap = String::new();
        let mut chars = role.chars();
        if let Some(first) = chars.next() {
            for c in first.to_uppercase() {
                role_cap.push(c);
            }
            role_cap.push_str(chars.as_str());
        }
        let chunk = format!("### {role_cap}\n{}\n", text.trim());
        let chunk_chars = chunk.chars().count();
        if chunk_chars > remaining {
            let keep = remaining.saturating_sub(24);
            let cut: String = chunk.chars().take(keep).collect();
            body_parts.push(format!("{}\n...(truncated)\n", cut.trim_end()));
            break;
        }
        body_parts.push(chunk);
        remaining -= chunk_chars;
    }

    let mut all = header;
    all.extend(body_parts);
    format!("{}\n", all.join("\n").trim())
}

pub struct HandoffOptions<'a> {
    pub from_ref: &'a str,
    pub to_target: &'a str,
    pub project: &'a str,
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub title_override: Option<&'a str>,
    pub prompt_suffix: Option<&'a str>,
    pub max_turns: usize,
    pub max_chars: usize,
    pub dry_run: bool,
}

pub fn handoff_chat(roots: StoreRoots<'_>, opts: &HandoffOptions<'_>) -> Result<Value, String> {
    let base_dir = roots.base_dir;
    let (meta, turns) = load_transcript_turns(opts.from_ref, roots)?;
    let transcript_md = format_transcript_markdown(&meta, &turns, opts.max_turns, opts.max_chars);
    let fallback_title = meta
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| meta.get("id").and_then(Value::as_str))
        .unwrap_or("chat");
    let title = opts
        .title_override
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Handoff: {fallback_title}"));
    let followup = opts.prompt_suffix.unwrap_or(
        "Review this imported conversation context from another tool and confirm you are ready to continue.",
    );
    let message = format!("{transcript_md}\n---\n\n{followup}\n");

    if opts.to_target == "t3" {
        let mut cmd_args = vec![
            "t3".to_string(),
            "thread".to_string(),
            "start".to_string(),
            "--base-dir".to_string(),
            base_dir.to_string_lossy().into_owned(),
            "--title".to_string(),
            title.clone(),
            "--json".to_string(),
        ];
        if let Some(prov) = opts.provider {
            cmd_args.push("--provider".to_string());
            cmd_args.push(prov.to_string());
        }
        if let Some(m) = opts.model {
            cmd_args.push("--model".to_string());
            cmd_args.push(m.to_string());
        }
        cmd_args.push(opts.project.to_string());
        cmd_args.push("-".to_string());

        if opts.dry_run {
            return Ok(json!({
                "status": "dry-run",
                "target": "t3",
                "command": cmd_args,
                "title": title,
                "message": message,
            }));
        }
        let mut child = Command::new(&cmd_args[0])
            .args(&cmd_args[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn `t3 thread start`: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(message.as_bytes());
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("wait `t3 thread start`: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(format!(
                "`t3 thread start` failed: {}",
                if !stderr.trim().is_empty() {
                    stderr.trim()
                } else {
                    stdout.trim()
                }
            ));
        }
        let parsed: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&output.stdout).trim() }));
        return Ok(json!({
            "status": "ok",
            "target": "t3",
            "title": title,
            "result": parsed,
        }));
    }

    if opts.to_target == "antigravity" {
        let ls_addr = std::env::var("ANTIGRAVITY_LS_ADDRESS")
            .unwrap_or_default()
            .trim()
            .to_string();
        let csrf = std::env::var("ANTIGRAVITY_CSRF_TOKEN")
            .unwrap_or_default()
            .trim()
            .to_string();
        let mut payload = Map::new();
        payload.insert("title".to_string(), Value::String(title.clone()));
        payload.insert("tags".to_string(), json!(["agent-chat-sync"]));
        payload.insert("prompt".to_string(), json!([{ "text": message }]));
        if let Some(m) = opts.model {
            payload.insert("model".to_string(), Value::String(m.to_string()));
        }
        if let Ok(pid) = std::env::var("ANTIGRAVITY_PROJECT_ID") {
            let pid = pid.trim();
            if !pid.is_empty() {
                payload.insert("projectId".to_string(), Value::String(pid.to_string()));
            }
        }
        if opts.dry_run {
            let host = if ls_addr.is_empty() {
                "<ANTIGRAVITY_LS_ADDRESS>"
            } else {
                &ls_addr
            };
            return Ok(json!({
                "status": "dry-run",
                "target": "antigravity",
                "endpoint": format!("http://{host}/product.v1.ConversationService/CreateConversation"),
                "title": title,
                "message": message,
            }));
        }
        if ls_addr.is_empty() || csrf.is_empty() {
            return Err(
                "ANTIGRAVITY_LS_ADDRESS and ANTIGRAVITY_CSRF_TOKEN are not set in this shell. \
                 Run `agent-chat-sync handoff --to antigravity` from inside an Antigravity session, \
                 or use `--dry-run` / `agent-chat-sync show` to copy the Markdown handoff."
                    .to_string(),
            );
        }
        let endpoint =
            format!("http://{ls_addr}/product.v1.ConversationService/CreateConversation");
        let body = serde_json::to_vec(&Value::Object(payload)).map_err(|e| e.to_string())?;
        let (status, resp_body) = http_request(
            "POST",
            &endpoint,
            &[
                ("Content-Type", "application/json"),
                ("Connect-Protocol-Version", "1"),
                ("x-antigravity-csrf-token", &csrf),
            ],
            Some(&body),
            Duration::from_secs(15),
            false,
        )?;
        if !(200..300).contains(&status) {
            return Err(format!(
                "Antigravity CreateConversation returned HTTP {status}: {}",
                String::from_utf8_lossy(&resp_body)
            ));
        }
        let created: Value = serde_json::from_slice(&resp_body)
            .map_err(|e| format!("parse CreateConversation JSON: {e}"))?;
        return Ok(json!({
            "status": "ok",
            "target": "antigravity",
            "title": title,
            "result": created,
        }));
    }

    Err(format!("Unsupported handoff target: {}", opts.to_target))
}
