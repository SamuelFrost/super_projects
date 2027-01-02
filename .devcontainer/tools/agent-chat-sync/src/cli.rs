use std::path::PathBuf;

use crate::cursor::default_cursor_desktop_dir;
use crate::gemini::default_gemini_dir;
use crate::grok::default_grok_dir;
use crate::hub_db::default_hub_db_path;
use crate::util::expand_tilde;

#[derive(Debug, Clone)]
pub struct GlobalArgs {
    pub base_dir: PathBuf,
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
    pub cursor_dir: PathBuf,
    pub cursor_desktop_dir: PathBuf,
    pub grok_dir: PathBuf,
    pub gemini_dir: PathBuf,
    pub antigravity_stores: Option<Vec<String>>,
    pub db_path: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub no_config: bool,
    pub command: Command,
}

impl GlobalArgs {
    /// Effective SQLite hub DB path: explicit `--db` or default (`AGENT_CHAT_SYNC_DB` / XDG / `~/.local/share/agent-chat-sync/sync.sqlite`).
    pub fn effective_db_path(&self) -> PathBuf {
        self.db_path.clone().unwrap_or_else(default_hub_db_path)
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    Sync(SyncArgs),
    List(ListArgs),
    Search(SearchArgs),
    Show(ShowArgs),
    Handoff(HandoffArgs),
}

#[derive(Debug, Clone)]
pub struct SyncArgs {
    pub from: Option<String>,
    pub to: Option<String>,
    pub mode: Option<String>,
    pub same_family_only: bool,
    pub workspace: Option<String>,
    pub create_projects: bool,
    pub create_projects_explicit: bool,
    pub allow_mixed_t3_import: bool,
    pub allow_mixed_t3_import_explicit: bool,
    pub include_empty: bool,
    pub include_empty_explicit: bool,
    pub refresh_acp_threads: bool,
    pub refresh_acp_threads_explicit: bool,
    pub acp_import_limit: usize,
    pub time_budget: f64,
    pub time_budget_explicit: bool,
    pub wait_for_t3: f64,
    pub wait_for_t3_explicit: bool,
    pub dry_run: bool,
    pub quiet: bool,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct ListArgs {
    pub source: String,
    pub limit: usize,
    pub include_empty: bool,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct SearchArgs {
    pub query: String,
    pub source: String,
    pub limit: usize,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct ShowArgs {
    pub chat_ref: String,
    pub max_turns: usize,
    pub max_chars: usize,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct HandoffArgs {
    pub from_ref: String,
    pub to_target: String,
    pub project: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub max_turns: usize,
    pub max_chars: usize,
    pub dry_run: bool,
    pub json: bool,
}

#[derive(Debug)]
pub enum ParseOutcome {
    Parsed(Box<GlobalArgs>),
    Help(String),
}

pub fn default_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/home/developer"))
}

pub fn default_t3_base_dir() -> PathBuf {
    std::env::var_os("T3CODE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_home().join(".t3"))
}

pub fn default_claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_home().join(".claude"))
}

pub fn default_codex_dir() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_home().join(".codex"))
}

pub fn default_cursor_dir() -> PathBuf {
    std::env::var_os("CURSOR_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_home().join(".cursor"))
}

fn root_help() -> String {
    r#"usage: agent-chat-sync [-h] [--db DB_PATH] [--config-dir CONFIG_DIR] [--no-config]
                       [--base-dir BASE_DIR] [--claude-dir CLAUDE_DIR]
                       [--codex-dir CODEX_DIR] [--cursor-dir CURSOR_DIR]
                       [--cursor-desktop-dir CURSOR_DESKTOP_DIR]
                       [--grok-dir GROK_DIR] [--gemini-dir GEMINI_DIR]
                       [--antigravity-store ANTIGRAVITY_STORE]
                       {sync,list,search,show,handoff} ...

Cross-product and same-provider local agent chat synchronization, SQLite lineage/search hub, and handoff CLI.
Works independently of T3 Code; T3 Code is an optional spoke synced automatically when installed and running.

positional arguments:
  {sync,list,search,show,handoff}
    sync                Synchronize chats across installed local agent products (same-family lossless + cross-product conversion)
    list                List chats across Claude Code, Codex, Grok Build, Cursor, Gemini CLI, Antigravity stores, and T3 Code
    search              Search titles, workspaces, and transcripts across all local providers
    show                Render a readable transcript for `<source>:<id>`
    handoff             Seed a new thread in T3 Code or Antigravity from any provider's chat

options:
  -h, --help            show this help message and exit
  --db DB_PATH          SQLite sync hub DB path (default: ~/.local/share/agent-chat-sync/sync.sqlite)
  --config-dir DIR      Directory containing agent-chat-sync.config.yaml and sync-targets.yaml (default: $AGENT_CHAT_SYNC_CONFIG_DIR or ./.devcontainer/config/agent-chat-sync; falls back to syncing all installed stores two-way when absent)
  --no-config           Ignore auto-discovered .devcontainer/config/agent-chat-sync configuration
  --base-dir BASE_DIR   Optional T3 Code base dir (default: ~/.t3)
  --claude-dir CLAUDE_DIR
                        Claude Code dir (default: ~/.claude)
  --codex-dir CODEX_DIR
                        Codex dir (default: ~/.codex)
  --cursor-dir CURSOR_DIR
                        Cursor config/data dir (default: ~/.cursor)
  --cursor-desktop-dir CURSOR_DESKTOP_DIR
                        Cursor Desktop profile dir (default: ~/.config/Cursor)
  --grok-dir GROK_DIR   Grok Build CLI dir (default: $GROK_HOME or ~/.grok)
  --gemini-dir GEMINI_DIR
                        Gemini CLI dir (default: $GEMINI_CLI_HOME or ~/.gemini)
  --antigravity-store ANTIGRAVITY_STORE
                        Explicit Antigravity store in label=path format (repeatable; overrides auto-discovery)
"#
    .to_string()
}

fn subcommand_help(cmd: &str) -> String {
    match cmd {
        "sync" => r#"usage: agent-chat-sync sync [-h] [--config-dir DIR] [--no-config]
                            [--from STORES] [--to STORES]
                            [--mode {two-way,one-way}] [--same-family-only]
                            [--workspace WORKSPACE] [--create-projects | --no-create-projects]
                            [--allow-mixed-t3-import] [--include-empty]
                            [--refresh-acp-threads]
                            [--acp-import-limit ACP_IMPORT_LIMIT]
                            [--time-budget TIME_BUDGET] [--wait-for-t3 SECONDS]
                            [--dry-run] [--quiet] [--json]

options:
  -h, --help            show this help message and exit
  --from STORES         Comma-separated source stores/products (all, claude, codex, grok, cursor, cursor-cli, cursor-acp, cursor-ide, cursor-sdk, cursor-desktop, antigravity, antigravity-ide, antigravity-cli, gemini, t3)
  --to STORES           Comma-separated destination stores/products (defaults to all installed products)
  --mode {two-way,one-way}
                        Sync mode (defaults to two-way when --from/--to match or are omitted; one-way when explicit distinct --from and --to are given)
  --same-family-only    Only run same-family lossless sync (Antigravity stores, Cursor CLI/ACP, T3 imports) without cross-product conversion
  --workspace WORKSPACE Optional workspace path filter (for example /workspaces)
  --create-projects     Register scanned projects in T3 via `t3 project add` (when T3 is running)
  --no-create-projects  Disable automatic T3 project registration even when enabled in config
  --allow-mixed-t3-import
                        Allow T3 agentSessions.import on mixed-provider projects
  --include-empty       Include 0-step/0-turn untitled stub conversations
  --refresh-acp-threads Opt in to deleting and re-importing idle out-of-date ACP threads in T3
  --acp-import-limit N  Optional cap on ACP sessions imported per provider per run (0 for all)
  --time-budget SECONDS Optional soft time budget in seconds; stops cleanly before starting new imports (0 for unlimited)
  --wait-for-t3 SECONDS Wait up to N seconds for local T3 Code server to listen before running T3 imports
  --dry-run             Preview sync actions without writing changes
  --quiet               Print a concise one-line summary
  --json                Emit JSON output
"#
        .to_string(),
        "list" => r#"usage: agent-chat-sync list [-h] [--source SOURCE] [--limit LIMIT]
                            [--include-empty] [--json]

options:
  -h, --help            show this help message and exit
  --source SOURCE       Filter: all, grok, gemini, claude, codex, antigravity, antigravity-ide, antigravity-cli, cursor, cursor-cli, cursor-acp, cursor-sdk, cursor-transcripts, cursor-desktop, t3
  --limit LIMIT         Max items to show (0 for all, default: 25)
  --include-empty       Include 0-step untitled conversations
  --json                Emit JSON output
"#
        .to_string(),
        "search" => r#"usage: agent-chat-sync search [-h] [--source SOURCE] [--limit LIMIT] [--json] query

positional arguments:
  query                 Case-insensitive substring or full-text query to search for

options:
  -h, --help            show this help message and exit
  --source SOURCE       Source filter (default: all)
  --limit LIMIT         Max matches to show (0 for all, default: 20)
  --json                Emit JSON output
"#
        .to_string(),
        "show" => r#"usage: agent-chat-sync show [-h] [--max-turns MAX_TURNS] [--max-chars MAX_CHARS] [--json] ref

positional arguments:
  ref                   Chat reference from `agent-chat-sync list`, e.g. grok:<uuid>, antigravity-ide:<uuid>, claude:<uuid>, codex:<uuid>, or t3:<id>

options:
  -h, --help            show this help message and exit
  --max-turns N         Maximum recent turns to include (0 for all, default: 12)
  --max-chars N         Maximum characters to print (default: 12000)
  --json                Emit JSON output
"#
        .to_string(),
        "handoff" => r#"usage: agent-chat-sync handoff [-h] --from FROM_REF --to {t3,antigravity}
                               [--project PROJECT] [--provider PROVIDER] [--model MODEL]
                               [--title TITLE] [--prompt PROMPT]
                               [--max-turns MAX_TURNS] [--max-chars MAX_CHARS]
                               [--dry-run] [--json]

options:
  -h, --help            show this help message and exit
  --from FROM_REF       Source chat ref `<source>:<id>`
  --to {t3,antigravity} Target tool
  --project PROJECT     Project path/ID for `--to t3` (default: /workspaces)
  --provider PROVIDER   Optional T3 provider instance ID (pass with --model)
  --model MODEL         Optional model slug/tier
  --title TITLE         Optional thread title override
  --prompt PROMPT       Follow-up prompt appended after the imported transcript
  --max-turns N         Maximum recent turns to include (default: 12)
  --max-chars N         Maximum transcript characters (default: 12000)
  --dry-run             Preview the handoff command and payload without sending
  --json                Emit JSON output
"#
        .to_string(),
        _ => root_help(),
    }
}

fn split_flag_value<'a>(
    arg: &'a str,
    rest: &[String],
    idx: &mut usize,
) -> Result<(&'a str, String), String> {
    if let Some((flag, val)) = arg.split_once('=') {
        return Ok((flag, val.to_string()));
    }
    if *idx + 1 >= rest.len() {
        return Err(format!("option {arg} requires a value"));
    }
    *idx += 1;
    Ok((arg, rest[*idx].clone()))
}

fn parse_usize_nonneg(flag: &str, raw: &str) -> Result<usize, String> {
    let v: i64 = raw
        .parse()
        .map_err(|_| format!("invalid integer value for {flag}: {raw:?}"))?;
    Ok(if v <= 0 { 0 } else { v as usize })
}

fn parse_f64_nonneg(flag: &str, raw: &str) -> Result<f64, String> {
    let v: f64 = raw
        .parse()
        .map_err(|_| format!("invalid number value for {flag}: {raw:?}"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!("value for {flag} must be >= 0 (got {raw:?})"));
    }
    Ok(v)
}

pub fn parse_args<I, S>(iter: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = iter.into_iter().map(Into::into).collect();
    let mut base_dir = default_t3_base_dir();
    let mut claude_dir = default_claude_dir();
    let mut codex_dir = default_codex_dir();
    let mut cursor_dir = default_cursor_dir();
    let mut cursor_desktop_dir = default_cursor_desktop_dir();
    let mut grok_dir = default_grok_dir();
    let mut gemini_dir = default_gemini_dir();
    let mut ag_stores: Vec<String> = Vec::new();
    let mut db_path: Option<PathBuf> = None;
    let mut config_dir: Option<PathBuf> = None;
    let mut no_config = false;

    let mut i = 0usize;
    let mut subcmd: Option<String> = None;
    let mut sub_args: Vec<String> = Vec::new();

    let is_global_flag = |name: &str| -> bool {
        matches!(
            name,
            "--db"
                | "--config-dir"
                | "--base-dir"
                | "--claude-dir"
                | "--codex-dir"
                | "--cursor-dir"
                | "--cursor-desktop-dir"
                | "--grok-dir"
                | "--gemini-dir"
                | "--antigravity-store"
        )
    };

    while i < args.len() {
        let a = args[i].as_str();
        if subcmd.is_none() {
            let name = a.split('=').next().unwrap_or("");
            if a == "-h" || a == "--help" {
                return Ok(ParseOutcome::Help(root_help()));
            }
            if a == "--no-config" {
                no_config = true;
            } else if is_global_flag(name) {
                let (flag, val) = split_flag_value(a, &args, &mut i)?;
                match flag {
                    "--db" => db_path = Some(expand_tilde(&val)),
                    "--config-dir" => config_dir = Some(expand_tilde(&val)),
                    "--base-dir" => base_dir = expand_tilde(&val),
                    "--claude-dir" => claude_dir = expand_tilde(&val),
                    "--codex-dir" => codex_dir = expand_tilde(&val),
                    "--cursor-dir" => cursor_dir = expand_tilde(&val),
                    "--cursor-desktop-dir" => cursor_desktop_dir = expand_tilde(&val),
                    "--grok-dir" => grok_dir = expand_tilde(&val),
                    "--gemini-dir" => gemini_dir = expand_tilde(&val),
                    "--antigravity-store" => ag_stores.push(val),
                    _ => unreachable!(),
                }
            } else if a.starts_with('-') {
                return Err(format!("unrecognized argument: {a}"));
            } else if matches!(a, "sync" | "list" | "search" | "show" | "handoff") {
                subcmd = Some(a.to_string());
            } else {
                return Err(format!(
                    "invalid command {a:?} (choose from 'sync', 'list', 'search', 'show', 'handoff')"
                ));
            }
        } else {
            sub_args.push(args[i].clone());
        }
        i += 1;
    }

    let Some(cmd_name) = subcmd else {
        return Err(
            "the following arguments are required: command (sync, list, search, show, handoff)"
                .to_string(),
        );
    };

    let mut parsed_sub_args: Vec<String> = Vec::new();
    let mut j = 0usize;
    while j < sub_args.len() {
        let a = sub_args[j].as_str();
        if a == "-h" || a == "--help" {
            return Ok(ParseOutcome::Help(subcommand_help(&cmd_name)));
        }
        let name = a.split('=').next().unwrap_or("");
        if a == "--no-config" {
            no_config = true;
        } else if is_global_flag(name) {
            let (flag, val) = split_flag_value(a, &sub_args, &mut j)?;
            match flag {
                "--db" => db_path = Some(expand_tilde(&val)),
                "--config-dir" => config_dir = Some(expand_tilde(&val)),
                "--base-dir" => base_dir = expand_tilde(&val),
                "--claude-dir" => claude_dir = expand_tilde(&val),
                "--codex-dir" => codex_dir = expand_tilde(&val),
                "--cursor-dir" => cursor_dir = expand_tilde(&val),
                "--cursor-desktop-dir" => cursor_desktop_dir = expand_tilde(&val),
                "--grok-dir" => grok_dir = expand_tilde(&val),
                "--gemini-dir" => gemini_dir = expand_tilde(&val),
                "--antigravity-store" => ag_stores.push(val),
                _ => unreachable!(),
            }
        } else {
            parsed_sub_args.push(sub_args[j].clone());
        }
        j += 1;
    }

    let command = match cmd_name.as_str() {
        "sync" => parse_sync_args(&parsed_sub_args)?,
        "list" => parse_list_args(&parsed_sub_args)?,
        "search" => parse_search_args(&parsed_sub_args)?,
        "show" => parse_show_args(&parsed_sub_args)?,
        "handoff" => parse_handoff_args(&parsed_sub_args)?,
        _ => unreachable!(),
    };

    Ok(ParseOutcome::Parsed(Box::new(GlobalArgs {
        base_dir,
        claude_dir,
        codex_dir,
        cursor_dir,
        cursor_desktop_dir,
        grok_dir,
        gemini_dir,
        antigravity_stores: if ag_stores.is_empty() {
            None
        } else {
            Some(ag_stores)
        },
        db_path,
        config_dir,
        no_config,
        command,
    })))
}

fn parse_sync_args(args: &[String]) -> Result<Command, String> {
    let mut out = SyncArgs {
        from: None,
        to: None,
        mode: None,
        same_family_only: false,
        workspace: None,
        create_projects: false,
        create_projects_explicit: false,
        allow_mixed_t3_import: false,
        allow_mixed_t3_import_explicit: false,
        include_empty: false,
        include_empty_explicit: false,
        refresh_acp_threads: false,
        refresh_acp_threads_explicit: false,
        acp_import_limit: 0,
        time_budget: 0.0,
        time_budget_explicit: false,
        wait_for_t3: 0.0,
        wait_for_t3_explicit: false,
        dry_run: false,
        quiet: false,
        json: false,
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let name = a.split('=').next().unwrap_or("");
        match name {
            "--from" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                out.from = Some(v);
            }
            "--to" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                out.to = Some(v);
            }
            "--mode" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                if !matches!(v.as_str(), "two-way" | "one-way") {
                    return Err(format!(
                        "invalid choice for --mode: {v:?} (choose from 'two-way', 'one-way')"
                    ));
                }
                out.mode = Some(v);
            }
            "--same-family-only" => out.same_family_only = true,
            "--workspace" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                out.workspace = Some(v);
            }
            "--acp-import-limit" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                out.acp_import_limit = parse_usize_nonneg(flag, &v)?;
            }
            "--time-budget" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                out.time_budget = parse_f64_nonneg(flag, &v)?;
                out.time_budget_explicit = true;
            }
            "--wait-for-t3" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                out.wait_for_t3 = parse_f64_nonneg(flag, &v)?;
                out.wait_for_t3_explicit = true;
            }
            "--create-projects" => {
                out.create_projects = true;
                out.create_projects_explicit = true;
            }
            "--no-create-projects" => {
                out.create_projects = false;
                out.create_projects_explicit = true;
            }
            "--allow-mixed-t3-import" => {
                out.allow_mixed_t3_import = true;
                out.allow_mixed_t3_import_explicit = true;
            }
            "--include-empty" => {
                out.include_empty = true;
                out.include_empty_explicit = true;
            }
            "--refresh-acp-threads" => {
                out.refresh_acp_threads = true;
                out.refresh_acp_threads_explicit = true;
            }
            "--dry-run" => out.dry_run = true,
            "--quiet" => out.quiet = true,
            "--json" => out.json = true,
            _ => return Err(format!("unrecognized argument for sync: {a}")),
        }
        i += 1;
    }
    Ok(Command::Sync(out))
}

fn parse_list_args(args: &[String]) -> Result<Command, String> {
    let mut out = ListArgs {
        source: "all".to_string(),
        limit: 25,
        include_empty: false,
        json: false,
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let name = a.split('=').next().unwrap_or("");
        match name {
            "--source" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                out.source = v;
            }
            "--limit" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                out.limit = parse_usize_nonneg(flag, &v)?;
            }
            "--include-empty" => out.include_empty = true,
            "--json" => out.json = true,
            _ => return Err(format!("unrecognized argument for list: {a}")),
        }
        i += 1;
    }
    Ok(Command::List(out))
}

fn parse_search_args(args: &[String]) -> Result<Command, String> {
    let mut query: Option<String> = None;
    let mut source = "all".to_string();
    let mut limit = 20usize;
    let mut json = false;
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let name = a.split('=').next().unwrap_or("");
        match name {
            "--source" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                source = v;
            }
            "--limit" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                limit = parse_usize_nonneg(flag, &v)?;
            }
            "--json" => json = true,
            _ if a.starts_with('-') => {
                return Err(format!("unrecognized argument for search: {a}"));
            }
            _ => {
                if query.is_some() {
                    return Err(format!("unexpected extra positional argument: {a}"));
                }
                query = Some(a.to_string());
            }
        }
        i += 1;
    }
    let query = query.ok_or_else(|| "the following arguments are required: query".to_string())?;
    Ok(Command::Search(SearchArgs {
        query,
        source,
        limit,
        json,
    }))
}

fn parse_show_args(args: &[String]) -> Result<Command, String> {
    let mut chat_ref: Option<String> = None;
    let mut max_turns = 12usize;
    let mut max_chars = 12000usize;
    let mut json = false;
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let name = a.split('=').next().unwrap_or("");
        match name {
            "--max-turns" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                max_turns = parse_usize_nonneg(flag, &v)?;
            }
            "--max-chars" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                max_chars = parse_usize_nonneg(flag, &v)?;
            }
            "--json" => json = true,
            _ if a.starts_with('-') => return Err(format!("unrecognized argument for show: {a}")),
            _ => {
                if chat_ref.is_some() {
                    return Err(format!("unexpected extra positional argument: {a}"));
                }
                chat_ref = Some(a.to_string());
            }
        }
        i += 1;
    }
    let chat_ref =
        chat_ref.ok_or_else(|| "the following arguments are required: ref".to_string())?;
    Ok(Command::Show(ShowArgs {
        chat_ref,
        max_turns,
        max_chars,
        json,
    }))
}

fn parse_handoff_args(args: &[String]) -> Result<Command, String> {
    let mut from_ref: Option<String> = None;
    let mut to_target: Option<String> = None;
    let mut project = "/workspaces".to_string();
    let mut provider: Option<String> = None;
    let mut model: Option<String> = None;
    let mut title: Option<String> = None;
    let mut prompt: Option<String> = None;
    let mut max_turns = 12usize;
    let mut max_chars = 12000usize;
    let mut dry_run = false;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let name = a.split('=').next().unwrap_or("");
        match name {
            "--from" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                from_ref = Some(v);
            }
            "--to" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                if !matches!(v.as_str(), "t3" | "antigravity") {
                    return Err(format!(
                        "invalid choice for --to: {v:?} (choose from 't3', 'antigravity')"
                    ));
                }
                to_target = Some(v);
            }
            "--project" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                project = v;
            }
            "--provider" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                provider = Some(v);
            }
            "--model" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                model = Some(v);
            }
            "--title" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                title = Some(v);
            }
            "--prompt" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                prompt = Some(v);
            }
            "--max-turns" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                max_turns = parse_usize_nonneg(flag, &v)?;
            }
            "--max-chars" => {
                let (flag, v) = split_flag_value(a, args, &mut i)?;
                max_chars = parse_usize_nonneg(flag, &v)?;
            }
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            _ => return Err(format!("unrecognized argument for handoff: {a}")),
        }
        i += 1;
    }
    let from_ref =
        from_ref.ok_or_else(|| "the following arguments are required: --from".to_string())?;
    let to_target =
        to_target.ok_or_else(|| "the following arguments are required: --to".to_string())?;

    Ok(Command::Handoff(HandoffArgs {
        from_ref,
        to_target,
        project,
        provider,
        model,
        title,
        prompt,
        max_turns,
        max_chars,
        dry_run,
        json,
    }))
}
