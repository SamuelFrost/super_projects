use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use uuid::Uuid;

use agent_chat_sync::antigravity::{
    AntigravityStore, AntigravitySyncOptions, inspect_antigravity_db_uncached,
    sync_antigravity_stores,
};
use agent_chat_sync::cursor::{
    CursorSyncOptions, cursor_cwd_md5, decode_cursor_store_db, sync_cursor_stores,
};
use agent_chat_sync::protobuf::{
    PbField, RawSummaryPatch, decode_fields, decode_varint, derive_cli_cid, derive_ide_cid,
    encode_fields, encode_varint, extract_step_cascade_id, extract_step_timestamp_secs,
    rewrite_raw_summary_patch,
};
use agent_chat_sync::t3_db::read_t3_provider_thread_info;
use agent_chat_sync::util::{hex_encode, set_path_times_ns};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("agent-chat-sync-edge-{prefix}-{}", Uuid::new_v4()));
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

fn list_ag_db_stems(store_root: &Path) -> Vec<String> {
    let conv_dir = store_root.join("conversations");
    let Ok(entries) = fs::read_dir(conv_dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("db"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    out.sort();
    out
}

fn read_all_ag_step_payloads(store_root: &Path) -> Vec<Vec<Vec<u8>>> {
    let mut all = Vec::new();
    for cid in list_ag_db_stems(store_root) {
        let con =
            Connection::open(store_root.join("conversations").join(format!("{cid}.db"))).unwrap();
        let mut stmt = con
            .prepare("SELECT step_payload FROM steps ORDER BY idx ASC")
            .unwrap();
        let payloads: Vec<Vec<u8>> = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))
            .unwrap()
            .flatten()
            .collect();
        all.push(payloads);
    }
    all.sort();
    all
}

fn create_ag_db(
    store_root: &Path,
    cid: &str,
    steps: &[(i64, i64, &[u8])],
    source: i64,
    project_id: &str,
    workspace_uri: Option<&str>,
    mtime: i64,
) -> PathBuf {
    let conv_dir = store_root.join("conversations");
    fs::create_dir_all(&conv_dir).unwrap();
    let db_path = conv_dir.join(format!("{cid}.db"));
    let con = Connection::open(&db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE trajectory_meta (trajectory_id TEXT, cascade_id TEXT, trajectory_type INTEGER, source INTEGER, PRIMARY KEY (trajectory_id));
         CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL DEFAULT 0, status INTEGER NOT NULL DEFAULT 0, step_payload BLOB);
         CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB);",
    )
    .unwrap();
    con.execute(
        "INSERT INTO trajectory_meta VALUES (?1, ?2, 1, ?3)",
        rusqlite::params![format!("traj-{cid}"), cid, source],
    )
    .unwrap();
    for (idx, (step_type, status, payload)) in steps.iter().enumerate() {
        con.execute(
            "INSERT INTO steps VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![idx as i64, step_type, status, payload],
        )
        .unwrap();
    }
    let mut meta_fields = vec![
        PbField {
            field_num: 6,
            wire_type: 2,
            raw: cid.as_bytes().to_vec(),
        },
        PbField {
            field_num: 18,
            wire_type: 2,
            raw: project_id.as_bytes().to_vec(),
        },
    ];
    if let Some(ws) = workspace_uri {
        let nested = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: ws.as_bytes().to_vec(),
        }]);
        meta_fields.push(PbField {
            field_num: 9,
            wire_type: 2,
            raw: nested,
        });
    }
    let meta_blob = encode_fields(&meta_fields);
    con.execute(
        "INSERT INTO trajectory_metadata_blob VALUES ('main', ?1)",
        [&meta_blob],
    )
    .unwrap();
    drop(con);
    backdate(&db_path, mtime);
    db_path
}

fn append_ag_step(
    store_root: &Path,
    cid: &str,
    idx: i64,
    step_type: i64,
    payload: &[u8],
    mtime: i64,
) {
    let db_path = store_root.join("conversations").join(format!("{cid}.db"));
    let con = Connection::open(&db_path).unwrap();
    con.execute(
        "INSERT INTO steps VALUES (?1, ?2, 3, ?3)",
        rusqlite::params![idx, step_type, payload],
    )
    .unwrap();
    drop(con);
    backdate(&db_path, mtime);
}

#[allow(clippy::too_many_arguments)]
fn upsert_ag_summary(
    store_root: &Path,
    app_data_dir: &str,
    cid: &str,
    title: &str,
    step_count: i64,
    workspace_uris: &str,
    project_id: &str,
    source: &str,
    status: &str,
    not_fully_idle: i64,
    last_modified: &str,
) {
    fs::create_dir_all(store_root).unwrap();
    let db_path = store_root.join("conversation_summaries.db");
    let con = Connection::open(&db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            app_data_dir TEXT,
            title TEXT,
            step_count INTEGER,
            workspace_uris TEXT,
            project_id TEXT,
            source TEXT,
            status TEXT,
            not_fully_idle INTEGER,
            last_modified_time TEXT,
            preview TEXT,
            raw_summary BLOB
        );",
    )
    .unwrap();
    let raw_meta = encode_fields(&[
        PbField {
            field_num: 6,
            wire_type: 2,
            raw: cid.as_bytes().to_vec(),
        },
        PbField {
            field_num: 18,
            wire_type: 2,
            raw: project_id.as_bytes().to_vec(),
        },
    ]);
    let mut raw_fields = vec![
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: title.as_bytes().to_vec(),
        },
        PbField {
            field_num: 2,
            wire_type: 0,
            raw: {
                let mut v = Vec::new();
                encode_varint(step_count.max(0) as u64, &mut v);
                v
            },
        },
        PbField {
            field_num: 4,
            wire_type: 2,
            raw: format!("traj-{cid}").into_bytes(),
        },
        PbField {
            field_num: 15,
            wire_type: 2,
            raw: encode_fields(&[PbField {
                field_num: 1,
                wire_type: 2,
                raw: title.as_bytes().to_vec(),
            }]),
        },
        PbField {
            field_num: 17,
            wire_type: 2,
            raw: raw_meta,
        },
    ];
    if !source.is_empty() {
        raw_fields.push(PbField {
            field_num: 20,
            wire_type: 0,
            raw: vec![1],
        });
    }
    let raw_summary = encode_fields(&raw_fields);
    con.execute(
        "INSERT OR REPLACE INTO conversation_summaries VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, '', ?11)",
        rusqlite::params![
            cid,
            app_data_dir,
            title,
            step_count,
            workspace_uris,
            project_id,
            source,
            status,
            not_fully_idle,
            last_modified,
            raw_summary
        ],
    )
    .unwrap();
}

fn create_cursor_db(
    db_path: &Path,
    agent_id: &str,
    name: &str,
    user_msgs: &[&str],
    is_subagent: bool,
    mtime: i64,
) {
    fs::create_dir_all(db_path.parent().unwrap()).unwrap();
    let con = Connection::open(db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE IF NOT EXISTS blobs (id TEXT PRIMARY KEY, data BLOB);",
    )
    .unwrap();
    con.execute("DELETE FROM blobs", []).unwrap();

    let mut turn_bids = Vec::new();
    for msg in user_msgs {
        let um_blob = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: msg.as_bytes().to_vec(),
        }]);
        let um_hash = Sha256::digest(&um_blob).to_vec();
        con.execute(
            "INSERT OR REPLACE INTO blobs VALUES (?1, ?2)",
            rusqlite::params![hex_encode(&um_hash), um_blob],
        )
        .unwrap();
        let at_blob = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: um_hash,
        }]);
        let turn_blob = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: at_blob,
        }]);
        let turn_hash = Sha256::digest(&turn_blob).to_vec();
        con.execute(
            "INSERT OR REPLACE INTO blobs VALUES (?1, ?2)",
            rusqlite::params![hex_encode(&turn_hash), turn_blob],
        )
        .unwrap();
        turn_bids.push(turn_hash);
    }
    let root_fields: Vec<PbField> = turn_bids
        .into_iter()
        .map(|raw| PbField {
            field_num: 8,
            wire_type: 2,
            raw,
        })
        .collect();
    let root_blob = encode_fields(&root_fields);
    let root_hex = hex_encode(&Sha256::digest(&root_blob));
    con.execute(
        "INSERT OR REPLACE INTO blobs VALUES (?1, ?2)",
        rusqlite::params![root_hex, root_blob],
    )
    .unwrap();

    let mut meta = json!({
        "agentId": agent_id,
        "name": name,
        "latestRootBlobId": root_hex,
        "createdAt": 1_700_000_000_000_i64,
    });
    if is_subagent {
        meta["subagentInfo"] = json!({"parent": "p1"});
    }
    let meta_hex = hex_encode(meta.to_string().as_bytes());
    con.execute("INSERT OR REPLACE INTO meta VALUES ('0', ?1)", [meta_hex])
        .unwrap();
    drop(con);
    backdate(db_path, mtime);
}

fn list_cursor_cli_sids(cursor_dir: &Path, ws: &str) -> Vec<String> {
    let dir = cursor_dir.join("chats").join(cursor_cwd_md5(ws));
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().join("store.db").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

fn list_cursor_acp_sids(cursor_dir: &Path) -> Vec<String> {
    let dir = cursor_dir.join("acp-sessions");
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().join("store.db").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn test_antigravity_repeated_sync_idempotent_after_fork_and_state_reset() {
    let tmp = TempDir::new("ag-fork-reset");
    let ide_root = tmp.path().join("antigravity");
    let cli_root = tmp.path().join("antigravity-cli");
    let state_file = tmp.path().join("state.json");

    let u = "10000000-1111-2222-3333-444444444444";
    create_ag_db(
        &ide_root,
        u,
        &[(1, 3, b"initial"), (15, 3, b"reply")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        u,
        "Shared Chat",
        2,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:00:00Z",
    );

    let stores = vec![
        AntigravityStore {
            label: "antigravity-ide".into(),
            root: ide_root.clone(),
            app_data_dir: "antigravity".into(),
        },
        AntigravityStore {
            label: "antigravity-cli".into(),
            root: cli_root.clone(),
            app_data_dir: "antigravity-cli".into(),
        },
    ];
    let opts = AntigravitySyncOptions {
        base_dir: None,
        direction: "two-way",
        workspace_filter: None,
        include_empty: false,
        recent_write_window_s: 5.0,
        dry_run: false,
    };

    // Initial sync: IDE -> CLI.
    let r1 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r1["synced"].as_array().unwrap().len(), 1);
    let c = derive_cli_cid(u);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 1);
    assert_eq!(list_ag_db_stems(&cli_root), vec![c.clone()]);

    // Diverge BOTH sides independently.
    append_ag_step(&ide_root, u, 2, 1, b"ide-only branch", 1_700_000_100);
    append_ag_step(&cli_root, &c, 2, 1, b"cli-only branch", 1_700_000_200);

    // Fork sync: each store should now have exactly 2 conversations.
    let r2 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r2["forked"].as_array().unwrap().len(), 2);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);

    // Repeated syncs #3 and #4 must be 100% idempotent (0 synced, 0 forked).
    for _ in 0..2 {
        let r = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
        assert_eq!(r["synced"].as_array().unwrap().len(), 0);
        assert_eq!(r["forked"].as_array().unwrap().len(), 0);
        assert_eq!(r["up_to_date"], 2);
        assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
        assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
    }

    // DELETE state.json completely and sync twice more -> MUST recover fork twins without
    // re-colliding (U, C) or creating duplicates of duplicates!
    fs::remove_file(&state_file).unwrap();
    let _ = fs::remove_file(format!("{}-wal", state_file.display()));
    let _ = fs::remove_file(format!("{}-shm", state_file.display()));
    for _ in 0..2 {
        let r = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
        assert_eq!(r["synced"].as_array().unwrap().len(), 0);
        assert_eq!(r["forked"].as_array().unwrap().len(), 0);
        assert_eq!(r["up_to_date"], 2);
        assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
        assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
    }
    assert_eq!(
        read_all_ag_step_payloads(&ide_root),
        read_all_ag_step_payloads(&cli_root)
    );
}

#[test]
fn test_antigravity_fork_then_subsequent_edits_and_second_generation_fork() {
    let tmp = TempDir::new("ag-fork-gen2");
    let ide_root = tmp.path().join("antigravity");
    let cli_root = tmp.path().join("antigravity-cli");
    let state_file = tmp.path().join("state.json");

    let u = "20000000-1111-2222-3333-444444444444";
    create_ag_db(
        &ide_root,
        u,
        &[(1, 3, b"base")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        u,
        "Gen Chat",
        1,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:00:00Z",
    );

    let stores = vec![
        AntigravityStore {
            label: "antigravity-ide".into(),
            root: ide_root.clone(),
            app_data_dir: "antigravity".into(),
        },
        AntigravityStore {
            label: "antigravity-cli".into(),
            root: cli_root.clone(),
            app_data_dir: "antigravity-cli".into(),
        },
    ];
    let opts = AntigravitySyncOptions {
        base_dir: None,
        direction: "two-way",
        workspace_filter: None,
        include_empty: false,
        recent_write_window_s: 5.0,
        dry_run: false,
    };

    sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    let c = derive_cli_cid(u);
    append_ag_step(&ide_root, u, 1, 1, b"ide-v1", 1_700_000_100);
    append_ag_step(&cli_root, &c, 1, 1, b"cli-v1", 1_700_000_200);

    let r_fork1 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_fork1["forked"].as_array().unwrap().len(), 2);
    let f_cli = r_fork1["forked"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["from"] == "antigravity-ide")
        .unwrap()["cli_conversation_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Edit ONE forked twin (u) -> propagates to f_cli without creating any 3rd copy.
    append_ag_step(&ide_root, u, 2, 15, b"ide-v2", 1_700_000_300);
    let r_edit1 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_edit1["synced"].as_array().unwrap().len(), 1);
    assert_eq!(r_edit1["forked"].as_array().unwrap().len(), 0);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);

    // Edit the OTHER forked twin (c) -> propagates cleanly without creating any 3rd copy.
    append_ag_step(&cli_root, &c, 2, 15, b"cli-v2", 1_700_000_400);
    let r_edit2 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_edit2["synced"].as_array().unwrap().len(), 1);
    assert_eq!(r_edit2["forked"].as_array().unwrap().len(), 0);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);

    // Now diverge u vs f_cli a SECOND time (2nd-generation fork) -> should yield exactly 3 per store.
    append_ag_step(&ide_root, u, 3, 1, b"ide-gen2-a", 1_700_000_500);
    append_ag_step(&cli_root, &f_cli, 3, 1, b"cli-gen2-b", 1_700_000_600);
    let r_fork2 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_fork2["forked"].as_array().unwrap().len(), 2);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 3);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 3);

    // Steady-state AND post-state-reset sync must stay at EXACTLY 3 per store!
    let r_steady = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_steady["synced"].as_array().unwrap().len(), 0);
    assert_eq!(r_steady["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r_steady["up_to_date"], 3);

    fs::remove_file(&state_file).unwrap();
    let _ = fs::remove_file(format!("{}-wal", state_file.display()));
    let _ = fs::remove_file(format!("{}-shm", state_file.display()));
    let r_after_wipe = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_after_wipe["synced"].as_array().unwrap().len(), 0);
    assert_eq!(r_after_wipe["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r_after_wipe["up_to_date"], 3);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 3);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 3);
}

#[test]
fn test_antigravity_three_store_divergence_no_overwrite_and_no_duplicates() {
    let tmp = TempDir::new("ag-3store-div");
    let ide_root = tmp.path().join("antigravity");
    let cli_root = tmp.path().join("antigravity-cli");
    let t3_root = tmp.path().join("antigravity-acp");
    let state_file = tmp.path().join("state.json");

    let u = "30000000-1111-2222-3333-444444444444";
    create_ag_db(
        &ide_root,
        u,
        &[(1, 3, b"root-prompt")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        u,
        "Three Way",
        1,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:00:00Z",
    );

    let stores = vec![
        AntigravityStore {
            label: "antigravity-ide".into(),
            root: ide_root.clone(),
            app_data_dir: "antigravity".into(),
        },
        AntigravityStore {
            label: "antigravity-cli".into(),
            root: cli_root.clone(),
            app_data_dir: "antigravity-cli".into(),
        },
        AntigravityStore {
            label: "antigravity-t3:deadbeef".into(),
            root: t3_root.clone(),
            app_data_dir: "antigravity-acp".into(),
        },
    ];
    let opts = AntigravitySyncOptions {
        base_dir: None,
        direction: "two-way",
        workspace_filter: None,
        include_empty: false,
        recent_write_window_s: 5.0,
        dry_run: false,
    };

    // Sync #1 propagates u -> cli & t3 under derived cli CID.
    sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    let c = derive_cli_cid(u);
    assert_eq!(list_ag_db_stems(&ide_root), vec![u.to_string()]);
    assert_eq!(list_ag_db_stems(&cli_root), vec![c.clone()]);
    assert_eq!(list_ag_db_stems(&t3_root), vec![c.clone()]);

    // Now diverge ALL THREE stores independently!
    append_ag_step(&ide_root, u, 1, 1, b"branch-ide", 1_700_000_100);
    append_ag_step(&cli_root, &c, 1, 1, b"branch-cli", 1_700_000_200);
    append_ag_step(&t3_root, &c, 1, 1, b"branch-t3", 1_700_000_300);

    let r_div = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_div["forked"].as_array().unwrap().len(), 3);

    // Every single store MUST hold ALL 3 distinct branches (no overwrite of t3/cli!).
    let expected = vec![
        vec![b"root-prompt".to_vec(), b"branch-cli".to_vec()],
        vec![b"root-prompt".to_vec(), b"branch-ide".to_vec()],
        vec![b"root-prompt".to_vec(), b"branch-t3".to_vec()],
    ];
    assert_eq!(list_ag_db_stems(&ide_root).len(), 3);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 3);
    assert_eq!(list_ag_db_stems(&t3_root).len(), 3);
    assert_eq!(read_all_ag_step_payloads(&ide_root), expected);
    assert_eq!(read_all_ag_step_payloads(&cli_root), expected);
    assert_eq!(read_all_ag_step_payloads(&t3_root), expected);

    // Follow-up syncs AND post-state-wipe sync must produce ZERO duplicates of duplicates!
    let r2 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r2["synced"].as_array().unwrap().len(), 0);
    assert_eq!(r2["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r2["up_to_date"], 3);

    fs::remove_file(&state_file).unwrap();
    let _ = fs::remove_file(format!("{}-wal", state_file.display()));
    let _ = fs::remove_file(format!("{}-shm", state_file.display()));
    let r3 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r3["synced"].as_array().unwrap().len(), 0);
    assert_eq!(r3["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r3["up_to_date"], 3);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 3);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 3);
    assert_eq!(list_ag_db_stems(&t3_root).len(), 3);
}

#[test]
fn test_antigravity_one_way_to_t3_and_from_t3_fork_no_duplicates() {
    for (first_dir, wipe_state_before_two_way) in [
        ("to-t3", false),
        ("to-t3", true),
        ("from-t3", false),
        ("from-t3", true),
    ] {
        let tmp = TempDir::new(&format!(
            "ag-oneway-{first_dir}-wipe-{wipe_state_before_two_way}"
        ));
        let ide_root = tmp.path().join("antigravity");
        let cli_root = tmp.path().join("antigravity-cli");
        let state_file = tmp.path().join("state.json");

        // Diverged legacy same-UUID collision (hardest case for one-way mode!).
        let x = "40000000-1111-2222-3333-444444444444";
        create_ag_db(
            &ide_root,
            x,
            &[(1, 3, b"common"), (2, 1, b"ide-div")],
            1,
            "proj-1",
            Some("file:///workspaces"),
            1_700_000_000,
        );
        upsert_ag_summary(
            &ide_root,
            "antigravity",
            x,
            "OneWay Chat",
            2,
            "[\"file:///workspaces\"]",
            "proj-1",
            "",
            "CASCADE_RUN_STATUS_IDLE",
            0,
            "2026-12-20T12:00:00Z",
        );
        create_ag_db(
            &cli_root,
            x,
            &[(1, 3, b"common"), (2, 1, b"cli-div")],
            2,
            "default-cli-project",
            Some("file:///workspaces"),
            1_700_000_100,
        );
        upsert_ag_summary(
            &cli_root,
            "antigravity-cli",
            x,
            "OneWay Chat",
            2,
            "[\"file:///workspaces\"]",
            "default-cli-project",
            "CORTEX_TRAJECTORY_SOURCE_CLI",
            "CASCADE_RUN_STATUS_IDLE",
            0,
            "2026-12-20T12:01:00Z",
        );

        let stores = vec![
            AntigravityStore {
                label: "antigravity-ide".into(),
                root: ide_root.clone(),
                app_data_dir: "antigravity".into(),
            },
            AntigravityStore {
                label: "antigravity-cli".into(),
                root: cli_root.clone(),
                app_data_dir: "antigravity-cli".into(),
            },
        ];

        let one_way = AntigravitySyncOptions {
            base_dir: None,
            direction: first_dir,
            workspace_filter: None,
            include_empty: false,
            recent_write_window_s: 5.0,
            dry_run: false,
        };
        let two_way = AntigravitySyncOptions {
            direction: "two-way",
            ..one_way
        };

        // Run one-way #1.
        let r1 = sync_antigravity_stores(&stores, &state_file, &one_way).unwrap();
        assert_eq!(r1["forked"].as_array().unwrap().len(), 1);
        if first_dir == "to-t3" {
            // to-t3 MUST NOT modify or delete anything in IDE!
            assert_eq!(list_ag_db_stems(&ide_root), vec![x.to_string()]);
            assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
        } else {
            assert_eq!(list_ag_db_stems(&cli_root), vec![x.to_string()]);
            assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
        }

        // Run one-way #2 -> MUST NOT create a duplicate fork!
        let r2 = sync_antigravity_stores(&stores, &state_file, &one_way).unwrap();
        assert_eq!(r2["forked"].as_array().unwrap().len(), 0);
        assert_eq!(r2["synced"].as_array().unwrap().len(), 0);

        if wipe_state_before_two_way {
            let _ = fs::remove_file(&state_file);
        }

        // Follow up with two-way #3 and #4 -> MUST converge to EXACTLY 2 chats per side
        // preserving both original diverged branches with ZERO duplicates of duplicates!
        sync_antigravity_stores(&stores, &state_file, &two_way).unwrap();
        let r4 = sync_antigravity_stores(&stores, &state_file, &two_way).unwrap();
        assert_eq!(r4["synced"].as_array().unwrap().len(), 0);
        assert_eq!(r4["forked"].as_array().unwrap().len(), 0);
        assert_eq!(r4["up_to_date"], 2);
        assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
        assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
        let expected = vec![
            vec![b"common".to_vec(), b"cli-div".to_vec()],
            vec![b"common".to_vec(), b"ide-div".to_vec()],
        ];
        assert_eq!(read_all_ag_step_payloads(&ide_root), expected);
        assert_eq!(read_all_ag_step_payloads(&cli_root), expected);
    }
}

#[test]
fn test_antigravity_interrupted_legacy_migration_and_rewind_and_active_guards() {
    let tmp = TempDir::new("ag-legacy-rewind-active");
    let ide_root = tmp.path().join("antigravity");
    let cli_root = tmp.path().join("antigravity-cli");
    let base_dir = tmp.path().join("t3");
    let state_file = tmp.path().join("state.json");

    // Seed T3 DB with an active run on `cid-t3-running`.
    fs::create_dir_all(base_dir.join("userdata")).unwrap();
    {
        let con = Connection::open(base_dir.join("userdata").join("statev2.sqlite")).unwrap();
        con.execute_batch(
            "CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, payload_json TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('r1', 't-run', 'running', NULL)",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-run', 't-run', '{\"nativeThreadRef\":{\"nativeId\":\"cid-t3-running\"}}')",
            [],
        )
        .unwrap();
    }

    // 1. Interrupted legacy migration where legacy IDE diverged from target IDE!
    let col_x = "50000000-1111-2222-3333-444444444444";
    let target_ide = derive_ide_cid(col_x);
    create_ag_db(
        &ide_root,
        col_x,
        &[(1, 3, b"s0"), (2, 1, b"legacy-diverged")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        col_x,
        "Interrupted Legacy",
        2,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:00:00Z",
    );
    create_ag_db(
        &ide_root,
        &target_ide,
        &[(1, 3, b"s0"), (2, 1, b"target-branch")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_100,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        &target_ide,
        "Interrupted Legacy",
        2,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:01:00Z",
    );
    create_ag_db(
        &cli_root,
        col_x,
        &[(1, 3, b"s0"), (2, 1, b"target-branch")],
        2,
        "default-cli-project",
        Some("file:///workspaces"),
        1_700_000_100,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        col_x,
        "Interrupted Legacy",
        2,
        "[\"file:///workspaces\"]",
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:01:00Z",
    );

    // 2. Active conversation guards (status RUNNING, step status=2, and active T3 run).
    create_ag_db(
        &ide_root,
        "cid-status-running",
        &[(1, 3, b"running")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        "cid-status-running",
        "Running Status",
        1,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_RUNNING",
        0,
        "2026-12-20T12:00:00Z",
    );
    create_ag_db(
        &ide_root,
        "cid-step-running",
        &[(1, 2, b"step2")],
        1,
        "proj-1",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        "cid-step-running",
        "Running Step",
        1,
        "[\"file:///workspaces\"]",
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:00:00Z",
    );
    create_ag_db(
        &cli_root,
        "cid-t3-running",
        &[(1, 3, b"t3-run")],
        2,
        "default-cli-project",
        Some("file:///workspaces"),
        1_700_000_000,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        "cid-t3-running",
        "T3 Running",
        1,
        "[\"file:///workspaces\"]",
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-20T12:00:00Z",
    );

    let stores = vec![
        AntigravityStore {
            label: "antigravity-ide".into(),
            root: ide_root.clone(),
            app_data_dir: "antigravity".into(),
        },
        AntigravityStore {
            label: "antigravity-cli".into(),
            root: cli_root.clone(),
            app_data_dir: "antigravity-cli".into(),
        },
    ];
    let opts = AntigravitySyncOptions {
        base_dir: Some(&base_dir),
        direction: "two-way",
        workspace_filter: None,
        include_empty: false,
        recent_write_window_s: 5.0,
        dry_run: false,
    };

    let to_t3_opts = AntigravitySyncOptions {
        direction: "to-t3",
        ..opts
    };
    // One-way `to-t3` MUST NOT mutate or delete the diverged legacy IDE copy!
    let r_to_t3 = sync_antigravity_stores(&stores, &state_file, &to_t3_opts).unwrap();
    assert_eq!(r_to_t3["forked"].as_array().unwrap().len(), 0);
    assert!(
        ide_root
            .join("conversations")
            .join(format!("{col_x}.db"))
            .is_file()
    );

    let r1 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r1["skipped_active"], 3);
    assert_eq!(r1["forked"].as_array().unwrap().len(), 1);
    // Legacy colliding file removed from IDE, diverged legacy preserved and immediately synced to CLI!
    assert!(
        !ide_root
            .join("conversations")
            .join(format!("{col_x}.db"))
            .is_file()
    );

    // Next sync MUST already be 100% steady-state (single-pass resolution, zero extra syncs/forks!).
    let r2 = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r2["synced"].as_array().unwrap().len(), 0);
    assert_eq!(r2["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r2["up_to_date"], 2);
    assert_eq!(r2["skipped_active"], 3);

    // Single-side rewind on watermarked `target_ide` (drop step 2 -> 1 step): must propagate without forking!
    {
        let p = ide_root
            .join("conversations")
            .join(format!("{target_ide}.db"));
        let con = Connection::open(&p).unwrap();
        con.execute("DELETE FROM steps WHERE idx = 1", []).unwrap();
        drop(con);
        backdate(&p, 1_700_000_500);
    }
    let r_rewind = sync_antigravity_stores(&stores, &state_file, &opts).unwrap();
    assert_eq!(r_rewind["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r_rewind["synced"].as_array().unwrap().len(), 1);
    let cli_after = inspect_antigravity_db_uncached(
        &cli_root.join("conversations").join(format!("{col_x}.db")),
        None,
        false,
    )
    .unwrap();
    assert_eq!(cli_after.step_count, 1);
}

#[test]
fn test_cursor_one_way_and_two_way_fork_no_duplicates_of_duplicates() {
    // Exercise both lexicographic orderings (sid < fork_sid AND sid > fork_sid) as well as
    // state.json deletion between one-way and two-way runs!
    for (first_dir, sid, wipe_state) in [
        ("from-t3", "0000-cursor-div", false),
        ("from-t3", "zzzz-cursor-div", true),
        ("to-t3", "0000-cursor-div", false),
        ("to-t3", "zzzz-cursor-div", true),
    ] {
        let tmp = TempDir::new(&format!(
            "cursor-oneway-{first_dir}-{sid}-wipe-{wipe_state}"
        ));
        let base_dir = tmp.path().join("t3");
        let cursor_dir = tmp.path().join("cursor");
        let ws_dir = tmp.path().join("ws");
        fs::create_dir_all(&ws_dir).unwrap();
        let ws = ws_dir.to_string_lossy().into_owned();
        let state_file = tmp.path().join("state.json");

        let cli_db = cursor_dir
            .join("chats")
            .join(cursor_cwd_md5(&ws))
            .join(sid)
            .join("store.db");
        let acp_dir = cursor_dir.join("acp-sessions").join(sid);
        let acp_db = acp_dir.join("store.db");

        // Create diverged CLI and ACP copies sharing `sid`.
        create_cursor_db(
            &cli_db,
            sid,
            "Cursor Chat",
            &["base", "cli-branch"],
            false,
            1_700_000_000,
        );
        create_cursor_db(
            &acp_db,
            sid,
            "Cursor Chat",
            &["base", "acp-branch"],
            false,
            1_700_000_100,
        );
        fs::write(
            acp_dir.join("meta.json"),
            json!({ "schemaVersion": 1, "cwd": ws, "title": "Cursor Chat" }).to_string(),
        )
        .unwrap();

        // Also seed a subagent and an empty untitled session -> must be ignored!
        let sub_db = cursor_dir
            .join("chats")
            .join(cursor_cwd_md5(&ws))
            .join("subagent-1")
            .join("store.db");
        create_cursor_db(&sub_db, "subagent-1", "Sub", &["hi"], true, 1_700_000_000);
        let empty_db = cursor_dir
            .join("chats")
            .join(cursor_cwd_md5(&ws))
            .join("empty-1")
            .join("store.db");
        create_cursor_db(&empty_db, "empty-1", "", &[], false, 1_700_000_000);

        let one_way = CursorSyncOptions {
            direction: first_dir,
            workspace_filter: Some(&ws),
            include_empty: false,
            recent_write_window_s: 5.0,
            dry_run: false,
        };
        let two_way = CursorSyncOptions {
            direction: "two-way",
            ..one_way
        };

        // One-way #1 forks once.
        let r1 = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &one_way).unwrap();
        assert_eq!(r1["forked"].as_array().unwrap().len(), 1);
        assert_eq!(r1["skipped_empty"], 1);

        // One-way #2 MUST be idempotent (0 forked!).
        let r2 = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &one_way).unwrap();
        assert_eq!(r2["forked"].as_array().unwrap().len(), 0);
        assert_eq!(r2["synced"].as_array().unwrap().len(), 0);

        if wipe_state {
            let _ = fs::remove_file(&state_file);
        }

        // Now run two-way #3 -> MUST resolve to EXACTLY 2 real sessions on each side with ZERO warnings!
        let r3 = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &two_way).unwrap();
        assert!(
            r3["warnings"].as_array().unwrap().is_empty(),
            "unexpected warnings on two-way after {first_dir} (sid={sid}, wipe={wipe_state}): {:?}",
            r3["warnings"]
        );
        assert_eq!(r3["synced"].as_array().unwrap().len(), 0);
        assert_eq!(r3["forked"].as_array().unwrap().len(), 1);
        let acp_sids = list_cursor_acp_sids(&cursor_dir);
        let cli_real_sids: Vec<String> = list_cursor_cli_sids(&cursor_dir, &ws)
            .into_iter()
            .filter(|s| s != "subagent-1" && s != "empty-1")
            .collect();
        assert_eq!(
            acp_sids.len(),
            2,
            "acp_sids={acp_sids:?} after {first_dir}->two-way"
        );
        assert_eq!(cli_real_sids, acp_sids);

        // Two-way #4 and #5 -> 0 synced, 0 forked, 2 up_to_date!
        for _ in 0..2 {
            let r = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &two_way).unwrap();
            assert_eq!(r["synced"].as_array().unwrap().len(), 0);
            assert_eq!(r["forked"].as_array().unwrap().len(), 0);
            assert_eq!(r["up_to_date"], 2);
        }

        // Verify both original branches ("cli-branch" and "acp-branch") survived intact!
        let mut texts: Vec<String> = acp_sids
            .iter()
            .map(|s| {
                let info = decode_cursor_store_db(
                    &cursor_dir.join("acp-sessions").join(s).join("store.db"),
                    true,
                )
                .unwrap();
                info.turns.last().unwrap().1.clone()
            })
            .collect();
        texts.sort();
        assert_eq!(
            texts,
            vec!["acp-branch".to_string(), "cli-branch".to_string()]
        );
    }
}

#[test]
fn test_cursor_single_side_rewind_propagates_without_fork() {
    let tmp = TempDir::new("cursor-rewind");
    let base_dir = tmp.path().join("t3");
    let cursor_dir = tmp.path().join("cursor");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&ws_dir).unwrap();
    let ws = ws_dir.to_string_lossy().into_owned();
    let state_file = tmp.path().join("state.json");

    let sid = "cursor-rw-1";
    let cli_db = cursor_dir
        .join("chats")
        .join(cursor_cwd_md5(&ws))
        .join(sid)
        .join("store.db");
    create_cursor_db(&cli_db, sid, "Rewind", &["t1", "t2"], false, 1_700_000_000);

    let opts = CursorSyncOptions {
        direction: "two-way",
        workspace_filter: Some(&ws),
        include_empty: false,
        recent_write_window_s: 5.0,
        dry_run: false,
    };
    sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &opts).unwrap();

    // Rewind CLI from 2 turns -> 1 turn (ACP unchanged at 2 turns).
    create_cursor_db(&cli_db, sid, "Rewind", &["t1"], false, 1_700_000_200);
    let r = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &opts).unwrap();
    assert_eq!(r["forked"].as_array().unwrap().len(), 0);
    assert_eq!(r["synced"].as_array().unwrap().len(), 1);
    let acp_info = decode_cursor_store_db(
        &cursor_dir.join("acp-sessions").join(sid).join("store.db"),
        true,
    )
    .unwrap();
    assert_eq!(acp_info.turn_count, 1);
}

#[test]
fn test_t3_db_inactive_provider_thread_reimport_shell_and_archived_owner() {
    let tmp = TempDir::new("t3-db-edge");
    let userdata = tmp.path().join("userdata");
    fs::create_dir_all(&userdata).unwrap();
    let db = userdata.join("statev2.sqlite");
    let con = Connection::open(&db).unwrap();
    con.execute_batch(
        "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
         CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
         CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
    )
    .unwrap();

    con.execute(
        "INSERT INTO projection_projects VALUES ('p1', 'ws', '/workspaces', '2026-12-28T00:00:00Z', NULL)",
        [],
    )
    .unwrap();
    // 1. Thread with active_provider_thread_id = 'pt-active' AND an older inactive 'pt-old' row for the SAME provider_instance_id!
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-multi', 'p1', 'Multi Row', 'acpRegistry', 'pt-active', '2026-12-28T10:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-old', 't-multi', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-inactive\"}}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-active', 't-multi', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-current\"}}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_runs VALUES ('r1', 't-multi', 'completed', '2026-12-28T09:50:00Z')",
        [],
    )
    .unwrap();

    // 2. Empty `:reimport:` shell competing with populated thread for `sid-shared` -> populated MUST win!
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-reimport-shell', 'p1', 'Shell', 'acpRegistry', 'pt:reimport:shell', '2026-12-29T00:00:00Z', NULL, NULL, '{\"historyOrigin\":null}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt:reimport:shell', 't-reimport-shell', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-shared\"}}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-populated', 'p1', 'Real Thread', 'acpRegistry', 'pt-real', '2026-12-27T00:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-real', 't-populated', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-shared\"}}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_messages VALUES ('m1', 't-populated', 'user', '2026-12-27T00:00:00Z', '{\"text\":\"hello\"}')",
        [],
    )
    .unwrap();

    // 3. Archived thread (archived_at IS NOT NULL, deleted_at IS NULL) -> still owned!
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-archived', 'p1', 'Archived', 'acpRegistry', 'pt-arch', '2026-12-26T00:00:00Z', '2026-12-27T00:00:00Z', NULL, '{\"historyOrigin\":\"v1_import\"}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-arch', 't-archived', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-archived\"}}')",
        [],
    )
    .unwrap();

    // 4. Soft-deleted thread -> must NOT appear in by_tid or by_native.
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-deleted', 'p1', 'Deleted', 'acpRegistry', 'pt-del', '2026-12-26T00:00:00Z', NULL, '2026-12-27T00:00:00Z', '{\"historyOrigin\":\"v1_import\"}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-del', 't-deleted', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-deleted\"}}')",
        [],
    )
    .unwrap();
    drop(con);

    let (by_tid, by_native) = read_t3_provider_thread_info(tmp.path());
    let inst = "acpRegistry_antigravity_cli_acp".to_string();

    assert!(!by_native[&(inst.clone(), "sid-inactive".into())].is_current_native);
    assert!(by_native[&(inst.clone(), "sid-current".into())].is_current_native);
    assert_eq!(
        by_native[&(inst.clone(), "sid-shared".into())].thread_id,
        "t-populated"
    );
    assert!(by_native.contains_key(&(inst.clone(), "sid-archived".into())));
    assert!(by_tid["t-archived"].archived_at.is_some());
    assert!(!by_tid.contains_key("t-deleted"));
    assert!(!by_native.contains_key(&(inst, "sid-deleted".into())));
}

struct MockT3State {
    imported_acp: Mutex<Vec<String>>,
    deleted_threads: Mutex<Vec<String>>,
    import_started_count: AtomicUsize,
    native_scan_candidates: Mutex<Vec<Value>>,
    native_imported_projects: Mutex<Vec<String>>,
    rpc_tags: Mutex<Vec<String>>,
}

impl MockT3State {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            imported_acp: Mutex::new(Vec::new()),
            deleted_threads: Mutex::new(Vec::new()),
            import_started_count: AtomicUsize::new(0),
            native_scan_candidates: Mutex::new(Vec::new()),
            native_imported_projects: Mutex::new(Vec::new()),
            rpc_tags: Mutex::new(Vec::new()),
        })
    }
}

/// Start a real loopback HTTP + RFC 6455 WebSocket mock T3 server that handles:
/// - `GET /` -> 200 OK
/// - `POST /api/auth/websocket-ticket/rpc` -> `{"ticket":"mock-ws-ticket"}`
/// - `GET /ws?...` -> WebSocket upgrade + JSON-RPC (`server.getConfig`,
///   `server.importAcpRegistrySession`, `agentSessions.scan`, `agentSessions.import`)
///
/// Every `server.importAcpRegistrySession` updates the real SQLite DB in `base_dir`
/// so subsequent runs see the newly imported thread in `statev2.sqlite`!
fn spawn_mock_t3_server(
    t3_db_path: PathBuf,
    import_delay_ms: u64,
    state: Arc<MockT3State>,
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
                        if first_line.starts_with("GET /ws") {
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
                                let opcode = hdr[0] & 0x0f;
                                if opcode == 0x8 {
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
                                st.rpc_tags.lock().unwrap().push(tag.to_string());
                                let value = match tag {
                                    "server.getConfig" => json!({
                                        "providers": [
                                            {
                                                "instanceId": "acpRegistry_antigravity_cli_acp",
                                                "installed": true,
                                                "auth": { "status": "authenticated" },
                                                "nativeSessions": { "canList": true, "canLoad": true, "canResume": true }
                                            },
                                            {
                                                "instanceId": "acpRegistry_cursor_acp",
                                                "installed": true,
                                                "auth": { "status": "authenticated" },
                                                "nativeSessions": { "canList": true, "canLoad": true, "canResume": true }
                                            }
                                        ]
                                    }),
                                    "server.importAcpRegistrySession" => {
                                        st.import_started_count.fetch_add(1, Ordering::SeqCst);
                                        if import_delay_ms > 0 {
                                            thread::sleep(Duration::from_millis(import_delay_ms));
                                        }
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

                                        let con = Connection::open(&db_p).unwrap();
                                        let existing: Option<String> = con
                                            .query_row(
                                                "SELECT thread_id FROM orchestration_v2_projection_provider_threads WHERE provider_instance_id = ?1 AND json_extract(payload_json, '$.nativeThreadRef.nativeId') = ?2",
                                                rusqlite::params![&inst_id, &sid],
                                                |r| r.get(0),
                                            )
                                            .ok();
                                        let tid = existing.unwrap_or_else(|| {
                                            format!("thread:imp:{inst_id}:{sid}")
                                        });
                                        con.execute(
                                            "INSERT OR REPLACE INTO orchestration_v2_projection_threads VALUES (?1, ?2, ?3, 'acpRegistry', ?4, '2026-12-29T00:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
                                            rusqlite::params![tid, proj_id, title, format!("pt:{inst_id}:{sid}")],
                                        )
                                        .unwrap();
                                        con.execute(
                                            "INSERT OR REPLACE INTO orchestration_v2_projection_provider_threads VALUES (?1, ?2, 'acpRegistry', ?3, ?4)",
                                            rusqlite::params![
                                                format!("pt:{inst_id}:{sid}"),
                                                tid,
                                                inst_id,
                                                json!({"nativeThreadRef": {"nativeId": sid}}).to_string()
                                            ],
                                        )
                                        .unwrap();
                                        con.execute(
                                            "INSERT OR REPLACE INTO orchestration_v2_projection_messages VALUES (?1, ?2, 'user', '2026-12-29T00:00:00Z', '{\"text\":\"imported\"}')",
                                            rusqlite::params![format!("m:{inst_id}:{sid}"), tid],
                                        )
                                        .unwrap();
                                        json!({ "threadId": tid, "imported": true })
                                    }
                                    "orchestration.dispatchCommand" => {
                                        if frame["payload"]["type"].as_str()
                                            == Some("thread.delete")
                                            && let Some(tid) = frame["payload"]["threadId"].as_str()
                                        {
                                            st.deleted_threads
                                                .lock()
                                                .unwrap()
                                                .push(tid.to_string());
                                            let con = Connection::open(&db_p).unwrap();
                                            let _ = con.execute(
                                                "UPDATE orchestration_v2_projection_threads SET deleted_at = '2026-12-29T00:00:00Z' WHERE thread_id = ?1",
                                                [tid],
                                            );
                                        }
                                        json!({ "ok": true })
                                    }
                                    "agentSessions.scan" => {
                                        let cands =
                                            st.native_scan_candidates.lock().unwrap().clone();
                                        json!({ "candidates": cands })
                                    }
                                    "agentSessions.import" => {
                                        let pid = frame["payload"]["projectId"]
                                            .as_str()
                                            .unwrap_or("")
                                            .to_string();
                                        st.native_imported_projects.lock().unwrap().push(pid);
                                        json!({ "importedCount": 1, "skippedCount": 0 })
                                    }
                                    _ => json!({}),
                                };
                                let reply = json!({
                                    "_tag": "Exit",
                                    "requestId": req_id,
                                    "exit": { "_tag": "Success", "value": value }
                                })
                                .to_string();
                                let rb = reply.as_bytes();
                                let mut out = Vec::with_capacity(10 + rb.len());
                                out.push(0x81);
                                if rb.len() < 126 {
                                    out.push(rb.len() as u8);
                                } else {
                                    out.push(126);
                                    out.extend_from_slice(&(rb.len() as u16).to_be_bytes());
                                }
                                out.extend_from_slice(rb);
                                if stream.write_all(&out).is_err() {
                                    break;
                                }
                            }
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (port, handle)
}

fn hermetic_bin_cmd(bin: &str, fake_home: &Path, path_env: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env("HOME", fake_home)
        .env("PATH", path_env)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CURSOR_CONFIG_DIR")
        .env_remove("T3CODE_HOME");
    cmd
}

fn create_fake_t3_cli(bin_dir: &Path, auth_log: &Path) {
    fs::create_dir_all(bin_dir).unwrap();
    let script = bin_dir.join("t3");
    let body = format!(
        r#"#!/bin/sh
if [ "$1" = "auth" ] && [ "$2" = "session" ] && [ "$3" = "issue" ]; then
  sid="sess-$$-$(date +%s%N)"
  printf 'issue %s\n' "$sid" >> "{log}"
  printf '{{"sessionId":"%s","token":"tok-%s"}}\n' "$sid" "$sid"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "session" ] && [ "$3" = "revoke" ]; then
  shift 3
  while [ "$#" -gt 1 ]; do shift; done
  printf 'revoke %s\n' "$1" >> "{log}"
  exit 0
fi
exit 0
"#,
        log = auth_log.display()
    );
    fs::write(&script, body).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
}

fn parse_auth_log(auth_log: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(txt) = fs::read_to_string(auth_log) else {
        return (Vec::new(), Vec::new());
    };
    let mut issued = Vec::new();
    let mut revoked = Vec::new();
    for line in txt.lines() {
        if let Some(id) = line.strip_prefix("issue ") {
            issued.push(id.trim().to_string());
        } else if let Some(id) = line.strip_prefix("revoke ") {
            revoked.push(id.trim().to_string());
        }
    }
    (issued, revoked)
}

#[test]
fn test_e2e_acp_import_dedupe_priority_time_budget_and_sigterm() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-rpc");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ws_dir = tmp.path().join("workspace");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    // Seed settings.json with Antigravity ACP enabled.
    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity-acp" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // Seed statev2.sqlite with 1 project + pre-existing threads covering ALL duplicate traps.
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        // Pending 0-item shell (MUST be prioritized FIRST!).
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pending', 'p1', 'Pending Chat', 'acpRegistry', 'pt-pend', '2026-12-28T01:00:00Z', NULL, NULL, '{\"historyOrigin\":null}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-pend', 't-pending', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cid-pending\"}}')",
            [],
        )
        .unwrap();
        // Existing live thread with: active native `cid-live`, inactive provider_thread `cid-inactive`,
        // rolled-back turn `cid-rolled-back`, and incoming context-handoff session `cid-handoff-live`.
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-live', 'p1', 'Live Thread', 'acpRegistry', 'pt-live-2', '2026-12-28T10:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-live-1', 't-live', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cid-inactive\"}}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-live-2', 't-live', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cid-live\"}}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_turns VALUES ('provider-turn:provider:acpRegistry:native-turn:provider-instance%3AacpRegistry_antigravity_cli_acp%3Acid-rolled-back%3Aturn%3A1', 't-live')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES ('m-live', 't-live', 'user', '2026-12-28T10:00:00Z', '{\"text\":\"hi\"}')",
            [],
        )
        .unwrap();
        // Archived thread -> must NEVER be re-imported as a duplicate!
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-arch', 'p1', 'Archived', 'acpRegistry', 'pt-arch', '2026-12-25T00:00:00Z', '2026-12-26T00:00:00Z', NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-arch', 't-arch', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cid-archived\"}}')",
            [],
        )
        .unwrap();
    }

    // Seed 10 Antigravity CLI sessions: ONLY 3 (`cid-pending`, `cid-new-1`, `cid-nosummary`) should ever import!
    let seed = |cid: &str,
                steps: &[(i64, i64, &[u8])],
                title: &str,
                ws_u: &str,
                ws_j: &str,
                lm: &str,
                with_sum: bool| {
        create_ag_db(
            &cli_root,
            cid,
            steps,
            2,
            "default-cli-project",
            Some(ws_u),
            1_700_000_000,
        );
        if with_sum {
            upsert_ag_summary(
                &cli_root,
                "antigravity-cli",
                cid,
                title,
                steps.len() as i64,
                ws_j,
                "default-cli-project",
                "CORTEX_TRAJECTORY_SOURCE_CLI",
                "CASCADE_RUN_STATUS_IDLE",
                0,
                lm,
            );
        }
    };
    seed(
        "cid-pending",
        &[(1, 3, b"q"), (15, 3, b"a")],
        "Pending Chat",
        &ws_uri,
        &ws_json,
        "2026-12-20T01:00:00Z",
        true,
    );
    seed(
        "cid-new-1",
        &[(1, 3, b"new1"), (15, 3, b"ans1")],
        "New Chat 1",
        &ws_uri,
        &ws_json,
        "2026-12-28T12:00:00Z",
        true,
    );
    seed(
        "cid-nosummary",
        &[(1, 3, b"nosum"), (15, 3, b"ans")],
        "",
        &ws_uri,
        &ws_json,
        "",
        false,
    );
    seed(
        "cid-zero",
        &[],
        "Empty Stub",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-ephemeral",
        &[(1, 3, b"q"), (15, 3, b"a")],
        "Eph",
        "file:///tmp/t3-acp-text-xyz",
        "[\"file:///tmp/t3-acp-text-xyz\"]",
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-titlegen",
        &[(1, 3, b"Regenerate the title for an existing T3 Code thread")],
        "TitleGen",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-aborted-handoff",
        &[(
            1,
            3,
            b"Provider context handoff. Thread: t-missing. Covered app runs: 1-2.",
        )],
        "Aborted",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-handoff-live",
        &[
            (
                1,
                3,
                b"Provider context handoff. Thread: t-live. Covered app runs: 1-2.",
            ),
            (15, 3, b"ok"),
        ],
        "Handoff Live",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-rolled-back",
        &[(1, 3, b"rb"), (15, 3, b"ok")],
        "Rolled Back",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-inactive",
        &[(1, 3, b"inact"), (15, 3, b"ok")],
        "Inactive Row",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-archived",
        &[(1, 3, b"arch"), (15, 3, b"ok")],
        "Archived",
        &ws_uri,
        &ws_json,
        "2026-12-28T13:00:00Z",
        true,
    );
    seed(
        "cid-live",
        &[(1, 3, b"live"), (15, 3, b"ok")],
        "Live Thread",
        &ws_uri,
        &ws_json,
        "2026-12-28T09:00:00Z",
        true,
    );

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 10, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();

    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // Run #1: MUST import pending FIRST, then new-1, then nosummary — ZERO duplicates!
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(rep1["antigravity_t3_import"]["imported"], 3);
    let logged1 = mock_state.imported_acp.lock().unwrap().clone();
    assert_eq!(logged1[0], "cid-pending");
    let imported_set: HashSet<String> = logged1.iter().cloned().collect();
    assert_eq!(
        imported_set,
        HashSet::from([
            "cid-pending".to_string(),
            "cid-new-1".to_string(),
            "cid-nosummary".to_string(),
        ])
    );

    // Verify auth session issued == revoked (0 leaked tokens!).
    let (iss1, rev1) = parse_auth_log(&auth_log);
    assert_eq!(iss1.len(), 1);
    assert_eq!(iss1, rev1);

    // Run #2 & Run #3: MUST hit fast local pre-filter (ZERO new auth sessions, ZERO imports, ZERO duplicates!).
    for _ in 0..2 {
        let out = hermetic_bin_cmd(bin, &fake_home, &path_env)
            .args([
                "--base-dir",
                &base_dir.to_string_lossy(),
                "sync",
                "--from",
                "antigravity",
                "--to",
                "t3",
                "--mode",
                "two-way",
                "--same-family-only",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(rep["antigravity_t3_import"]["imported"], 0);
        assert_eq!(
            rep["antigravity_t3_import"]["candidates"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }
    let (iss_after, rev_after) = parse_auth_log(&auth_log);
    assert_eq!(
        iss_after.len(),
        1,
        "steady-state runs must not open RPC sessions!"
    );
    assert_eq!(iss_after, rev_after);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();

    // --- Scenario 3 & 4: Graceful SIGTERM mid-RPC + follow-up resume (zero stranded shells, zero duplicates!) ---
    let slow_state = MockT3State::new();
    let slow_stop = Arc::new(Mutex::new(false));
    let (slow_port, slow_handle) = spawn_mock_t3_server(
        t3_db.clone(),
        500, // 500ms per importAcpRegistrySession RPC
        slow_state.clone(),
        slow_stop.clone(),
    );
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{slow_port}"), "port": slow_port }).to_string(),
    )
    .unwrap();

    seed(
        "cid-sig-1",
        &[(1, 3, b"sig1"), (15, 3, b"ans")],
        "Sig 1",
        &ws_uri,
        &ws_json,
        "2026-12-29T02:00:00Z",
        true,
    );
    seed(
        "cid-sig-2",
        &[(1, 3, b"sig2"), (15, 3, b"ans")],
        "Sig 2",
        &ws_uri,
        &ws_json,
        "2026-12-29T01:00:00Z",
        true,
    );

    let child = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id() as libc::pid_t;
    // Wait deterministically until the first importAcpRegistrySession RPC has entered the mock server!
    let wait_start = std::time::Instant::now();
    while slow_state.import_started_count.load(Ordering::SeqCst) == 0 {
        assert!(
            wait_start.elapsed() < Duration::from_secs(5),
            "timed out waiting for first import RPC"
        );
        thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let sig_out = child.wait_with_output().unwrap();
    assert!(
        sig_out.status.success(),
        "SIGTERM should exit cleanly after finishing in-flight import; stderr={}",
        String::from_utf8_lossy(&sig_out.stderr)
    );
    let sig_rep: Value = serde_json::from_slice(&sig_out.stdout).unwrap();
    // In-flight cid-sig-1 finished completely, cid-sig-2 was deferred cleanly!
    assert_eq!(sig_rep["antigravity_t3_import"]["imported"], 1);
    assert_eq!(
        slow_state.imported_acp.lock().unwrap().as_slice(),
        &["cid-sig-1"]
    );
    // Bearer token MUST be revoked even after SIGTERM!
    let (iss_sig, rev_sig) = parse_auth_log(&auth_log);
    assert_eq!(iss_sig, rev_sig);

    // Follow-up run imports ONLY cid-sig-2 (cid-sig-1 is NOT duplicated!).
    let resume_out = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(resume_out.status.success());
    let resume_rep: Value = serde_json::from_slice(&resume_out.stdout).unwrap();
    assert_eq!(resume_rep["antigravity_t3_import"]["imported"], 1);
    assert_eq!(
        slow_state.imported_acp.lock().unwrap().as_slice(),
        &["cid-sig-1", "cid-sig-2"]
    );
    let (iss_end, rev_end) = parse_auth_log(&auth_log);
    assert_eq!(iss_end, rev_end);

    // --- Scenario 5: Explicit --time-budget deferral + clean follow-up resume ---
    seed(
        "cid-tb-1",
        &[(1, 3, b"tb1"), (15, 3, b"ans")],
        "TB 1",
        &ws_uri,
        &ws_json,
        "2026-12-29T04:00:00Z",
        true,
    );
    seed(
        "cid-tb-2",
        &[(1, 3, b"tb2"), (15, 3, b"ans")],
        "TB 2",
        &ws_uri,
        &ws_json,
        "2026-12-29T03:00:00Z",
        true,
    );
    let tb_out = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--time-budget",
            "0.9",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(tb_out.status.success());
    let tb_rep: Value = serde_json::from_slice(&tb_out.stdout).unwrap();
    // With 0.9s budget (reserve(0)=0.36s, reserve(1)=0.45s) and 500ms/import, 1st finishes and 2nd is deferred!
    assert_eq!(tb_rep["antigravity_t3_import"]["imported"], 1);
    let tb_warns = tb_rep["antigravity_t3_import"]["warnings"]
        .as_array()
        .unwrap();
    assert!(
        tb_warns
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("Deferred 1 remaining")),
        "expected time-budget deferral warning, got {tb_warns:?}"
    );
    let (iss_tb, rev_tb) = parse_auth_log(&auth_log);
    assert_eq!(iss_tb, rev_tb);

    // Follow-up resume imports ONLY cid-tb-2 (cid-tb-1 is NOT duplicated!).
    let tb_resume = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(tb_resume.status.success());
    let tb_resume_rep: Value = serde_json::from_slice(&tb_resume.stdout).unwrap();
    assert_eq!(tb_resume_rep["antigravity_t3_import"]["imported"], 1);
    assert_eq!(
        slow_state.imported_acp.lock().unwrap().as_slice(),
        &["cid-sig-1", "cid-sig-2", "cid-tb-1", "cid-tb-2"]
    );
    let (iss_final, rev_final) = parse_auth_log(&auth_log);
    assert_eq!(iss_final, rev_final);

    *slow_stop.lock().unwrap() = true;
    let _ = slow_handle.join();
}

#[test]
fn test_e2e_cursor_acp_import_dedupe_empty_skip_and_steady_state() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-cursor-acp");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let cursor_dir = fake_home.join(".cursor");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_cursor_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Cursor Agent CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agent", "agentId": "cursor" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        // Pending shell (must import FIRST!).
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-cpend', 'p1', 'Cursor Pending', 'acpRegistry', 'pt-cpend', '2026-12-28T00:00:00Z', NULL, NULL, '{\"historyOrigin\":null}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-cpend', 't-cpend', 'acpRegistry', 'acpRegistry_cursor_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cur-pending\"}}')",
            [],
        )
        .unwrap();
        // Existing live thread + inactive row + handoff target.
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-clive', 'p1', 'Cursor Live', 'acpRegistry', 'pt-clive-2', '2026-12-28T10:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-clive-1', 't-clive', 'acpRegistry', 'acpRegistry_cursor_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cur-inactive\"}}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-clive-2', 't-clive', 'acpRegistry', 'acpRegistry_cursor_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cur-live\"}}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES ('m-clive', 't-clive', 'user', '2026-12-28T10:00:00Z', '{\"text\":\"hi\"}')",
            [],
        )
        .unwrap();
        // Archived thread -> must NEVER duplicate!
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-carch', 'p1', 'Archived', 'acpRegistry', 'pt-carch', '2026-12-25T00:00:00Z', '2026-12-26T00:00:00Z', NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-carch', 't-carch', 'acpRegistry', 'acpRegistry_cursor_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cur-archived\"}}')",
            [],
        )
        .unwrap();
    }

    let seed_acp = |sid: &str, name: &str, msgs: &[&str], cwd: &str, mtime: i64| {
        let dir = cursor_dir.join("acp-sessions").join(sid);
        create_cursor_db(&dir.join("store.db"), sid, name, msgs, false, mtime);
        fs::write(
            dir.join("meta.json"),
            json!({ "schemaVersion": 1, "cwd": cwd, "title": name }).to_string(),
        )
        .unwrap();
    };
    seed_acp("cur-pending", "Pending", &["q1"], &ws_str, 1_700_000_000);
    seed_acp("cur-new", "Brand New", &["hello"], &ws_str, 1_700_000_100);
    seed_acp("cur-zero", "Empty Stub", &[], &ws_str, 1_700_000_200);
    seed_acp(
        "cur-ephemeral",
        "Eph",
        &["q"],
        "/tmp/t3-acp-text-abc",
        1_700_000_200,
    );
    seed_acp(
        "cur-titlegen",
        "TitleGen",
        &["Regenerate the title for an existing T3 Code thread"],
        &ws_str,
        1_700_000_200,
    );
    seed_acp(
        "cur-handoff",
        "Handoff",
        &["Provider context handoff. Thread: t-clive. Covered app runs: 1-2."],
        &ws_str,
        1_700_000_200,
    );
    seed_acp("cur-inactive", "Inactive", &["old"], &ws_str, 1_700_000_200);
    seed_acp(
        "cur-archived",
        "Archived",
        &["arch"],
        &ws_str,
        1_700_000_200,
    );
    seed_acp("cur-live", "Live", &["live"], &ws_str, 1_700_000_000);

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "cursor",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(rep1["cursor_t3_import"]["imported"], 2);
    assert_eq!(
        mock_state.imported_acp.lock().unwrap().as_slice(),
        &["cur-pending", "cur-new"]
    );
    let (iss1, rev1) = parse_auth_log(&auth_log);
    assert_eq!(iss1.len(), 1);
    assert_eq!(iss1, rev1);

    // Run #2 MUST hit the fast local path: ZERO new RPC sessions, ZERO imports!
    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "cursor",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(rep2["cursor_t3_import"]["imported"], 0);
    let (iss2, rev2) = parse_auth_log(&auth_log);
    assert_eq!(iss2.len(), 1);
    assert_eq!(iss2, rev2);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_e2e_t3_native_fast_precheck_rpc_import_and_mixed_guard() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-native");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let claude_proj = fake_home.join(".claude").join("projects").join("ws");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&claude_proj).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    // Create a recent Claude JSONL already imported into T3 with a newer updated_at!
    let claude_existing = claude_proj.join("claude-existing.jsonl");
    fs::write(
        &claude_existing,
        format!(
            "{}\n",
            json!({ "cwd": ws_str, "message": { "role": "user", "content": "hi" } })
        ),
    )
    .unwrap();
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    backdate(&claude_existing, now_s - 60);

    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2099-01-01T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('import:claude-existing', 'p1', 'Existing', 'claudeAgent', 'pt-c1', '2099-01-01T00:00:00Z', NULL, NULL, '{}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-c1', 'import:claude-existing', 'claudeAgent', 'claudeAgent', '{\"nativeThreadRef\":{\"nativeId\":\"claude-existing\"}}')",
            [],
        )
        .unwrap();
    }

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // Run #1: Everything up to date -> MUST skip RPC completely (0 auth sessions, 0 scan calls!).
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "claude",
            "--to",
            "t3",
            "--mode",
            "one-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out1.status.success());
    let (iss1, _) = parse_auth_log(&auth_log);
    assert_eq!(iss1.len(), 0, "up-to-date native sync must not open RPC!");

    // Now add a brand-new unimported Claude JSONL; mock scan reports mixed [claudeAgent, codex]!
    let claude_new = claude_proj.join("claude-new.jsonl");
    fs::write(
        &claude_new,
        format!(
            "{}\n",
            json!({ "cwd": ws_str, "message": { "role": "user", "content": "new" } })
        ),
    )
    .unwrap();
    *mock_state.native_scan_candidates.lock().unwrap() = vec![json!({
        "path": ws_str,
        "projectId": "p1",
        "sources": ["claudeAgent", "codex"],
        "threadCount": 2,
        "alreadyImported": false
    })];

    // Run #2 without --allow-mixed-t3-import -> warns and does NOT import!
    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "claude",
            "--to",
            "t3",
            "--mode",
            "one-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(rep2["t3_native_import"]["imported"], 0);
    assert!(
        mock_state
            .native_imported_projects
            .lock()
            .unwrap()
            .is_empty(),
        "mixed project must be skipped unless --allow-mixed-t3-import is passed"
    );
    assert!(
        rep2["t3_native_import"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("disabled provider"))
    );

    // Run #3 WITH --allow-mixed-t3-import -> calls agentSessions.import for p1!
    let out3 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "claude",
            "--to",
            "t3",
            "--mode",
            "one-way",
            "--same-family-only",
            "--allow-mixed-t3-import",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out3.status.success());
    let rep3: Value = serde_json::from_slice(&out3.stdout).unwrap();
    assert_eq!(rep3["t3_native_import"]["imported"], 1);
    assert_eq!(
        mock_state
            .native_imported_projects
            .lock()
            .unwrap()
            .as_slice(),
        &["p1"]
    );
    let (iss_end, rev_end) = parse_auth_log(&auth_log);
    assert_eq!(iss_end, rev_end);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_dry_run_makes_zero_mutations_across_all_providers() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-dry-run");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let ide_root = fake_home.join(".gemini").join("antigravity");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let cursor_dir = fake_home.join(".cursor");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity-acp" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
    }

    // Seed un-synced Antigravity IDE chat + un-synced Antigravity CLI chat + un-synced Cursor CLI chat.
    create_ag_db(
        &ide_root,
        "dry-ide-1",
        &[(1, 3, b"ide-q")],
        1,
        "proj-1",
        Some(&ws_uri),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        "dry-ide-1",
        "Dry IDE",
        1,
        &json!([ws_uri]).to_string(),
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-28T00:00:00Z",
    );
    create_ag_db(
        &cli_root,
        "dry-cli-1",
        &[(1, 3, b"cli-q")],
        2,
        "default-cli-project",
        Some(&ws_uri),
        1_700_000_000,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        "dry-cli-1",
        "Dry CLI",
        1,
        &json!([ws_uri]).to_string(),
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-28T00:00:00Z",
    );
    let cur_cli_db = cursor_dir
        .join("chats")
        .join(cursor_cwd_md5(&ws_str))
        .join("dry-cur-1")
        .join("store.db");
    create_cursor_db(
        &cur_cli_db,
        "dry-cur-1",
        "Dry Cur",
        &["hi"],
        false,
        1_700_000_000,
    );

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let hub_db = tmp.path().join("dry-state.sqlite");
    let out = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "--db",
            &hub_db.to_string_lossy(),
            "sync",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(rep["antigravity_sync"]["status"], "dry-run");
    assert_eq!(
        rep["antigravity_sync"]["synced"].as_array().unwrap().len(),
        2
    );
    assert_eq!(rep["cursor_sync"]["status"], "dry-run");
    assert_eq!(rep["cursor_sync"]["synced"].as_array().unwrap().len(), 1);
    assert_eq!(rep["antigravity_t3_import"]["status"], "dry-run");
    assert_eq!(
        rep["antigravity_t3_import"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Zero filesystem, state, or RPC side effects!
    assert!(!hub_db.exists(), "dry-run must not write sync.sqlite");
    assert_eq!(list_ag_db_stems(&ide_root), vec!["dry-ide-1".to_string()]);
    assert_eq!(list_ag_db_stems(&cli_root), vec!["dry-cli-1".to_string()]);
    assert!(list_cursor_acp_sids(&cursor_dir).is_empty());
    assert!(mock_state.imported_acp.lock().unwrap().is_empty());
    assert!(parse_auth_log(&auth_log).0.is_empty());

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_sha256_all_sqlite_types_parity_with_python_format() {
    // Verify hash_sqlite_value matches Python's `str(col).encode('utf-8') + b'\x00'`
    // (or raw bytes for BLOB) across NULL, INTEGER, REAL (whole & fractional), TEXT, BLOB.
    let tmp = TempDir::new("sha-types");
    let db = tmp.path().join("conversations").join("types.db");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let con = Connection::open(&db).unwrap();
    con.execute_batch("CREATE TABLE steps (a INTEGER, b REAL, c REAL, d TEXT, e BLOB, f TEXT);")
        .unwrap();
    con.execute(
        "INSERT INTO steps VALUES (42, 1.0, 2.5, 'hello', X'0102ff', NULL)",
        [],
    )
    .unwrap();
    drop(con);

    let insp = inspect_antigravity_db_uncached(&db, None, false).unwrap();
    assert_eq!(insp.step_count, 1);

    let mut expected = Sha256::new();
    for piece in [
        b"42".as_slice(),
        b"1.0".as_slice(),
        b"2.5".as_slice(),
        b"hello".as_slice(),
        &[0x01, 0x02, 0xff],
        b"None".as_slice(),
    ] {
        expected.update(piece);
        expected.update(b"\x00");
    }
    let expected_hex = hex_encode(&expected.finalize())[..32].to_string();
    assert_eq!(insp.steps_sha256, expected_hex);
}

#[test]
fn test_cursor_same_size_same_mtime_in_page_edit_invalidates_sig_cache() {
    let tmp = TempDir::new("cursor-sigcache-inpage");
    let base_dir = tmp.path().join("t3");
    let cursor_dir = tmp.path().join("cursor");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&ws_dir).unwrap();
    let ws = ws_dir.to_string_lossy().into_owned();
    let state_file = tmp.path().join("state.json");

    let sid = "cursor-inpage-1";
    let cli_db = cursor_dir
        .join("chats")
        .join(cursor_cwd_md5(&ws))
        .join(sid)
        .join("store.db");
    let fixed_mtime = 1_700_000_000;
    create_cursor_db(&cli_db, sid, "InPage", &["aaaa-1111"], false, fixed_mtime);

    let opts = CursorSyncOptions {
        direction: "two-way",
        workspace_filter: Some(&ws),
        include_empty: false,
        recent_write_window_s: 5.0,
        dry_run: false,
    };
    let r1 = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &opts).unwrap();
    assert_eq!(r1["synced"].as_array().unwrap().len(), 1);
    let size_before = fs::metadata(&cli_db).unwrap().len();

    // Mutate CLI DB with an equal-length message and restore the EXACT original mtime.
    // File size and mtime are identical, so ONLY SQLite's header file change counter differs!
    create_cursor_db(&cli_db, sid, "InPage", &["bbbb-2222"], false, fixed_mtime);
    assert_eq!(fs::metadata(&cli_db).unwrap().len(), size_before);

    let r2 = sync_cursor_stores(&cursor_dir, &base_dir, &state_file, &opts).unwrap();
    assert_eq!(r2["synced"].as_array().unwrap().len(), 1);
    assert_eq!(r2["forked"].as_array().unwrap().len(), 0);

    let acp_info = decode_cursor_store_db(
        &cursor_dir.join("acp-sessions").join(sid).join("store.db"),
        true,
    )
    .unwrap();
    assert_eq!(acp_info.turns[0].1, "bbbb-2222");
}

#[test]
fn test_concurrent_sync_invocations_serialize_with_zero_duplicates() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-concurrent");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let ide_root = fake_home.join(".gemini").join("antigravity");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let cursor_dir = fake_home.join(".cursor");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity-acp" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
    }

    // Seed a diverged Antigravity legacy collision AND a diverged Cursor session!
    let ag_x = "60000000-1111-2222-3333-444444444444";
    create_ag_db(
        &ide_root,
        ag_x,
        &[(1, 3, b"base"), (2, 1, b"ide-race")],
        1,
        "proj-1",
        Some(&ws_uri),
        1_700_000_000,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        ag_x,
        "Race AG",
        2,
        &ws_json,
        "proj-1",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-28T00:00:00Z",
    );
    create_ag_db(
        &cli_root,
        ag_x,
        &[(1, 3, b"base"), (2, 1, b"cli-race")],
        2,
        "default-cli-project",
        Some(&ws_uri),
        1_700_000_100,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        ag_x,
        "Race AG",
        2,
        &ws_json,
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-28T00:01:00Z",
    );

    let cur_sid = "race-cur-1";
    let cur_cli = cursor_dir
        .join("chats")
        .join(cursor_cwd_md5(&ws_str))
        .join(cur_sid)
        .join("store.db");
    let cur_acp_dir = cursor_dir.join("acp-sessions").join(cur_sid);
    create_cursor_db(
        &cur_cli,
        cur_sid,
        "Race Cur",
        &["base", "cli-cur"],
        false,
        1_700_000_000,
    );
    create_cursor_db(
        &cur_acp_dir.join("store.db"),
        cur_sid,
        "Race Cur",
        &["base", "acp-cur"],
        false,
        1_700_000_100,
    );
    fs::write(
        cur_acp_dir.join("meta.json"),
        json!({ "schemaVersion": 1, "cwd": ws_str, "title": "Race Cur" }).to_string(),
    )
    .unwrap();

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 100, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // Spawn TWO sync processes concurrently -> FileLock must serialize them with ZERO duplicates!
    let c1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity,cursor",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let c2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity,cursor",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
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

    // Exact 2 Antigravity DBs per store, exact 2 Cursor sessions per side, exact 2 ACP imports total!
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
    assert_eq!(list_cursor_acp_sids(&cursor_dir).len(), 2);
    assert_eq!(list_cursor_cli_sids(&cursor_dir, &ws_str).len(), 2);
    let imported = mock_state.imported_acp.lock().unwrap().clone();
    assert_eq!(
        imported.len(),
        2,
        "expected 2 unique imports, got {imported:?}"
    );
    let unique_imported: HashSet<String> = imported.iter().cloned().collect();
    assert_eq!(unique_imported.len(), 2);
    let (iss, rev) = parse_auth_log(&auth_log);
    assert_eq!(iss, rev);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_e2e_acp_refresh_flag_and_running_thread_protection() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-refresh");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity-acp" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-20T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-grow', 'p1', 'Growing Chat', 'acpRegistry', 'pt-grow', '2023-11-14T22:13:20Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-grow', 't-grow', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cid-grow\"}}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES ('m-g1', 't-grow', 'user', '2023-11-14T22:13:20Z', '{\"text\":\"q1\"}')",
            [],
        )
        .unwrap();
    }

    // Seed CLI DB with newer mtime & extra steps compared to T3's updated_at (1_700_000_000 = 2023-11-14T22:13:20Z).
    create_ag_db(
        &cli_root,
        "cid-grow",
        &[(1, 3, b"q1"), (15, 3, b"a1"), (1, 3, b"q2")],
        2,
        "default-cli-project",
        Some(&ws_uri),
        1_700_000_200,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        "cid-grow",
        "Growing Chat",
        3,
        &ws_json,
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2023-11-14T22:16:40Z",
    );

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // 1. Default sync (without --refresh-acp-threads): reports out_of_date=1, ZERO delete/import RPCs!
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out1.status.success());
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(rep1["antigravity_t3_import"]["out_of_date"], 1);
    assert_eq!(rep1["antigravity_t3_import"]["imported"], 0);
    assert_eq!(rep1["antigravity_t3_import"]["refreshed"], 0);
    assert!(mock_state.deleted_threads.lock().unwrap().is_empty());
    assert!(parse_auth_log(&auth_log).0.is_empty());

    // 2. Mark `t-grow` as currently running -> --refresh-acp-threads MUST NOT delete or refresh it!
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('r-active', 't-grow', 'running', NULL)",
            [],
        )
        .unwrap();
    }
    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--refresh-acp-threads",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(rep2["antigravity_t3_import"]["refreshed"], 0);
    assert!(mock_state.deleted_threads.lock().unwrap().is_empty());

    // 3. Complete the run -> --refresh-acp-threads deletes `t-grow` once and re-imports once (0 duplicates!).
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute(
            "UPDATE orchestration_v2_projection_runs SET status = 'completed', completed_at = '2026-12-28T00:00:00Z' WHERE run_id = 'r-active'",
            [],
        )
        .unwrap();
    }
    let out3 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--refresh-acp-threads",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out3.status.success());
    let rep3: Value = serde_json::from_slice(&out3.stdout).unwrap();
    assert_eq!(rep3["antigravity_t3_import"]["refreshed"], 1);
    assert_eq!(
        mock_state.deleted_threads.lock().unwrap().as_slice(),
        &["t-grow"]
    );
    assert_eq!(
        mock_state.imported_acp.lock().unwrap().as_slice(),
        &["cid-grow"]
    );

    // 4. Follow-up sync with --refresh-acp-threads is immediately steady-state (0 refreshed, 0 RPCs!).
    let out4 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--refresh-acp-threads",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out4.status.success());
    let rep4: Value = serde_json::from_slice(&out4.stdout).unwrap();
    assert_eq!(rep4["antigravity_t3_import"]["refreshed"], 0);
    assert_eq!(rep4["antigravity_t3_import"]["imported"], 0);
    let (iss, rev) = parse_auth_log(&auth_log);
    assert_eq!(iss.len(), 1);
    assert_eq!(iss, rev);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_e2e_antigravity_ide_continuation_of_t3_handoff_thread_forks_into_two_t3_threads() {
    // Reproduces the exact `pstack and t3` scenario:
    // 1. Live T3 thread `t-pstack` ("pstack and t3") has T3 runs (`total_runs > 0`) and its
    //    backing Antigravity CLI session `cid-pstack` starts with a T3 Context Handoff marker
    //    (`Provider context handoff. Thread: t-pstack`) and generic title
    //    `Configure T3 Code interaction mode`.
    // 2. User continues chatting in Antigravity IDE (`ide-pstack`) after syncing.
    // 3. Sync MUST NOT silently overwrite `cid-pstack` underneath `t-pstack`; instead it keeps
    //    `cid-pstack` untouched for `t-pstack`, forks the progressed IDE copy onto a fresh CLI
    //    UUID titled `pstack and t3 (antigravity-ide)`, and imports that fork into T3 Code as a
    //    second thread (without being suppressed by the inherited step-0 handoff marker!).
    // 4. Subsequent IDE edits, T3 edits, repeated syncs, and state.json resets MUST stay at
    //    exact 2 DBs per store and exact 2 T3 threads (zero duplicates of duplicates!).
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-pstack-div");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let ide_root = fake_home.join(".gemini").join("antigravity");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(ide_root.join("conversations")).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity-acp" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let cli_cid = "9f699364-9c3a-48a7-9c5a-0b62d4cdc8a7";
    let ide_cid = derive_ide_cid(cli_cid);
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack', 'p1', 'pstack and t3', 'acpRegistry', 'pt-pstack', '2026-12-29T06:13:35Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-pstack', 't-pstack', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": cli_cid}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES ('m-1', 't-pstack', 'user', '2026-12-29T06:13:35Z', '{\"text\":\"rewrite in rust\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('run-17', 't-pstack', 'completed', '2026-12-29T06:13:35Z')",
            [],
        )
        .unwrap();
    }

    // Seed CLI DB starting with a T3 Context Handoff marker pointing to `t-pstack`.
    let handoff_step0 = b"Provider context handoff. Thread: t-pstack. Covered app runs: 1-7.";
    create_ag_db(
        &cli_root,
        cli_cid,
        &[(14, 3, handoff_step0), (15, 3, b"rust rewrite complete")],
        2,
        "default-cli-project",
        Some(&ws_uri),
        1_700_000_000,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        cli_cid,
        "Configure T3 Code interaction mode",
        2,
        &ws_json,
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-29T06:13:35Z",
    );

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let state_file = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");

    // Sync #1: copies CLI -> IDE cleanly, 0 forks, 0 new T3 imports.
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(
        rep1["antigravity_sync"]["synced"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        rep1["antigravity_sync"]["forked"].as_array().unwrap().len(),
        0
    );
    assert_eq!(rep1["antigravity_t3_import"]["imported"], 0);
    assert_eq!(list_ag_db_stems(&ide_root), vec![ide_cid.clone()]);

    // User continues chatting in Antigravity IDE (`ide_cid`) while `t-pstack` (`cli_cid`) has T3 runs!
    append_ag_step(
        &ide_root,
        &ide_cid,
        2,
        14,
        b"Add edge-case tests",
        1_700_000_200,
    );
    append_ag_step(
        &ide_root,
        &ide_cid,
        3,
        15,
        b"Added 16 edge-case tests",
        1_700_000_201,
    );

    // Sync #2: MUST protect `cli_cid` (staying at 2 steps for `t-pstack`), fork `ide_cid` to a
    // new CLI UUID titled `pstack and t3 (antigravity-ide)`, and import it as a SECOND T3 thread!
    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(
        rep2["antigravity_sync"]["forked"].as_array().unwrap().len(),
        2
    );
    assert_eq!(rep2["antigravity_t3_import"]["imported"], 1);
    let imp2 = rep2["antigravity_t3_import"]["imported_threads"]
        .as_array()
        .unwrap();
    assert_eq!(imp2.len(), 1);
    assert_eq!(imp2[0]["title"], "pstack and t3 (antigravity-ide)");
    let forked_cli_cid = imp2[0]["sessionId"].as_str().unwrap().to_string();
    assert_ne!(forked_cli_cid, cli_cid);

    // Original `cli_cid` MUST still have 2 steps (NOT mutated underneath `t-pstack`!).
    let orig_cli_insp = inspect_antigravity_db_uncached(
        &cli_root.join("conversations").join(format!("{cli_cid}.db")),
        None,
        false,
    )
    .unwrap();
    assert_eq!(orig_cli_insp.step_count, 2);
    // Forked `forked_cli_cid` MUST have all 4 steps (including the IDE continuation!).
    let fork_cli_insp = inspect_antigravity_db_uncached(
        &cli_root
            .join("conversations")
            .join(format!("{forked_cli_cid}.db")),
        None,
        false,
    )
    .unwrap();
    assert_eq!(fork_cli_insp.step_count, 4);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);

    // Further IDE turn on `ide_cid` updates `forked_cli_cid` in place (since the newly imported T3
    // thread has total_runs == 0) WITHOUT creating a 3rd fork or a 3rd T3 thread!
    append_ag_step(&ide_root, &ide_cid, 4, 14, b"Move tools/", 1_700_000_400);
    let out3 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out3.status.success());
    let rep3: Value = serde_json::from_slice(&out3.stdout).unwrap();
    assert_eq!(
        rep3["antigravity_sync"]["forked"].as_array().unwrap().len(),
        0
    );
    assert_eq!(
        rep3["antigravity_sync"]["synced"].as_array().unwrap().len(),
        1
    );
    assert_eq!(rep3["antigravity_t3_import"]["imported"], 0);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);

    // Further T3 turn on `t-pstack` (`cli_cid`) syncs to its paired IDE fork WITHOUT creating a 3rd fork!
    append_ag_step(&cli_root, cli_cid, 2, 14, b"T3 follow-up", 1_700_000_500);
    let out4 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out4.status.success());
    let rep4: Value = serde_json::from_slice(&out4.stdout).unwrap();
    assert_eq!(
        rep4["antigravity_sync"]["forked"].as_array().unwrap().len(),
        0
    );
    assert_eq!(
        rep4["antigravity_sync"]["synced"].as_array().unwrap().len(),
        1
    );
    assert_eq!(rep4["antigravity_t3_import"]["imported"], 0);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);

    // Delete state.json and sync twice -> MUST stay at exact 2 DBs per store and exact 2 T3 threads!
    fs::remove_file(&state_file).unwrap();
    let _ = fs::remove_file(format!("{}-wal", state_file.display()));
    let _ = fs::remove_file(format!("{}-shm", state_file.display()));
    for _ in 0..2 {
        let out = hermetic_bin_cmd(bin, &fake_home, &path_env)
            .args([
                "--base-dir",
                &base_dir.to_string_lossy(),
                "sync",
                "--from",
                "antigravity",
                "--to",
                "t3",
                "--mode",
                "two-way",
                "--same-family-only",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            rep["antigravity_sync"]["forked"].as_array().unwrap().len(),
            0
        );
        assert_eq!(
            rep["antigravity_sync"]["synced"].as_array().unwrap().len(),
            0
        );
        assert_eq!(rep["antigravity_t3_import"]["imported"], 0);
    }
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
    assert_eq!(mock_state.imported_acp.lock().unwrap().len(), 1);
    let (iss, rev) = parse_auth_log(&auth_log);
    assert_eq!(iss.len(), 1);
    assert_eq!(iss, rev);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_e2e_cursor_cli_continuation_of_t3_handoff_thread_forks_into_two_t3_threads() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-cursor-t3-div");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let cursor_dir = fake_home.join(".cursor");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);

    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_cursor_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Cursor Agent CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agent", "agentId": "cursor" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let sid = "cur-t3-live";
    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-cur-live', 'p1', 'Cursor Feature', 'acpRegistry', 'pt-cur', '2026-12-29T06:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-cur', 't-cur-live', 'acpRegistry', 'acpRegistry_cursor_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": sid}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES ('m-1', 't-cur-live', 'user', '2026-12-29T06:00:00Z', '{\"text\":\"base\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('r-1', 't-cur-live', 'completed', '2026-12-29T06:00:00Z')",
            [],
        )
        .unwrap();
    }

    let handoff_turn = "Provider context handoff. Thread: t-cur-live. Covered app runs: 1-2.";
    let acp_dir = cursor_dir.join("acp-sessions").join(sid);
    create_cursor_db(
        &acp_dir.join("store.db"),
        sid,
        "Cursor Feature",
        &[handoff_turn],
        false,
        1_700_000_000,
    );
    fs::write(
        acp_dir.join("meta.json"),
        json!({ "schemaVersion": 1, "cwd": ws_str, "title": "Cursor Feature" }).to_string(),
    )
    .unwrap();

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let state_file = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");

    // Sync #1 copies ACP -> CLI cleanly.
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "cursor",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out1.status.success());

    // User continues in Cursor CLI while `t-cur-live` has T3 runs (`total_runs == 1`)!
    let cli_db = cursor_dir
        .join("chats")
        .join(cursor_cwd_md5(&ws_str))
        .join(sid)
        .join("store.db");
    create_cursor_db(
        &cli_db,
        sid,
        "Cursor Feature",
        &[handoff_turn, "CLI continuation turn"],
        false,
        1_700_000_200,
    );

    // Sync #2 MUST leave `acp/cur-t3-live` untouched at 1 turn, fork CLI's 2-turn copy onto a
    // new ACP UUID, and import that fork as a SECOND T3 thread (bypassing handoff_owner)!
    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "cursor",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(rep2["cursor_sync"]["forked"].as_array().unwrap().len(), 1);
    assert_eq!(rep2["cursor_t3_import"]["imported"], 1);
    assert_eq!(
        rep2["cursor_t3_import"]["imported_threads"][0]["title"],
        "Cursor Feature (cursor-cli)"
    );
    assert_eq!(list_cursor_acp_sids(&cursor_dir).len(), 2);
    assert_eq!(list_cursor_cli_sids(&cursor_dir, &ws_str).len(), 2);
    let orig_acp = decode_cursor_store_db(&acp_dir.join("store.db"), true).unwrap();
    assert_eq!(orig_acp.turn_count, 1);

    // Repeated sync AND state reset MUST stay at exact 2 sessions per side and 0 new imports!
    fs::remove_file(&state_file).unwrap();
    let _ = fs::remove_file(format!("{}-wal", state_file.display()));
    let _ = fs::remove_file(format!("{}-shm", state_file.display()));
    for _ in 0..2 {
        let out = hermetic_bin_cmd(bin, &fake_home, &path_env)
            .args([
                "--base-dir",
                &base_dir.to_string_lossy(),
                "sync",
                "--from",
                "cursor",
                "--to",
                "t3",
                "--mode",
                "two-way",
                "--same-family-only",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(rep["cursor_sync"]["forked"].as_array().unwrap().len(), 0);
        assert_eq!(rep["cursor_sync"]["synced"].as_array().unwrap().len(), 0);
        assert_eq!(rep["cursor_t3_import"]["imported"], 0);
    }
    assert_eq!(mock_state.imported_acp.lock().unwrap().len(), 1);
    let (iss, rev) = parse_auth_log(&auth_log);
    assert_eq!(iss.len(), 1);
    assert_eq!(iss, rev);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

fn read_summary_title_and_pb_title(
    store_root: &Path,
    cid: &str,
) -> (String, i64, Option<String>, Option<String>, Option<u64>) {
    let con = Connection::open(store_root.join("conversation_summaries.db")).unwrap();
    let (title, step_count, raw): (String, i64, Vec<u8>) = con
        .query_row(
            "SELECT title, step_count, raw_summary FROM conversation_summaries WHERE conversation_id = ?1",
            [cid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let fields = decode_fields(&raw).unwrap();
    let pb_title = fields
        .iter()
        .find(|f| f.field_num == 1 && f.wire_type == 2)
        .and_then(|f| std::str::from_utf8(&f.raw).ok())
        .map(ToString::to_string);
    let pb_f15_title = fields
        .iter()
        .find(|f| f.field_num == 15 && f.wire_type == 2)
        .and_then(|f| decode_fields(&f.raw).ok())
        .and_then(|subs| {
            subs.into_iter()
                .find(|sf| sf.field_num == 1 && sf.wire_type == 2)
                .and_then(|sf| String::from_utf8(sf.raw).ok())
        });
    let pb_steps = fields
        .iter()
        .find(|f| f.field_num == 2 && f.wire_type == 0)
        .and_then(|f| decode_varint(&f.raw));
    (title, step_count, pb_title, pb_f15_title, pb_steps)
}

fn build_step_meta_blob(cascade_id: &str, epoch_secs: u64) -> Vec<u8> {
    let mut sec_v = Vec::new();
    encode_varint(epoch_secs, &mut sec_v);
    let ts_blob = encode_fields(&[PbField {
        field_num: 1,
        wire_type: 0,
        raw: sec_v,
    }]);
    let f20_blob = encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: b"traj-step".to_vec(),
        },
        PbField {
            field_num: 4,
            wire_type: 2,
            raw: cascade_id.as_bytes().to_vec(),
        },
    ]);
    encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: ts_blob,
        },
        PbField {
            field_num: 20,
            wire_type: 2,
            raw: f20_blob,
        },
    ])
}

fn create_ag_db_with_step_meta(
    store_root: &Path,
    cid: &str,
    steps: &[(i64, i64, &[u8], &[u8])],
    source: i64,
    project_id: &str,
    workspace_uri: Option<&str>,
    mtime: i64,
) -> PathBuf {
    let conv_dir = store_root.join("conversations");
    fs::create_dir_all(&conv_dir).unwrap();
    let db_path = conv_dir.join(format!("{cid}.db"));
    let con = Connection::open(&db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE trajectory_meta (trajectory_id TEXT, cascade_id TEXT, trajectory_type INTEGER, source INTEGER, PRIMARY KEY (trajectory_id));
         CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL DEFAULT 0, status INTEGER NOT NULL DEFAULT 0, metadata BLOB, step_payload BLOB);
         CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
         CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB);",
    )
    .unwrap();
    con.execute(
        "INSERT INTO trajectory_meta VALUES (?1, ?2, 4, ?3)",
        rusqlite::params![format!("traj-{cid}"), cid, source],
    )
    .unwrap();
    for (idx, (step_type, status, meta, payload)) in steps.iter().enumerate() {
        con.execute(
            "INSERT INTO steps VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![idx as i64, step_type, status, meta, payload],
        )
        .unwrap();
        con.execute(
            "INSERT INTO gen_metadata VALUES (?1, ?2)",
            rusqlite::params![idx as i64, b"gen"],
        )
        .unwrap();
    }
    let mut meta_fields = vec![
        PbField {
            field_num: 6,
            wire_type: 2,
            raw: cid.as_bytes().to_vec(),
        },
        PbField {
            field_num: 18,
            wire_type: 2,
            raw: project_id.as_bytes().to_vec(),
        },
    ];
    if let Some(ws) = workspace_uri {
        let nested = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: ws.as_bytes().to_vec(),
        }]);
        meta_fields.push(PbField {
            field_num: 9,
            wire_type: 2,
            raw: nested,
        });
    }
    let meta_blob = encode_fields(&meta_fields);
    con.execute(
        "INSERT INTO trajectory_metadata_blob VALUES ('main', ?1)",
        [&meta_blob],
    )
    .unwrap();
    drop(con);
    backdate(&db_path, mtime);
    db_path
}

#[test]
fn test_raw_summary_patch_title_step_count_idle_and_step_meta_extractors() {
    let view_ts_raw = vec![0x08, 0x84, 0xf4, 0xcd, 0xd9, 0x06];
    let orig_f15 = encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: b"Configure T3 Code interaction mode".to_vec(),
        },
        PbField {
            field_num: 7,
            wire_type: 2,
            raw: view_ts_raw.clone(),
        },
    ]);
    let mut steps_900 = Vec::new();
    encode_varint(900, &mut steps_900);
    let mut lu_879 = Vec::new();
    encode_varint(879, &mut lu_879);
    let raw_sum = encode_fields(&[
        PbField {
            field_num: 1,
            wire_type: 2,
            raw: b"Configure T3 Code interaction mode".to_vec(),
        },
        PbField {
            field_num: 2,
            wire_type: 0,
            raw: steps_900,
        },
        PbField {
            field_num: 4,
            wire_type: 2,
            raw: b"old-traj".to_vec(),
        },
        PbField {
            field_num: 5,
            wire_type: 0,
            raw: vec![2], // RUNNING
        },
        PbField {
            field_num: 15,
            wire_type: 2,
            raw: orig_f15,
        },
        PbField {
            field_num: 16,
            wire_type: 0,
            raw: lu_879,
        },
        PbField {
            field_num: 20,
            wire_type: 0,
            raw: vec![17],
        },
        PbField {
            field_num: 21,
            wire_type: 0,
            raw: vec![1],
        },
        PbField {
            field_num: 26,
            wire_type: 0,
            raw: vec![1],
        },
    ]);

    let patched = rewrite_raw_summary_patch(
        &raw_sum,
        &RawSummaryPatch {
            project_id: Some("proj-ws"),
            clear_cli_source: true,
            root_conversation_id: Some("fork-cid"),
            trajectory_id: Some("fork-traj"),
            title: Some("pstack and t3 (antigravity-ide)"),
            step_count: Some(764),
            last_user_step_idx: Some(734),
            set_idle_status: true,
        },
    )
    .unwrap();
    let fields = decode_fields(&patched).unwrap();
    assert!(
        fields
            .iter()
            .any(|f| f.field_num == 1 && f.raw == b"pstack and t3 (antigravity-ide)")
    );
    assert!(
        fields
            .iter()
            .any(|f| f.field_num == 2 && decode_varint(&f.raw) == Some(764))
    );
    assert!(
        fields
            .iter()
            .any(|f| f.field_num == 5 && decode_varint(&f.raw) == Some(1))
    );
    assert!(
        fields
            .iter()
            .any(|f| f.field_num == 16 && decode_varint(&f.raw) == Some(734))
    );
    assert!(!fields.iter().any(|f| matches!(f.field_num, 20 | 21 | 26)));
    let f15 = fields.iter().find(|f| f.field_num == 15).unwrap();
    let sub15 = decode_fields(&f15.raw).unwrap();
    assert!(
        sub15
            .iter()
            .any(|sf| sf.field_num == 1 && sf.raw == b"pstack and t3 (antigravity-ide)")
    );
    assert!(
        sub15
            .iter()
            .any(|sf| sf.field_num == 7 && sf.raw == view_ts_raw)
    );

    let step_meta = build_step_meta_blob("62dad856-e59d-5a9d-b303-473d17aac161", 1_798_530_069);
    assert_eq!(
        extract_step_cascade_id(&step_meta, &[]).as_deref(),
        Some("62dad856-e59d-5a9d-b303-473d17aac161")
    );
    assert_eq!(
        extract_step_timestamp_secs(&step_meta),
        Some(1_798_530_069.0)
    );
    let payload_fallback = encode_fields(&[PbField {
        field_num: 5,
        wire_type: 2,
        raw: step_meta,
    }]);
    assert_eq!(
        extract_step_cascade_id(&[], &payload_fallback).as_deref(),
        Some("62dad856-e59d-5a9d-b303-473d17aac161")
    );
}

#[test]
fn test_e2e_antigravity_fused_ide_divergence_recovery_and_no_duplicates_of_duplicates() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-ag-fused-recovery");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let ide_root = fake_home.join(".gemini").join("antigravity");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(ide_root.join("annotations")).unwrap();
    fs::create_dir_all(cli_root.join("annotations")).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);
    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // Thread 1 (pstack and t3): ALREADY fused — CLI/IDE both have T3 steps 0..1, injected IDE
    // steps 2..3 (originating from `ide_cid`), then subsequent T3 steps 4..5 (`cli_cid`)!
    let cli_cid = "9f699364-9c3a-48a7-9c5a-0b62d4cdc8a7";
    let ide_cid = derive_ide_cid(cli_cid);
    // Thread 2 (normal IDE -> T3 import): IDE steps 0..1 BEFORE T3 steps 2..3 -> MUST NOT trigger!
    let norm_cli_cid = "0a86ab95-c94a-53fc-976c-d1ab51fedb5a";
    let norm_ide_cid = derive_ide_cid(norm_cli_cid);

    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack', 'p1', 'pstack and t3', 'acpRegistry', 'pt-pstack', '2026-12-29T08:56:13Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-pstack', 't-pstack', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": cli_cid}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('run-20', 't-pstack', 'completed', '2026-12-29T08:56:13Z')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-norm', 'p1', 'Normal IDE Import', 'acpRegistry', 'pt-norm', '2026-12-28T16:27:39Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-norm', 't-norm', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": norm_cli_cid}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('run-n1', 't-norm', 'completed', '2026-12-28T16:27:39Z')",
            [],
        )
        .unwrap();
    }

    let m_cli_0 = build_step_meta_blob(cli_cid, 1_798_478_925);
    let m_ide_2 = build_step_meta_blob(&ide_cid, 1_798_528_055);
    let m_cli_4 = build_step_meta_blob(cli_cid, 1_798_531_291);
    let handoff_p0 = b"<t3_code_instructions>Provider context handoff. Thread: t-pstack.";
    let fused_steps: Vec<(i64, i64, &[u8], &[u8])> = vec![
        (14, 3, &m_cli_0, handoff_p0),
        (15, 3, &m_cli_0, b"rust rewrite complete"),
        (14, 3, &m_ide_2, b"Add edge-case tests in IDE"),
        (15, 3, &m_ide_2, b"Added edge-case tests"),
        (14, 3, &m_cli_4, b"<t3_code_instructions>commit and push"),
        (15, 3, &m_cli_4, b"committed and pushed"),
    ];
    for (root, cid, app_dir, src_num, src_str) in [
        (
            &cli_root,
            cli_cid,
            "antigravity-cli",
            2,
            "CORTEX_TRAJECTORY_SOURCE_CLI",
        ),
        (&ide_root, ide_cid.as_str(), "antigravity", 1, ""),
    ] {
        create_ag_db_with_step_meta(
            root,
            cid,
            &fused_steps,
            src_num,
            "proj-ws",
            Some(&ws_uri),
            1_700_000_000,
        );
        upsert_ag_summary(
            root,
            app_dir,
            cid,
            "Configure T3 Code interaction mode",
            6,
            &ws_json,
            "proj-ws",
            src_str,
            "CASCADE_RUN_STATUS_IDLE",
            0,
            "2026-12-29T08:56:13Z",
        );
        fs::write(
            root.join("annotations").join(format!("{cid}.pbtxt")),
            "title:\"Configure T3 Code interaction mode\"  last_user_view_time:{seconds:1798535022}\n",
        )
        .unwrap();
    }

    // Seed normal IDE-originated -> T3-continued chat (MUST NOT false-trigger).
    let m_n_ide = build_step_meta_blob(&norm_ide_cid, 1_798_400_000);
    let m_n_cli = build_step_meta_blob(norm_cli_cid, 1_798_450_000);
    let norm_steps: Vec<(i64, i64, &[u8], &[u8])> = vec![
        (14, 3, &m_n_ide, b"Initial IDE prompt"),
        (15, 3, &m_n_ide, b"Initial IDE reply"),
        (14, 3, &m_n_cli, b"<t3_code_instructions>Follow up in T3"),
        (15, 3, &m_n_cli, b"Follow up reply"),
    ];
    for (root, cid, app_dir, src_num, src_str) in [
        (
            &cli_root,
            norm_cli_cid,
            "antigravity-cli",
            2,
            "CORTEX_TRAJECTORY_SOURCE_CLI",
        ),
        (&ide_root, norm_ide_cid.as_str(), "antigravity", 1, ""),
    ] {
        create_ag_db_with_step_meta(
            root,
            cid,
            &norm_steps,
            src_num,
            "proj-ws",
            Some(&ws_uri),
            1_700_000_000,
        );
        upsert_ag_summary(
            root,
            app_dir,
            cid,
            "Normal IDE Import",
            4,
            &ws_json,
            "proj-ws",
            src_str,
            "CASCADE_RUN_STATUS_IDLE",
            0,
            "2026-12-28T16:27:39Z",
        );
    }

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let state_file = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");

    // Sync #1: MUST recover the exact 4-step IDE branch into BOTH IDE and CLI, normalize `ide_cid`
    // title to `pstack and t3`, import the recovered fork into T3 Code, and NOT touch `norm_cli_cid`!
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    let forks1 = rep1["antigravity_sync"]["forked"].as_array().unwrap();
    assert_eq!(forks1.len(), 1, "rep1={rep1}");
    assert_eq!(forks1[0]["recovered_fused_divergence"], true);
    assert_eq!(forks1[0]["step_count"], 4);
    assert_eq!(forks1[0]["title"], "pstack and t3 (antigravity-ide)");
    let rec_cli_cid = forks1[0]["cli_conversation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let rec_ide_cid = forks1[0]["ide_conversation_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(rec_ide_cid, derive_ide_cid(&rec_cli_cid));

    // T3 Code imported the recovered fork (bypassing handoff_owner suppression)!
    assert_eq!(rep1["antigravity_t3_import"]["imported"], 1);
    assert_eq!(
        rep1["antigravity_t3_import"]["imported_threads"][0]["sessionId"],
        rec_cli_cid
    );
    assert_eq!(
        rep1["antigravity_t3_import"]["imported_threads"][0]["title"],
        "pstack and t3 (antigravity-ide)"
    );

    // Verify trimmed DB has exact 4 steps AND companion `gen_metadata` trimmed to 4 rows!
    for (root, cid) in [(&cli_root, &rec_cli_cid), (&ide_root, &rec_ide_cid)] {
        let dbp = root.join("conversations").join(format!("{cid}.db"));
        let con = Connection::open(&dbp).unwrap();
        let sc: i64 = con
            .query_row("SELECT COUNT(*) FROM steps", [], |r| r.get(0))
            .unwrap();
        let gm: i64 = con
            .query_row("SELECT COUNT(*) FROM gen_metadata", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sc, 4);
        assert_eq!(gm, 4);
        let (sql_t, sql_sc, pb_t, pb_f15_t, pb_sc) = read_summary_title_and_pb_title(root, cid);
        assert_eq!(sql_t, "pstack and t3 (antigravity-ide)");
        assert_eq!(sql_sc, 4);
        assert_eq!(pb_t.as_deref(), Some("pstack and t3 (antigravity-ide)"));
        assert_eq!(pb_f15_t.as_deref(), Some("pstack and t3 (antigravity-ide)"));
        assert_eq!(pb_sc, Some(4));
        let ann =
            fs::read_to_string(root.join("annotations").join(format!("{cid}.pbtxt"))).unwrap();
        assert!(
            ann.contains("title:\"pstack and t3 (antigravity-ide)\""),
            "ann={ann}"
        );
        assert!(
            ann.contains("last_user_view_time:{seconds:1798535022}"),
            "ann={ann}"
        );
    }

    // Verify original IDE copy `ide_cid` was ALSO normalized from generic title -> `pstack and t3`!
    let (orig_sql_t, _, orig_pb_t, orig_f15_t, _) =
        read_summary_title_and_pb_title(&ide_root, &ide_cid);
    assert_eq!(orig_sql_t, "pstack and t3");
    assert_eq!(orig_pb_t.as_deref(), Some("pstack and t3"));
    assert_eq!(orig_f15_t.as_deref(), Some("pstack and t3"));
    let orig_ann = fs::read_to_string(
        ide_root
            .join("annotations")
            .join(format!("{ide_cid}.pbtxt")),
    )
    .unwrap();
    assert!(
        orig_ann.contains("title:\"pstack and t3\""),
        "orig_ann={orig_ann}"
    );
    // Verify `agyhub_summaries_proto.pb` contains BOTH `ide_cid` (`pstack and t3`) and `rec_ide_cid`!
    let hub_pb = fs::read(ide_root.join("agyhub_summaries_proto.pb")).unwrap();
    let hub_str = String::from_utf8_lossy(&hub_pb);
    assert!(hub_str.contains(&rec_ide_cid));
    assert!(hub_str.contains("pstack and t3 (antigravity-ide)"));
    assert!(hub_str.contains(&ide_cid));

    // Sync #2 (steady state): ZERO forks, ZERO syncs, ZERO imports!
    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(
        rep2["antigravity_sync"]["forked"].as_array().unwrap().len(),
        0
    );
    assert_eq!(
        rep2["antigravity_sync"]["synced"].as_array().unwrap().len(),
        0
    );
    assert_eq!(rep2["antigravity_t3_import"]["imported"], 0);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 3);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 3);

    // Adversarial test: delete state.json, add another T3 run to `cli_cid` AND add a T3 run +
    // step (with `rec_cli_cid`) to the recovered fork `rec_cli_cid` itself -> MUST NOT re-fork!
    fs::remove_file(&state_file).unwrap();
    let _ = fs::remove_file(format!("{}-wal", state_file.display()));
    let _ = fs::remove_file(format!("{}-shm", state_file.display()));
    {
        let m_cli_6 = build_step_meta_blob(cli_cid, 1_798_540_000);
        let con =
            Connection::open(cli_root.join("conversations").join(format!("{cli_cid}.db"))).unwrap();
        con.execute(
            "INSERT INTO steps VALUES (6, 14, 3, ?1, ?2)",
            rusqlite::params![&m_cli_6, b"<t3_code_instructions>later T3 turn"],
        )
        .unwrap();
        drop(con);
        backdate(
            &cli_root.join("conversations").join(format!("{cli_cid}.db")),
            1_700_000_500,
        );

        let m_rec_4 = build_step_meta_blob(&rec_cli_cid, 1_798_541_000);
        let rcon = Connection::open(
            cli_root
                .join("conversations")
                .join(format!("{rec_cli_cid}.db")),
        )
        .unwrap();
        rcon.execute(
            "INSERT INTO steps VALUES (4, 14, 3, ?1, ?2)",
            rusqlite::params![&m_rec_4, b"<t3_code_instructions>run on forked thread"],
        )
        .unwrap();
        drop(rcon);
        backdate(
            &cli_root
                .join("conversations")
                .join(format!("{rec_cli_cid}.db")),
            1_700_000_600,
        );

        let tcon = Connection::open(&t3_db).unwrap();
        let fork_tid = format!("thread:imp:acpRegistry_antigravity_cli_acp:{rec_cli_cid}");
        tcon.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('run-fork-1', ?1, 'completed', '2026-12-29T09:10:00Z')",
            [&fork_tid],
        )
        .unwrap();
    }
    for _ in 0..2 {
        let out = hermetic_bin_cmd(bin, &fake_home, &path_env)
            .args([
                "--base-dir",
                &base_dir.to_string_lossy(),
                "sync",
                "--from",
                "antigravity",
                "--to",
                "t3",
                "--mode",
                "two-way",
                "--same-family-only",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            rep["antigravity_sync"]["forked"].as_array().unwrap().len(),
            0,
            "rep={rep}"
        );
        assert_eq!(rep["antigravity_t3_import"]["imported"], 0);
    }
    assert_eq!(list_ag_db_stems(&ide_root).len(), 3);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 3);
    assert_eq!(mock_state.imported_acp.lock().unwrap().len(), 1);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_e2e_superseded_historical_t3_session_ide_continuation_forks_into_t3() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-ag-superseded-fork");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let ide_root = fake_home.join(".gemini").join("antigravity");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(&ide_root).unwrap();
    fs::create_dir_all(&cli_root).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);
    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // `t-pstack` has active_provider_thread_id pointing to `cur_cli_cid`, while `old_cli_cid`
    // is a superseded historical session (`is_current_native == false`) recorded in provider_turns.
    let old_cli_cid = "0a86ab95-c94a-53fc-976c-d1ab51fedb5a";
    let old_ide_cid = derive_ide_cid(old_cli_cid);
    let cur_cli_cid = "9f699364-9c3a-48a7-9c5a-0b62d4cdc8a7";

    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack', 'p1', 'pstack and t3', 'acpRegistry', 'pt-cur', '2026-12-29T06:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-cur', 't-pstack', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": cur_cli_cid}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_turns VALUES (?1, 't-pstack')",
            [format!("provider-turn:provider:acpRegistry:native-turn:provider-instance%3AacpRegistry_antigravity_cli_acp%3A{old_cli_cid}%3Aturn%3A1")],
        )
        .unwrap();
    }

    // Seed old_cli_cid (2 steps) and old_ide_cid (progressed to 4 steps in IDE!).
    create_ag_db(
        &cli_root,
        old_cli_cid,
        &[(14, 3, b"old turn 1"), (15, 3, b"old reply 1")],
        2,
        "proj-ws",
        Some(&ws_uri),
        1_700_000_000,
    );
    upsert_ag_summary(
        &cli_root,
        "antigravity-cli",
        old_cli_cid,
        "pstack and t3",
        2,
        &ws_json,
        "proj-ws",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-28T16:27:39Z",
    );
    create_ag_db(
        &ide_root,
        &old_ide_cid,
        &[
            (14, 3, b"old turn 1"),
            (15, 3, b"old reply 1"),
            (14, 3, b"continued old IDE chat"),
            (15, 3, b"continued old IDE reply"),
        ],
        1,
        "proj-ws",
        Some(&ws_uri),
        1_700_000_200,
    );
    upsert_ag_summary(
        &ide_root,
        "antigravity",
        &old_ide_cid,
        "pstack and t3",
        4,
        &ws_json,
        "proj-ws",
        "",
        "CASCADE_RUN_STATUS_IDLE",
        0,
        "2026-12-29T07:00:00Z",
    );

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // Sync MUST protect superseded `old_cli_cid` (not overwrite it where T3 would ignore it!)
    // and fork `old_ide_cid` into a fresh CLI UUID that imports into T3 Code!
    let out = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rep: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        rep["antigravity_sync"]["forked"].as_array().unwrap().len(),
        2,
        "rep={rep}"
    );
    assert_eq!(rep["antigravity_t3_import"]["imported"], 1);
    assert_eq!(
        rep["antigravity_t3_import"]["imported_threads"][0]["title"],
        "pstack and t3 (antigravity-ide)"
    );
    let old_cli_after = inspect_antigravity_db_uncached(
        &cli_root
            .join("conversations")
            .join(format!("{old_cli_cid}.db")),
        None,
        false,
    )
    .unwrap();
    assert_eq!(old_cli_after.step_count, 2);

    // Verify BOTH IDE chats have distinct non-generic titles in SQL, raw_summary protobuf, and annotations!
    let (ide_sql_t, ide_sql_sc, ide_pb_t, ide_f15_t, ide_pb_sc) =
        read_summary_title_and_pb_title(&ide_root, &old_ide_cid);
    assert_eq!(ide_sql_t, "pstack and t3 (antigravity-ide)");
    assert_eq!(ide_sql_sc, 4);
    assert_eq!(ide_pb_t.as_deref(), Some("pstack and t3 (antigravity-ide)"));
    assert_eq!(
        ide_f15_t.as_deref(),
        Some("pstack and t3 (antigravity-ide)")
    );
    assert_eq!(ide_pb_sc, Some(4));

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}

#[test]
fn test_e2e_antigravity_compaction_does_not_duplicate_recovered_fused_fork() {
    let bin = env!("CARGO_BIN_EXE_agent-chat-sync");
    let tmp = TempDir::new("e2e-ag-compaction-fused");
    let fake_home = tmp.path().join("home");
    let base_dir = fake_home.join(".t3");
    let userdata = base_dir.join("userdata");
    let ide_root = fake_home.join(".gemini").join("antigravity");
    let cli_root = fake_home.join(".gemini").join("antigravity-cli");
    let ws_dir = tmp.path().join("ws");
    fs::create_dir_all(&userdata).unwrap();
    fs::create_dir_all(ide_root.join("annotations")).unwrap();
    fs::create_dir_all(cli_root.join("annotations")).unwrap();
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");
    let ws_json = json!([ws_uri]).to_string();

    let fake_bin = tmp.path().join("bin");
    let auth_log = tmp.path().join("auth.log");
    create_fake_t3_cli(&fake_bin, &auth_log);
    fs::write(
        userdata.join("settings.json"),
        json!({
            "providerInstances": {
                "acpRegistry_antigravity_cli_acp": {
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": { "commandPath": "agy", "agentId": "antigravity" }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // Source fused conversation (`pstack and t3`) AND a pre-existing legacy recovered fork whose
    // UUID came from a pre-compaction `prefix_sha` (NOT from the new `branch_fingerprint`).
    let cli_cid = "9f699364-9c3a-48a7-9c5a-0b62d4cdc8a7";
    let ide_cid = derive_ide_cid(cli_cid);
    let legacy_rec_cli_cid = "8d41b32c-4f00-5286-867a-83ba83d76d01";
    let legacy_rec_ide_cid = derive_ide_cid(legacy_rec_cli_cid);

    let t3_db = userdata.join("statev2.sqlite");
    {
        let con = Connection::open(&t3_db).unwrap();
        con.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, active_provider_thread_id TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
             CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
        )
        .unwrap();
        con.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'ws', ?1, '2026-12-28T00:00:00Z', NULL)",
            [&ws_str],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack', 'p1', 'pstack and t3', 'acpRegistry', 'pt-pstack', '2026-12-29T09:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-pstack', 't-pstack', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": cli_cid}}).to_string()],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('run-20', 't-pstack', 'completed', '2026-12-29T09:00:00Z')",
            [],
        )
        .unwrap();
        // Pre-existing imported T3 thread for the legacy recovered IDE fork!
        con.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pstack-fork', 'p1', 'pstack and t3 (antigravity-ide)', 'acpRegistry', 'pt-fork', '2026-12-29T09:34:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
            [],
        )
        .unwrap();
        con.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-fork', 't-pstack-fork', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', ?1)",
            [json!({"nativeThreadRef": {"nativeId": legacy_rec_cli_cid}}).to_string()],
        )
        .unwrap();
    }

    let m_cli_0 = build_step_meta_blob(cli_cid, 1_798_478_925);
    let m_ide_2 = build_step_meta_blob(&ide_cid, 1_798_528_055);
    let m_cli_4 = build_step_meta_blob(cli_cid, 1_798_531_291);
    let m_cli_6 = build_step_meta_blob(cli_cid, 1_798_545_000);
    let orig_handoff_p0 =
        b"<t3_code_instructions>Provider context handoff. Thread: t-pstack. FULL UNCOMPACTED PAYLOAD";
    let compacted_handoff_p0 =
        b"<t3_code_instructions>Provider context handoff. Thread: t-pstack. COMPACTED";

    // Pre-existing legacy recovered fork still holds the UNCOMPACTED (status=3) 4-step prefix!
    let uncompacted_fork_steps: Vec<(i64, i64, &[u8], &[u8])> = vec![
        (14, 3, &m_cli_0, orig_handoff_p0),
        (15, 3, &m_cli_0, b"full verbose planner response"),
        (14, 3, &m_ide_2, b"Add edge-case tests in IDE"),
        (15, 3, &m_ide_2, b"Added edge-case tests"),
    ];
    for (root, cid, app_dir, src_num, src_str) in [
        (
            &cli_root,
            legacy_rec_cli_cid,
            "antigravity-cli",
            2,
            "CORTEX_TRAJECTORY_SOURCE_CLI",
        ),
        (&ide_root, legacy_rec_ide_cid.as_str(), "antigravity", 1, ""),
    ] {
        create_ag_db_with_step_meta(
            root,
            cid,
            &uncompacted_fork_steps,
            src_num,
            "proj-ws",
            Some(&ws_uri),
            1_700_000_100,
        );
        upsert_ag_summary(
            root,
            app_dir,
            cid,
            "pstack and t3 (antigravity-ide)",
            4,
            &ws_json,
            "proj-ws",
            src_str,
            "CASCADE_RUN_STATUS_IDLE",
            2,
            "2026-12-29T09:33:00Z",
        );
    }

    // Source `cli_cid` was COMPACTED by Antigravity (steps 0..1 status 3 -> 5 CLEARED + shortened
    // payloads) AND progressed with new T3 steps 6..7!
    let compacted_source_steps: Vec<(i64, i64, &[u8], &[u8])> = vec![
        (14, 5, &m_cli_0, compacted_handoff_p0),
        (15, 5, &m_cli_0, b"cleared"),
        (14, 3, &m_ide_2, b"Add edge-case tests in IDE"),
        (15, 3, &m_ide_2, b"Added edge-case tests"),
        (14, 3, &m_cli_4, b"<t3_code_instructions>commit and push"),
        (15, 3, &m_cli_4, b"committed and pushed"),
        (
            14,
            3,
            &m_cli_6,
            b"<t3_code_instructions>post compaction turn",
        ),
        (15, 3, &m_cli_6, b"post compaction reply"),
    ];
    for (root, cid, app_dir, src_num, src_str) in [
        (
            &cli_root,
            cli_cid,
            "antigravity-cli",
            2,
            "CORTEX_TRAJECTORY_SOURCE_CLI",
        ),
        (&ide_root, ide_cid.as_str(), "antigravity", 1, ""),
    ] {
        create_ag_db_with_step_meta(
            root,
            cid,
            &compacted_source_steps,
            src_num,
            "proj-ws",
            Some(&ws_uri),
            1_700_000_200,
        );
        upsert_ag_summary(
            root,
            app_dir,
            cid,
            "pstack and t3",
            8,
            &ws_json,
            "proj-ws",
            src_str,
            "CASCADE_RUN_STATUS_IDLE",
            6,
            "2026-12-29T12:16:00Z",
        );
    }

    // Seed SQLite hub state with links and forked CLI metadata (no prior recovered-fork entry;
    // compaction-invariant branch-fingerprint matching must still recognize the recovered fork!).
    let hub_db = fake_home
        .join(".local")
        .join("share")
        .join("agent-chat-sync")
        .join("sync.sqlite");
    {
        let mut hub = agent_chat_sync::hub_db::HubDb::open(&hub_db).unwrap();
        let state_obj = json!({
            "antigravity_links": {
                ide_cid.clone(): cli_cid,
                legacy_rec_ide_cid.clone(): legacy_rec_cli_cid,
            },
            "antigravity_forked_cli_cids": {
                legacy_rec_cli_cid: {
                    "origin_cid": ide_cid,
                    "origin_cli_cid": cli_cid,
                    "recovered_fused": true,
                    "title": "pstack and t3 (antigravity-ide)",
                }
            },
        });
        hub.save_state_sections(state_obj.as_object().unwrap())
            .unwrap();
    }

    let mock_state = MockT3State::new();
    let stop_flag = Arc::new(Mutex::new(false));
    let (port, srv_handle) =
        spawn_mock_t3_server(t3_db.clone(), 0, mock_state.clone(), stop_flag.clone());
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let path_env = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // Sync #1 (migrates legacy JSON -> sync.sqlite and inspects compacted `cli_cid`):
    // MUST recognize `legacy_rec_cli_cid` as ALREADY recovered -> 0 new forks, 0 new imports!
    let out1 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let rep1: Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(
        rep1["antigravity_sync"]["forked"].as_array().unwrap().len(),
        0,
        "Compaction must NEVER duplicate an already-recovered fused fork: rep1={rep1}"
    );
    assert_eq!(rep1["antigravity_t3_import"]["imported"], 0);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);

    // Verify uncompacted recovered fork was NOT overwritten with status=5!
    {
        let con = Connection::open(
            cli_root
                .join("conversations")
                .join(format!("{legacy_rec_cli_cid}.db")),
        )
        .unwrap();
        let st0: i64 = con
            .query_row("SELECT status FROM steps WHERE idx = 0", [], |r| r.get(0))
            .unwrap();
        assert_eq!(st0, 3, "Existing uncompacted fork must stay status=3");
    }

    // Adversarial Sync #2: delete sync.sqlite completely, compact step 2 as well,
    // append another step to `cli_cid`, AND append a new turn to `legacy_rec_cli_cid` itself!
    let _ = fs::remove_file(&hub_db);
    let _ = fs::remove_file(format!("{}-wal", hub_db.display()));
    let _ = fs::remove_file(format!("{}-shm", hub_db.display()));
    {
        let m_cli_8 = build_step_meta_blob(cli_cid, 1_798_550_000);
        let con =
            Connection::open(cli_root.join("conversations").join(format!("{cli_cid}.db"))).unwrap();
        con.execute("UPDATE steps SET status = 5 WHERE idx = 2", [])
            .unwrap();
        con.execute(
            "INSERT INTO steps VALUES (8, 14, 3, ?1, ?2)",
            rusqlite::params![&m_cli_8, b"<t3_code_instructions>second compaction turn"],
        )
        .unwrap();
        drop(con);
        backdate(
            &cli_root.join("conversations").join(format!("{cli_cid}.db")),
            1_700_000_600,
        );

        let m_rec_4 = build_step_meta_blob(legacy_rec_cli_cid, 1_798_551_000);
        let rcon = Connection::open(
            cli_root
                .join("conversations")
                .join(format!("{legacy_rec_cli_cid}.db")),
        )
        .unwrap();
        rcon.execute(
            "INSERT INTO steps VALUES (4, 14, 3, ?1, ?2)",
            rusqlite::params![&m_rec_4, b"user continued recovered fork later"],
        )
        .unwrap();
        drop(rcon);
        backdate(
            &cli_root
                .join("conversations")
                .join(format!("{legacy_rec_cli_cid}.db")),
            1_700_000_600,
        );
    }

    let out2 = hermetic_bin_cmd(bin, &fake_home, &path_env)
        .args([
            "--base-dir",
            &base_dir.to_string_lossy(),
            "sync",
            "--from",
            "antigravity",
            "--to",
            "t3",
            "--mode",
            "two-way",
            "--same-family-only",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let rep2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(
        rep2["antigravity_sync"]["forked"].as_array().unwrap().len(),
        0,
        "State wipe + further compaction must still recognize existing recovered fork via branch fingerprint: rep2={rep2}"
    );
    assert_eq!(rep2["antigravity_t3_import"]["imported"], 0);
    assert_eq!(list_ag_db_stems(&cli_root).len(), 2);
    assert_eq!(list_ag_db_stems(&ide_root).len(), 2);

    *stop_flag.lock().unwrap() = true;
    let _ = srv_handle.join();
}
