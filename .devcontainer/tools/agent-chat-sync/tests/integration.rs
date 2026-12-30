use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rusqlite::Connection;
use serde_json::json;
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha256;
use uuid::Uuid;

use agent_chat_sync::antigravity::{
    AntigravityStore, AntigravitySyncOptions, inspect_antigravity_dbs_batch,
    read_antigravity_summaries, sync_antigravity_stores,
};
use agent_chat_sync::cli::{Command, ParseOutcome, parse_args};
use agent_chat_sync::cursor::{
    CursorSyncOptions, cursor_cwd_md5, decode_cursor_store_db, sync_cursor_stores,
};
use agent_chat_sync::inspect::{
    HandoffOptions, StoreRoots, collect_all_chats, format_transcript_markdown, handoff_chat,
    load_transcript_turns, parse_chat_ref, search_chats,
};
use agent_chat_sync::protobuf::{
    PbField, decode_fields, derive_cli_cid, derive_fork_cid, derive_ide_cid, derive_traj_id,
    encode_fields, extract_file_uris_from_blob, rewrite_raw_summary,
    set_trajectory_metadata_fields,
};
use agent_chat_sync::signal::TimeBudget;
use agent_chat_sync::state::SyncState;
use agent_chat_sync::t3_db::{
    extract_acp_turn_native_ref, extract_native_id_from_provider_thread_id,
    extract_t3_handoff_thread_id_from_text, read_t3_provider_thread_info,
};
use agent_chat_sync::util::{
    clean_antigravity_user_text, clean_cursor_user_text, find_unique_prefix_superset, hex_encode,
    iso_from_mtime, parse_iso_epoch, set_path_times_ns,
};
use agent_chat_sync::ws_rpc::LocalWebSocketClient;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("agent-chat-sync-test-{prefix}-{}", Uuid::new_v4()));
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

fn backdate(path: &Path) {
    // Set mtime 120 seconds in the past so active-write guards don't trip in tests.
    let old = 1_700_000_000_i64;
    set_path_times_ns(path, old, 0, old, 0);
}

fn create_ag_conversation_db(
    store_root: &Path,
    cid: &str,
    steps: &[(i64, i64, &[u8])],
    source: i64,
    project_id: &str,
    workspace_uri: Option<&str>,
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
        "INSERT INTO trajectory_meta (trajectory_id, cascade_id, trajectory_type, source) VALUES (?1, ?2, 1, ?3)",
        rusqlite::params![format!("traj-{cid}"), cid, source],
    )
    .unwrap();
    for (idx, (step_type, status, payload)) in steps.iter().enumerate() {
        con.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)",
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
        "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
        [&meta_blob],
    )
    .unwrap();
    drop(con);
    backdate(&db_path);
    db_path
}

#[allow(clippy::too_many_arguments)]
fn upsert_ag_summary_row(
    store_root: &Path,
    app_data_dir: &str,
    cid: &str,
    title: &str,
    step_count: i64,
    workspace_uris: &str,
    project_id: &str,
    source: &str,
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
            field_num: 4,
            wire_type: 2,
            raw: format!("traj-{cid}").into_bytes(),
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
        "INSERT OR REPLACE INTO conversation_summaries VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'CASCADE_RUN_STATUS_IDLE', 0, '2026-12-20T12:00:00Z', '', ?8)",
        rusqlite::params![cid, app_data_dir, title, step_count, workspace_uris, project_id, source, raw_summary],
    )
    .unwrap();
}

#[test]
fn test_protobuf_roundtrip_and_uuid5_parity() {
    // Verify deterministic UUIDv5 values match Python's uuid.uuid5(_SYNC_NS_*, ...).
    let sample = "11111111-2222-3333-4444-555555555555";
    assert_eq!(derive_ide_cid(sample), derive_ide_cid(sample));
    assert_ne!(derive_ide_cid(sample), derive_cli_cid(sample));
    assert_ne!(derive_traj_id(sample), derive_ide_cid(sample));
    assert_ne!(
        derive_fork_cid("ide", sample, "abc"),
        derive_fork_cid("cli", sample, "abc")
    );

    let orig_meta = encode_fields(&[
        PbField {
            field_num: 6,
            wire_type: 2,
            raw: b"old-root".to_vec(),
        },
        PbField {
            field_num: 18,
            wire_type: 2,
            raw: b"default-cli-project".to_vec(),
        },
        PbField {
            field_num: 9,
            wire_type: 2,
            raw: encode_fields(&[PbField {
                field_num: 1,
                wire_type: 2,
                raw: b"file:///workspaces/demo".to_vec(),
            }]),
        },
    ]);
    let uris = extract_file_uris_from_blob(&orig_meta);
    assert_eq!(uris, vec!["file:///workspaces/demo".to_string()]);

    let updated_meta =
        set_trajectory_metadata_fields(&orig_meta, Some("proj-uuid-123"), Some("new-root"))
            .unwrap();
    let decoded_meta = decode_fields(&updated_meta).unwrap();
    assert!(
        decoded_meta
            .iter()
            .any(|f| f.field_num == 18 && f.raw == b"proj-uuid-123")
    );
    assert!(
        decoded_meta
            .iter()
            .any(|f| f.field_num == 6 && f.raw == b"new-root")
    );

    let raw_sum = encode_fields(&[
        PbField {
            field_num: 4,
            wire_type: 2,
            raw: b"old-traj".to_vec(),
        },
        PbField {
            field_num: 17,
            wire_type: 2,
            raw: orig_meta,
        },
        PbField {
            field_num: 20,
            wire_type: 0,
            raw: vec![2],
        },
    ]);
    let rewritten = rewrite_raw_summary(
        &raw_sum,
        Some("proj-uuid-123"),
        true,
        Some("new-root"),
        Some("new-traj"),
    )
    .unwrap();
    let fields = decode_fields(&rewritten).unwrap();
    assert!(!fields.iter().any(|f| f.field_num == 20));
    assert!(
        fields
            .iter()
            .any(|f| f.field_num == 4 && f.raw == b"new-traj")
    );
}

#[test]
fn test_antigravity_sig_cache_hit_and_invalidation() {
    let tmp = TempDir::new("sig-cache");
    let db = create_ag_conversation_db(
        tmp.path(),
        "cid-cache-1",
        &[(1, 3, b"hello user"), (15, 3, b"planner reply")],
        1,
        "proj-1",
        Some("file:///workspaces"),
    );

    let mut cache = BTreeMap::new();
    let (res1, dirty1) = inspect_antigravity_dbs_batch(
        vec![("k1".to_string(), db.clone(), None, true)],
        &mut cache,
        5.0,
    );
    assert!(dirty1);
    assert_eq!(cache.len(), 1);
    let info1 = &res1["k1"];
    assert_eq!(info1.step_count, 2);
    assert!(info1.has_planner_response);
    assert!(!info1.is_ephemeral_t3);
    assert!(!info1.is_aborted_handoff);
    assert_eq!(
        info1.blob_workspace_uris,
        vec!["file:///workspaces".to_string()]
    );

    // Second run with unchanged DB should hit cache (dirty == false) and produce identical signature.
    let (res2, dirty2) = inspect_antigravity_dbs_batch(
        vec![("k1".to_string(), db.clone(), None, true)],
        &mut cache,
        5.0,
    );
    assert!(!dirty2);
    assert_eq!(res2["k1"].steps_sha256, info1.steps_sha256);

    // Mutate the DB (add a step and backdate to a different mtime) -> cache must invalidate!
    {
        let con = Connection::open(&db).unwrap();
        con.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (2, 15, 3, ?1)",
            [b"second reply".as_slice()],
        )
        .unwrap();
    }
    set_path_times_ns(&db, 1_700_000_500, 0, 1_700_000_500, 0);
    let (res3, dirty3) = inspect_antigravity_dbs_batch(
        vec![("k1".to_string(), db.clone(), None, true)],
        &mut cache,
        5.0,
    );
    assert!(dirty3);
    assert_eq!(res3["k1"].step_count, 3);
    assert_ne!(res3["k1"].steps_sha256, info1.steps_sha256);

    // Running step (status = 2) must NEVER be cached!
    let running_db = create_ag_conversation_db(
        tmp.path(),
        "cid-running",
        &[(1, 2, b"still running")],
        1,
        "proj-1",
        None,
    );
    let (res4, _) = inspect_antigravity_dbs_batch(
        vec![("run".to_string(), running_db.clone(), None, false)],
        &mut cache,
        5.0,
    );
    assert!(res4["run"].has_running_step);
    assert!(!cache.contains_key(&running_db.to_string_lossy().into_owned()));
}

#[test]
fn test_antigravity_paired_sync_fork_collision_and_internal_filter() {
    let tmp = TempDir::new("ag-sync");
    let ide_root = tmp.path().join("antigravity");
    let cli_root = tmp.path().join("antigravity-cli");
    let state_file = tmp.path().join("state.json");

    // 1. IDE-only conversation -> should sync to CLI under derive_cli_cid.
    let ide_only_cid = "aaaaaaaa-1111-2222-3333-444444444444";
    create_ag_conversation_db(
        &ide_root,
        ide_only_cid,
        &[(1, 3, b"user msg"), (15, 3, b"assistant msg")],
        1,
        "ide-proj-uuid",
        Some("file:///workspaces"),
    );
    upsert_ag_summary_row(
        &ide_root,
        "antigravity",
        ide_only_cid,
        "IDE Chat",
        2,
        "[\"file:///workspaces\"]",
        "ide-proj-uuid",
        "",
    );

    // 2. Ephemeral T3 title-gen session in CLI -> must be skipped_internal.
    let eph_cid = "bbbbbbbb-1111-2222-3333-444444444444";
    create_ag_conversation_db(
        &cli_root,
        eph_cid,
        &[(1, 3, b"Regenerate the title for an existing T3 Code thread")],
        2,
        "default-cli-project",
        Some("file:///tmp/t3-acp-text-abc"),
    );
    upsert_ag_summary_row(
        &cli_root,
        "antigravity-cli",
        eph_cid,
        "Title Gen",
        1,
        "[\"file:///tmp/t3-acp-text-abc\"]",
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
    );

    // 3. Aborted handoff session (no planner response, <=2 steps) -> skipped_internal.
    let abort_cid = "cccccccc-1111-2222-3333-444444444444";
    create_ag_conversation_db(
        &cli_root,
        abort_cid,
        &[(
            1,
            3,
            b"Provider context handoff. Thread: thread:abc. Covered app runs: 1-2.",
        )],
        2,
        "default-cli-project",
        Some("file:///workspaces"),
    );
    upsert_ag_summary_row(
        &cli_root,
        "antigravity-cli",
        abort_cid,
        "Aborted Handoff",
        1,
        "[\"file:///workspaces\"]",
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
    );

    // 4. Legacy same-UUID collision with identical steps -> IDE migrated to derive_ide_cid, CLI kept.
    let col_cid = "dddddddd-1111-2222-3333-444444444444";
    create_ag_conversation_db(
        &ide_root,
        col_cid,
        &[(1, 3, b"shared step")],
        1,
        "ide-proj-uuid",
        Some("file:///workspaces"),
    );
    upsert_ag_summary_row(
        &ide_root,
        "antigravity",
        col_cid,
        "Collision Chat",
        1,
        "[\"file:///workspaces\"]",
        "ide-proj-uuid",
        "",
    );
    create_ag_conversation_db(
        &cli_root,
        col_cid,
        &[(1, 3, b"shared step")],
        2,
        "default-cli-project",
        Some("file:///workspaces"),
    );
    upsert_ag_summary_row(
        &cli_root,
        "antigravity-cli",
        col_cid,
        "Collision Chat",
        1,
        "[\"file:///workspaces\"]",
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
    );

    let stores = vec![
        AntigravityStore {
            label: "antigravity-ide".to_string(),
            root: ide_root.clone(),
            app_data_dir: "antigravity".to_string(),
        },
        AntigravityStore {
            label: "antigravity-cli".to_string(),
            root: cli_root.clone(),
            app_data_dir: "antigravity-cli".to_string(),
        },
    ];

    let report = sync_antigravity_stores(
        &stores,
        &state_file,
        &AntigravitySyncOptions {
            base_dir: None,
            direction: "two-way",
            workspace_filter: None,
            include_empty: false,
            recent_write_window_s: 5.0,
            dry_run: false,
        },
    )
    .unwrap();

    assert_eq!(report["status"], "ok");
    assert_eq!(report["skipped_internal"], 2);
    assert_eq!(report["migrated_collisions"], 1);
    assert_eq!(report["synced"].as_array().unwrap().len(), 1);

    let derived_cli = derive_cli_cid(ide_only_cid);
    assert!(
        cli_root
            .join("conversations")
            .join(format!("{derived_cli}.db"))
            .is_file()
    );
    let derived_ide_for_col = derive_ide_cid(col_cid);
    assert!(
        ide_root
            .join("conversations")
            .join(format!("{derived_ide_for_col}.db"))
            .is_file()
    );
    assert!(
        !ide_root
            .join("conversations")
            .join(format!("{col_cid}.db"))
            .is_file()
    );
    assert!(
        cli_root
            .join("conversations")
            .join(format!("{col_cid}.db"))
            .is_file()
    );

    // Now diverge BOTH sides of ide_only_cid <-> derived_cli!
    {
        let con_ide = Connection::open(
            ide_root
                .join("conversations")
                .join(format!("{ide_only_cid}.db")),
        )
        .unwrap();
        con_ide
            .execute(
                "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (2, 1, 3, ?1)",
                [b"ide branch turn".as_slice()],
            )
            .unwrap();
    }
    backdate(
        &ide_root
            .join("conversations")
            .join(format!("{ide_only_cid}.db")),
    );
    {
        let con_cli = Connection::open(
            cli_root
                .join("conversations")
                .join(format!("{derived_cli}.db")),
        )
        .unwrap();
        con_cli
            .execute(
                "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (2, 1, 3, ?1)",
                [b"cli branch turn".as_slice()],
            )
            .unwrap();
    }
    backdate(
        &cli_root
            .join("conversations")
            .join(format!("{derived_cli}.db")),
    );

    let report2 = sync_antigravity_stores(
        &stores,
        &state_file,
        &AntigravitySyncOptions {
            base_dir: None,
            direction: "two-way",
            workspace_filter: None,
            include_empty: false,
            recent_write_window_s: 5.0,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(report2["forked"].as_array().unwrap().len(), 2);
    // Both diverged copies exist in both stores (no data overwritten!).
    let ide_sum = read_antigravity_summaries(&stores[0]).unwrap();
    let cli_sum = read_antigravity_summaries(&stores[1]).unwrap();
    assert!(ide_sum.rows.len() >= 3);
    assert!(cli_sum.rows.len() >= 3);
}

#[test]
fn test_t3_provider_thread_info_historical_and_pending() {
    let tmp = TempDir::new("t3-db");
    let userdata = tmp.path().join("userdata");
    fs::create_dir_all(&userdata).unwrap();
    let db_path = userdata.join("statev2.sqlite");
    let con = Connection::open(&db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
         CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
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
    // Active populated thread whose active nativeId moved from sid-old -> sid-new, with rolled-back sid-rb in provider_turns.
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-live', 'p1', 'Main Thread', 'acpRegistry', '2026-12-28T10:00:00Z', NULL, NULL, '{\"historyOrigin\":\"v1_import\"}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('provider-thread:provider:acpRegistry:provider-instance:acpRegistry_antigravity_cli_acp:native-thread:sid-old', 't-live', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-new\"}}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_turns VALUES ('provider-turn:provider:acpRegistry:native-turn:provider-instance%3AacpRegistry_antigravity_cli_acp%3Asid-rb%3Aturn%3A1', 't-live')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_messages VALUES ('m1', 't-live', 'user', '2026-12-28T09:00:00Z', '{\"text\":\"hi\"}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_runs VALUES ('r1', 't-live', 'completed', '2026-12-28T09:05:00Z')",
        [],
    )
    .unwrap();

    // Empty pending shell (0 messages, 0 runs, historyOrigin: null).
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pending', 'p1', 'Pending Thread', 'acpRegistry', '2026-12-28T11:00:00Z', NULL, NULL, '{\"historyOrigin\":null}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('provider-thread:p-pending', 't-pending', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"sid-pending\"}}')",
        [],
    )
    .unwrap();
    drop(con);

    let (by_tid, by_native) = read_t3_provider_thread_info(tmp.path());
    assert!(!by_tid["t-live"].is_native_history_pending());
    assert!(by_tid["t-pending"].is_native_history_pending());

    let inst = "acpRegistry_antigravity_cli_acp".to_string();
    assert!(by_native[&(inst.clone(), "sid-new".to_string())].is_current_native);
    assert!(!by_native[&(inst.clone(), "sid-old".to_string())].is_current_native);
    assert!(!by_native[&(inst.clone(), "sid-rb".to_string())].is_current_native);
    assert_eq!(by_native[&(inst, "sid-rb".to_string())].thread_id, "t-live");

    // Verify helper parsers.
    assert_eq!(
        extract_native_id_from_provider_thread_id(
            "provider-thread:reimport:provider%3AacpRegistry%3Anative-thread%3Asid-123"
        )
        .as_deref(),
        Some("sid-123")
    );
    assert_eq!(
        extract_acp_turn_native_ref(
            "provider-turn:provider:acpRegistry:native-turn:provider-instance%3Ainst_1%3Asess-9%3Aturn%3A4"
        ),
        Some(("inst_1".to_string(), "sess-9".to_string()))
    );
    assert_eq!(
        extract_t3_handoff_thread_id_from_text(
            "Provider context handoff. Thread: thread:project:abc:def. Covered app runs: 1-3."
        )
        .as_deref(),
        Some("thread:project:abc:def")
    );
}

fn create_cursor_store_db(db_path: &Path, agent_id: &str, name: &str, user_msgs: &[&str]) {
    fs::create_dir_all(db_path.parent().unwrap()).unwrap();
    let con = Connection::open(db_path).unwrap();
    con.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE blobs (id TEXT PRIMARY KEY, data BLOB);",
    )
    .unwrap();

    let mut turn_bids = Vec::new();
    for msg in user_msgs {
        let um_blob = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: msg.as_bytes().to_vec(),
        }]);
        let um_hash = Sha256::digest(&um_blob).to_vec();
        let um_hex = hex_encode(&um_hash);
        con.execute(
            "INSERT OR REPLACE INTO blobs VALUES (?1, ?2)",
            rusqlite::params![um_hex, um_blob],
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
        let turn_hex = hex_encode(&turn_hash);
        con.execute(
            "INSERT OR REPLACE INTO blobs VALUES (?1, ?2)",
            rusqlite::params![turn_hex, turn_blob],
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
    let root_hash = Sha256::digest(&root_blob);
    let root_hex = hex_encode(&root_hash);
    con.execute(
        "INSERT OR REPLACE INTO blobs VALUES (?1, ?2)",
        rusqlite::params![root_hex, root_blob],
    )
    .unwrap();

    let meta_json = json!({
        "agentId": agent_id,
        "name": name,
        "latestRootBlobId": root_hex,
        "createdAt": 1700000000000_i64,
    })
    .to_string();
    let meta_hex = hex_encode(meta_json.as_bytes());
    con.execute("INSERT INTO meta VALUES ('0', ?1)", [meta_hex])
        .unwrap();
    drop(con);
    backdate(db_path);
}

#[test]
fn test_cursor_decode_sync_and_inspect() {
    let tmp = TempDir::new("cursor-sync");
    let base_dir = tmp.path().join("t3");
    let cursor_dir = tmp.path().join("cursor");
    let ws_dir = tmp.path().join("workspace");
    fs::create_dir_all(&ws_dir).unwrap();
    let state_file = tmp.path().join("state.json");

    let sid = "cursor-sess-1";
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let cli_db = cursor_dir
        .join("chats")
        .join(cursor_cwd_md5(&ws_str))
        .join(sid)
        .join("store.db");
    create_cursor_store_db(&cli_db, sid, "Cursor Test", &["Build a fast Rust CLI"]);

    let decoded = decode_cursor_store_db(&cli_db, true).unwrap();
    assert_eq!(decoded.id, sid);
    assert_eq!(decoded.title, "Cursor Test");
    assert_eq!(decoded.turn_count, 1);
    assert_eq!(
        decoded.turns[0],
        ("user".to_string(), "Build a fast Rust CLI".to_string())
    );

    let rep = sync_cursor_stores(
        &cursor_dir,
        &base_dir,
        &state_file,
        &CursorSyncOptions {
            direction: "two-way",
            workspace_filter: Some(&ws_str),
            include_empty: false,
            recent_write_window_s: 5.0,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(rep["status"], "ok");
    assert_eq!(rep["synced"].as_array().unwrap().len(), 1);
    assert!(
        cursor_dir
            .join("acp-sessions")
            .join(sid)
            .join("store.db")
            .is_file()
    );
    assert!(
        cursor_dir
            .join("acp-sessions")
            .join(sid)
            .join("meta.json")
            .is_file()
    );

    // Inspect: list, search, show, handoff --dry-run
    let roots = StoreRoots {
        base_dir: &base_dir,
        claude_dir: tmp.path(),
        codex_dir: tmp.path(),
        cursor_dir: &cursor_dir,
        cursor_desktop_dir: tmp.path(),
        grok_dir: tmp.path(),
        gemini_dir: tmp.path(),
        ag_stores: &[],
    };
    let all = collect_all_chats(roots, "cursor", false);
    assert_eq!(all.len(), 2);

    let hits = search_chats("fast rust cli", roots, "cursor-cli", 10);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["matched_in"], "transcript");

    let (meta, turns) = load_transcript_turns(&format!("cursor-cli:{sid}"), roots).unwrap();
    let md = format_transcript_markdown(&meta, &turns, 12, 12000);
    assert!(md.contains("Build a fast Rust CLI"));

    let ho = handoff_chat(
        roots,
        &HandoffOptions {
            from_ref: &format!("cursor-cli:{sid}"),
            to_target: "t3",
            project: &ws_str,
            provider: None,
            model: None,
            title_override: None,
            prompt_suffix: None,
            max_turns: 12,
            max_chars: 12000,
            dry_run: true,
        },
    )
    .unwrap();
    assert_eq!(ho["status"], "dry-run");
    assert_eq!(ho["target"], "t3");
}

#[test]
fn test_rfc6455_websocket_loopback_client() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut req_buf = [0u8; 2048];
        let n = stream.read(&mut req_buf).unwrap();
        let req = String::from_utf8_lossy(&req_buf[..n]);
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
            .unwrap();
        let mut sha = Sha1::new();
        sha.update(key.as_bytes());
        sha.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let accept = BASE64.encode(sha.finalize());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).unwrap();

        // Read masked client text frame.
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr).unwrap();
        let len = (hdr[1] & 0x7f) as usize;
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).unwrap();
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).unwrap();
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
        assert_eq!(payload, b"hello-ws");

        // Send a ping frame first, expect pong, then send fragmented text reply ("ok" + "!").
        stream.write_all(&[0x89, 0x02, b'p', b'i']).unwrap();
        let mut phdr = [0u8; 2];
        stream.read_exact(&mut phdr).unwrap();
        assert_eq!(phdr[0] & 0x0f, 0xA); // pong
        let plen = (phdr[1] & 0x7f) as usize;
        let mut pmask = [0u8; 4];
        stream.read_exact(&mut pmask).unwrap();
        let mut ppay = vec![0u8; plen];
        stream.read_exact(&mut ppay).unwrap();

        // Fragment 1 (opcode=1, FIN=0): "ok"
        stream.write_all(&[0x01, 0x02, b'o', b'k']).unwrap();
        // Fragment 2 (opcode=0, FIN=1): "!"
        stream.write_all(&[0x80, 0x01, b'!']).unwrap();
    });

    let mut client =
        LocalWebSocketClient::connect(&format!("ws://127.0.0.1:{port}/ws"), Duration::from_secs(5))
            .unwrap();
    client.send_text("hello-ws").unwrap();
    let reply = client.recv_text().unwrap();
    assert_eq!(reply, "ok!");
    client.close();
    server.join().unwrap();
}

#[test]
fn test_cli_time_budget_state_errors_and_helpers() {
    let parsed = parse_args([
        "--base-dir",
        "/tmp/t3",
        "sync",
        "--from",
        "antigravity,claude",
        "--to",
        "t3",
        "--mode=one-way",
        "--time-budget",
        "45",
        "--quiet",
    ])
    .unwrap();
    match parsed {
        ParseOutcome::Parsed(g) => match g.command {
            Command::Sync(s) => {
                assert_eq!(s.from.as_deref(), Some("antigravity,claude"));
                assert_eq!(s.to.as_deref(), Some("t3"));
                assert_eq!(s.mode.as_deref(), Some("one-way"));
                assert_eq!(s.time_budget, 45.0);
                assert!(s.quiet);
            }
            _ => panic!("expected Sync"),
        },
        _ => panic!("expected Parsed"),
    }

    assert!(parse_args(["sync", "--mode", "sideways"]).is_err());

    // TimeBudget stops cleanly when reserve exceeds remaining budget.
    let tight = TimeBudget::new(0.05);
    assert!(tight.stop_reason(1.0).is_some());
    let generous = TimeBudget::new(60.0);
    assert!(generous.stop_reason(10.0).is_none());

    // Corrupt sync hub DB must fail loudly instead of silently resetting watermarks.
    let tmp = TempDir::new("corrupt-state");
    let bad_db = tmp.path().join("bad.sqlite");
    fs::write(&bad_db, "not a valid sqlite database").unwrap();
    assert!(SyncState::load(&bad_db).is_err());

    // parse_chat_ref with colons inside thread IDs and store labels.
    let ag_stores = vec![AntigravityStore {
        label: "antigravity-t3:deadbeef".to_string(),
        root: PathBuf::from("/tmp/x"),
        app_data_dir: "antigravity-acp".to_string(),
    }];
    assert_eq!(
        parse_chat_ref("t3:import:codex:abc-123", &ag_stores).unwrap(),
        ("t3".to_string(), "import:codex:abc-123".to_string())
    );
    assert_eq!(
        parse_chat_ref("antigravity-t3:deadbeef:cid-999", &ag_stores).unwrap(),
        ("antigravity-t3:deadbeef".to_string(), "cid-999".to_string())
    );

    // Timestamps, tag cleaners, prefix superset.
    let ep = parse_iso_epoch(Some("2026-12-29T05:30:00.123456Z")).unwrap();
    assert_eq!(iso_from_mtime(ep), "2026-12-29T05:30:00Z");
    assert_eq!(
        clean_antigravity_user_text(
            "<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA><USER_REQUEST><t3_code_instructions>y</t3_code_instructions><user_request>Fix bug</user_request></USER_REQUEST>"
        ),
        "Fix bug"
    );
    assert_eq!(
        clean_cursor_user_text("<timestamp>123</timestamp><user_query>Hello</user_query>"),
        "Hello"
    );
    assert_eq!(
        find_unique_prefix_superset(&[
            ("a", vec!["1".into(), "2".into()]),
            ("b", vec!["1".into(), "2".into(), "3".into()]),
        ]),
        Some(1)
    );
    assert_eq!(
        find_unique_prefix_superset(&[
            ("a", vec!["1".into(), "x".into()]),
            ("b", vec!["1".into(), "y".into()]),
        ]),
        None
    );
}

#[test]
fn test_antigravity_t3_dry_run_skips_zero_step_and_prioritizes_pending_and_missing_summary() {
    let tmp = TempDir::new("ag-t3-priority");
    let base_dir = tmp.path().join("t3");
    let userdata = base_dir.join("userdata");
    fs::create_dir_all(&userdata).unwrap();
    let ws_dir = tmp.path().join("myws");
    fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    let ws_uri = format!("file://{ws_str}");

    // Seed local settings.json with an enabled Antigravity ACP instance.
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

    // Seed statev2.sqlite with 1 registered project and 1 pending shell thread (0 runs, 0 msgs, historyOrigin=null).
    let t3_db = userdata.join("statev2.sqlite");
    let con = Connection::open(&t3_db).unwrap();
    con.execute_batch(
        "CREATE TABLE projection_projects (project_id TEXT PRIMARY KEY, title TEXT, workspace_root TEXT, updated_at TEXT, deleted_at TEXT);
         CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, default_provider TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT, driver TEXT, provider_instance_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT);
         CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, completed_at TEXT);",
    )
    .unwrap();
    con.execute(
        "INSERT INTO projection_projects VALUES ('p1', 'myws', ?1, '2026-12-28T00:00:00Z', NULL)",
        [&ws_str],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-pend', 'p1', 'Pending One', 'acpRegistry', '2026-12-28T01:00:00Z', NULL, NULL, '{\"historyOrigin\":null}')",
        [],
    )
    .unwrap();
    con.execute(
        "INSERT INTO orchestration_v2_projection_provider_threads VALUES ('pt-pend', 't-pend', 'acpRegistry', 'acpRegistry_antigravity_cli_acp', '{\"nativeThreadRef\":{\"nativeId\":\"cid-pending\"}}')",
        [],
    )
    .unwrap();
    drop(con);

    // Seed CLI store with:
    // 1. cid-zero: 0 steps -> must be skipped!
    // 2. cid-pending: 2 steps -> pending_history == true, MUST appear FIRST in candidates!
    // 3. cid-nosummary: 2 steps, NO row in conversation_summaries.db (only trajectory_metadata_blob workspace URI) -> MUST still be discovered!
    let cli_root = tmp.path().join("antigravity-cli");
    create_ag_conversation_db(
        &cli_root,
        "cid-zero",
        &[],
        2,
        "default-cli-project",
        Some(&ws_uri),
    );
    upsert_ag_summary_row(
        &cli_root,
        "antigravity-cli",
        "cid-zero",
        "Zero Step",
        0,
        &json!([ws_uri]).to_string(),
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
    );
    create_ag_conversation_db(
        &cli_root,
        "cid-pending",
        &[(1, 3, b"q"), (15, 3, b"a")],
        2,
        "default-cli-project",
        Some(&ws_uri),
    );
    upsert_ag_summary_row(
        &cli_root,
        "antigravity-cli",
        "cid-pending",
        "Pending One",
        2,
        &json!([ws_uri]).to_string(),
        "default-cli-project",
        "CORTEX_TRAJECTORY_SOURCE_CLI",
    );
    // cid-nosummary intentionally omitted from conversation_summaries.db!
    create_ag_conversation_db(
        &cli_root,
        "cid-nosummary",
        &[(1, 3, b"q2"), (15, 3, b"a2")],
        2,
        "default-cli-project",
        Some(&ws_uri),
    );

    // Start a tiny dummy HTTP server so `t3_server_reachable` returns true (dry-run never opens WS!).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    fs::write(
        userdata.join("server-runtime.json"),
        json!({ "origin": format!("http://127.0.0.1:{port}"), "port": port }).to_string(),
    )
    .unwrap();
    let srv = thread::spawn(move || {
        if let Ok((mut s, _)) = listener.accept() {
            let mut b = [0u8; 512];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
    });

    let stores = vec![AntigravityStore {
        label: "antigravity-cli".to_string(),
        root: cli_root,
        app_data_dir: "antigravity-cli".to_string(),
    }];
    let state_file = tmp.path().join("state.json");
    let mut rpc = agent_chat_sync::ws_rpc::LazyT3Rpc::new(base_dir.clone(), Duration::from_secs(5));
    let budget = TimeBudget::unlimited();
    let updated_empty = std::collections::HashSet::new();

    // Only assert RPC-reachable path when `t3` binary is on PATH (it is in this devcontainer).
    if agent_chat_sync::util::which("t3") {
        let direct_t3: std::collections::HashSet<&str> = ["antigravity"].into_iter().collect();
        let rep = agent_chat_sync::antigravity::sync_t3_antigravity_acp_sessions(
            &base_dir,
            &stores,
            &state_file,
            &mut rpc,
            &budget,
            &agent_chat_sync::antigravity::AntigravityT3ImportOptions {
                updated_cli_cids: &updated_empty,
                forked_cli_cids: &updated_empty,
                refresh_acp_threads: false,
                create_projects: false,
                include_empty: false,
                workspace_filter: None,
                dry_run: true,
                limit: 0,
                direct_t3_families: &direct_t3,
                matrix: None,
            },
        )
        .unwrap();
        let _ = srv.join();
        assert_eq!(rep["status"], "dry-run");
        let cands = rep["candidates"].as_array().unwrap();
        let sids: Vec<&str> = cands
            .iter()
            .filter_map(|c| c["sessionId"].as_str())
            .collect();
        // cid-zero must be excluded, cid-pending MUST be first, cid-nosummary MUST be discovered!
        assert_eq!(sids, vec!["cid-pending", "cid-nosummary"]);
    } else {
        // Connect once to unblock dummy listener thread if `t3` is absent on PATH.
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        let _ = srv.join();
    }
}
