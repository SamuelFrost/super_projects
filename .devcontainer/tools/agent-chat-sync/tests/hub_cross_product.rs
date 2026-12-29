use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

use agent_chat_sync::antigravity::AntigravityStore;
use agent_chat_sync::cross_product::{
    SessionWriteSpec, encode_claude_project_dir, write_antigravity_session, write_claude_session,
    write_codex_session, write_cursor_session,
};
use agent_chat_sync::grok::{
    GrokWriteSpec, discover_grok_sessions, grok_bucket_name, write_grok_session,
};
use agent_chat_sync::hub_db::{HubCanonicalTurn, HubDb, SyncProvenance};
use agent_chat_sync::util::set_path_times_ns;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("agent-chat-sync-hub-{prefix}-{}", Uuid::new_v4()));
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
    cmd.env("HOME", fake_home)
        .env("PATH", path_env)
        .env_remove("AGENT_CHAT_SYNC_DB")
        .env_remove("XDG_DATA_HOME")
        .env_remove("T3CODE_HOME")
        .env_remove("T3CODE_PORT")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CURSOR_CONFIG_DIR")
        .env_remove("GROK_HOME");
    cmd
}

fn count_claude_sessions(claude_dir: &Path) -> usize {
    let mut n = 0usize;
    let projects = claude_dir.join("projects");
    if let Ok(pdirs) = fs::read_dir(projects) {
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

fn count_ag_dbs(store_root: &Path) -> usize {
    fs::read_dir(store_root.join("conversations"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    e.path().is_file()
                        && e.path().extension().and_then(|ex| ex.to_str()) == Some("db")
                })
                .count()
        })
        .unwrap_or(0)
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

fn seed_native_claude(
    claude_dir: &Path,
    sid: &str,
    cwd: &str,
    title: &str,
    turns: &[(&str, &str)],
) {
    let slug = encode_claude_project_dir(cwd);
    let path = claude_dir
        .join("projects")
        .join(slug)
        .join(format!("{sid}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut lines = Vec::new();
    let mut prev: Option<String> = None;
    for (idx, (role, text)) in turns.iter().enumerate() {
        let uid = format!("{sid}-t{idx}");
        lines.push(
            json!({
                "parentUuid": prev,
                "isSidechain": false,
                "cwd": cwd,
                "sessionId": sid,
                "type": role,
                "message": { "role": role, "content": text },
                "uuid": uid,
                "timestamp": "2026-12-20T10:00:00Z",
            })
            .to_string(),
        );
        prev = Some(uid);
    }
    lines.push(
        json!({
            "type": "summary",
            "summary": title,
            "leafUuid": prev.unwrap_or_default(),
        })
        .to_string(),
    );
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    backdate(&path, 1_700_000_100);
}

fn seed_native_codex(codex_dir: &Path, sid: &str, cwd: &str, title: &str, turns: &[(&str, &str)]) {
    let dir = codex_dir
        .join("sessions")
        .join("2026")
        .join("12")
        .join("20");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-12-20T10-00-00-{sid}.jsonl"));
    let mut lines = vec![
        json!({
            "timestamp": "2026-12-20T10:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": sid,
                "session_id": sid,
                "timestamp": "2026-12-20T10:00:00Z",
                "cwd": cwd,
                "source": "cli",
            }
        })
        .to_string(),
    ];
    for (role, text) in turns {
        let block_type = if *role == "user" {
            "input_text"
        } else {
            "output_text"
        };
        lines.push(
            json!({
                "timestamp": "2026-12-20T10:01:00Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": role,
                    "content": [{ "type": block_type, "text": text }]
                }
            })
            .to_string(),
        );
    }
    fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
    backdate(&path, 1_700_000_100);
    let idx_path = codex_dir.join("session_index.jsonl");
    let mut existing = fs::read_to_string(&idx_path).unwrap_or_default();
    existing.push_str(&format!(
        "{}\n",
        json!({
            "id": sid,
            "thread_name": title,
            "updated_at": "2026-12-20T10:01:00Z",
        })
    ));
    fs::write(&idx_path, existing).unwrap();
}

fn seed_native_grok(grok_dir: &Path, sid: &str, cwd: &str, title: &str, turns: &[(&str, &str)]) {
    let canonical: Vec<HubCanonicalTurn> = turns
        .iter()
        .map(|(r, t)| HubCanonicalTurn {
            role: (*r).to_string(),
            text: (*t).to_string(),
            timestamp: "2026-12-20T10:00:00Z".to_string(),
        })
        .collect();
    let res = write_grok_session(
        grok_dir,
        &GrokWriteSpec {
            session_id: sid,
            cwd,
            title,
            created_at: "2026-12-20T10:00:00Z",
            updated_at: "2026-12-20T10:01:00Z",
            turns: &canonical,
            provenance: None,
        },
    )
    .unwrap();
    for f in ["summary.json", "updates.jsonl", "chat_history.jsonl"] {
        backdate(&res.session_dir.join(f), 1_700_000_100);
    }
}

fn seed_native_cursor_cli(
    cursor_dir: &Path,
    sid: &str,
    cwd: &str,
    title: &str,
    turns: &[(&str, &str)],
) {
    // Write a Cursor store WITHOUT provenance so it looks like a pure native Cursor CLI session.
    let canonical: Vec<HubCanonicalTurn> = turns
        .iter()
        .map(|(r, t)| HubCanonicalTurn {
            role: (*r).to_string(),
            text: (*t).to_string(),
            timestamp: "2026-12-20T10:00:00Z".to_string(),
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
    let (db_path, _) = write_cursor_session(
        cursor_dir,
        "cursor-cli",
        &SessionWriteSpec {
            session_id: sid,
            cwd,
            title,
            created_at: "2026-12-20T10:00:00Z",
            updated_at: "2026-12-20T10:01:00Z",
            turns: &canonical,
            provenance: &dummy_prov,
            source_epoch: 1_700_000_100.0,
            recent_write_window_s: 5.0,
        },
    )
    .unwrap();
    // Strip `agent_chat_sync` from meta so it is treated as a pure native Cursor CLI session!
    let con = Connection::open(&db_path).unwrap();
    let raw_hex: String = con
        .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| r.get(0))
        .unwrap();
    let decoded = agent_chat_sync::util::hex_decode(&raw_hex).unwrap();
    let mut val: Value = serde_json::from_slice(&decoded).unwrap();
    val.as_object_mut().unwrap().remove("agent_chat_sync");
    let clean_hex = agent_chat_sync::util::hex_encode(val.to_string().as_bytes());
    con.execute("UPDATE meta SET value = ?1 WHERE key = '0'", [clean_hex])
        .unwrap();
    drop(con);
    backdate(&db_path, 1_700_000_100);
}

fn seed_native_antigravity(
    store: &AntigravityStore,
    cid: &str,
    cwd: &str,
    title: &str,
    turns: &[(&str, &str)],
) {
    let canonical: Vec<HubCanonicalTurn> = turns
        .iter()
        .map(|(r, t)| HubCanonicalTurn {
            role: (*r).to_string(),
            text: (*t).to_string(),
            timestamp: "2026-12-20T10:00:00Z".to_string(),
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
    let (db_path, _) = write_antigravity_session(
        store,
        &SessionWriteSpec {
            session_id: cid,
            cwd,
            title,
            created_at: "2026-12-20T10:00:00Z",
            updated_at: "2026-12-20T10:01:00Z",
            turns: &canonical,
            provenance: &dummy_prov,
            source_epoch: 1_700_000_100.0,
            recent_write_window_s: 5.0,
        },
    )
    .unwrap();
    // Remove provenance sidecar so it is treated as a pure native Antigravity session!
    let _ = fs::remove_file(
        store
            .root
            .join("brain")
            .join(cid)
            .join(".agent-chat-sync.json"),
    );
    backdate(&db_path, 1_700_000_100);
}

#[test]
fn test_zero_t3_standalone_cross_product_sync_all_five_families_and_zero_duplicates_after_db_reset()
{
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("zero-t3-all5");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();

    let grok_dir = fake_home.join(".grok");
    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let cursor_dir = fake_home.join(".cursor");
    let ag_ide_root = fake_home.join(".gemini").join("antigravity");
    let ag_cli_root = fake_home.join(".gemini").join("antigravity-cli");
    fs::create_dir_all(ag_ide_root.join("conversations")).unwrap();
    fs::create_dir_all(ag_cli_root.join("conversations")).unwrap();

    // Seed 1 native chat in each of the 5 product families — ZERO T3 Code dir and ZERO `t3` on PATH!
    seed_native_grok(
        &grok_dir,
        "11111111-1111-4111-8111-111111111111",
        &ws_str,
        "Grok Architecture Plan",
        &[
            ("user", "Design the Option A SQLite hub."),
            (
                "assistant",
                "We use logical_conversations and store_copies.",
            ),
        ],
    );
    seed_native_claude(
        &claude_dir,
        "22222222-2222-4222-8222-222222222222",
        &ws_str,
        "Claude Refactor Session",
        &[
            ("user", "Refactor the parser for clarity."),
            ("assistant", "Split CLI parsing into focused helpers."),
        ],
    );
    seed_native_codex(
        &codex_dir,
        "33333333-3333-4333-8333-333333333333",
        &ws_str,
        "Codex Perf Audit",
        &[
            ("user", "Profile sqlite queries."),
            ("assistant", "Added WAL mode and logical_id index."),
        ],
    );
    seed_native_cursor_cli(
        &cursor_dir,
        "44444444-4444-4444-8444-444444444444",
        &ws_str,
        "Cursor UI Polish",
        &[
            ("user", "Tighten sidebar spacing."),
            ("assistant", "Updated CSS variables for compact rows."),
        ],
    );
    let ag_ide_store = AntigravityStore {
        label: "antigravity-ide".to_string(),
        root: ag_ide_root.clone(),
        app_data_dir: "antigravity".to_string(),
    };
    seed_native_antigravity(
        &ag_ide_store,
        "55555555-5555-4555-8555-555555555555",
        &ws_str,
        "Antigravity Hub Sync",
        &[
            ("user", "Sync IDE and CLI without duplicates."),
            ("assistant", "Paired UUIDv5 links prevent collisions."),
        ],
    );

    let path_env = empty_bin.to_string_lossy().into_owned();

    // Run #1: automatic all-installed cross-product sync WITHOUT T3 Code!
    let o1 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(
        o1.status.success(),
        "run1 failed: stderr={}",
        String::from_utf8_lossy(&o1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&o1.stdout).unwrap();
    assert!(
        !fake_home.join(".t3").exists(),
        "~/.t3 must NOT be created when T3 Code is absent!"
    );

    let hub_db_path = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");
    assert!(hub_db_path.is_file(), "default SQLite hub DB must exist");

    // Every single installed product family must now contain ALL 5 conversations!
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 5);
    assert_eq!(count_claude_sessions(&claude_dir), 5);
    assert_eq!(count_codex_sessions(&codex_dir), 5);
    assert_eq!(count_cursor_cli_sessions(&cursor_dir), 5);
    assert_eq!(count_ag_dbs(&ag_cli_root), 5);
    assert_eq!(count_ag_dbs(&ag_ide_root), 5);
    assert_eq!(
        rep1["cross_product_sync"]["converted"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    // Check HubDb relational rows + FTS5 index!
    {
        let hub = HubDb::open_readonly(&hub_db_path).unwrap();
        assert_eq!(hub.list_logical_conversations().unwrap().len(), 5);
        let hits = hub.search_fts("logical_conversations", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Grok Architecture Plan");
    }

    // Run #2: strict idempotency -> ZERO new conversions, ZERO forks, exact 5 chats everywhere!
    let o2 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o2.status.success());
    let rep2: Value = serde_json::from_slice(&o2.stdout).unwrap();
    assert_eq!(
        rep2["cross_product_sync"]["converted"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "Run #2 must not ping-pong or re-convert! rep2={rep2}"
    );
    assert_eq!(
        rep2["cross_product_sync"]["forked"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 5);
    assert_eq!(count_claude_sessions(&claude_dir), 5);
    assert_eq!(count_codex_sessions(&codex_dir), 5);
    assert_eq!(count_cursor_cli_sessions(&cursor_dir), 5);
    assert_eq!(count_ag_dbs(&ag_cli_root), 5);
    assert_eq!(count_ag_dbs(&ag_ide_root), 5);

    // Adversarial Hub DB Reset: delete sync.sqlite completely and sync TWICE more!
    fs::remove_file(&hub_db_path).unwrap();
    let _ = fs::remove_file(format!("{}-wal", hub_db_path.display()));
    let _ = fs::remove_file(format!("{}-shm", hub_db_path.display()));

    for run_idx in 3..=4 {
        let out = hermetic_cmd(bin, &fake_home, &path_env)
            .args(["sync", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            rep["cross_product_sync"]["converted"]
                .as_array()
                .unwrap()
                .len(),
            0,
            "Run #{run_idx} after full sync.sqlite deletion must produce ZERO duplicates! rep={rep}"
        );
        assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 5);
        assert_eq!(count_claude_sessions(&claude_dir), 5);
        assert_eq!(count_codex_sessions(&codex_dir), 5);
        assert_eq!(count_cursor_cli_sessions(&cursor_dir), 5);
        assert_eq!(count_ag_dbs(&ag_cli_root), 5);
        assert_eq!(count_ag_dbs(&ag_ide_root), 5);
    }
}

#[test]
fn test_explicit_from_to_one_way_and_two_way_and_same_family_only() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("from-to");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();
    let path_env = empty_bin.to_string_lossy().into_owned();

    let grok_dir = fake_home.join(".grok");
    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");

    seed_native_grok(
        &grok_dir,
        "aaaaaaaa-1111-4111-8111-111111111111",
        &ws_str,
        "Only In Grok",
        &[("user", "Grok question"), ("assistant", "Grok answer")],
    );
    seed_native_claude(
        &claude_dir,
        "bbbbbbbb-2222-4222-8222-222222222222",
        &ws_str,
        "Only In Claude",
        &[("user", "Claude question"), ("assistant", "Claude answer")],
    );
    seed_native_codex(
        &codex_dir,
        "cccccccc-3333-4333-8333-333333333333",
        &ws_str,
        "Only In Codex",
        &[("user", "Codex question"), ("assistant", "Codex answer")],
    );

    // 1. --same-family-only must NOT convert across products!
    let o_same = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--same-family-only", "--json"])
        .output()
        .unwrap();
    assert!(o_same.status.success());
    let rep_same: Value = serde_json::from_slice(&o_same.stdout).unwrap();
    assert!(rep_same.get("cross_product_sync").is_none());
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 1);
    assert_eq!(count_claude_sessions(&claude_dir), 1);
    assert_eq!(count_codex_sessions(&codex_dir), 1);

    // 2. Explicit --from grok --to claude defaults to one-way (Grok -> Claude ONLY, Codex untouched).
    let o1 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--from", "grok", "--to", "claude", "--json"])
        .output()
        .unwrap();
    assert!(o1.status.success());
    let rep1: Value = serde_json::from_slice(&o1.stdout).unwrap();
    assert_eq!(rep1["mode"], "one-way");
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 1);
    assert_eq!(count_claude_sessions(&claude_dir), 2);
    assert_eq!(count_codex_sessions(&codex_dir), 1);

    // 3. Explicit --from grok --to claude --mode two-way brings Claude -> Grok too, Codex still untouched!
    let o2 = hermetic_cmd(bin, &fake_home, &path_env)
        .args([
            "sync", "--from", "grok", "--to", "claude", "--mode", "two-way", "--json",
        ])
        .output()
        .unwrap();
    assert!(o2.status.success());
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 2);
    assert_eq!(count_claude_sessions(&claude_dir), 2);
    assert_eq!(count_codex_sessions(&codex_dir), 1);
}

#[test]
fn test_cross_product_in_place_update_and_continuation_fork_without_overwriting_native() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("cross-fork");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();
    let path_env = empty_bin.to_string_lossy().into_owned();

    let grok_dir = fake_home.join(".grok");
    let codex_dir = fake_home.join(".codex");
    let claude_dir = fake_home.join(".claude");
    fs::create_dir_all(&codex_dir).unwrap();
    fs::create_dir_all(&claude_dir).unwrap();

    let grok_sid = "dddddddd-4444-4444-8444-444444444444";
    seed_native_grok(
        &grok_dir,
        grok_sid,
        &ws_str,
        "Deploy Pipeline",
        &[("user", "Step 1"), ("assistant", "Done 1")],
    );

    // Sync #1: Grok (2 turns) -> Codex (2 turns) & Claude (2 turns).
    let o1 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o1.status.success());
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 1);
    assert_eq!(count_codex_sessions(&codex_dir), 1);
    assert_eq!(count_claude_sessions(&claude_dir), 1);

    // Grow original native Grok chat to 4 turns -> untouched converted Codex & Claude update IN PLACE!
    seed_native_grok(
        &grok_dir,
        grok_sid,
        &ws_str,
        "Deploy Pipeline",
        &[
            ("user", "Step 1"),
            ("assistant", "Done 1"),
            ("user", "Step 2"),
            ("assistant", "Done 2"),
        ],
    );
    let o2 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o2.status.success());
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 1);
    assert_eq!(count_codex_sessions(&codex_dir), 1);
    assert_eq!(count_claude_sessions(&claude_dir), 1);

    // Now user continues chatting INSIDE the converted Codex copy (appending Turn 5 & Turn 6)!
    let mut codex_files = Vec::new();
    fn find_jsonls(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    find_jsonls(&p, out);
                } else if p.extension().and_then(|ex| ex.to_str()) == Some("jsonl") {
                    out.push(p);
                }
            }
        }
    }
    find_jsonls(&codex_dir.join("sessions"), &mut codex_files);
    assert_eq!(codex_files.len(), 1);
    let codex_file = &codex_files[0];
    let mut existing = fs::read_to_string(codex_file).unwrap();
    existing.push_str(&format!(
        "{}\n{}\n",
        json!({
            "timestamp": "2026-12-20T12:00:00Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": "Step 3 continued in Codex" }]
            }
        }),
        json!({
            "timestamp": "2026-12-20T12:01:00Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "Codex reply 3" }]
            }
        })
    ));
    fs::write(codex_file, existing).unwrap();
    backdate(codex_file, 1_700_000_200);

    // Sync #3: MUST fork "Deploy Pipeline (codex)" cleanly without overwriting original native Grok!
    let o3 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o3.status.success());
    let rep3: Value = serde_json::from_slice(&o3.stdout).unwrap();
    assert_eq!(
        rep3["cross_product_sync"]["forked"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "Expected 1 fork when converted Codex copy was continued! rep3={rep3}"
    );

    // Original Grok session MUST remain untouched at 4 turns, while Grok ALSO gets the 6-turn (codex) fork!
    let grok_sessions = discover_grok_sessions(&grok_dir, 0.0);
    assert_eq!(grok_sessions.len(), 2);
    let orig = grok_sessions
        .iter()
        .find(|s| s.session_id == grok_sid)
        .unwrap();
    assert_eq!(orig.turns.len(), 4);
    let forked_grok = grok_sessions
        .iter()
        .find(|s| s.session_id != grok_sid)
        .unwrap();
    assert_eq!(forked_grok.turns.len(), 6);
    assert!(forked_grok.title.contains("(codex)"));

    // Codex MUST stay at exact 1 session (excluded_targets stops original Grok from duplicating back into Codex)!
    assert_eq!(count_codex_sessions(&codex_dir), 1);
    // Claude gets both the 4-turn original and the 6-turn (codex) fork!
    assert_eq!(count_claude_sessions(&claude_dir), 2);

    // Check lineage edge recorded in HubDb!
    let hub_db_path = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");
    let hub = HubDb::open_readonly(&hub_db_path).unwrap();
    let edges = hub.list_lineage_edges().unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].reason, "converted_copy_continued");

    // Sync #4 & #5: strictly idempotent -> ZERO new forks, ZERO new conversions, ZERO duplicates-of-duplicates!
    for _ in 0..2 {
        let o = hermetic_cmd(bin, &fake_home, &path_env)
            .args(["sync", "--json"])
            .output()
            .unwrap();
        assert!(o.status.success());
        let rep: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(
            rep["cross_product_sync"]["converted"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            rep["cross_product_sync"]["forked"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 2);
        assert_eq!(count_codex_sessions(&codex_dir), 1);
        assert_eq!(count_claude_sessions(&claude_dir), 2);
    }
}

#[test]
fn test_legacy_json_migration_grok_inspect_rewind_subagent_and_active_guard() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("legacy-grok-inspect");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();
    let path_env = empty_bin.to_string_lossy().into_owned();

    // 1. Seed a legacy ~/.t3/userdata/super-projects-chat-sync-state.json (without T3 server running).
    let legacy_dir = fake_home.join(".t3").join("userdata");
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_json = legacy_dir.join("super-projects-chat-sync-state.json");
    fs::write(
        &legacy_json,
        json!({
            "antigravity": {},
            "antigravity_links": { "cli-old-1": "ide-old-1" },
            "cursor": { "cur-1": { "base_turns": 2 } }
        })
        .to_string(),
    )
    .unwrap();

    // 2. Seed Grok sessions:
    //    (a) normal session with a /rewind marker (2 prompts, rewound to prompt 1, then new prompt 1)
    //    (b) hidden subagent session (must be skipped!)
    //    (c) active session listed in active_sessions.json with our live PID (must be skipped as active!)
    let grok_dir = fake_home.join(".grok");
    let bucket = grok_bucket_name(&ws_str);
    let sid_rewind = "eeeeeeee-1111-4111-8111-111111111111";
    let dir_rewind = grok_dir.join("sessions").join(&bucket).join(sid_rewind);
    fs::create_dir_all(&dir_rewind).unwrap();
    fs::write(
        dir_rewind.join("summary.json"),
        json!({
            "info": { "id": sid_rewind, "cwd": ws_str },
            "generated_title": "Rewound Grok Session",
            "created_at": { "secs_since_epoch": 1700000000, "nanos_since_epoch": 0 },
            "updated_at": { "secs_since_epoch": 1700000100, "nanos_since_epoch": 0 },
            "num_messages": 4,
        })
        .to_string(),
    )
    .unwrap();
    let updates_rewind = [
        json!({"timestamp": 1700000001, "method": "session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "Keep turn 0"}, "_meta": {"promptIndex": 0}}}}),
        json!({"timestamp": 1700000002, "method": "session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Keep answer 0"}}}}),
        json!({"timestamp": 1700000003, "method": "session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "DISCARDED REWOUND PROMPT"}, "_meta": {"promptIndex": 1}}}}),
        json!({"timestamp": 1700000004, "method": "session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "DISCARDED REWOUND ANSWER"}}}}),
        json!({"timestamp": 1700000005, "method": "_x.ai/session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "rewind_marker", "target_prompt_index": 1}}}),
        json!({"timestamp": 1700000006, "method": "session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "Final replacement prompt"}, "_meta": {"promptIndex": 1}}}}),
        json!({"timestamp": 1700000007, "method": "session/update", "params": {"sessionId": sid_rewind, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Final replacement answer"}}}}),
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    fs::write(
        dir_rewind.join("updates.jsonl"),
        format!("{updates_rewind}\n"),
    )
    .unwrap();
    for f in ["summary.json", "updates.jsonl"] {
        backdate(&dir_rewind.join(f), 1_700_000_100);
    }

    // Subagent session (MUST be ignored!)
    let sid_sub = "eeeeeeee-2222-4222-8222-222222222222";
    let dir_sub = grok_dir.join("sessions").join(&bucket).join(sid_sub);
    fs::create_dir_all(&dir_sub).unwrap();
    fs::write(
        dir_sub.join("summary.json"),
        json!({
            "info": { "id": sid_sub, "cwd": ws_str },
            "generated_title": "Internal Subagent",
            "session_kind": "subagent_worker",
            "hidden": true
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir_sub.join("updates.jsonl"),
        format!(
            "{}\n",
            json!({"method": "session/update", "params": {"sessionId": sid_sub, "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "subagent noise"}}}})
        ),
    )
    .unwrap();

    // Active session with live current PID in active_sessions.json (MUST be skipped as active!)
    let sid_active = "eeeeeeee-3333-4333-8333-333333333333";
    seed_native_grok(
        &grok_dir,
        sid_active,
        &ws_str,
        "Currently Running Grok Chat",
        &[("user", "In progress"), ("assistant", "Streaming...")],
    );
    fs::write(
        grok_dir.join("active_sessions.json"),
        json!([{ "session_id": sid_active, "pid": std::process::id() }]).to_string(),
    )
    .unwrap();

    let claude_dir = fake_home.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();

    // Run sync -> should migrate legacy JSON, convert ONLY sid_rewind (NOT sid_sub, NOT sid_active)!
    let o = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o.status.success());
    let rep: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(rep["migrated_legacy_state_json"], true);
    assert!(
        legacy_json.is_file(),
        "legacy JSON backup should stay intact"
    );
    assert_eq!(
        rep["cross_product_sync"]["converted"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(rep["cross_product_sync"]["skipped_active"], 1);
    assert_eq!(count_claude_sessions(&claude_dir), 1);

    // Check migrated sections inside sync.sqlite!
    let hub_db_path = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");
    let hub = HubDb::open_readonly(&hub_db_path).unwrap();
    let sections = hub.load_legacy_sections().unwrap();
    assert_eq!(sections["antigravity_links"]["cli-old-1"], "ide-old-1");

    // Verify rewound turns were excluded from the converted Claude session AND from `show grok:<id>`!
    let o_show = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["show", &format!("grok:{sid_rewind}")])
        .output()
        .unwrap();
    assert!(o_show.status.success());
    let md = String::from_utf8_lossy(&o_show.stdout);
    assert!(md.contains("Keep turn 0"));
    assert!(md.contains("Final replacement answer"));
    assert!(!md.contains("DISCARDED REWOUND"));

    // Verify `list --source grok --json` and `search --source grok`!
    let o_list = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["list", "--source", "grok", "--json"])
        .output()
        .unwrap();
    assert!(o_list.status.success());
    let listed: Vec<Value> = serde_json::from_slice(&o_list.stdout).unwrap();
    // Subagent excluded; rewound + active listed = 2!
    assert_eq!(listed.len(), 2);

    let o_search = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["search", "--source", "grok", "replacement", "--json"])
        .output()
        .unwrap();
    assert!(o_search.status.success());
    let hits: Vec<Value> = serde_json::from_slice(&o_search.stdout).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["id"], sid_rewind);
}

#[test]
fn test_concurrent_cross_product_sync_race_zero_duplicates() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("race-cross");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();
    let path_env = empty_bin.to_string_lossy().into_owned();

    let grok_dir = fake_home.join(".grok");
    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");

    seed_native_grok(
        &grok_dir,
        "f1111111-1111-4111-8111-111111111111",
        &ws_str,
        "Concurrent Grok",
        &[("user", "Race test A"), ("assistant", "Reply A")],
    );
    seed_native_claude(
        &claude_dir,
        "f2222222-2222-4222-8222-222222222222",
        &ws_str,
        "Concurrent Claude",
        &[("user", "Race test B"), ("assistant", "Reply B")],
    );
    seed_native_codex(
        &codex_dir,
        "f3333333-3333-4333-8333-333333333333",
        &ws_str,
        "Concurrent Codex",
        &[("user", "Race test C"), ("assistant", "Reply C")],
    );

    let c1 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let c2 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let o1 = c1.wait_with_output().unwrap();
    let o2 = c2.wait_with_output().unwrap();
    assert!(
        o1.status.success(),
        "c1 stderr={}",
        String::from_utf8_lossy(&o1.stderr)
    );
    assert!(
        o2.status.success(),
        "c2 stderr={}",
        String::from_utf8_lossy(&o2.stderr)
    );

    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 3);
    assert_eq!(count_claude_sessions(&claude_dir), 3);
    assert_eq!(count_codex_sessions(&codex_dir), 3);

    // Every session ID in Grok must be unique!
    let ids: HashSet<String> = discover_grok_sessions(&grok_dir, 0.0)
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(ids.len(), 3);
}

#[test]
fn test_hub_t3_single_thread_dedupe_decision_logic() {
    let tmp = TempDir::new("t3-dedup");
    let db_path = tmp.path().join("sync.sqlite");
    let hub = HubDb::open(&db_path).unwrap();

    // Logical conversation L1 originated in Antigravity (native) and was converted to Claude & Codex.
    let lid1 = "logical-ag-origin-1";
    hub.upsert_logical_conversation(&agent_chat_sync::hub_db::LogicalConversationRow {
        logical_id: lid1.to_string(),
        origin_family: "antigravity".to_string(),
        origin_store_id: "antigravity-cli".to_string(),
        origin_native_id: "ag-orig-1".to_string(),
        canonical_title: "AG Chat".to_string(),
        title_authority: "explicit".to_string(),
        workspace_path: "/workspaces".to_string(),
        handoff_origin_thread_id: None,
        created_at: "2026-12-20T10:00:00Z".to_string(),
        updated_at: "2026-12-20T10:00:00Z".to_string(),
        canonical_turns_sha256: "abc".to_string(),
        canonical_turn_count: 2,
    })
    .unwrap();
    hub.upsert_store_copy(&agent_chat_sync::hub_db::StoreCopyRow {
        copy_id: "antigravity-cli:ag-orig-1".to_string(),
        logical_id: lid1.to_string(),
        store_id: "antigravity-cli".to_string(),
        provider_family: "antigravity".to_string(),
        native_id: "ag-orig-1".to_string(),
        sync_kind: "native".to_string(),
        base_units: 2,
        base_sha256: "h1".to_string(),
        base_canonical_sha256: "abc".to_string(),
        last_units: 2,
        last_sha256: "h1".to_string(),
        mtime_ns: 0,
        file_size: 0,
        wal_mtime_ns: 0,
        wal_size: 0,
        sqlite_change_counter: 0,
        is_active: false,
        is_run_backed: false,
        is_current_native: true,
        is_archived: false,
        metadata_json: "{}".to_string(),
    })
    .unwrap();
    hub.upsert_store_copy(&agent_chat_sync::hub_db::StoreCopyRow {
        copy_id: "claude:conv-claude-1".to_string(),
        logical_id: lid1.to_string(),
        store_id: "claude".to_string(),
        provider_family: "claude".to_string(),
        native_id: "conv-claude-1".to_string(),
        sync_kind: "converted".to_string(),
        base_units: 2,
        base_sha256: "h2".to_string(),
        base_canonical_sha256: "abc".to_string(),
        last_units: 2,
        last_sha256: "h2".to_string(),
        mtime_ns: 0,
        file_size: 0,
        wal_mtime_ns: 0,
        wal_size: 0,
        sqlite_change_counter: 0,
        is_active: false,
        is_run_backed: false,
        is_current_native: true,
        is_archived: false,
        metadata_json: "{}".to_string(),
    })
    .unwrap();

    // Native Antigravity copy MUST be allowed for T3 import; converted Claude copy MUST be skipped!
    assert!(!hub.should_skip_t3_import_for_copy("antigravity-cli", "ag-orig-1"));
    assert!(hub.should_skip_t3_import_for_copy("claude", "conv-claude-1"));

    // Logical conversation L2 originated in Grok (no native T3 importer), converted to Claude + Codex.
    let lid2 = "logical-grok-origin-2";
    hub.upsert_logical_conversation(&agent_chat_sync::hub_db::LogicalConversationRow {
        logical_id: lid2.to_string(),
        origin_family: "grok".to_string(),
        origin_store_id: "grok".to_string(),
        origin_native_id: "grok-orig-2".to_string(),
        canonical_title: "Grok Chat".to_string(),
        title_authority: "explicit".to_string(),
        workspace_path: "/workspaces".to_string(),
        handoff_origin_thread_id: None,
        created_at: "2026-12-20T10:00:00Z".to_string(),
        updated_at: "2026-12-20T10:00:00Z".to_string(),
        canonical_turns_sha256: "def".to_string(),
        canonical_turn_count: 2,
    })
    .unwrap();
    for (st, fam, nid) in [
        ("grok", "grok", "grok-orig-2"),
        ("claude", "claude", "conv-claude-2"),
        ("codex", "codex", "conv-codex-2"),
    ] {
        hub.upsert_store_copy(&agent_chat_sync::hub_db::StoreCopyRow {
            copy_id: format!("{st}:{nid}"),
            logical_id: lid2.to_string(),
            store_id: st.to_string(),
            provider_family: fam.to_string(),
            native_id: nid.to_string(),
            sync_kind: if st == "grok" { "native" } else { "converted" }.to_string(),
            base_units: 2,
            base_sha256: "hx".to_string(),
            base_canonical_sha256: "def".to_string(),
            last_units: 2,
            last_sha256: "hx".to_string(),
            mtime_ns: 0,
            file_size: 0,
            wal_mtime_ns: 0,
            wal_size: 0,
            sqlite_change_counter: 0,
            is_active: false,
            is_run_backed: false,
            is_current_native: true,
            is_archived: false,
            metadata_json: "{}".to_string(),
        })
        .unwrap();
    }
    // Before T3 import claims one, Claude copy is eligible (Grok is not natively imported by T3).
    assert!(!hub.should_skip_t3_import_for_copy("claude", "conv-claude-2"));
    // Once Claude copy is recorded as T3's dedup owner, Codex copy is skipped -> exact 1 T3 thread!
    hub.record_t3_dedup(&agent_chat_sync::hub_db::T3DedupDecision {
        logical_id: lid2.to_string(),
        preferred_store_id: "claude".to_string(),
        preferred_native_id: "conv-claude-2".to_string(),
        t3_thread_id: "import:claude:conv-claude-2".to_string(),
        updated_at: "2026-12-20T10:05:00Z".to_string(),
    })
    .unwrap();
    assert!(!hub.should_skip_t3_import_for_copy("claude", "conv-claude-2"));
    assert!(hub.should_skip_t3_import_for_copy("codex", "conv-codex-2"));
}

#[test]
fn test_write_claude_and_codex_roundtrip_and_state_5_sqlite_upsert() {
    let tmp = TempDir::new("codex-state5");
    let claude_dir = tmp.path().join("claude");
    let codex_dir = tmp.path().join("codex");
    fs::create_dir_all(&codex_dir).unwrap();

    // Create a minimal Codex state_5.sqlite matching real Codex schema to verify safe upsert!
    let state5 = codex_dir.join("state_5.sqlite");
    let con = Connection::open(&state5).unwrap();
    con.execute_batch(
        "CREATE TABLE threads (
           id TEXT PRIMARY KEY,
           rollout_path TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL,
           source TEXT NOT NULL,
           model_provider TEXT NOT NULL,
           cwd TEXT NOT NULL,
           title TEXT NOT NULL,
           sandbox_policy TEXT NOT NULL,
           approval_mode TEXT NOT NULL,
           tokens_used INTEGER NOT NULL DEFAULT 0,
           has_user_event INTEGER NOT NULL DEFAULT 0,
           archived INTEGER NOT NULL DEFAULT 0,
           cli_version TEXT NOT NULL DEFAULT '',
           first_user_message TEXT NOT NULL DEFAULT ''
         );",
    )
    .unwrap();
    drop(con);

    let turns = vec![
        HubCanonicalTurn {
            role: "user".to_string(),
            text: "Hello Codex & Claude!".to_string(),
            timestamp: "2026-12-21T08:00:00Z".to_string(),
        },
        HubCanonicalTurn {
            role: "assistant".to_string(),
            text: "Ready to help!".to_string(),
            timestamp: "2026-12-21T08:00:05Z".to_string(),
        },
    ];
    let prov = SyncProvenance {
        logical_id: "log-1".to_string(),
        origin_family: "grok".to_string(),
        origin_store_id: "grok".to_string(),
        origin_native_id: "g-1".to_string(),
        base_canonical_sha256: "sha".to_string(),
        source_store_id: "grok".to_string(),
    };
    let (codex_path, _) = write_codex_session(
        &codex_dir,
        &SessionWriteSpec {
            session_id: "99999999-9999-4999-8999-999999999999",
            cwd: "/workspaces/super_projects",
            title: "Test Codex Thread",
            created_at: "2026-12-21T08:00:00Z",
            updated_at: "2026-12-21T08:00:05Z",
            turns: &turns,
            provenance: &prov,
            source_epoch: 1_700_000_100.0,
            recent_write_window_s: 5.0,
        },
    )
    .unwrap();
    assert!(codex_path.is_file());

    let con = Connection::open(&state5).unwrap();
    let title: String = con
        .query_row(
            "SELECT title FROM threads WHERE id = '99999999-9999-4999-8999-999999999999'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(title, "Test Codex Thread");

    let (claude_path, _) = write_claude_session(
        &claude_dir,
        &SessionWriteSpec {
            session_id: "88888888-8888-4888-8888-888888888888",
            cwd: "/workspaces/super_projects",
            title: "Test Claude Thread",
            created_at: "2026-12-21T08:00:00Z",
            updated_at: "2026-12-21T08:00:05Z",
            turns: &turns,
            provenance: &prov,
            source_epoch: 1_700_000_100.0,
            recent_write_window_s: 5.0,
        },
    )
    .unwrap();
    assert!(claude_path.is_file());
    assert!(
        claude_path
            .to_string_lossy()
            .contains("-workspaces-super-projects")
    );
}

#[test]
fn test_t3_native_only_thread_can_sync_outward_to_grok_and_claude_without_running_server() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("from-t3-out");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();
    let path_env = empty_bin.to_string_lossy().into_owned();

    // Build a read-only statev2.sqlite with a T3-only thread (no `t3` binary on PATH!).
    let userdata = fake_home.join(".t3").join("userdata");
    fs::create_dir_all(&userdata).unwrap();
    let t3_db = userdata.join("statev2.sqlite");
    let con = Connection::open(&t3_db).unwrap();
    con.execute_batch(
        "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, workspace_root TEXT, title TEXT, deleted_at TEXT, updated_at TEXT);
         CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, updated_at TEXT, deleted_at TEXT, archived_at TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, payload_json TEXT, created_at TEXT);
         CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);
         CREATE TABLE orchestration_v2_projection_provider_threads (thread_id TEXT, provider_thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_provider_turns (thread_id TEXT, provider_turn_id TEXT);",
    )
    .unwrap();
    con.execute(
        "INSERT INTO projection_projects VALUES ('proj-1', ?1, 'WS', NULL, '2026-12-20T10:00:00Z')",
        [&ws_str],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t3-only-thread-1', 'proj-1', 'T3 Exclusive Architecture', 'claudeAgent', '2026-12-20T10:05:00Z', NULL, NULL, '{}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_messages VALUES ('m1', 't3-only-thread-1', 'user', '{\"text\":\"Explain the sync hub.\"}', '2026-12-20T10:01:00Z')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_messages VALUES ('m2', 't3-only-thread-1', 'assistant', '{\"text\":\"SQLite WAL hub tracks logical conversations and store copies.\"}', '2026-12-20T10:02:00Z')",
        [],
    )
    .unwrap();
    drop(con);

    let grok_dir = fake_home.join(".grok");
    let claude_dir = fake_home.join(".claude");
    fs::create_dir_all(&grok_dir).unwrap();
    fs::create_dir_all(&claude_dir).unwrap();

    // Sync explicitly `--from t3 --to grok,claude` even when `t3` server is stopped and `t3` CLI is absent!
    let o1 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--from", "t3", "--to", "grok,claude", "--json"])
        .output()
        .unwrap();
    assert!(
        o1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&o1.stderr)
    );
    let grok_sess = discover_grok_sessions(&grok_dir, 0.0);
    assert_eq!(grok_sess.len(), 1);
    assert_eq!(grok_sess[0].title, "T3 Exclusive Architecture");
    assert_eq!(grok_sess[0].turns.len(), 2);
    assert_eq!(count_claude_sessions(&claude_dir), 1);

    // Second run is strictly idempotent (0 writes, exact 1 chat per store).
    let o2 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--from", "t3", "--to", "grok,claude", "--json"])
        .output()
        .unwrap();
    assert!(o2.status.success());
    let rep2: Value = serde_json::from_slice(&o2.stdout).unwrap();
    assert_eq!(
        rep2["cross_product_sync"]["converted"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 1);
    assert_eq!(count_claude_sessions(&claude_dir), 1);
}

#[test]
fn test_aborted_antigravity_handoff_skipped_and_multi_session_t3_thread_unified_no_duplicates() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("unified-t3-aborted-handoff");
    let fake_home = tmp.path().join("home");
    let empty_bin = tmp.path().join("empty_bin");
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&fake_home).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let ws_str = ws.to_string_lossy().into_owned();
    let path_env = empty_bin.to_string_lossy().into_owned();

    let userdata = fake_home.join(".t3").join("userdata");
    let ag_cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ag_ide_root = fake_home.join(".gemini").join("antigravity");
    let claude_dir = fake_home.join(".claude");
    let codex_dir = fake_home.join(".codex");
    let grok_dir = fake_home.join(".grok");
    let cursor_dir = fake_home.join(".cursor");
    for d in [
        &userdata,
        &ag_cli_root,
        &ag_ide_root,
        &claude_dir,
        &codex_dir,
        &grok_dir,
        &cursor_dir,
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let ag_cli_store = AntigravityStore {
        label: "antigravity-cli".to_string(),
        root: ag_cli_root.clone(),
        app_data_dir: "antigravity-cli".to_string(),
    };
    let ag_ide_store = AntigravityStore {
        label: "antigravity-ide".to_string(),
        root: ag_ide_root.clone(),
        app_data_dir: "antigravity".to_string(),
    };

    // Multi-session T3 thread `t-pstack` (`pstack and t3`, 4 full turns):
    // - Superseded pre-handoff Antigravity pair (`0a86...` CLI / `9298...` IDE, 2 turns)
    // - Current post-handoff Antigravity pair (`9f69...` CLI / `62da...` IDE, 2 turns, step-0 handoff marker)
    // - Aborted 2-step rolled-back handoff stub (`d23e...`, 1 user step with handoff marker, 0 planner responses)
    // - Legitimate separate IDE fork (`8d41...` CLI / `6493...` IDE, in `antigravity_forked_cli_cids`, own T3 thread `t-pstack-fork`)
    let old_cli = "0a86ab95-c94a-53fc-976c-d1ab51fedb5a";
    let old_ide = "92985be6-c6c1-444e-850c-2daa2d361f35";
    let cur_cli = "9f699364-9c3a-48a7-9c5a-0b62d4cdc8a7";
    let cur_ide = "62dad856-e59d-5a9d-b303-473d17aac161";
    let aborted_ide = "d23e1537-2559-544b-a933-ed33fd35ccf4";
    let fork_cli = "8d41b32c-4f00-5286-867a-83ba83d76d01";
    let fork_ide = "64938d07-7829-5182-a52b-0fc695c53944";

    let dummy_prov = SyncProvenance {
        logical_id: String::new(),
        origin_family: String::new(),
        origin_store_id: String::new(),
        origin_native_id: String::new(),
        base_canonical_sha256: String::new(),
        source_store_id: String::new(),
    };
    let make_native_ag =
        |store: &AntigravityStore, cid: &str, title: &str, turns: &[(&str, &str)]| {
            let canonical: Vec<HubCanonicalTurn> = turns
                .iter()
                .map(|(r, t)| HubCanonicalTurn {
                    role: (*r).to_string(),
                    text: (*t).to_string(),
                    timestamp: "2026-12-28T10:00:00Z".to_string(),
                })
                .collect();
            let (db_p, _) = write_antigravity_session(
                store,
                &SessionWriteSpec {
                    session_id: cid,
                    cwd: &ws_str,
                    title,
                    created_at: "2026-12-28T10:00:00Z",
                    updated_at: "2026-12-28T10:05:00Z",
                    turns: &canonical,
                    provenance: &dummy_prov,
                    source_epoch: 1_700_000_100.0,
                    recent_write_window_s: 0.0,
                },
            )
            .unwrap();
            // Remove sidecar provenance so these act as genuine native Antigravity sessions.
            let _ = fs::remove_file(
                store
                    .root
                    .join("brain")
                    .join(cid)
                    .join(".agent-chat-sync.json"),
            );
            backdate(&db_p, 1_700_000_100);
        };

    let copy_native_ag_to_ide = |cli_cid: &str, ide_cid: &str, title: &str| {
        let src_db = ag_cli_root
            .join("conversations")
            .join(format!("{cli_cid}.db"));
        let dst_dir = ag_ide_root.join("conversations");
        fs::create_dir_all(&dst_dir).unwrap();
        let dst_db = dst_dir.join(format!("{ide_cid}.db"));
        fs::copy(&src_db, &dst_db).unwrap();
        backdate(&dst_db, 1_700_000_100);
        let src_sum = ag_cli_root.join("conversation_summaries.db");
        let dst_sum = ag_ide_root.join("conversation_summaries.db");
        if !dst_sum.exists() {
            fs::copy(&src_sum, &dst_sum).unwrap();
            let dcon = Connection::open(&dst_sum).unwrap();
            dcon.execute("DELETE FROM conversation_summaries", [])
                .unwrap();
        }
        let scon = Connection::open(&src_sum).unwrap();
        let (preview, step_count, lmt, ws_uris, raw_sum): (String, i64, String, String, Vec<u8>) =
            scon.query_row(
                "SELECT preview, step_count, last_modified_time, workspace_uris, raw_summary \
                 FROM conversation_summaries WHERE conversation_id = ?1",
                [cli_cid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        let dcon = Connection::open(&dst_sum).unwrap();
        dcon.execute(
            "INSERT OR REPLACE INTO conversation_summaries \
             (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, status, source, project_id, last_user_input_time, last_user_input_step_index, app_data_dir, raw_summary) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'IDLE', 'IDE', '', ?5, 0, 'antigravity', ?7)",
            rusqlite::params![ide_cid, title, preview, step_count, lmt, ws_uris, raw_sum],
        )
        .unwrap();
    };

    make_native_ag(
        &ag_cli_store,
        old_cli,
        "pstack and t3",
        &[
            ("user", "Part 1 before handoff"),
            ("assistant", "Part 1 reply"),
        ],
    );
    copy_native_ag_to_ide(old_cli, old_ide, "pstack and t3");
    make_native_ag(
        &ag_cli_store,
        cur_cli,
        "pstack and t3",
        &[
            (
                "user",
                "Provider context handoff. Thread: t-pstack. Part 2 after handoff",
            ),
            ("assistant", "Part 2 reply"),
        ],
    );
    copy_native_ag_to_ide(cur_cli, cur_ide, "pstack and t3");
    // Aborted handoff stub: user prompt with handoff marker and ZERO planner response steps!
    make_native_ag(
        &ag_ide_store,
        aborted_ide,
        "Configure T3 Code interaction mode",
        &[(
            "user",
            "Provider context handoff. Thread: t-pstack. Rolled back attempt",
        )],
    );
    // Legitimate separate IDE fork (has handoff marker + planner response + own T3 thread):
    make_native_ag(
        &ag_cli_store,
        fork_cli,
        "pstack and t3 (antigravity-ide)",
        &[
            (
                "user",
                "Provider context handoff. Thread: t-pstack. Forked IDE turn",
            ),
            ("assistant", "Forked IDE reply"),
        ],
    );
    copy_native_ag_to_ide(fork_cli, fork_ide, "pstack and t3 (antigravity-ide)");

    // Seed T3 statev2.sqlite with BOTH threads (`t-pstack` owning `cur_cli` + historical `old_cli`,
    // and `t-pstack-fork` owning `fork_cli`).
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, workspace_root TEXT, title TEXT, deleted_at TEXT, updated_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, deleted_at TEXT, archived_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, payload_json TEXT, created_at TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (thread_id TEXT, provider_thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (thread_id TEXT, provider_turn_id TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', ?1, 'ws', NULL, '2026-12-28T00:00:00Z')",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack', 'p1', 'pstack and t3', 'acpRegistry', 'pt-cur', '2026-12-29T12:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('t-pstack', 'pt-cur', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": cur_cli}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_turns VALUES ('t-pstack', ?1)",
            [format!("provider-turn:provider:acpRegistry:native-turn:provider-instance:acpRegistry_antigravity_cli_acp:{old_cli}:turn:1")],
        )
        .unwrap();
        for (mid, role, txt, ts) in [
            (
                "m1",
                "user",
                "Part 1 before handoff",
                "2026-12-28T10:00:00Z",
            ),
            ("m2", "assistant", "Part 1 reply", "2026-12-28T10:01:00Z"),
            ("m3", "user", "Part 2 after handoff", "2026-12-29T10:00:00Z"),
            ("m4", "assistant", "Part 2 reply", "2026-12-29T10:01:00Z"),
        ] {
            con.execute(
                "INSERT INTO orchestration_v2_projection_messages VALUES (?1, 't-pstack', ?2, ?3, ?4)",
                rusqlite::params![mid, role, json!({"text": txt}).to_string(), ts],
            )
            .unwrap();
        }
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack-fork', 'p1', 'pstack and t3 (antigravity-ide)', 'acpRegistry', 'pt-fork', '2026-12-29T09:34:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('t-pstack-fork', 'pt-fork', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": fork_cli}}).to_string()],
        )
        .unwrap();
        for (mid, role, txt, ts) in [
            ("fm1", "user", "Forked IDE turn", "2026-12-29T09:00:00Z"),
            (
                "fm2",
                "assistant",
                "Forked IDE reply",
                "2026-12-29T09:01:00Z",
            ),
        ] {
            con.execute(
                "INSERT INTO orchestration_v2_projection_messages VALUES (?1, 't-pstack-fork', ?2, ?3, ?4)",
                rusqlite::params![mid, role, json!({"text": txt}).to_string(), ts],
            )
            .unwrap();
        }
    }

    // Seed legacy JSON links (`ide_cid -> cli_cid`) & forked CLI metadata like real meta-dev.
    fs::write(
        userdata.join("super-projects-chat-sync-state.json"),
        json!({
            "antigravity_links": {
                old_ide: old_cli,
                cur_ide: cur_cli,
                fork_ide: fork_cli,
            },
            "antigravity_forked_cli_cids": {
                fork_cli: {
                    "origin_cid": cur_ide,
                    "origin_cli_cid": cur_cli,
                    "recovered_fused": true,
                    "title": "pstack and t3 (antigravity-ide)",
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // Sync #1: cross-product across all installed stores!
    let o1 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(
        o1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&o1.stderr)
    );

    // Every non-Antigravity target store MUST have EXACTLY 2 conversations:
    // 1 unified `pstack and t3` (4 full turns from `t-pstack`, NOT 2!) and 1 `pstack and t3 (antigravity-ide)`,
    // and ZERO aborted `Configure T3 Code interaction mode` stubs!
    let grok_sessions = discover_grok_sessions(&grok_dir, 0.0);
    assert_eq!(
        grok_sessions.len(),
        2,
        "Expected exact 2 Grok sessions (unified pstack + fork, 0 aborted): {:?}",
        grok_sessions
            .iter()
            .map(|s| (&s.title, s.turns.len()))
            .collect::<Vec<_>>()
    );
    let pstack_grok = grok_sessions
        .iter()
        .find(|s| s.title == "pstack and t3")
        .expect("missing unified pstack and t3");
    assert_eq!(pstack_grok.turns.len(), 4);
    assert!(
        grok_sessions
            .iter()
            .any(|s| s.title == "pstack and t3 (antigravity-ide)")
    );
    assert!(
        !grok_sessions
            .iter()
            .any(|s| s.title.contains("Configure T3 Code"))
    );
    assert_eq!(count_claude_sessions(&claude_dir), 2);
    assert_eq!(count_codex_sessions(&codex_dir), 2);
    assert_eq!(count_cursor_cli_sessions(&cursor_dir), 2);

    // Verify Sync #2 and full sync.sqlite reset + Sync #3 keep EXACTLY 2 conversations per store!
    let o2 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o2.status.success());
    let rep2: Value = serde_json::from_slice(&o2.stdout).unwrap();
    assert_eq!(
        rep2["cross_product_sync"]["converted"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let hub_db = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");
    let _ = fs::remove_file(&hub_db);
    let _ = fs::remove_file(format!("{}-wal", hub_db.display()));
    let _ = fs::remove_file(format!("{}-shm", hub_db.display()));
    let o3 = hermetic_cmd(bin, &fake_home, &path_env)
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert!(o3.status.success());
    assert_eq!(discover_grok_sessions(&grok_dir, 0.0).len(), 2);
    assert_eq!(count_claude_sessions(&claude_dir), 2);
    assert_eq!(count_codex_sessions(&codex_dir), 2);
    assert_eq!(count_cursor_cli_sessions(&cursor_dir), 2);
}
