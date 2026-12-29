use std::path::PathBuf;

use crate::util::expand_tilde;

#[derive(Debug, Clone)]
pub struct GlobalArgs {
    pub base_dir: PathBuf,
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
    pub cursor_dir: PathBuf,
    pub antigravity_stores: Option<Vec<String>>,
    pub state_file: Option<PathBuf>,
    pub command: Command,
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
    pub providers: String,
    pub direction: String,
    pub workspace: Option<String>,
    pub create_projects: bool,
    pub allow_mixed_t3_import: bool,
    pub include_empty: bool,
    pub refresh_acp_threads: bool,
    pub acp_import_limit: usize,
    pub time_budget: f64,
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
    r#"usage: t3-chat-sync [-h] [--base-dir BASE_DIR] [--claude-dir CLAUDE_DIR]
                    [--codex-dir CODEX_DIR] [--cursor-dir CURSOR_DIR]
                    [--antigravity-store ANTIGRAVITY_STORE]
                    [--state-file STATE_FILE]
                    {sync,list,search,show,handoff} ...

Same-provider two-way chat sync and cross-provider context handoff for T3 Code and agent providers.

positional arguments:
  {sync,list,search,show,handoff}
    sync                Run same-provider chat sync (two-way, to-t3, or from-t3)
    list                List chats across T3 Code, Antigravity stores, Cursor, Claude Code, and Codex
    search              Search titles, workspaces, and transcripts across all local providers
    show                Render a readable transcript for `<source>:<id>`
    handoff             Seed a new thread in T3 Code or Antigravity from any provider's chat

options:
  -h, --help            show this help message and exit
  --base-dir BASE_DIR   T3 Code base dir (default: ~/.t3)
  --claude-dir CLAUDE_DIR
                        Claude Code dir (default: ~/.claude)
  --codex-dir CODEX_DIR
                        Codex dir (default: ~/.codex)
  --cursor-dir CURSOR_DIR
                        Cursor config/data dir (default: ~/.cursor)
  --antigravity-store ANTIGRAVITY_STORE
                        Explicit Antigravity store in label=path format (repeatable; overrides auto-discovery)
  --state-file STATE_FILE
                        Watermark state JSON path
"#
    .to_string()
}

fn subcommand_help(cmd: &str) -> String {
    match cmd {
        "sync" => r#"usage: t3-chat-sync sync [-h] [--providers PROVIDERS]
                         [--direction {two-way,to-t3,from-t3}]
                         [--workspace WORKSPACE] [--create-projects]
                         [--allow-mixed-t3-import] [--include-empty]
                         [--refresh-acp-threads]
                         [--acp-import-limit ACP_IMPORT_LIMIT]
                         [--time-budget TIME_BUDGET]
                         [--dry-run] [--quiet] [--json]

options:
  -h, --help            show this help message and exit
  --providers PROVIDERS Comma-separated: all, t3-native, claude, codex, cursor, antigravity
  --direction {two-way,to-t3,from-t3}
                        Sync direction: two-way (default), to-t3, or from-t3
  --workspace WORKSPACE Optional workspace path filter (for example /workspaces)
  --create-projects     Register scanned projects in T3 via `t3 project add`
  --allow-mixed-t3-import
                        Allow T3 agentSessions.import on mixed-provider projects
  --include-empty       Include 0-step/0-turn untitled stub conversations
  --refresh-acp-threads Opt in to deleting and re-importing idle out-of-date ACP threads
  --acp-import-limit N  Optional cap on ACP sessions imported per provider per run (0 for all)
  --time-budget SECONDS Optional soft time budget in seconds; stops cleanly before starting new imports (0 for unlimited)
  --dry-run             Preview sync actions without writing changes
  --quiet               Print a concise one-line summary
  --json                Emit JSON output
"#
        .to_string(),
        "list" => r#"usage: t3-chat-sync list [-h] [--source SOURCE] [--limit LIMIT]
                         [--include-empty] [--json]

options:
  -h, --help            show this help message and exit
  --source SOURCE       Filter: all, t3, antigravity, antigravity-ide, antigravity-cli, cursor, cursor-cli, cursor-acp, cursor-sdk, cursor-transcripts, claude, codex
  --limit LIMIT         Max items to show (0 for all, default: 25)
  --include-empty       Include 0-step untitled conversations
  --json                Emit JSON output
"#
        .to_string(),
        "search" => r#"usage: t3-chat-sync search [-h] [--source SOURCE] [--limit LIMIT] [--json] query

positional arguments:
  query                 Case-insensitive substring to search for

options:
  -h, --help            show this help message and exit
  --source SOURCE       Source filter (default: all)
  --limit LIMIT         Max matches to show (0 for all, default: 20)
  --json                Emit JSON output
"#
        .to_string(),
        "show" => r#"usage: t3-chat-sync show [-h] [--max-turns MAX_TURNS] [--max-chars MAX_CHARS] [--json] ref

positional arguments:
  ref                   Chat reference from `t3-chat-sync list`, e.g. antigravity-ide:<uuid> or t3:<id>

options:
  -h, --help            show this help message and exit
  --max-turns N         Maximum recent turns to include (0 for all, default: 12)
  --max-chars N         Maximum characters to print (default: 12000)
  --json                Emit JSON output
"#
        .to_string(),
        "handoff" => r#"usage: t3-chat-sync handoff [-h] --from FROM_REF --to {t3,antigravity}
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
    let mut ag_stores: Vec<String> = Vec::new();
    let mut state_file: Option<PathBuf> = None;

    let mut i = 0usize;
    let mut subcmd: Option<String> = None;
    let mut sub_args: Vec<String> = Vec::new();

    while i < args.len() {
        let a = args[i].as_str();
        if subcmd.is_none() {
            match a {
                "-h" | "--help" => return Ok(ParseOutcome::Help(root_help())),
                "--base-dir"
                | "--claude-dir"
                | "--codex-dir"
                | "--cursor-dir"
                | "--antigravity-store"
                | "--state-file" => {
                    let (flag, val) = split_flag_value(a, &args, &mut i)?;
                    match flag {
                        "--base-dir" => base_dir = expand_tilde(&val),
                        "--claude-dir" => claude_dir = expand_tilde(&val),
                        "--codex-dir" => codex_dir = expand_tilde(&val),
                        "--cursor-dir" => cursor_dir = expand_tilde(&val),
                        "--antigravity-store" => ag_stores.push(val),
                        "--state-file" => state_file = Some(expand_tilde(&val)),
                        _ => unreachable!(),
                    }
                }
                _ if a.starts_with("--base-dir=")
                    || a.starts_with("--claude-dir=")
                    || a.starts_with("--codex-dir=")
                    || a.starts_with("--cursor-dir=")
                    || a.starts_with("--antigravity-store=")
                    || a.starts_with("--state-file=") =>
                {
                    let (flag, val) = split_flag_value(a, &args, &mut i)?;
                    match flag {
                        "--base-dir" => base_dir = expand_tilde(&val),
                        "--claude-dir" => claude_dir = expand_tilde(&val),
                        "--codex-dir" => codex_dir = expand_tilde(&val),
                        "--cursor-dir" => cursor_dir = expand_tilde(&val),
                        "--antigravity-store" => ag_stores.push(val),
                        "--state-file" => state_file = Some(expand_tilde(&val)),
                        _ => unreachable!(),
                    }
                }
                _ if a.starts_with('-') => {
                    return Err(format!("unrecognized argument: {a}"));
                }
                "sync" | "list" | "search" | "show" | "handoff" => {
                    subcmd = Some(a.to_string());
                }
                other => {
                    return Err(format!(
                        "invalid command {other:?} (choose from 'sync', 'list', 'search', 'show', 'handoff')"
                    ));
                }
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

    // Allow global options after subcommand as a convenience too, while preserving strict validation.
    let mut parsed_sub_args: Vec<String> = Vec::new();
    let mut j = 0usize;
    while j < sub_args.len() {
        let a = sub_args[j].as_str();
        if a == "-h" || a == "--help" {
            return Ok(ParseOutcome::Help(subcommand_help(&cmd_name)));
        }
        let is_global = matches!(
            a.split('=').next().unwrap_or(""),
            "--base-dir"
                | "--claude-dir"
                | "--codex-dir"
                | "--cursor-dir"
                | "--antigravity-store"
                | "--state-file"
        );
        if is_global {
            let (flag, val) = split_flag_value(a, &sub_args, &mut j)?;
            match flag {
                "--base-dir" => base_dir = expand_tilde(&val),
                "--claude-dir" => claude_dir = expand_tilde(&val),
                "--codex-dir" => codex_dir = expand_tilde(&val),
                "--cursor-dir" => cursor_dir = expand_tilde(&val),
                "--antigravity-store" => ag_stores.push(val),
                "--state-file" => state_file = Some(expand_tilde(&val)),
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
        antigravity_stores: if ag_stores.is_empty() {
            None
        } else {
            Some(ag_stores)
        },
        state_file,
        command,
    })))
}

fn parse_sync_args(args: &[String]) -> Result<Command, String> {
    let mut out = SyncArgs {
        providers: "all".to_string(),
        direction: "two-way".to_string(),
        workspace: None,
        create_projects: false,
        allow_mixed_t3_import: false,
        include_empty: false,
        refresh_acp_threads: false,
        acp_import_limit: 0,
        time_budget: 0.0,
        dry_run: false,
        quiet: false,
        json: false,
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let name = a.split('=').next().unwrap_or("");
        match name {
            "--providers" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                out.providers = v;
            }
            "--direction" => {
                let (_, v) = split_flag_value(a, args, &mut i)?;
                if !matches!(v.as_str(), "two-way" | "to-t3" | "from-t3") {
                    return Err(format!(
                        "invalid choice for --direction: {v:?} (choose from 'two-way', 'to-t3', 'from-t3')"
                    ));
                }
                out.direction = v;
            }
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
            }
            "--create-projects" => out.create_projects = true,
            "--allow-mixed-t3-import" => out.allow_mixed_t3_import = true,
            "--include-empty" => out.include_empty = true,
            "--refresh-acp-threads" => out.refresh_acp_threads = true,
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
