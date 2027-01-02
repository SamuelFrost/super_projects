use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha1::{Digest as _, Sha1};
use uuid::Uuid;

use agent_chat_sync::config::load_config_bundle;
use agent_chat_sync::cross_product::{
    SessionWriteSpec, cursor_workspace_md5, encode_claude_project_dir, write_cursor_session,
};
use agent_chat_sync::cursor::cursor_sanitize_project_slug;
use agent_chat_sync::gemini::{discover_gemini_sessions, gemini_project_hash};
use agent_chat_sync::grok::{GrokWriteSpec, discover_grok_sessions, write_grok_session};
use agent_chat_sync::hub_db::{HubCanonicalTurn, SyncProvenance};
use agent_chat_sync::util::{now_epoch_secs, set_path_times_ns};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("agent-chat-sync-stcg-{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self { path: dir }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn backdate(path: &Path, epoch_secs: i64) {
    set_path_times_ns(path, epoch_secs, 0, epoch_secs, 0);
}

fn hermetic_cmd(bin: &str, fake_home: &Path, path_env: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(fake_home)
        .env("HOME", fake_home)
        .env("PATH", path_env)
        .env_remove("AGENT_CHAT_SYNC_DB")
        .env_remove("AGENT_CHAT_SYNC_CONFIG_DIR")
        .env_remove("AGENT_CHAT_SYNC_ENABLED_STORES")
        .env_remove("XDG_DATA_HOME")
        .env_remove("T3CODE_HOME")
        .env_remove("T3CODE_PORT")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CURSOR_CONFIG_DIR")
        .env_remove("GEMINI_CLI_HOME")
        .env_remove("GROK_HOME");
    cmd
}

fn write_all_true_config(cfg_dir: &Path) {
    fs::create_dir_all(cfg_dir).unwrap();
    fs::write(
        cfg_dir.join("agent-chat-sync.config.yaml"),
        "auto_sync: true\ncreate_projects: true\ntime_budget: 60\nwait_for_t3_seconds: 0\n",
    )
    .unwrap();
    fs::write(
        cfg_dir.join("sync-targets.yaml"),
        "\
claude:
  codex: true
  grok: true
  cursor: true
  antigravity: true
  gemini: true
  t3: true

codex:
  claude: true
  grok: true
  cursor: true
  antigravity: true
  gemini: true
  t3: true

grok:
  claude: true
  codex: true
  cursor: true
  antigravity: true
  gemini: true
  t3: true

cursor:
  cursor: true
  claude: true
  codex: true
  grok: true
  antigravity: true
  gemini: true
  t3: true

antigravity:
  antigravity: true
  claude: true
  codex: true
  grok: true
  cursor: true
  gemini: true
  t3: true

gemini:
  claude: true
  codex: true
  grok: true
  cursor: true
  antigravity: true
  t3: true

t3:
  claude: true
  codex: true
  grok: true
  cursor: true
  antigravity: true
  gemini: true
",
    )
    .unwrap();
}

fn count_claude_sessions(claude_dir: &Path) -> usize {
    let mut n = 0usize;
    if let Ok(pdirs) = fs::read_dir(claude_dir.join("projects")) {
        for pe in pdirs.flatten() {
            if let Ok(files) = fs::read_dir(pe.path()) {
                for fe in files.flatten() {
                    let p = fe.path();
                    if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                        n += 1;
                    }
                }
            }
        }
    }
    n
}

fn count_codex_sessions(codex_dir: &Path) -> usize {
    fn walk(dir: &Path, count: &mut usize) {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, count);
                } else if p.extension().and_then(|ex| ex.to_str()) == Some("jsonl") {
                    *count += 1;
                }
            }
        }
    }
    let mut n = 0usize;
    walk(&codex_dir.join("sessions"), &mut n);
    n
}

fn count_cursor_cli_sessions(cursor_dir: &Path) -> usize {
    let mut n = 0usize;
    if let Ok(ws_dirs) = fs::read_dir(cursor_dir.join("chats")) {
        for we in ws_dirs.flatten() {
            if let Ok(s_dirs) = fs::read_dir(we.path()) {
                for se in s_dirs.flatten() {
                    if se.path().join("store.db").is_file() {
                        n += 1;
                    }
                }
            }
        }
    }
    n
}

fn list_ag_dbs(store_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(store_root.join("conversations")) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() && p.extension().and_then(|ex| ex.to_str()) == Some("db") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn seed_native_claude(
    claude_dir: &Path,
    sid: &str,
    cwd: &str,
    turns: &[(&str, &str)],
    epoch_secs: i64,
) {
    let path = claude_dir
        .join("projects")
        .join(encode_claude_project_dir(cwd))
        .join(format!("{sid}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut lines = Vec::new();
    let mut parent: Option<String> = None;
    for (i, (role, text)) in turns.iter().enumerate() {
        let u = format!("cu-{sid}-{i}");
        let ts = format!("2026-12-20T00:{:02}:00Z", i % 60);
        let entry = if *role == "user" {
            json!({
                "type": "user",
                "uuid": u,
                "parentUuid": parent,
                "sessionId": sid,
                "cwd": cwd,
                "timestamp": ts,
                "message": {"role": "user", "content": text},
            })
        } else {
            json!({
                "type": "assistant",
                "uuid": u,
                "parentUuid": parent,
                "sessionId": sid,
                "cwd": cwd,
                "timestamp": ts,
                "message": {"role": "assistant", "content": [{"type": "text", "text": text}]},
            })
        };
        lines.push(serde_json::to_string(&entry).unwrap());
        parent = Some(u);
    }
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    backdate(&path, epoch_secs);
}

fn seed_native_codex(
    codex_dir: &Path,
    sid: &str,
    cwd: &str,
    title: &str,
    turns: &[(&str, &str)],
    epoch_secs: i64,
) {
    let dir = codex_dir
        .join("sessions")
        .join("2026")
        .join("12")
        .join("20");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-12-20T00-00-00-{sid}.jsonl"));
    let mut lines = vec![
        serde_json::to_string(&json!({
            "timestamp": "2026-12-20T00:00:00Z",
            "type": "session_meta",
            "payload": {"id": sid, "cwd": cwd, "timestamp": "2026-12-20T00:00:00Z"},
        }))
        .unwrap(),
    ];
    for (i, (role, text)) in turns.iter().enumerate() {
        let block_type = if *role == "user" {
            "input_text"
        } else {
            "output_text"
        };
        lines.push(
            serde_json::to_string(&json!({
                "timestamp": format!("2026-12-20T00:{:02}:00Z", (i + 1) % 60),
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": role,
                    "content": [{"type": block_type, "text": text}],
                }
            }))
            .unwrap(),
        );
    }
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    backdate(&path, epoch_secs);

    let idx_path = codex_dir.join("session_index.jsonl");
    let mut existing = fs::read_to_string(&idx_path).unwrap_or_default();
    existing.push_str(&format!(
        "{}\n",
        serde_json::to_string(&json!({
            "id": sid,
            "thread_name": title,
            "updated_at": "2026-12-20T00:10:00Z",
        }))
        .unwrap()
    ));
    fs::write(&idx_path, existing).unwrap();
    backdate(&idx_path, epoch_secs);
}

fn seed_native_grok(
    grok_dir: &Path,
    sid: &str,
    cwd: &str,
    title: &str,
    turns: &[(&str, &str)],
    epoch_secs: i64,
) {
    let hub_turns: Vec<HubCanonicalTurn> = turns
        .iter()
        .enumerate()
        .map(|(i, (r, t))| HubCanonicalTurn {
            role: (*r).to_string(),
            text: (*t).to_string(),
            timestamp: format!("2026-12-20T00:{:02}:00Z", i % 60),
        })
        .collect();
    let res = write_grok_session(
        grok_dir,
        &GrokWriteSpec {
            session_id: sid,
            cwd,
            title,
            created_at: "2026-12-20T00:00:00Z",
            updated_at: "2026-12-20T00:10:00Z",
            turns: &hub_turns,
            provenance: None,
        },
    )
    .unwrap();
    backdate(&res.session_dir.join("summary.json"), epoch_secs);
    backdate(&res.session_dir.join("updates.jsonl"), epoch_secs);
    backdate(&res.session_dir.join("chat_history.jsonl"), epoch_secs);
}

fn seed_cursor_ide_transcript(
    cursor_dir: &Path,
    ws_slug: &str,
    sid: &str,
    turns: &[(&str, &str)],
    epoch_secs: i64,
) -> PathBuf {
    let dir = cursor_dir
        .join("projects")
        .join(ws_slug)
        .join("agent-transcripts")
        .join(sid);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{sid}.jsonl"));
    let mut lines = Vec::new();
    for (role, text) in turns {
        let formatted = if *role == "user" {
            format!("<user_query>\n{text}\n</user_query>")
        } else {
            (*text).to_string()
        };
        lines.push(
            serde_json::to_string(&json!({
                "role": role,
                "message": {"content": [{"type": "text", "text": formatted}]}
            }))
            .unwrap(),
        );
    }
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    backdate(&path, epoch_secs);
    path
}

fn seed_cursor_sdk_store(
    cursor_dir: &Path,
    ws_slug: &str,
    sid: &str,
    cwd: &str,
    title: &str,
    turns: &[(&str, &str)],
    epoch_secs: i64,
) -> PathBuf {
    // Generate a valid Cursor protobuf-blob store.db in a staging cursor_dir and move it into
    // `projects/<ws_slug>/sdk-agent-store/store-1/agents/<sid>/store.db`.
    let stage = TempDir::new("sdk-stage");
    let hub_turns: Vec<HubCanonicalTurn> = turns
        .iter()
        .enumerate()
        .map(|(i, (r, t))| HubCanonicalTurn {
            role: (*r).to_string(),
            text: (*t).to_string(),
            timestamp: format!("2026-12-20T00:{:02}:00Z", i % 60),
        })
        .collect();
    let dummy_prov = SyncProvenance {
        logical_id: String::new(),
        origin_family: String::new(),
        origin_store_id: String::new(),
        origin_native_id: String::new(),
        base_canonical_sha256: String::new(),
        source_store_id: String::new(),
    };
    let (staged_db, _) = write_cursor_session(
        stage.path(),
        "cursor-cli",
        &SessionWriteSpec {
            session_id: sid,
            cwd,
            title,
            created_at: "2026-12-20T00:00:00Z",
            updated_at: "2026-12-20T00:05:00Z",
            turns: &hub_turns,
            provenance: &dummy_prov,
            source_epoch: epoch_secs as f64,
            recent_write_window_s: 0.0,
        },
    )
    .unwrap();
    // Strip embedded provenance so it behaves as a native Cursor SDK store.
    {
        let con = Connection::open(&staged_db).unwrap();
        let raw_meta: String = con
            .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| r.get(0))
            .unwrap();
        let bytes = agent_chat_sync::util::hex_decode(raw_meta.trim()).unwrap();
        let mut obj: Value = serde_json::from_slice(&bytes).unwrap();
        obj.as_object_mut().unwrap().remove("agentChatSync");
        let new_hex =
            agent_chat_sync::util::hex_encode(serde_json::to_string(&obj).unwrap().as_bytes());
        con.execute("UPDATE meta SET value = ?1 WHERE key = '0'", [&new_hex])
            .unwrap();
    }
    let dir = cursor_dir
        .join("projects")
        .join(ws_slug)
        .join("sdk-agent-store")
        .join("store-1")
        .join("agents")
        .join(sid);
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("store.db");
    fs::copy(&staged_db, &db_path).unwrap();
    backdate(&db_path, epoch_secs);
    db_path
}

type DesktopComposerSpec<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>);

fn seed_cursor_desktop_db(
    cursor_desktop_dir: &Path,
    ws_hash: &str,
    ws_path: &str,
    composers: &[DesktopComposerSpec<'_>],
    epoch_secs: i64,
) -> PathBuf {
    let ws_dir = cursor_desktop_dir
        .join("User")
        .join("workspaceStorage")
        .join(ws_hash);
    fs::create_dir_all(&ws_dir).unwrap();
    fs::write(
        ws_dir.join("workspace.json"),
        serde_json::to_string(&json!({"folder": format!("file://{ws_path}")})).unwrap(),
    )
    .unwrap();

    let global_dir = cursor_desktop_dir.join("User").join("globalStorage");
    fs::create_dir_all(&global_dir).unwrap();
    let db_path = global_dir.join("state.vscdb");
    let con = Connection::open(&db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS composerHeaders (
            composerId TEXT PRIMARY KEY,
            workspaceId TEXT,
            createdAt INTEGER,
            lastUpdatedAt INTEGER,
            isSubagent INTEGER DEFAULT 0,
            value TEXT
         );
         CREATE TABLE IF NOT EXISTS cursorDiskKV (key TEXT PRIMARY KEY, value BLOB);",
    )
    .unwrap();

    for (cid, title, turns) in composers {
        for (i, (role, text)) in turns.iter().enumerate() {
            let bid = format!("b-{i}");
            if *role == "user" {
                con.execute(
                    "INSERT OR REPLACE INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    params![
                        format!("bubbleId:{cid}:{bid}"),
                        serde_json::to_string(&json!({
                            "type": 1,
                            "text": text,
                            "createdAt": format!("2026-12-20T01:{:02}:00Z", i % 60),
                        }))
                        .unwrap()
                    ],
                )
                .unwrap();
            } else {
                // Simulate Cursor Desktop assistant step stored under `/s:1` suffix.
                con.execute(
                    "INSERT OR REPLACE INTO cursorDiskKV (key, value) VALUES (?1, ?2)",
                    params![
                        format!("bubbleId:{cid}:{bid}/s:1"),
                        serde_json::to_string(&json!({
                            "type": 2,
                            "text": text,
                            "createdAt": format!("2026-12-20T01:{:02}:30Z", i % 60),
                        }))
                        .unwrap()
                    ],
                )
                .unwrap();
            }
        }
        let val_json = serde_json::to_string(&json!({
            "composerId": cid,
            "name": title,
            "isSubagent": false,
        }))
        .unwrap();
        con.execute(
            "INSERT OR REPLACE INTO composerHeaders (composerId, workspaceId, createdAt, lastUpdatedAt, isSubagent, value)
             VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            params![
                cid,
                ws_hash,
                epoch_secs * 1000,
                epoch_secs * 1000 + 5000,
                val_json,
            ],
        )
        .unwrap();
    }
    drop(con);
    backdate(&db_path, epoch_secs);
    db_path
}

// ============================================================================
// Test 1: Config & sync-targets.yaml + sync-targets.override.yaml enforcement
// ============================================================================

#[test]
fn test_sync_targets_config_and_overrides_directed_matrix() {
    // 1. Validate the tracked template config under .devcontainer/config/agent-chat-sync/.
    let repo_cfg = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("config")
        .join("agent-chat-sync");
    let tracked = load_config_bundle(&repo_cfg).expect("tracked config should load cleanly");
    assert!(
        tracked.config.auto_sync,
        "tracked auto_sync must default true"
    );
    assert!(tracked.config.create_projects);
    assert!(tracked.matrix.allows("cursor-ide", "t3"));
    assert!(tracked.matrix.allows("cursor-desktop", "gemini"));
    assert!(tracked.matrix.allows("gemini", "claude"));
    assert!(tracked.matrix.allows("t3", "claude"));
    assert!(tracked.matrix.allows("antigravity-ide", "antigravity-cli"));
    assert!(!tracked.matrix.allows("t3", "t3"));

    // 2. Test custom overrides + fine-grained store override + disabled source end-to-end.
    let tmp = TempDir::new("matrix");
    let fake_home = tmp.path().join("home");
    let cfg_dir = tmp.path().join("cfg");
    let ws = tmp.path().join("workspaces").join("demo");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().to_string();

    write_all_true_config(&cfg_dir);
    // Comment-only override file must preserve all defaults from sync-targets.yaml.
    fs::write(
        cfg_dir.join("sync-targets.override.yaml"),
        "# Auto-created comment-only local override\n",
    )
    .unwrap();
    let comment_only = load_config_bundle(&cfg_dir).unwrap();
    assert!(comment_only.matrix.allows("claude", "codex"));
    assert!(comment_only.matrix.allows("cursor-ide", "claude"));
    assert!(comment_only.matrix.allows("grok", "claude"));

    // Layer directed overrides (default reset, fine-grained store, single disable, disabled source).
    fs::write(
        cfg_dir.join("sync-targets.override.yaml"),
        "\
# Cursor family: only sync to gemini and t3 by default...
cursor: # inline header comment
  default: false
  gemini: true
  t3: true

# ...but fine-grained `cursor-ide` override also enables codex!
cursor-ide:
  codex: true

# Claude -> codex explicitly disabled (codex -> claude stays true).
claude:
  codex: false

# Grok source completely disabled.
grok:
  enabled: false
",
    )
    .unwrap();

    // Verify parser rejects malformed sync-targets YAML cleanly.
    let bad_dir = tmp.path().join("bad-cfg");
    fs::create_dir_all(&bad_dir).unwrap();
    for (label, bad_yaml) in [
        ("tab-indent", "claude:\n\tcodex: false\n"),
        ("indented-before-source", "  codex: false\n"),
        ("scalar-source", "claude: false\n"),
        (
            "inconsistent-indent",
            "claude:\n  codex: false\n    grok: true\n",
        ),
        ("unknown-source", "unknown_agent:\n  claude: true\n"),
        ("unknown-target", "claude:\n  unknown_dst: true\n"),
    ] {
        fs::write(bad_dir.join("sync-targets.yaml"), bad_yaml).unwrap();
        assert!(
            load_config_bundle(&bad_dir).is_err(),
            "expected malformed sync-targets.yaml ({label}) to fail"
        );
    }

    let loaded = load_config_bundle(&cfg_dir).unwrap();
    assert!(loaded.matrix.allows("cursor-ide", "gemini"));
    assert!(loaded.matrix.allows("cursor-ide", "t3"));
    assert!(loaded.matrix.allows("cursor-ide", "codex"));
    assert!(!loaded.matrix.allows("cursor-ide", "claude"));
    assert!(!loaded.matrix.allows("cursor-cli", "codex"));
    assert!(!loaded.matrix.allows("claude", "codex"));
    assert!(loaded.matrix.allows("codex", "claude"));
    assert!(!loaded.matrix.allows("grok", "claude"));
    assert!(!loaded.matrix.allows("grok", "gemini"));

    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let grok_dir = fake_home.join(".grok");
    let cursor_dir = fake_home.join(".cursor");
    let gemini_dir = fake_home.join(".gemini");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::create_dir_all(&codex_dir).unwrap();
    fs::create_dir_all(&grok_dir).unwrap();
    fs::create_dir_all(&cursor_dir).unwrap();
    fs::create_dir_all(gemini_dir.join("tmp").join("seed").join("chats")).unwrap();

    let old_epoch = 1_700_000_000;
    let ws_slug = cursor_sanitize_project_slug(&ws_str);
    seed_cursor_ide_transcript(
        &cursor_dir,
        &ws_slug,
        "11111111-1111-4111-8111-111111111111",
        &[
            ("user", "Cursor IDE prompt about matrix routing"),
            ("assistant", "Cursor IDE reply confirming matrix"),
        ],
        old_epoch,
    );
    seed_native_claude(
        &claude_dir,
        "22222222-2222-4222-8222-222222222222",
        &ws_str,
        &[
            ("user", "Claude prompt blocked from codex"),
            ("assistant", "Claude reply allowed in gemini and grok"),
        ],
        old_epoch + 10,
    );
    seed_native_grok(
        &grok_dir,
        "33333333-3333-4333-8333-333333333333",
        &ws_str,
        "Grok disabled source chat",
        &[
            ("user", "Grok prompt that must not propagate"),
            ("assistant", "Grok reply staying local only"),
        ],
        old_epoch + 20,
    );

    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let out = hermetic_cmd(bin, &fake_home, "/usr/bin:/bin")
        .args(["sync", "--config-dir", cfg_dir.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "sync failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // Claude had 1 native chat; cursor-ide -> claude is false; grok is disabled -> still 1!
    assert_eq!(
        count_claude_sessions(&claude_dir),
        1,
        "neither cursor-ide nor disabled grok should write to claude"
    );
    // Codex had 0 native chats; cursor-ide -> codex is true (override), claude -> codex is false, grok disabled -> exact 1!
    assert_eq!(
        count_codex_sessions(&codex_dir),
        1,
        "only cursor-ide (via fine-grained override) should convert into codex"
    );
    // Gemini had 0 chats; cursor-ide -> gemini is true, claude -> gemini is true, grok disabled -> exact 2!
    let gem_sessions = discover_gemini_sessions(&gemini_dir, 0.0);
    assert_eq!(
        gem_sessions.len(),
        2,
        "cursor-ide and claude should convert into gemini; disabled grok must not"
    );
    // Grok had 1 native chat; claude -> grok is true, cursor-ide -> grok is false -> exact 2!
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 2);
    // Uninstalled antigravity stores should NOT have phantom directories created!
    assert!(!gemini_dir.join("antigravity-cli").exists());
    assert!(!gemini_dir.join("antigravity").exists());
}

// ============================================================================
// Test 2: AGENT_CHAT_SYNC_ENABLED_STORES ignores pre-created empty mountpoints
// ============================================================================

#[test]
fn test_enabled_stores_env_prevents_empty_mountpoint_pollution() {
    let tmp = TempDir::new("enabled-env");
    let fake_home = tmp.path().join("home");
    let cfg_dir = tmp.path().join("cfg");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    write_all_true_config(&cfg_dir);

    // Pre-create empty mountpoint dirs just like Dockerfile does for all optional features.
    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let grok_dir = fake_home.join(".grok");
    let cursor_dir = fake_home.join(".cursor");
    let gemini_dir = fake_home.join(".gemini");
    for d in [&claude_dir, &codex_dir, &grok_dir, &cursor_dir, &gemini_dir] {
        fs::create_dir_all(d).unwrap();
    }

    seed_native_codex(
        &codex_dir,
        "44444444-4444-4444-8444-444444444444",
        ws.to_str().unwrap(),
        "Codex to Gemini only",
        &[
            ("user", "Only enabled stores should receive this"),
            ("assistant", "Confirmed, unmounted stores stay untouched"),
        ],
        1_700_000_000,
    );

    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let out = hermetic_cmd(bin, &fake_home, "/usr/bin:/bin")
        .env("AGENT_CHAT_SYNC_ENABLED_STORES", "codex,gemini")
        .args(["sync", "--config-dir", cfg_dir.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    assert_eq!(discover_gemini_sessions(&gemini_dir, 0.0).len(), 1);
    assert_eq!(count_claude_sessions(&claude_dir), 0);
    assert!(!claude_dir.join("projects").exists());
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 0);
    assert!(!grok_dir.join("sessions").exists());
    assert_eq!(count_cursor_cli_sessions(&cursor_dir), 0);
    assert!(!cursor_dir.join("chats").exists());
    assert!(!gemini_dir.join("antigravity-cli").exists());
}

// ============================================================================
// Test 3: Cursor IDE + Desktop + SDK discovery, title enrichment, dedup,
//         and Antigravity PRAGMA user_version = 1 / 3
// ============================================================================

#[test]
fn test_cursor_ide_desktop_sdk_discovery_dedup_and_pragma_user_version() {
    let tmp = TempDir::new("cursor-all");
    let fake_home = tmp.path().join("home");
    let cfg_dir = tmp.path().join("cfg");
    let ws = tmp.path().join("workspaces").join("demo");
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().to_string();
    let ws_slug = cursor_sanitize_project_slug(&ws_str);
    write_all_true_config(&cfg_dir);

    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let grok_dir = fake_home.join(".grok");
    let cursor_dir = fake_home.join(".cursor");
    let cursor_desktop_dir = fake_home.join(".config").join("Cursor");
    let gemini_dir = fake_home.join(".gemini");
    let ag_cli_dir = gemini_dir.join("antigravity-cli");
    for d in [
        &claude_dir,
        &codex_dir,
        &grok_dir,
        &cursor_dir,
        &ag_cli_dir,
        &gemini_dir.join("tmp").join("seed").join("chats"),
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let old_epoch = 1_700_001_000;
    let ide_cid = "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa";
    let ide_dup_cid = "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb";
    let desktop_only_cid = "cccccccc-3333-4333-8333-cccccccccccc";
    let sdk_cid = "dddddddd-4444-4444-8444-dddddddddddd";
    let ephem_cid = "eeeeeeee-5555-4555-8555-eeeeeeeeeeee";

    // 1) Cursor IDE transcript + subagent (ignored) + identical checkpoint dup (deduped) + ephemeral stub (skipped).
    let ide_turns = [
        ("user", "Investigate the Cursor IDE login token refresh bug"),
        (
            "assistant",
            "Found the expired token check in auth.ts and patched it.",
        ),
    ];
    seed_cursor_ide_transcript(&cursor_dir, &ws_slug, ide_cid, &ide_turns, old_epoch);
    // Identical content checkpoint duplicate in same workspace:
    seed_cursor_ide_transcript(
        &cursor_dir,
        &ws_slug,
        ide_dup_cid,
        &ide_turns,
        old_epoch - 60,
    );
    // Subagent transcript inside ide_cid/subagents/ must be ignored:
    let sub_dir = cursor_dir
        .join("projects")
        .join(&ws_slug)
        .join("agent-transcripts")
        .join(ide_cid)
        .join("subagents");
    fs::create_dir_all(&sub_dir).unwrap();
    let sub_file = sub_dir.join("99999999-9999-4999-8999-999999999999.jsonl");
    fs::write(
        &sub_file,
        "{\"role\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"subagent task\"}]}}\n",
    )
    .unwrap();
    backdate(&sub_file, old_epoch);
    // Ephemeral T3 title-gen stub must be skipped:
    seed_cursor_ide_transcript(
        &cursor_dir,
        &ws_slug,
        ephem_cid,
        &[
            (
                "user",
                "Regenerate the title for an existing T3 Code thread based on the messages below.",
            ),
            ("assistant", "{\"title\":\"Ignored\"}"),
        ],
        old_epoch,
    );

    // 2) Cursor Desktop state.vscdb: enriches ide_cid title AND holds desktop_only_cid!
    seed_cursor_desktop_db(
        &cursor_desktop_dir,
        "ws-hash-demo",
        &ws_str,
        &[
            (ide_cid, "Fix Cursor Login Flow", vec![]),
            (
                desktop_only_cid,
                "Desktop Composer Refactor",
                vec![
                    ("user", "Refactor the desktop sidebar layout"),
                    ("assistant", "Updated sidebar flex layout cleanly."),
                ],
            ),
        ],
        old_epoch + 10,
    );

    // 3) Cursor SDK store:
    seed_cursor_sdk_store(
        &cursor_dir,
        &ws_slug,
        sdk_cid,
        &ws_str,
        "Cursor SDK Migration",
        &[
            ("user", "Migrate SDK session persistence"),
            ("assistant", "Moved SDK store blobs to WAL mode."),
        ],
        old_epoch + 20,
    );

    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let run_sync = || {
        hermetic_cmd(bin, &fake_home, "/usr/bin:/bin")
            .args([
                "sync",
                "--config-dir",
                cfg_dir.to_str().unwrap(),
                "--cursor-desktop-dir",
                cursor_desktop_dir.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap()
    };

    let out1 = run_sync();
    assert!(
        out1.status.success(),
        "run1 failed: stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    let converted = rep1["cross_product_sync"]["converted"]
        .as_array()
        .expect("converted array");
    assert_eq!(
        converted.len(),
        3,
        "expected exact 3 Cursor conversations (IDE + Desktop-only + SDK); got {converted:#?}"
    );
    let titles: HashSet<&str> = converted
        .iter()
        .filter_map(|c| c["title"].as_str())
        .collect();
    assert!(
        titles.contains("Fix Cursor Login Flow"),
        "expected Cursor IDE transcript title to be enriched from Cursor Desktop DB; titles={titles:?}"
    );
    assert!(titles.contains("Desktop Composer Refactor"));
    assert!(titles.contains("Cursor SDK Migration"));

    // Verify all writable target stores received exact 3 sessions!
    assert_eq!(count_claude_sessions(&claude_dir), 3);
    assert_eq!(count_codex_sessions(&codex_dir), 3);
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 3);
    assert_eq!(discover_gemini_sessions(&gemini_dir, 0.0).len(), 3);
    assert_eq!(count_cursor_cli_sessions(&cursor_dir), 3);
    let ag_dbs = list_ag_dbs(&ag_cli_dir);
    assert_eq!(ag_dbs.len(), 3);

    // Critical regression check: every generated Antigravity conversation DB MUST have PRAGMA user_version = 1,
    // and conversation_summaries.db MUST have PRAGMA user_version = 3!
    for db_path in &ag_dbs {
        let con = Connection::open(db_path).unwrap();
        let uv: i64 = con
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            uv,
            1,
            "Antigravity DB {} must initialize PRAGMA user_version = 1 for agy acp",
            db_path.display()
        );
    }
    let sum_con = Connection::open(ag_cli_dir.join("conversation_summaries.db")).unwrap();
    let sum_uv: i64 = sum_con
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        sum_uv, 3,
        "conversation_summaries.db must set PRAGMA user_version = 3"
    );

    // Verify Cursor CLI bucket used the decoded workspace path.
    let expected_bucket = cursor_dir.join("chats").join(cursor_workspace_md5(&ws_str));
    assert!(
        expected_bucket.is_dir(),
        "expected Cursor CLI bucket at {}",
        expected_bucket.display()
    );

    // Run #2: 100% idempotent, zero new conversions or duplicates!
    let out2 = run_sync();
    assert!(out2.status.success());
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(
        rep2["cross_product_sync"]["converted"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        0
    );
    assert_eq!(count_claude_sessions(&claude_dir), 3);
    assert_eq!(discover_gemini_sessions(&gemini_dir, 0.0).len(), 3);
    assert_eq!(list_ag_dbs(&ag_cli_dir).len(), 3);

    // Inspect CLI (`list --source cursor` and `show`) works across Cursor Desktop & IDE transcripts.
    let list_out = hermetic_cmd(bin, &fake_home, "/usr/bin:/bin")
        .args([
            "list",
            "--source",
            "cursor",
            "--cursor-desktop-dir",
            cursor_desktop_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_json: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    let list_items = list_json
        .as_array()
        .or_else(|| list_json["items"].as_array())
        .or_else(|| list_json["chats"].as_array())
        .unwrap();
    let list_titles: HashSet<&str> = list_items
        .iter()
        .filter_map(|c| c["title"].as_str())
        .collect();
    assert!(list_titles.contains("Fix Cursor Login Flow"));
    assert!(list_titles.contains("Desktop Composer Refactor"));
    assert!(list_titles.contains("Cursor SDK Migration"));
}

// ============================================================================
// Test 4: Gemini CLI native roundtrip ($rewindTo, $patch, legacy .json,
//         subagent filtering, hub DB wipe recovery, inspect commands)
// ============================================================================

#[test]
fn test_gemini_cli_native_roundtrip_rewind_subagent_and_db_wipe() {
    let tmp = TempDir::new("gemini-rt");
    let fake_home = tmp.path().join("home");
    let cfg_dir = tmp.path().join("cfg");
    let ws = tmp.path().join("proj");
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().to_string();
    write_all_true_config(&cfg_dir);

    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let grok_dir = fake_home.join(".grok");
    let gemini_dir = fake_home.join(".gemini");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::create_dir_all(&codex_dir).unwrap();
    fs::create_dir_all(&grok_dir).unwrap();

    let slug_dir = gemini_dir.join("tmp").join("proj");
    let chats_dir = slug_dir.join("chats");
    fs::create_dir_all(&chats_dir).unwrap();
    fs::write(slug_dir.join(".project_root"), format!("{ws_str}\n")).unwrap();
    fs::write(
        gemini_dir.join("projects.json"),
        serde_json::to_string_pretty(&json!({"projects": { ws_str.clone(): "proj" }})).unwrap(),
    )
    .unwrap();

    let proj_hash = gemini_project_hash(&ws_str);
    let old_epoch = 1_700_002_000;

    // 1) JSONL session with $rewindTo + $patch + $set summary:
    let sid_jsonl = "12345678-1111-4111-8111-1234567890ab";
    let jsonl_path = chats_dir.join("session-2026-12-20T00-00-12345678.jsonl");
    let jsonl_lines = [
        json!({
            "sessionId": sid_jsonl,
            "projectHash": proj_hash,
            "startTime": "2026-12-20T00:00:00Z",
            "lastUpdated": "2026-12-20T00:05:00Z",
            "kind": "main",
            "directories": [ws_str],
        }),
        json!({"id": "m1", "timestamp": "2026-12-20T00:01:00Z", "type": "user", "content": [{"text": "Draft API schema"}]}),
        json!({"id": "m2", "timestamp": "2026-12-20T00:02:00Z", "type": "gemini", "content": "Initial draft"}),
        json!({"$patch": {"id": "m2", "content": "Patched final API schema"}}),
        json!({"id": "m3", "timestamp": "2026-12-20T00:03:00Z", "type": "user", "content": "Mistaken branch to rewind"}),
        json!({"id": "m4", "timestamp": "2026-12-20T00:04:00Z", "type": "gemini", "content": "Mistaken answer to discard"}),
        json!({"$rewindTo": "m3"}),
        json!({"$set": {"summary": "Gemini API Schema Design", "lastUpdated": "2026-12-20T00:06:00Z"}}),
    ];
    fs::write(
        &jsonl_path,
        format!(
            "{}\n",
            jsonl_lines
                .iter()
                .map(|v| serde_json::to_string(v).unwrap())
                .collect::<Vec<_>>()
                .join("\n")
        ),
    )
    .unwrap();
    backdate(&jsonl_path, old_epoch);

    // 2) Legacy .json session:
    let sid_legacy = "22345678-2222-4222-8222-2234567890ab";
    let legacy_path = chats_dir.join("session-2026-12-19T12-00-22345678.json");
    fs::write(
        &legacy_path,
        serde_json::to_string_pretty(&json!({
            "sessionId": sid_legacy,
            "projectHash": proj_hash,
            "startTime": "2026-12-19T12:00:00Z",
            "lastUpdated": "2026-12-19T12:05:00Z",
            "summary": "Legacy Gemini JSON Session",
            "messages": [
                {"id": "l1", "timestamp": "2026-12-19T12:01:00Z", "type": "user", "content": "Legacy question"},
                {"id": "l2", "timestamp": "2026-12-19T12:02:00Z", "type": "gemini", "content": "Legacy answer"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    backdate(&legacy_path, old_epoch - 100);

    // 3) Subagent session (must be skipped!):
    let sub_path = chats_dir.join("session-2026-12-20T00-07-33333333.jsonl");
    fs::write(
        &sub_path,
        format!(
            "{}\n{}\n",
            json!({"sessionId": "33333333-3333-4333-8333-333333333333", "projectHash": proj_hash, "startTime": "2026-12-20T00:07:00Z", "lastUpdated": "2026-12-20T00:07:00Z", "kind": "subagent"}),
            json!({"id": "s1", "timestamp": "2026-12-20T00:07:01Z", "type": "user", "content": "subagent internal prompt"})
        ),
    )
    .unwrap();
    backdate(&sub_path, old_epoch);

    // 4) Also seed 1 native Claude session so we test writing INTO Gemini CLI!
    seed_native_claude(
        &claude_dir,
        "44345678-4444-4444-8444-4434567890ab",
        &ws_str,
        &[
            ("user", "Claude session syncing to Gemini CLI"),
            ("assistant", "Converted cleanly into Gemini JSONL."),
        ],
        old_epoch + 50,
    );

    // Verify Gemini reader semantics before sync:
    let discovered = discover_gemini_sessions(&gemini_dir, 0.0);
    assert_eq!(discovered.len(), 2, "subagent must be skipped");
    let j_sess = discovered
        .iter()
        .find(|s| s.session_id == sid_jsonl)
        .unwrap();
    assert_eq!(j_sess.title, "Gemini API Schema Design");
    assert_eq!(j_sess.turns.len(), 2, "$rewindTo must drop m3 and m4");
    assert_eq!(j_sess.turns[1].text, "Patched final API schema");

    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let run_sync = || {
        hermetic_cmd(bin, &fake_home, "/usr/bin:/bin")
            .args(["sync", "--config-dir", cfg_dir.to_str().unwrap(), "--json"])
            .output()
            .unwrap()
    };

    let out1 = run_sync();
    assert!(
        out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );

    // All 4 stores should now have exact 3 logical conversations (2 Gemini + 1 Claude)!
    assert_eq!(discover_gemini_sessions(&gemini_dir, 0.0).len(), 3);
    assert_eq!(count_claude_sessions(&claude_dir), 3);
    assert_eq!(count_codex_sessions(&codex_dir), 3);
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 3);

    // Inspect commands (`list --source gemini`, `show gemini:<sid>`, `search`) work cleanly.
    let show_out = hermetic_cmd(bin, &fake_home, "/usr/bin:/bin")
        .args(["show", &format!("gemini:{sid_jsonl}")])
        .output()
        .unwrap();
    assert!(show_out.status.success());
    let show_txt = String::from_utf8_lossy(&show_out.stdout);
    assert!(show_txt.contains("Patched final API schema"));
    assert!(!show_txt.contains("Mistaken answer to discard"));

    // Wipe sync.sqlite completely and re-run -> embedded `agentChatSync` provenance prevents duplicates!
    let hub_db = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");
    assert!(hub_db.is_file());
    fs::remove_file(&hub_db).unwrap();
    let _ = fs::remove_file(hub_db.with_extension("sqlite-wal"));
    let _ = fs::remove_file(hub_db.with_extension("sqlite-shm"));

    let out2 = run_sync();
    assert!(out2.status.success());
    assert_eq!(discover_gemini_sessions(&gemini_dir, 0.0).len(), 3);
    assert_eq!(count_claude_sessions(&claude_dir), 3);
    assert_eq!(count_codex_sessions(&codex_dir), 3);
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 3);
}

// ============================================================================
// Test 5: cursor / grok / gemini -> t3 bridge routing + single-thread dedupe
//         + sync-targets -> t3 policy (with & without Antigravity ACP)
// ============================================================================

#[derive(Default)]
struct MockBridgeT3State {
    imported_acp: Mutex<Vec<String>>,
    imported_native: Mutex<Vec<String>>,
    ag_cli_dir: PathBuf,
    claude_dir: PathBuf,
    codex_dir: PathBuf,
    ws_str: String,
    has_ag_acp: bool,
}

fn write_ws_text_frame(stream: &mut TcpStream, text: &str) -> std::io::Result<()> {
    let bytes = text.as_bytes();
    let mut frame = Vec::with_capacity(bytes.len() + 10);
    frame.push(0x81);
    if bytes.len() < 126 {
        frame.push(bytes.len() as u8);
    } else if bytes.len() <= 65535 {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    stream.write_all(&frame)
}

fn spawn_mock_bridge_t3_server(
    t3_db_path: PathBuf,
    state: Arc<MockBridgeT3State>,
    stop_flag: Arc<Mutex<bool>>,
) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();

    let handle = thread::spawn(move || {
        while !*stop_flag.lock().unwrap() {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let db_p = t3_db_path.clone();
                    let st = state.clone();
                    thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        let Ok(n) = stream.read(&mut buf) else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first_line = req.lines().next().unwrap_or("");
                        if first_line.starts_with("GET / HTTP") {
                            let _ =
                                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                            return;
                        }
                        if first_line.starts_with("POST /api/auth/websocket-ticket/rpc") {
                            let body = r#"{"ticket":"mock-ws-ticket"}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        if !first_line.starts_with("GET /ws") {
                            return;
                        }
                        let key = req
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                if k.eq_ignore_ascii_case("sec-websocket-key") {
                                    Some(v.trim().to_string())
                                } else {
                                    None
                                }
                            })
                            .unwrap_or_default();
                        let mut sha = Sha1::new();
                        sha.update(key.as_bytes());
                        sha.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
                        let accept = BASE64.encode(sha.finalize());
                        let resp = format!(
                            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                        );
                        if stream.write_all(resp.as_bytes()).is_err() {
                            return;
                        }
                        loop {
                            let mut hdr = [0u8; 2];
                            if stream.read_exact(&mut hdr).is_err() {
                                break;
                            }
                            if (hdr[0] & 0x0f) == 0x8 {
                                break;
                            }
                            let mut len = (hdr[1] & 0x7f) as usize;
                            if len == 126 {
                                let mut ext = [0u8; 2];
                                if stream.read_exact(&mut ext).is_err() {
                                    break;
                                }
                                len = u16::from_be_bytes(ext) as usize;
                            } else if len == 127 {
                                let mut ext = [0u8; 8];
                                if stream.read_exact(&mut ext).is_err() {
                                    break;
                                }
                                len = u64::from_be_bytes(ext) as usize;
                            }
                            let mut mask = [0u8; 4];
                            if stream.read_exact(&mut mask).is_err() {
                                break;
                            }
                            let mut payload = vec![0u8; len];
                            if stream.read_exact(&mut payload).is_err() {
                                break;
                            }
                            for (i, b) in payload.iter_mut().enumerate() {
                                *b ^= mask[i & 3];
                            }
                            let Ok(frame) = serde_json::from_slice::<Value>(&payload) else {
                                break;
                            };
                            let req_id = frame["id"].as_str().unwrap_or("1");
                            let tag = frame["tag"].as_str().unwrap_or("");
                            let value = match tag {
                                "server.getSettings" => {
                                    let mut pi = serde_json::Map::new();
                                    pi.insert(
                                        "cursor".to_string(),
                                        json!({"driver": "cursor", "enabled": true}),
                                    );
                                    if st.has_ag_acp {
                                        pi.insert(
                                            "acpRegistry_antigravity_cli_acp".to_string(),
                                            json!({
                                                "driver": "acpRegistry",
                                                "enabled": true,
                                                "config": {
                                                    "source": "registry",
                                                    "agentId": "antigravity-acp",
                                                    "commandPath": "agy"
                                                }
                                            }),
                                        );
                                    }
                                    json!({"providerInstances": pi})
                                }
                                "server.getConfig" => {
                                    let mut providers = vec![json!({
                                        "instanceId": "cursor",
                                        "installed": true,
                                        "auth": {"status": "authenticated"}
                                    })];
                                    if st.has_ag_acp {
                                        providers.push(json!({
                                            "instanceId": "acpRegistry_antigravity_cli_acp",
                                            "installed": true,
                                            "auth": {"status": "authenticated"},
                                            "nativeSessions": {"canList": true, "canLoad": true, "canResume": true}
                                        }));
                                    }
                                    json!({"providers": providers})
                                }
                                "server.listAcpRegistrySessions" => {
                                    let cwd = frame["payload"]["cwd"].as_str().unwrap_or("");
                                    let mut sessions = Vec::new();
                                    if st.has_ag_acp {
                                        for db_p in list_ag_dbs(&st.ag_cli_dir) {
                                            // Enforce PRAGMA user_version == 1 just like real `agy acp`!
                                            let con = Connection::open(&db_p).unwrap();
                                            let uv: i64 = con
                                                .query_row("PRAGMA user_version", [], |r| r.get(0))
                                                .unwrap();
                                            assert_eq!(
                                                uv, 1,
                                                "agy acp rejects DBs without user_version=1"
                                            );
                                            let cid = db_p
                                                .file_stem()
                                                .unwrap()
                                                .to_string_lossy()
                                                .to_string();
                                            sessions.push(json!({
                                                "sessionId": cid,
                                                "cwd": cwd,
                                                "title": format!("ACP {cid}"),
                                                "updatedAt": "2026-12-20T00:05:00Z",
                                            }));
                                        }
                                    }
                                    json!({"sessions": sessions, "nextCursor": null})
                                }
                                "server.importAcpRegistrySession" => {
                                    let sid = frame["payload"]["sessionId"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_string();
                                    let proj_id = frame["payload"]["projectId"]
                                        .as_str()
                                        .unwrap_or("p1")
                                        .to_string();
                                    let title = frame["payload"]["title"]
                                        .as_str()
                                        .unwrap_or("Imported")
                                        .to_string();
                                    let inst_id = frame["payload"]["instanceId"]
                                        .as_str()
                                        .unwrap_or("acpRegistry_antigravity_cli_acp")
                                        .to_string();
                                    st.imported_acp.lock().unwrap().push(sid.clone());
                                    let tid = format!("thread:acp:{sid}");
                                    let con = Connection::open(&db_p).unwrap();
                                    con.execute(
                                        "INSERT OR REPLACE INTO orchestration_v2_projection_threads VALUES (?1, ?2, ?3, 'acpRegistry', ?4, '2026-12-20T00:10:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
                                        params![tid, proj_id, title, format!("pt:acp:{sid}")],
                                    )
                                    .unwrap();
                                    con.execute(
                                        "INSERT OR REPLACE INTO orchestration_v2_projection_provider_threads VALUES (?1, ?2, 'acpRegistry', ?3, ?4)",
                                        params![
                                            format!("pt:acp:{sid}"),
                                            tid,
                                            inst_id,
                                            json!({"nativeThreadRef": {"nativeId": sid}}).to_string()
                                        ],
                                    )
                                    .unwrap();
                                    con.execute(
                                        "INSERT OR REPLACE INTO orchestration_v2_projection_messages VALUES (?1, ?2, 'user', '2026-12-20T00:10:00Z', '{\"text\":\"imported\"}')",
                                        params![format!("m:acp:{sid}"), tid],
                                    )
                                    .unwrap();
                                    json!({"threadId": tid, "created": true})
                                }
                                "agentSessions.scan" => {
                                    let claude_n = count_claude_sessions(&st.claude_dir);
                                    let codex_n = count_codex_sessions(&st.codex_dir);
                                    let mut sources = Vec::new();
                                    if claude_n > 0 {
                                        sources.push("claudeAgent");
                                    }
                                    if codex_n > 0 {
                                        sources.push("codex");
                                    }
                                    let total = claude_n + codex_n;
                                    let cands = if total > 0 {
                                        vec![json!({
                                            "projectId": "p1",
                                            "path": st.ws_str,
                                            "sources": sources,
                                            "threadCount": total,
                                            "alreadyImported": false,
                                        })]
                                    } else {
                                        Vec::new()
                                    };
                                    json!({ "candidates": cands })
                                }
                                "agentSessions.import" => {
                                    let con = Connection::open(&db_p).unwrap();
                                    let mut imported_ids = Vec::new();
                                    // Import all Claude files in claude_dir
                                    if let Ok(pdirs) = fs::read_dir(st.claude_dir.join("projects"))
                                    {
                                        for pe in pdirs.flatten() {
                                            if let Ok(files) = fs::read_dir(pe.path()) {
                                                for fe in files.flatten() {
                                                    let p = fe.path();
                                                    if p.extension().and_then(|e| e.to_str())
                                                        == Some("jsonl")
                                                    {
                                                        let sid = p
                                                            .file_stem()
                                                            .unwrap()
                                                            .to_string_lossy()
                                                            .to_string();
                                                        let tid = format!("import:claude:{sid}");
                                                        let exists: bool = con
                                                            .query_row(
                                                                "SELECT COUNT(*) > 0 FROM orchestration_v2_projection_threads WHERE thread_id = ?1 AND deleted_at IS NULL",
                                                                [&tid],
                                                                |r| r.get(0),
                                                            )
                                                            .unwrap_or(false);
                                                        if !exists {
                                                            con.execute(
                                                                "INSERT OR REPLACE INTO orchestration_v2_projection_threads VALUES (?1, 'p1', ?2, 'claudeAgent', ?3, '2026-12-20T00:10:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
                                                                params![tid, format!("Claude {sid}"), format!("pt:claude:{sid}")],
                                                            )
                                                            .unwrap();
                                                            con.execute(
                                                                "INSERT OR REPLACE INTO orchestration_v2_projection_provider_threads VALUES (?1, ?2, 'claudeAgent', 'claudeAgent', ?3)",
                                                                params![format!("pt:claude:{sid}"), tid, json!({"nativeThreadRef": {"nativeId": sid}}).to_string()],
                                                            )
                                                            .unwrap();
                                                            con.execute(
                                                                "INSERT OR REPLACE INTO orchestration_v2_projection_messages VALUES (?1, ?2, 'user', '2026-12-20T00:10:00Z', '{\"text\":\"imported\"}')",
                                                                params![format!("m:claude:{sid}"), tid],
                                                            )
                                                            .unwrap();
                                                            imported_ids.push(sid.clone());
                                                            st.imported_native
                                                                .lock()
                                                                .unwrap()
                                                                .push(format!("claude:{sid}"));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    // Import all Codex files in codex_dir
                                    let mut codex_files = Vec::new();
                                    fn collect_codex(dir: &Path, out: &mut Vec<PathBuf>) {
                                        if let Ok(es) = fs::read_dir(dir) {
                                            for e in es.flatten() {
                                                let p = e.path();
                                                if p.is_dir() {
                                                    collect_codex(&p, out);
                                                } else if p.extension().and_then(|ex| ex.to_str())
                                                    == Some("jsonl")
                                                {
                                                    out.push(p);
                                                }
                                            }
                                        }
                                    }
                                    collect_codex(&st.codex_dir.join("sessions"), &mut codex_files);
                                    for p in codex_files {
                                        let stem =
                                            p.file_stem().unwrap().to_string_lossy().to_string();
                                        let sid = stem
                                            .strip_prefix("rollout-2026-12-20T00-00-00-")
                                            .or_else(|| {
                                                if stem.len() >= 36 {
                                                    Some(&stem[stem.len() - 36..])
                                                } else {
                                                    None
                                                }
                                            })
                                            .unwrap_or(&stem)
                                            .to_string();
                                        let tid = format!("import:codex:{sid}");
                                        let exists: bool = con
                                            .query_row(
                                                "SELECT COUNT(*) > 0 FROM orchestration_v2_projection_threads WHERE thread_id = ?1 AND deleted_at IS NULL",
                                                [&tid],
                                                |r| r.get(0),
                                            )
                                            .unwrap_or(false);
                                        if !exists {
                                            con.execute(
                                                "INSERT OR REPLACE INTO orchestration_v2_projection_threads VALUES (?1, 'p1', ?2, 'codex', ?3, '2026-12-20T00:10:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
                                                params![tid, format!("Codex {sid}"), format!("pt:codex:{sid}")],
                                            )
                                            .unwrap();
                                            con.execute(
                                                "INSERT OR REPLACE INTO orchestration_v2_projection_provider_threads VALUES (?1, ?2, 'codex', 'codex', ?3)",
                                                params![format!("pt:codex:{sid}"), tid, json!({"nativeThreadRef": {"nativeId": sid}}).to_string()],
                                            )
                                            .unwrap();
                                            con.execute(
                                                "INSERT OR REPLACE INTO orchestration_v2_projection_messages VALUES (?1, ?2, 'user', '2026-12-20T00:10:00Z', '{\"text\":\"imported\"}')",
                                                params![format!("m:codex:{sid}"), tid],
                                            )
                                            .unwrap();
                                            imported_ids.push(sid.clone());
                                            st.imported_native
                                                .lock()
                                                .unwrap()
                                                .push(format!("codex:{sid}"));
                                        }
                                    }
                                    json!({
                                        "importedCount": imported_ids.len(),
                                        "updatedCount": 0,
                                        "skippedCount": 0,
                                    })
                                }
                                "orchestration.dispatchCommand" => {
                                    if frame["payload"]["type"].as_str() == Some("thread.delete")
                                        && let Some(tid) = frame["payload"]["threadId"].as_str()
                                    {
                                        let con = Connection::open(&db_p).unwrap();
                                        let _ = con.execute(
                                            "UPDATE orchestration_v2_projection_threads SET deleted_at = '2026-12-20T00:11:00Z' WHERE thread_id = ?1",
                                            [tid],
                                        );
                                    }
                                    json!({"ok": true})
                                }
                                _ => json!({}),
                            };
                            let reply = json!({
                                "_tag": "Exit",
                                "requestId": req_id,
                                "exit": { "_tag": "Success", "value": value }
                            });
                            if write_ws_text_frame(
                                &mut stream,
                                &serde_json::to_string(&reply).unwrap(),
                            )
                            .is_err()
                            {
                                break;
                            }
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (port, handle)
}

fn init_mock_t3_env(
    fake_home: &Path,
    ws_str: &str,
    port: u16,
    has_ag_acp: bool,
) -> (PathBuf, PathBuf) {
    let base_dir = fake_home.join(".t3");
    let ud = base_dir.join("userdata");
    fs::create_dir_all(&ud).unwrap();

    let mut pi = serde_json::Map::new();
    pi.insert(
        "cursor".to_string(),
        json!({"driver": "cursor", "enabled": true}),
    );
    if has_ag_acp {
        pi.insert(
            "acpRegistry_antigravity_cli_acp".to_string(),
            json!({
                "driver": "acpRegistry",
                "enabled": true,
                "config": {
                    "source": "registry",
                    "agentId": "antigravity-acp",
                    "commandPath": "agy"
                }
            }),
        );
    }
    fs::write(
        ud.join("settings.json"),
        serde_json::to_string_pretty(&json!({"providerInstances": pi})).unwrap(),
    )
    .unwrap();
    fs::write(
        ud.join("server-runtime.json"),
        serde_json::to_string(&json!({"origin": format!("http://127.0.0.1:{port}")})).unwrap(),
    )
    .unwrap();

    let db_path = ud.join("statev2.sqlite");
    let con = Connection::open(&db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE projection_projects (
            project_id TEXT PRIMARY KEY,
            title TEXT,
            workspace_root TEXT,
            updated_at TEXT,
            deleted_at TEXT
         );
         CREATE TABLE orchestration_v2_projection_threads (
            thread_id TEXT PRIMARY KEY,
            project_id TEXT,
            title TEXT,
            default_provider TEXT,
            active_provider_thread_id TEXT,
            updated_at TEXT,
            archived_at TEXT,
            deleted_at TEXT,
            payload_json TEXT
         );
         CREATE TABLE orchestration_v2_projection_provider_threads (
            provider_thread_id TEXT PRIMARY KEY,
            thread_id TEXT,
            driver TEXT,
            provider_instance_id TEXT,
            payload_json TEXT
         );
         CREATE TABLE orchestration_v2_projection_provider_turns (
            provider_turn_id TEXT PRIMARY KEY,
            thread_id TEXT
         );
         CREATE TABLE orchestration_v2_projection_messages (
            message_id TEXT PRIMARY KEY,
            thread_id TEXT,
            role TEXT,
            created_at TEXT,
            payload_json TEXT
         );
         CREATE TABLE orchestration_v2_projection_runs (
            run_id TEXT PRIMARY KEY,
            thread_id TEXT,
            status TEXT,
            completed_at TEXT
         );",
    )
    .unwrap();
    con.execute(
        "INSERT INTO projection_projects VALUES ('p1', 'demo', ?1, '2026-12-20T00:00:00Z', NULL)",
        [ws_str],
    )
    .unwrap();
    drop(con);

    // Mock `t3` CLI handling `auth session issue`, `auth session revoke`, and `project add`.
    let mock_bin = fake_home.join("mock-bin");
    fs::create_dir_all(&mock_bin).unwrap();
    let t3_script = mock_bin.join("t3");
    fs::write(
        &t3_script,
        format!(
            "#!/bin/sh\ncase \"$1 $2 $3\" in\n  'auth session issue') printf '{{\"token\":\"tok\",\"sessionId\":\"sid-1\",\"origin\":\"http://127.0.0.1:{port}\"}}\\n' ;;\n  'auth session revoke') printf '{{\"revoked\":true}}\\n' ;;\n  *) printf '{{}}\\n' ;;\nesac\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&t3_script, fs::Permissions::from_mode(0o755)).unwrap();
    (base_dir, mock_bin)
}

#[test]
fn test_cursor_grok_gemini_to_t3_bridge_single_thread_and_matrix_policy() {
    // --- Part A: Antigravity ACP configured (no Cursor ACP); cursor & grok -> t3 true, gemini -> t3 false ---
    let tmp = TempDir::new("bridge-acp");
    let fake_home = tmp.path().join("home");
    let cfg_dir = tmp.path().join("cfg");
    let ws = tmp.path().join("workspaces").join("demo");
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().to_string();
    let ws_slug = cursor_sanitize_project_slug(&ws_str);

    write_all_true_config(&cfg_dir);
    // cursor -> ONLY t3 (default: false, t3: true): proves pure T3 bridge via antigravity-cli
    // without leaking into antigravity-ide or claude/codex!
    // gemini -> t3: false (tests policy blocks gemini from landing in T3!)
    fs::write(
        cfg_dir.join("sync-targets.override.yaml"),
        "\
cursor:
  default: false
  t3: true

gemini:
  t3: false
",
    )
    .unwrap();

    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let grok_dir = fake_home.join(".grok");
    let cursor_dir = fake_home.join(".cursor");
    let gemini_dir = fake_home.join(".gemini");
    let ag_ide_dir = gemini_dir.join("antigravity");
    let ag_cli_dir = gemini_dir.join("antigravity-cli");
    for d in [
        &claude_dir,
        &codex_dir,
        &grok_dir,
        &cursor_dir,
        &ag_ide_dir.join("conversations"),
        &ag_cli_dir.join("conversations"),
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let old_epoch = (now_epoch_secs() as i64) - 600;
    seed_cursor_ide_transcript(
        &cursor_dir,
        &ws_slug,
        "c0000001-1111-4111-8111-111111111111",
        &[
            ("user", "Cursor chat bridging into T3"),
            ("assistant", "Cursor answer bridged via Antigravity ACP"),
        ],
        old_epoch,
    );
    seed_native_grok(
        &grok_dir,
        "g0000002-2222-4222-8222-222222222222",
        &ws_str,
        "Grok chat bridging into T3",
        &[
            ("user", "Grok question for T3"),
            ("assistant", "Grok answer bridged into T3"),
        ],
        old_epoch + 10,
    );
    // Gemini CLI native chat (gemini -> t3 is FALSE in override!)
    let g_slug = gemini_dir.join("tmp").join("demo");
    fs::create_dir_all(g_slug.join("chats")).unwrap();
    fs::write(g_slug.join(".project_root"), format!("{ws_str}\n")).unwrap();
    fs::write(
        gemini_dir.join("projects.json"),
        serde_json::to_string(&json!({"projects": { ws_str.clone(): "demo" }})).unwrap(),
    )
    .unwrap();
    let gem_file = g_slug
        .join("chats")
        .join("session-2026-12-20T00-00-eeeeeeee.jsonl");
    fs::write(
        &gem_file,
        format!(
            "{}\n{}\n{}\n",
            json!({"sessionId": "e0000003-3333-4333-8333-333333333333", "projectHash": gemini_project_hash(&ws_str), "startTime": "2026-12-20T00:00:00Z", "lastUpdated": "2026-12-20T00:05:00Z", "kind": "main", "summary": "Gemini blocked from T3"}),
            json!({"id": "g1", "timestamp": "2026-12-20T00:01:00Z", "type": "user", "content": "Gemini prompt blocked from T3"}),
            json!({"id": "g2", "timestamp": "2026-12-20T00:02:00Z", "type": "gemini", "content": "Gemini reply blocked from T3"})
        ),
    )
    .unwrap();
    backdate(&gem_file, old_epoch + 20);
    // Native Claude chat:
    seed_native_claude(
        &claude_dir,
        "a0000004-4444-4444-8444-444444444444",
        &ws_str,
        &[
            ("user", "Native Claude chat for T3"),
            ("assistant", "Native Claude reply"),
        ],
        old_epoch + 30,
    );

    let stop = Arc::new(Mutex::new(false));
    let state = Arc::new(MockBridgeT3State {
        ag_cli_dir: ag_cli_dir.clone(),
        claude_dir: claude_dir.clone(),
        codex_dir: codex_dir.clone(),
        ws_str: ws_str.clone(),
        has_ag_acp: true,
        ..Default::default()
    });
    let t3_db_path = fake_home
        .join(".t3")
        .join("userdata")
        .join("statev2.sqlite");
    let (port, handle) =
        spawn_mock_bridge_t3_server(t3_db_path.clone(), state.clone(), stop.clone());
    let (base_dir, mock_bin) = init_mock_t3_env(&fake_home, &ws_str, port, true);

    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let path_env = format!("{}:/usr/bin:/bin", mock_bin.display());
    let out1 = hermetic_cmd(bin, &fake_home, &path_env)
        .env("T3CODE_PORT", port.to_string())
        .args([
            "sync",
            "--config-dir",
            cfg_dir.to_str().unwrap(),
            "--base-dir",
            base_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "bridge sync failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );

    // Inspect resulting T3 threads in statev2.sqlite:
    // Expect EXACT 3 T3 threads: 1 Cursor (bridged via ACP), 1 Grok (bridged via ACP), 1 Claude (native).
    // Gemini MUST NOT be in T3 (`gemini -> t3: false`), and ZERO duplicate threads from Claude/Codex!
    let con = Connection::open(&t3_db_path).unwrap();
    let thread_count: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        thread_count,
        3,
        "expected exact 3 T3 threads (Cursor + Grok via ACP bridge + Claude native, 0 Gemini, 0 duplicates); imported_acp={:?} imported_native={:?}\nstdout={}\nstderr={}",
        state.imported_acp.lock().unwrap(),
        state.imported_native.lock().unwrap(),
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr),
    );
    assert_eq!(
        state.imported_acp.lock().unwrap().len(),
        2,
        "Cursor and Grok should bridge cleanly via Antigravity ACP (not Claude or Gemini)"
    );
    // Verify Cursor bridge DB did NOT leak into antigravity-ide (since cursor -> antigravity: false)!
    // antigravity-ide should have Grok + Gemini + Claude = 3 (NOT Cursor)!
    assert_eq!(
        list_ag_dbs(&ag_ide_dir).len(),
        3,
        "cursor -> antigravity: false must prevent the Cursor T3 bridge DB from leaking into antigravity-ide"
    );

    // Re-run must be idempotent (0 new ACP imports, still exact 3 T3 threads).
    let out2 = hermetic_cmd(bin, &fake_home, &path_env)
        .env("T3CODE_PORT", port.to_string())
        .args([
            "sync",
            "--config-dir",
            cfg_dir.to_str().unwrap(),
            "--base-dir",
            base_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let thread_count2: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(thread_count2, 3);
    assert_eq!(state.imported_acp.lock().unwrap().len(), 2);

    *stop.lock().unwrap() = true;
    let _ = handle.join();

    // --- Part B: Default container WITHOUT Antigravity ACP (fallback bridge via Codex!) ---
    let tmp2 = TempDir::new("bridge-codex");
    let home2 = tmp2.path().join("home");
    let cfg2 = tmp2.path().join("cfg");
    let ws2 = tmp2.path().join("workspaces").join("demo");
    fs::create_dir_all(&ws2).unwrap();
    let ws2_str = ws2.to_string_lossy().to_string();
    let ws2_slug = cursor_sanitize_project_slug(&ws2_str);
    write_all_true_config(&cfg2);

    let codex2 = home2.join(".codex");
    let cursor2 = home2.join(".cursor");
    fs::create_dir_all(&codex2).unwrap();
    fs::create_dir_all(&cursor2).unwrap();
    seed_cursor_ide_transcript(
        &cursor2,
        &ws2_slug,
        "f0000001-1111-4111-8111-111111111111",
        &[
            ("user", "Cursor IDE chat in default container without agy"),
            ("assistant", "Bridges cleanly through Codex into T3!"),
        ],
        old_epoch,
    );

    let stop2 = Arc::new(Mutex::new(false));
    let state2 = Arc::new(MockBridgeT3State {
        ag_cli_dir: home2.join(".gemini").join("antigravity-cli"),
        claude_dir: home2.join(".claude"),
        codex_dir: codex2.clone(),
        ws_str: ws2_str.clone(),
        has_ag_acp: false,
        ..Default::default()
    });
    let t3_db2 = home2.join(".t3").join("userdata").join("statev2.sqlite");
    let (port2, handle2) =
        spawn_mock_bridge_t3_server(t3_db2.clone(), state2.clone(), stop2.clone());
    let (base2, mock_bin2) = init_mock_t3_env(&home2, &ws2_str, port2, false);

    let path_env2 = format!("{}:/usr/bin:/bin", mock_bin2.display());
    let out_b = hermetic_cmd(bin, &home2, &path_env2)
        .env("T3CODE_PORT", port2.to_string())
        .env("AGENT_CHAT_SYNC_ENABLED_STORES", "codex,cursor,t3")
        .args([
            "sync",
            "--config-dir",
            cfg2.to_str().unwrap(),
            "--base-dir",
            base2.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out_b.status.success(),
        "fallback bridge sync failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out_b.stdout),
        String::from_utf8_lossy(&out_b.stderr)
    );

    let con2 = Connection::open(&t3_db2).unwrap();
    let count_b: i64 = con2
        .query_row(
            "SELECT COUNT(*) FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        count_b, 1,
        "Cursor IDE chat should bridge via Codex into T3 when agy ACP is absent"
    );
    assert_eq!(count_codex_sessions(&codex2), 1);

    *stop2.lock().unwrap() = true;
    let _ = handle2.join();
}
