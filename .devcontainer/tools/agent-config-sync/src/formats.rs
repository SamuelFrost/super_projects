use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use toml_edit::{Array, DocumentMut, Item, Table, value as toml_value};

use crate::providers::{Provider, RuntimeContext, Scope};
use crate::util::{
    atomic_write_json, atomic_write_text, ensure_safe_dir, is_symlink, load_json_object_if_present,
    remove_path_if_exists, validate_safe_relative_name,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum McpTransport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSpec {
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub antigravity_server_key: Option<String>,
    #[serde(flatten)]
    pub transport: McpTransport,
    #[serde(default = "default_true")]
    pub autoload: bool,
    #[serde(default)]
    pub startup_timeout_sec: Option<u64>,
    #[serde(default)]
    pub tool_timeout_sec: Option<u64>,
}

fn default_true() -> bool {
    true
}

impl McpServerSpec {
    pub fn from_json_entry(
        name: &str,
        raw: &Map<String, Value>,
        default_autoload: bool,
    ) -> Result<Self, String> {
        validate_safe_relative_name(name, "MCP server")?;
        let display_name = raw
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let description = raw
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let antigravity_server_key = raw
            .get("antigravityServerKey")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let autoload = if let Some(b) = raw.get("autoload").and_then(Value::as_bool) {
            b
        } else if let Some(b) = raw.get("enabled").and_then(Value::as_bool) {
            b
        } else if let Some(disabled) = raw.get("disabled").and_then(Value::as_bool) {
            !disabled
        } else {
            default_autoload
        };

        let startup_timeout_sec = raw.get("startupTimeoutSec").and_then(Value::as_u64);
        let tool_timeout_sec = raw
            .get("toolTimeoutSec")
            .and_then(Value::as_u64)
            .or_else(|| {
                raw.get("timeout")
                    .and_then(Value::as_u64)
                    .map(|ms| ms.div_ceil(1000))
            });

        let server_type = raw
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let url_val = raw
            .get("url")
            .or_else(|| raw.get("httpUrl"))
            .or_else(|| raw.get("serverUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let cmd_val = raw
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let is_http = matches!(server_type.as_str(), "http" | "streamable-http" | "sse")
            || (url_val.is_some() && cmd_val.is_none());

        let transport = if is_http {
            let url = url_val
                .ok_or_else(|| format!("HTTP MCP server '{name}' is missing 'url'"))?
                .to_string();
            let headers = extract_string_map(raw.get("headers"));
            McpTransport::Http { url, headers }
        } else {
            let command = cmd_val
                .ok_or_else(|| format!("stdio MCP server '{name}' is missing 'command'"))?
                .to_string();
            let args = raw
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let env = extract_string_map(raw.get("env"));
            McpTransport::Stdio { command, args, env }
        };

        Ok(Self {
            name: name.to_string(),
            display_name,
            description,
            antigravity_server_key,
            transport,
            autoload,
            startup_timeout_sec,
            tool_timeout_sec,
        })
    }

    pub fn to_package_json(&self) -> Value {
        let mut obj = Map::new();
        if let Some(ref dn) = self.display_name {
            obj.insert("displayName".to_string(), json!(dn));
        }
        if let Some(ref desc) = self.description {
            obj.insert("description".to_string(), json!(desc));
        }
        if let Some(ref key) = self.antigravity_server_key {
            obj.insert("antigravityServerKey".to_string(), json!(key));
        }
        match &self.transport {
            McpTransport::Stdio { command, args, env } => {
                obj.insert("type".to_string(), json!("stdio"));
                obj.insert("command".to_string(), json!(command));
                if !args.is_empty() {
                    obj.insert("args".to_string(), json!(args));
                }
                if !env.is_empty() {
                    obj.insert("env".to_string(), json!(env));
                }
            }
            McpTransport::Http { url, headers } => {
                obj.insert("type".to_string(), json!("http"));
                obj.insert("url".to_string(), json!(url));
                if !headers.is_empty() {
                    obj.insert("headers".to_string(), json!(headers));
                }
            }
        }
        if let Some(t) = self.startup_timeout_sec {
            obj.insert("startupTimeoutSec".to_string(), json!(t));
        }
        if let Some(t) = self.tool_timeout_sec {
            obj.insert("toolTimeoutSec".to_string(), json!(t));
        }
        Value::Object(obj)
    }

    /// Normalize command paths for deterministic comparison across providers.
    pub fn canonical_fingerprint_json(&self, workspace_root: &Path) -> Value {
        let ws = workspace_root.to_string_lossy();
        let ws_prefix = format!("{}/", ws.trim_end_matches('/'));
        match &self.transport {
            McpTransport::Stdio { command, args, env } => {
                let norm_cmd = normalize_command_for_compare(command, &ws_prefix);
                json!({
                    "transport": "stdio",
                    "command": norm_cmd,
                    "args": args,
                    "env": env,
                    "autoload": self.autoload,
                })
            }
            McpTransport::Http { url, headers } => {
                json!({
                    "transport": "http",
                    "url": url,
                    "headers": headers,
                    "autoload": self.autoload,
                })
            }
        }
    }
}

fn normalize_command_for_compare(command: &str, ws_prefix: &str) -> String {
    if let Some(rest) = command.strip_prefix("${workspaceFolder}/") {
        rest.to_string()
    } else if let Some(rest) = command.strip_prefix(ws_prefix) {
        rest.to_string()
    } else if let Some(rest) = command.strip_prefix("/workspaces/") {
        rest.to_string()
    } else {
        command.to_string()
    }
}

fn extract_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(Value::Object(map)) = val {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_string());
            } else {
                out.insert(k.clone(), v.to_string());
            }
        }
    }
    out
}

pub fn resolve_command_for_provider(
    command: &str,
    provider: Provider,
    scope: Scope,
    workspace_root: &Path,
) -> String {
    let ws = workspace_root.to_string_lossy();
    let ws_trimmed = ws.trim_end_matches('/');
    // First strip `${workspaceFolder}/` if converting between providers.
    let stripped = command
        .strip_prefix("${workspaceFolder}/")
        .unwrap_or(command);

    if stripped.is_empty() || stripped.starts_with('/') || !stripped.contains('/') {
        return stripped.to_string();
    }

    // User-global configs apply from any CWD, so workspace-relative commands must be absolute.
    if scope == Scope::User {
        return format!("{ws_trimmed}/{stripped}");
    }

    match provider {
        Provider::Codex | Provider::Gemini => stripped.to_string(),
        Provider::Cursor | Provider::Vscode => format!("${{workspaceFolder}}/{stripped}"),
        Provider::Claude | Provider::Antigravity | Provider::Grok | Provider::T3 => {
            format!("{ws_trimmed}/{stripped}")
        }
    }
}

pub fn build_mcp_json_entry(
    spec: &McpServerSpec,
    provider: Provider,
    scope: Scope,
    workspace_root: &Path,
) -> Map<String, Value> {
    let mut entry = Map::new();
    match &spec.transport {
        McpTransport::Http { url, headers } => {
            if provider == Provider::Gemini {
                entry.insert("httpUrl".to_string(), json!(url));
            } else {
                if matches!(provider, Provider::Claude | Provider::Vscode) {
                    entry.insert("type".to_string(), json!("http"));
                }
                entry.insert("url".to_string(), json!(url));
            }
            if !headers.is_empty() {
                entry.insert("headers".to_string(), json!(headers));
            }
        }
        McpTransport::Stdio { command, args, env } => {
            if matches!(provider, Provider::Claude | Provider::Vscode) {
                entry.insert("type".to_string(), json!("stdio"));
            }
            let cmd = resolve_command_for_provider(command, provider, scope, workspace_root);
            entry.insert("command".to_string(), json!(cmd));
            if !args.is_empty() {
                entry.insert("args".to_string(), json!(args));
            }
            if !env.is_empty() {
                entry.insert("env".to_string(), json!(env));
            }
        }
    }
    if provider == Provider::Gemini
        && let Some(timeout_sec) = spec.tool_timeout_sec
    {
        entry.insert("timeout".to_string(), json!(timeout_sec * 1000));
    }
    entry
}

// ---- Reading MCP servers from every provider ----

pub fn read_provider_mcps(
    ctx: &RuntimeContext,
    provider: Provider,
    scope: Scope,
) -> Result<BTreeMap<String, McpServerSpec>, String> {
    let mut result = BTreeMap::new();
    match provider {
        Provider::Antigravity => {
            let plugins_dir = match scope {
                Scope::Workspace => ctx.workspace_root.join(".agents/plugins"),
                Scope::User => ctx.user_antigravity_plugins_dir(),
            };
            if plugins_dir.is_dir() && !is_symlink(&plugins_dir) {
                let mut entries: Vec<_> = fs::read_dir(&plugins_dir)
                    .map_err(|e| format!("Failed to read {}: {e}", plugins_dir.display()))?
                    .filter_map(|e| e.ok().map(|d| d.path()))
                    .collect();
                entries.sort();
                for plugin_dir in entries {
                    if !plugin_dir.is_dir() || is_symlink(&plugin_dir) {
                        continue;
                    }
                    let mcp_file = plugin_dir.join("mcp_config.json");
                    if !mcp_file.is_file() {
                        continue;
                    }
                    let plugin_json = load_json_object_if_present(&plugin_dir.join("plugin.json"))?
                        .unwrap_or_default();
                    let plugin_disabled = plugin_json
                        .get("disabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let plugin_name = plugin_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    if let Some(obj) = load_json_object_if_present(&mcp_file)?
                        && let Some(Value::Object(servers)) = obj.get("mcpServers")
                    {
                        for (server_key, val) in servers {
                            if let Some(entry_map) = val.as_object() {
                                let logical_name = if servers.len() == 1 && !plugin_name.is_empty()
                                {
                                    plugin_name.clone()
                                } else {
                                    server_key.clone()
                                };
                                if let Ok(mut spec) = McpServerSpec::from_json_entry(
                                    &logical_name,
                                    entry_map,
                                    !plugin_disabled,
                                ) {
                                    if server_key != &logical_name {
                                        spec.antigravity_server_key = Some(server_key.clone());
                                    }
                                    if let Some(dn) =
                                        plugin_json.get("displayName").and_then(Value::as_str)
                                    {
                                        spec.display_name = Some(dn.to_string());
                                    }
                                    if let Some(desc) =
                                        plugin_json.get("description").and_then(Value::as_str)
                                    {
                                        spec.description = Some(desc.to_string());
                                    }
                                    result.insert(logical_name, spec);
                                }
                            }
                        }
                    }
                }
            }
            if scope == Scope::User {
                let global_mcp = ctx.home_dir.join(".gemini/config/mcp_config.json");
                if let Some(obj) = load_json_object_if_present(&global_mcp)?
                    && let Some(Value::Object(servers)) = obj.get("mcpServers")
                {
                    for (name, val) in servers {
                        if let Some(entry_map) = val.as_object()
                            && let Ok(spec) = McpServerSpec::from_json_entry(name, entry_map, true)
                        {
                            result.entry(name.clone()).or_insert(spec);
                        }
                    }
                }
            }
        }
        Provider::Claude => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".mcp.json"),
                Scope::User => ctx.claude_config_dir.join(".claude.json"),
            };
            let disabled_set: BTreeSet<String> = if scope == Scope::Workspace {
                load_json_object_if_present(&ctx.workspace_claude_local_settings())?
                    .and_then(|m| m.get("disabledMcpjsonServers").cloned())
                    .and_then(|v| v.as_array().cloned())
                    .map(|arr| {
                        arr.into_iter()
                            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                BTreeSet::new()
            };
            if let Some(obj) = load_json_object_if_present(&path)?
                && let Some(Value::Object(servers)) = obj.get("mcpServers")
            {
                for (name, val) in servers {
                    if let Some(entry_map) = val.as_object()
                        && let Ok(spec) = McpServerSpec::from_json_entry(
                            name,
                            entry_map,
                            !disabled_set.contains(name),
                        )
                    {
                        result.insert(name.clone(), spec);
                    }
                }
            }
        }
        Provider::Cursor => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".cursor/mcp.json"),
                Scope::User => ctx.home_dir.join(".cursor/mcp.json"),
            };
            if let Some(obj) = load_json_object_if_present(&path)?
                && let Some(Value::Object(servers)) = obj.get("mcpServers")
            {
                for (name, val) in servers {
                    if let Some(entry_map) = val.as_object()
                        && let Ok(spec) = McpServerSpec::from_json_entry(name, entry_map, true)
                    {
                        result.insert(name.clone(), spec);
                    }
                }
            }
        }
        Provider::Gemini => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".gemini/settings.json"),
                Scope::User => ctx.home_dir.join(".gemini/settings.json"),
            };
            if let Some(obj) = load_json_object_if_present(&path)?
                && let Some(Value::Object(servers)) = obj.get("mcpServers")
            {
                for (name, val) in servers {
                    if let Some(entry_map) = val.as_object()
                        && let Ok(spec) = McpServerSpec::from_json_entry(name, entry_map, true)
                    {
                        result.insert(name.clone(), spec);
                    }
                }
            }
        }
        Provider::Vscode => {
            let paths = match scope {
                Scope::Workspace => vec![ctx.workspace_root.join(".vscode/mcp.json")],
                Scope::User => ctx.user_vscode_mcp_paths(),
            };
            for path in paths {
                if let Some(obj) = load_json_object_if_present(&path)?
                    && let Some(Value::Object(servers)) = obj.get("servers")
                {
                    for (name, val) in servers {
                        if let Some(entry_map) = val.as_object()
                            && let Ok(spec) = McpServerSpec::from_json_entry(name, entry_map, true)
                        {
                            result.entry(name.clone()).or_insert(spec);
                        }
                    }
                }
            }
        }
        Provider::Codex => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".codex/config.toml"),
                Scope::User => ctx.codex_home.join("config.toml"),
            };
            read_toml_mcps(&path, &mut result)?;
        }
        Provider::Grok => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".grok/config.toml"),
                Scope::User => ctx.grok_home.join("config.toml"),
            };
            read_toml_mcps(&path, &mut result)?;
        }
        Provider::T3 => {
            if scope == Scope::User {
                let path = ctx.t3_home.join("userdata/settings.json");
                if let Some(obj) = load_json_object_if_present(&path)?
                    && let Some(Value::Object(servers)) = obj.get("mcpServers")
                {
                    for (name, val) in servers {
                        if let Some(entry_map) = val.as_object()
                            && let Ok(spec) = McpServerSpec::from_json_entry(name, entry_map, true)
                        {
                            result.insert(name.clone(), spec);
                        }
                    }
                }
            }
        }
    }
    Ok(result)
}

fn read_toml_mcps(path: &Path, out: &mut BTreeMap<String, McpServerSpec>) -> Result<(), String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to read symlinked TOML file: {}",
            path.display()
        ));
    }
    if !path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
    let doc: DocumentMut = raw
        .parse()
        .map_err(|err| format!("Failed to parse TOML in {}: {err}", path.display()))?;
    let Some(mcp_table) = doc.get("mcp_servers").and_then(Item::as_table) else {
        return Ok(());
    };
    for (name, item) in mcp_table.iter() {
        let Some(tbl) = item.as_table() else {
            continue;
        };
        let enabled = tbl.get("enabled").and_then(Item::as_bool).unwrap_or(true);
        let startup_timeout_sec = tbl
            .get("startup_timeout_sec")
            .and_then(Item::as_integer)
            .and_then(|v| u64::try_from(v).ok());
        let tool_timeout_sec = tbl
            .get("tool_timeout_sec")
            .and_then(Item::as_integer)
            .and_then(|v| u64::try_from(v).ok());

        let transport = if let Some(url) = tbl.get("url").and_then(Item::as_str) {
            let mut headers = BTreeMap::new();
            for key in ["http_headers", "headers"] {
                if let Some(h_tbl) = tbl.get(key).and_then(Item::as_table) {
                    for (hk, hv) in h_tbl.iter() {
                        if let Some(s) = hv.as_str() {
                            headers.insert(hk.to_string(), s.to_string());
                        }
                    }
                }
            }
            McpTransport::Http {
                url: url.to_string(),
                headers,
            }
        } else if let Some(command) = tbl.get("command").and_then(Item::as_str) {
            let args = tbl
                .get("args")
                .and_then(Item::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let mut env = BTreeMap::new();
            if let Some(e_tbl) = tbl.get("env").and_then(Item::as_table) {
                for (ek, ev) in e_tbl.iter() {
                    if let Some(s) = ev.as_str() {
                        env.insert(ek.to_string(), s.to_string());
                    }
                }
            }
            McpTransport::Stdio {
                command: command.to_string(),
                args,
                env,
            }
        } else {
            continue;
        };

        out.insert(
            name.to_string(),
            McpServerSpec {
                name: name.to_string(),
                display_name: None,
                description: None,
                antigravity_server_key: None,
                transport,
                autoload: enabled,
                startup_timeout_sec,
                tool_timeout_sec,
            },
        );
    }
    Ok(())
}

// ---- Writing / removing individual MCP entries (key-level merge preserving user keys) ----

pub fn upsert_provider_mcp(
    ctx: &RuntimeContext,
    provider: Provider,
    scope: Scope,
    spec: &McpServerSpec,
) -> Result<Vec<String>, String> {
    let mut written = Vec::new();
    match provider {
        Provider::Antigravity => {
            let plugins_dir = match scope {
                Scope::Workspace => ctx.workspace_root.join(".agents/plugins"),
                Scope::User => ctx.user_antigravity_plugins_dir(),
            };
            let plugin_dir = plugins_dir.join(&spec.name);
            write_antigravity_mcp_plugin(&plugin_dir, spec, scope, &ctx.workspace_root)?;
            written.push(plugin_dir.display().to_string());
        }
        Provider::Claude => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".mcp.json"),
                Scope::User => ctx.claude_config_dir.join(".claude.json"),
            };
            let mut root = load_json_object_if_present(&path)?.unwrap_or_default();
            let servers = root
                .entry("mcpServers".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            let servers_map = servers
                .as_object_mut()
                .ok_or_else(|| format!("Expected mcpServers object in {}", path.display()))?;
            if scope == Scope::Workspace || spec.autoload {
                servers_map.insert(
                    spec.name.clone(),
                    Value::Object(build_mcp_json_entry(
                        spec,
                        Provider::Claude,
                        scope,
                        &ctx.workspace_root,
                    )),
                );
            } else {
                servers_map.remove(&spec.name);
            }
            let mode = if scope == Scope::User { 0o600 } else { 0o644 };
            atomic_write_json(&path, &Value::Object(root), mode)?;
            written.push(path.display().to_string());

            if scope == Scope::Workspace {
                let settings_path = ctx.workspace_claude_local_settings();
                let mut settings = load_json_object_if_present(&settings_path)?.unwrap_or_default();
                let mut disabled: BTreeSet<String> = settings
                    .get("disabledMcpjsonServers")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                if spec.autoload {
                    disabled.remove(&spec.name);
                } else {
                    disabled.insert(spec.name.clone());
                }
                settings.insert(
                    "disabledMcpjsonServers".to_string(),
                    json!(disabled.into_iter().collect::<Vec<_>>()),
                );
                atomic_write_json(&settings_path, &Value::Object(settings), 0o644)?;
            }
        }
        Provider::Cursor => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".cursor/mcp.json"),
                Scope::User => ctx.home_dir.join(".cursor/mcp.json"),
            };
            upsert_json_mcp_map(
                &path,
                "mcpServers",
                spec,
                Provider::Cursor,
                scope,
                &ctx.workspace_root,
                false,
            )?;
            written.push(path.display().to_string());
        }
        Provider::Gemini => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".gemini/settings.json"),
                Scope::User => ctx.home_dir.join(".gemini/settings.json"),
            };
            upsert_json_mcp_map(
                &path,
                "mcpServers",
                spec,
                Provider::Gemini,
                scope,
                &ctx.workspace_root,
                false,
            )?;
            written.push(path.display().to_string());
        }
        Provider::Vscode => {
            let paths = match scope {
                Scope::Workspace => vec![ctx.workspace_root.join(".vscode/mcp.json")],
                Scope::User => ctx.user_vscode_mcp_paths(),
            };
            for path in paths {
                upsert_json_mcp_map(
                    &path,
                    "servers",
                    spec,
                    Provider::Vscode,
                    scope,
                    &ctx.workspace_root,
                    true,
                )?;
                written.push(path.display().to_string());
            }
        }
        Provider::Codex => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".codex/config.toml"),
                Scope::User => ctx.codex_home.join("config.toml"),
            };
            upsert_toml_mcp(&path, spec, Provider::Codex, scope, &ctx.workspace_root)?;
            written.push(path.display().to_string());
        }
        Provider::Grok => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".grok/config.toml"),
                Scope::User => ctx.grok_home.join("config.toml"),
            };
            upsert_toml_mcp(&path, spec, Provider::Grok, scope, &ctx.workspace_root)?;
            written.push(path.display().to_string());
        }
        Provider::T3 => {
            let path = ctx.t3_home.join("userdata/settings.json");
            upsert_t3_mcp(&path, spec, &ctx.workspace_root)?;
            written.push(path.display().to_string());
        }
    }
    Ok(written)
}

pub fn remove_provider_mcp(
    ctx: &RuntimeContext,
    provider: Provider,
    scope: Scope,
    server_name: &str,
) -> Result<bool, String> {
    match provider {
        Provider::Antigravity => {
            let plugins_dir = match scope {
                Scope::Workspace => ctx.workspace_root.join(".agents/plugins"),
                Scope::User => ctx.user_antigravity_plugins_dir(),
            };
            let plugin_dir = plugins_dir.join(server_name);
            let mut removed = false;
            if plugin_dir.exists() {
                remove_path_if_exists(&plugin_dir)?;
                removed = true;
            }
            if scope == Scope::User {
                let global_mcp = ctx.home_dir.join(".gemini/config/mcp_config.json");
                if remove_json_mcp_key(&global_mcp, "mcpServers", server_name, 0o600)? {
                    removed = true;
                }
            }
            Ok(removed)
        }
        Provider::Claude => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".mcp.json"),
                Scope::User => ctx.claude_config_dir.join(".claude.json"),
            };
            let mode = if scope == Scope::User { 0o600 } else { 0o644 };
            let removed = remove_json_mcp_key(&path, "mcpServers", server_name, mode)?;
            if scope == Scope::Workspace {
                let settings_path = ctx.workspace_claude_local_settings();
                if let Some(mut settings) = load_json_object_if_present(&settings_path)?
                    && let Some(Value::Array(arr)) = settings.get_mut("disabledMcpjsonServers")
                {
                    let prev_len = arr.len();
                    arr.retain(|v| v.as_str() != Some(server_name));
                    if arr.len() != prev_len {
                        atomic_write_json(&settings_path, &Value::Object(settings), 0o644)?;
                    }
                }
            }
            Ok(removed)
        }
        Provider::Cursor => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".cursor/mcp.json"),
                Scope::User => ctx.home_dir.join(".cursor/mcp.json"),
            };
            remove_json_mcp_key(&path, "mcpServers", server_name, 0o644)
        }
        Provider::Gemini => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".gemini/settings.json"),
                Scope::User => ctx.home_dir.join(".gemini/settings.json"),
            };
            remove_json_mcp_key(&path, "mcpServers", server_name, 0o644)
        }
        Provider::Vscode => {
            let paths = match scope {
                Scope::Workspace => vec![ctx.workspace_root.join(".vscode/mcp.json")],
                Scope::User => ctx.user_vscode_mcp_paths(),
            };
            let mut any = false;
            for path in paths {
                if remove_json_mcp_key(&path, "servers", server_name, 0o644)? {
                    any = true;
                }
            }
            Ok(any)
        }
        Provider::Codex => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".codex/config.toml"),
                Scope::User => ctx.codex_home.join("config.toml"),
            };
            remove_toml_mcp(&path, server_name)
        }
        Provider::Grok => {
            let path = match scope {
                Scope::Workspace => ctx.workspace_root.join(".grok/config.toml"),
                Scope::User => ctx.grok_home.join("config.toml"),
            };
            remove_toml_mcp(&path, server_name)
        }
        Provider::T3 => {
            let path = ctx.t3_home.join("userdata/settings.json");
            remove_json_mcp_key(
                &path,
                "mcpServers",
                &server_name.to_ascii_lowercase(),
                0o600,
            )
        }
    }
}

pub fn write_antigravity_mcp_plugin(
    plugin_dir: &Path,
    spec: &McpServerSpec,
    scope: Scope,
    workspace_root: &Path,
) -> Result<(), String> {
    if is_symlink(plugin_dir) {
        return Err(format!(
            "Refusing to overwrite symlinked plugin directory: {}",
            plugin_dir.display()
        ));
    }
    ensure_safe_dir(plugin_dir)?;
    let mut manifest = Map::new();
    manifest.insert("name".to_string(), json!(spec.name));
    manifest.insert(
        "displayName".to_string(),
        json!(spec.display_name.as_deref().unwrap_or(&spec.name)),
    );
    manifest.insert(
        "description".to_string(),
        json!(
            spec.description
                .clone()
                .unwrap_or_else(|| format!("MCP server {}", spec.name))
        ),
    );
    if !spec.autoload {
        manifest.insert("disabled".to_string(), json!(true));
    }
    atomic_write_json(
        &plugin_dir.join("plugin.json"),
        &Value::Object(manifest),
        0o644,
    )?;

    let server_key = spec.antigravity_server_key.as_deref().unwrap_or(&spec.name);
    let mut servers_map = Map::new();
    servers_map.insert(
        server_key.to_string(),
        Value::Object(build_mcp_json_entry(
            spec,
            Provider::Antigravity,
            scope,
            workspace_root,
        )),
    );
    let mut mcp_config = Map::new();
    mcp_config.insert("mcpServers".to_string(), Value::Object(servers_map));
    atomic_write_json(
        &plugin_dir.join("mcp_config.json"),
        &Value::Object(mcp_config),
        0o644,
    )
}

fn upsert_json_mcp_map(
    path: &Path,
    servers_key: &str,
    spec: &McpServerSpec,
    provider: Provider,
    scope: Scope,
    workspace_root: &Path,
    ensure_inputs_array: bool,
) -> Result<(), String> {
    let mut root = load_json_object_if_present(path)?.unwrap_or_default();
    if ensure_inputs_array && !root.contains_key("inputs") {
        root.insert("inputs".to_string(), Value::Array(Vec::new()));
    }
    let servers = root
        .entry(servers_key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers_map = servers
        .as_object_mut()
        .ok_or_else(|| format!("Expected '{servers_key}' object in {}", path.display()))?;
    if spec.autoload {
        servers_map.insert(
            spec.name.clone(),
            Value::Object(build_mcp_json_entry(spec, provider, scope, workspace_root)),
        );
    } else {
        servers_map.remove(&spec.name);
    }
    atomic_write_json(path, &Value::Object(root), 0o644)
}

fn remove_json_mcp_key(
    path: &Path,
    servers_key: &str,
    server_name: &str,
    mode: u32,
) -> Result<bool, String> {
    let Some(mut root) = load_json_object_if_present(path)? else {
        return Ok(false);
    };
    let Some(servers_map) = root.get_mut(servers_key).and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    if servers_map.remove(server_name).is_none() {
        return Ok(false);
    }
    atomic_write_json(path, &Value::Object(root), mode)?;
    Ok(true)
}

pub fn upsert_toml_mcp(
    path: &Path,
    spec: &McpServerSpec,
    provider: Provider,
    scope: Scope,
    workspace_root: &Path,
) -> Result<(), String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to write symlinked TOML file: {}",
            path.display()
        ));
    }
    let mut doc: DocumentMut = if path.is_file() {
        fs::read_to_string(path)
            .map_err(|err| format!("Failed to read {}: {err}", path.display()))?
            .parse()
            .map_err(|err| format!("Failed to parse TOML in {}: {err}", path.display()))?
    } else {
        DocumentMut::new()
    };

    if !doc.contains_key("mcp_servers") {
        let mut t = Table::new();
        t.set_implicit(true);
        doc["mcp_servers"] = Item::Table(t);
    }
    let mcp_servers = doc["mcp_servers"]
        .as_table_mut()
        .ok_or_else(|| format!("Expected [mcp_servers] table in {}", path.display()))?;

    let mut srv = Table::new();
    match &spec.transport {
        McpTransport::Http { url, headers } => {
            srv["url"] = toml_value(url.as_str());
            srv["enabled"] = toml_value(spec.autoload);
            if let Some(t) = spec.startup_timeout_sec {
                srv["startup_timeout_sec"] = toml_value(t as i64);
            }
            if let Some(t) = spec.tool_timeout_sec {
                srv["tool_timeout_sec"] = toml_value(t as i64);
            }
            if !headers.is_empty() {
                let mut h_tbl = Table::new();
                for (k, v) in headers {
                    h_tbl[k.as_str()] = toml_value(v.as_str());
                }
                let header_key = if provider == Provider::Codex {
                    "http_headers"
                } else {
                    "headers"
                };
                srv[header_key] = Item::Table(h_tbl);
            }
        }
        McpTransport::Stdio { command, args, env } => {
            let cmd = resolve_command_for_provider(command, provider, scope, workspace_root);
            srv["command"] = toml_value(cmd.as_str());
            if !args.is_empty() {
                let mut arr = Array::new();
                for a in args {
                    arr.push(a.as_str());
                }
                srv["args"] = toml_value(arr);
            }
            srv["enabled"] = toml_value(spec.autoload);
            if let Some(t) = spec.startup_timeout_sec {
                srv["startup_timeout_sec"] = toml_value(t as i64);
            }
            if let Some(t) = spec.tool_timeout_sec {
                srv["tool_timeout_sec"] = toml_value(t as i64);
            }
            if !env.is_empty() {
                let mut e_tbl = Table::new();
                for (k, v) in env {
                    e_tbl[k.as_str()] = toml_value(v.as_str());
                }
                srv["env"] = Item::Table(e_tbl);
            }
        }
    }
    mcp_servers.insert(&spec.name, Item::Table(srv));
    let mode = if scope == Scope::User && provider == Provider::Grok {
        0o600
    } else {
        0o644
    };
    atomic_write_text(path, &doc.to_string(), mode)
}

pub fn remove_toml_mcp(path: &Path, server_name: &str) -> Result<bool, String> {
    if !path.is_file() || is_symlink(path) {
        return Ok(false);
    }
    let mut doc: DocumentMut = fs::read_to_string(path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?
        .parse()
        .map_err(|err| format!("Failed to parse TOML in {}: {err}", path.display()))?;
    let Some(mcp_servers) = doc.get_mut("mcp_servers").and_then(Item::as_table_mut) else {
        return Ok(false);
    };
    if mcp_servers.remove(server_name).is_none() {
        return Ok(false);
    }
    atomic_write_text(path, &doc.to_string(), 0o644)?;
    Ok(true)
}

pub fn is_valid_t3_server_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.is_empty() || lower.len() > 48 {
        return false;
    }
    if matches!(lower.as_str(), "t3-code" | "t3-code-direct") {
        return false;
    }
    let mut chars = lower.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn upsert_t3_mcp(path: &Path, spec: &McpServerSpec, workspace_root: &Path) -> Result<(), String> {
    if !is_valid_t3_server_name(&spec.name) {
        return Ok(());
    }
    let t3_name = spec.name.to_ascii_lowercase();
    let mut root = load_json_object_if_present(path)?.unwrap_or_default();
    let servers = root
        .entry("mcpServers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers_map = servers
        .as_object_mut()
        .ok_or_else(|| format!("Expected mcpServers object in {}", path.display()))?;

    let mut entry = build_mcp_json_entry(spec, Provider::T3, Scope::User, workspace_root);
    entry.insert("enabled".to_string(), json!(spec.autoload));
    if let Some(prev) = servers_map.get(&t3_name).and_then(Value::as_object) {
        for keep_key in ["oauth", "valueRedacted"] {
            if let Some(v) = prev.get(keep_key)
                && !entry.contains_key(keep_key)
            {
                entry.insert(keep_key.to_string(), v.clone());
            }
        }
    }
    servers_map.insert(t3_name, Value::Object(entry));
    atomic_write_json(path, &Value::Object(root), 0o600)
}

// ---- Frontmatter parsing and translation (Rules, Skills, Subagents) ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownFrontmatter {
    pub fields: Vec<(String, Vec<String>)>,
    pub body: String,
    pub had_frontmatter: bool,
}

pub fn split_markdown_frontmatter(content: &str) -> MarkdownFrontmatter {
    let normalized = content.replace("\r\n", "\n");
    if !normalized.starts_with("---\n") {
        return MarkdownFrontmatter {
            fields: Vec::new(),
            body: normalized,
            had_frontmatter: false,
        };
    }
    let rest = &normalized[4..];
    let mut end_offset = None;
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches('\n');
        if trimmed == "---" {
            end_offset = Some((pos, pos + line.len()));
            break;
        }
        pos += line.len();
    }
    let Some((fm_end, body_start)) = end_offset else {
        return MarkdownFrontmatter {
            fields: Vec::new(),
            body: normalized,
            had_frontmatter: false,
        };
    };
    let fm_text = &rest[..fm_end];
    let body = rest[body_start..].to_string();

    let mut fields: Vec<(String, Vec<String>)> = Vec::new();
    for line in fm_text.lines() {
        if !line.is_empty()
            && !line.starts_with(' ')
            && !line.starts_with('\t')
            && line.contains(':')
        {
            let (key, _) = line.split_once(':').unwrap();
            fields.push((key.trim().to_string(), vec![line.to_string()]));
        } else if let Some(last) = fields.last_mut() {
            last.1.push(line.to_string());
        } else if !line.trim().is_empty() {
            fields.push((String::new(), vec![line.to_string()]));
        }
    }

    MarkdownFrontmatter {
        fields,
        body,
        had_frontmatter: true,
    }
}

pub fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_fm_scalar(lines: &[String]) -> String {
    let first = lines
        .first()
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim())
        .unwrap_or("");
    if matches!(first, ">" | ">-" | "|" | "|-") {
        lines[1..]
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        strip_quotes(first)
    }
}

fn parse_fm_list(lines: &[String]) -> Vec<String> {
    let mut items = Vec::new();
    let inline = lines
        .first()
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| strip_quotes(v.trim()))
        .unwrap_or_default();
    if inline.starts_with('[') && inline.ends_with(']') {
        for tok in inline[1..inline.len() - 1].split(',') {
            let clean = strip_quotes(tok);
            if !clean.is_empty() {
                items.push(clean);
            }
        }
    } else if !inline.is_empty() {
        for tok in inline.split(',') {
            let clean = strip_quotes(tok);
            if !clean.is_empty() {
                items.push(clean);
            }
        }
    }
    for extra in lines.iter().skip(1) {
        let s = extra.trim();
        if let Some(rest) = s.strip_prefix("- ") {
            let clean = strip_quotes(rest);
            if !clean.is_empty() {
                items.push(clean);
            }
        }
    }
    items
}

fn yaml_quote_if_needed(val: &str) -> String {
    if val.is_empty()
        || val.contains(':')
        || val.contains('#')
        || val.contains('\n')
        || val.starts_with('*')
        || val.starts_with('[')
        || val.starts_with('{')
    {
        format!("\"{}\"", val.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        val.to_string()
    }
}

pub fn rewrite_skill_frontmatter(
    content: &str,
    projected_name: &str,
    disable_model_invocation: Option<bool>,
) -> String {
    let fm = split_markdown_frontmatter(content);
    if !fm.had_frontmatter {
        return content.to_string();
    }
    let mut out_lines: Vec<String> = Vec::new();
    let mut saw_name = false;
    let mut saw_dmi = false;
    for (key, lines) in &fm.fields {
        if key == "name" {
            out_lines.push(format!("name: {projected_name}"));
            saw_name = true;
        } else if key == "disable-model-invocation" {
            if let Some(dmi) = disable_model_invocation {
                out_lines.push(format!(
                    "disable-model-invocation: {}",
                    if dmi { "true" } else { "false" }
                ));
                saw_dmi = true;
            } else {
                out_lines.extend(lines.iter().cloned());
            }
        } else {
            out_lines.extend(lines.iter().cloned());
        }
    }
    if !saw_name {
        out_lines.insert(0, format!("name: {projected_name}"));
    }
    if let Some(dmi) = disable_model_invocation
        && !saw_dmi
    {
        out_lines.push(format!(
            "disable-model-invocation: {}",
            if dmi { "true" } else { "false" }
        ));
    }
    format!("---\n{}\n---\n{}", out_lines.join("\n"), fm.body)
}

// ---- Scoped Rules translation ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSpec {
    pub name: String,
    pub description: Option<String>,
    pub always_apply: bool,
    pub globs: Vec<String>,
    pub body: String,
}

impl RuleSpec {
    pub fn from_markdown(name: &str, content: &str) -> Self {
        let fm = split_markdown_frontmatter(content);
        let mut description = None;
        let mut always_apply = true;
        let mut explicit_always = false;
        let mut globs = Vec::new();

        for (key, lines) in &fm.fields {
            match key.as_str() {
                "description" | "summary" => {
                    let v = parse_fm_scalar(lines);
                    if !v.is_empty() {
                        description = Some(v);
                    }
                }
                "alwaysApply" => {
                    always_apply = parse_fm_scalar(lines).eq_ignore_ascii_case("true");
                    explicit_always = true;
                }
                "trigger" => {
                    let v = parse_fm_scalar(lines).to_ascii_lowercase();
                    always_apply = v == "always_on";
                    explicit_always = true;
                }
                "globs" | "paths" | "applyTo" => {
                    globs.extend(parse_fm_list(lines));
                }
                _ => {}
            }
        }
        if !explicit_always && !globs.is_empty() {
            always_apply = false;
        }
        Self {
            name: name.to_string(),
            description,
            always_apply,
            globs,
            body: fm.body,
        }
    }

    pub fn render_for_provider(&self, provider: Provider) -> String {
        let body = self.body.trim_start_matches('\n');
        match provider {
            Provider::Antigravity => {
                let mut fm = Vec::new();
                let trigger = if !self.globs.is_empty() {
                    "glob"
                } else if self.always_apply {
                    "always_on"
                } else {
                    "model_decision"
                };
                fm.push(format!("trigger: {trigger}"));
                if let Some(ref desc) = self.description {
                    fm.push(format!("description: {}", yaml_quote_if_needed(desc)));
                }
                if !self.globs.is_empty() {
                    fm.push(format!(
                        "globs: {}",
                        yaml_quote_if_needed(&self.globs.join(", "))
                    ));
                }
                format!("---\n{}\n---\n\n{}\n", fm.join("\n"), body.trim_end())
            }
            Provider::Claude => {
                let mut fm = Vec::new();
                if let Some(ref desc) = self.description {
                    fm.push(format!("description: {}", yaml_quote_if_needed(desc)));
                }
                if !self.globs.is_empty() {
                    fm.push("paths:".to_string());
                    for g in &self.globs {
                        fm.push(format!("  - {}", yaml_quote_if_needed(g)));
                    }
                }
                if fm.is_empty() {
                    format!("{}\n", body.trim_end())
                } else {
                    format!("---\n{}\n---\n\n{}\n", fm.join("\n"), body.trim_end())
                }
            }
            Provider::Cursor | Provider::Grok => {
                let mut fm = Vec::new();
                if let Some(ref desc) = self.description {
                    fm.push(format!("description: {}", yaml_quote_if_needed(desc)));
                }
                if !self.globs.is_empty() {
                    fm.push(format!(
                        "globs: {}",
                        yaml_quote_if_needed(&self.globs.join(", "))
                    ));
                }
                fm.push(format!(
                    "alwaysApply: {}",
                    if self.always_apply && self.globs.is_empty() {
                        "true"
                    } else {
                        "false"
                    }
                ));
                format!("---\n{}\n---\n\n{}\n", fm.join("\n"), body.trim_end())
            }
            Provider::Vscode => {
                let mut fm = Vec::new();
                if let Some(ref desc) = self.description {
                    fm.push(format!("description: {}", yaml_quote_if_needed(desc)));
                }
                let apply_to = if self.globs.is_empty() {
                    "**".to_string()
                } else {
                    self.globs.join(", ")
                };
                fm.push(format!("applyTo: {}", yaml_quote_if_needed(&apply_to)));
                format!("---\n{}\n---\n\n{}\n", fm.join("\n"), body.trim_end())
            }
            Provider::Codex | Provider::Gemini | Provider::T3 => {
                let mut out = String::new();
                out.push_str(&format!("## Rule: {}\n\n", self.name));
                if let Some(ref desc) = self.description {
                    out.push_str(&format!("_{desc}_\n\n"));
                }
                if !self.globs.is_empty() {
                    out.push_str(&format!("Applies to: `{}`\n\n", self.globs.join("`, `")));
                }
                out.push_str(body.trim_end());
                out.push('\n');
                out
            }
        }
    }
}

// ---- Subagents translation (Markdown, Antigravity frontmatter, Codex TOML) ----

const ANTIGRAVITY_VALID_MODEL_TIERS: &[&str] = &["inherit", "flash", "flash_lite", "pro"];
const ANTIGRAVITY_READONLY_TOOLS: &[&str] = &["read_file", "search_web"];
const ANTIGRAVITY_DEFAULT_TOOLS: &[&str] = &[
    "read_file",
    "edit_file",
    "write_file",
    "run_command",
    "manage_task",
    "search_web",
];

fn map_tool_to_antigravity(raw: &str) -> Vec<String> {
    match raw.to_ascii_lowercase().as_str() {
        "read" | "glob" | "grep" | "ls" => vec!["read_file".to_string()],
        "edit" | "multiedit" => vec!["edit_file".to_string()],
        "write" | "notebookedit" => vec!["write_file".to_string()],
        "bash" | "shell" => vec!["run_command".to_string(), "manage_task".to_string()],
        "websearch" | "webfetch" => vec!["search_web".to_string()],
        "task" | "agent" => vec!["invoke_subagent".to_string(), "send_message".to_string()],
        other => {
            if !other.is_empty()
                && other.chars().next().unwrap().is_ascii_lowercase()
                && other
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                vec![other.to_string()]
            } else {
                Vec::new()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentSpec {
    pub name: String,
    pub description: Option<String>,
    pub readonly: bool,
    pub raw_markdown: String,
    pub body: String,
}

impl SubagentSpec {
    pub fn from_markdown(name: &str, content: &str) -> Self {
        let fm = split_markdown_frontmatter(content);
        let mut description = None;
        let mut readonly = false;
        for (key, lines) in &fm.fields {
            if key == "description" {
                let d = parse_fm_scalar(lines);
                if !d.is_empty() {
                    description = Some(d);
                }
            } else if key == "readonly" && parse_fm_scalar(lines).eq_ignore_ascii_case("true") {
                readonly = true;
            }
        }
        Self {
            name: name.to_string(),
            description,
            readonly,
            raw_markdown: rewrite_skill_frontmatter(content, name, None),
            body: fm.body,
        }
    }

    pub fn from_codex_toml(fallback_name: &str, content: &str) -> Result<Self, String> {
        let doc: DocumentMut = content
            .parse()
            .map_err(|err| format!("Failed to parse Codex agent TOML: {err}"))?;
        let name = doc
            .get("name")
            .and_then(Item::as_str)
            .unwrap_or(fallback_name)
            .to_string();
        let description = doc
            .get("description")
            .and_then(Item::as_str)
            .map(ToOwned::to_owned);
        let readonly = doc
            .get("sandbox_mode")
            .and_then(Item::as_str)
            .map(|s| s == "read-only")
            .unwrap_or(false);
        let body = doc
            .get("developer_instructions")
            .and_then(Item::as_str)
            .unwrap_or("")
            .to_string();

        let mut fm = vec![format!("name: {name}")];
        if let Some(ref desc) = description {
            fm.push(format!("description: {}", yaml_quote_if_needed(desc)));
        }
        if readonly {
            fm.push("readonly: true".to_string());
        }
        let raw_markdown = format!("---\n{}\n---\n\n{}\n", fm.join("\n"), body.trim_end());
        Ok(Self {
            name,
            description,
            readonly,
            raw_markdown,
            body,
        })
    }

    pub fn render_for_provider(&self, provider: Provider) -> String {
        match provider {
            Provider::Antigravity => normalize_antigravity_agent_frontmatter(&self.raw_markdown),
            Provider::Codex => {
                let mut doc = DocumentMut::new();
                doc["name"] = toml_value(self.name.as_str());
                if let Some(ref desc) = self.description {
                    doc["description"] = toml_value(desc.as_str());
                }
                if self.readonly {
                    doc["sandbox_mode"] = toml_value("read-only");
                }
                doc["developer_instructions"] = toml_value(self.body.trim());
                doc.to_string()
            }
            _ => self.raw_markdown.clone(),
        }
    }
}

pub fn normalize_antigravity_agent_frontmatter(content: &str) -> String {
    let fm = split_markdown_frontmatter(content);
    if !fm.had_frontmatter {
        return content.to_string();
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut has_tools = false;
    let mut explicit_tools_mapped: Vec<String> = Vec::new();
    let mut explicit_tools_raw_nonempty = false;
    let mut disallowed_mapped: BTreeSet<String> = BTreeSet::new();
    let mut is_readonly = false;
    let mut has_subagent = false;
    let mut has_main_agent = false;

    for (key, lines) in &fm.fields {
        match key.as_str() {
            "color" | "is_background" => continue,
            "readonly" => {
                if parse_fm_scalar(lines).eq_ignore_ascii_case("true") {
                    is_readonly = true;
                }
                continue;
            }
            "disallowedTools" => {
                for raw in parse_fm_list(lines) {
                    for mapped in map_tool_to_antigravity(&raw) {
                        disallowed_mapped.insert(mapped);
                    }
                }
                continue;
            }
            "model" => {
                let val = parse_fm_scalar(lines);
                if ANTIGRAVITY_VALID_MODEL_TIERS.contains(&val.as_str()) {
                    out_lines.extend(lines.iter().cloned());
                }
                continue;
            }
            "tools" => {
                has_tools = true;
                let raw_items = parse_fm_list(lines);
                explicit_tools_raw_nonempty = !raw_items.is_empty();
                for raw in raw_items {
                    for mapped in map_tool_to_antigravity(&raw) {
                        if !explicit_tools_mapped.contains(&mapped) {
                            explicit_tools_mapped.push(mapped);
                        }
                    }
                }
                continue;
            }
            "subagent" => {
                has_subagent = true;
                out_lines.extend(lines.iter().cloned());
            }
            "mainAgent" => {
                has_main_agent = true;
                out_lines.extend(lines.iter().cloned());
            }
            _ => out_lines.extend(lines.iter().cloned()),
        }
    }

    let base_tools: Vec<String> = if is_readonly {
        if !explicit_tools_mapped.is_empty() {
            explicit_tools_mapped
                .into_iter()
                .filter(|t| ANTIGRAVITY_READONLY_TOOLS.contains(&t.as_str()))
                .collect()
        } else {
            ANTIGRAVITY_READONLY_TOOLS
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        }
    } else if has_tools {
        if !explicit_tools_mapped.is_empty() {
            explicit_tools_mapped
        } else if explicit_tools_raw_nonempty {
            ANTIGRAVITY_READONLY_TOOLS
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        } else {
            ANTIGRAVITY_DEFAULT_TOOLS
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        }
    } else {
        ANTIGRAVITY_DEFAULT_TOOLS
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    };

    let mut final_tools: Vec<String> = base_tools
        .into_iter()
        .filter(|t| !disallowed_mapped.contains(t))
        .collect();
    if final_tools.is_empty() && disallowed_mapped.is_empty() {
        final_tools = ANTIGRAVITY_READONLY_TOOLS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }

    if !has_subagent {
        out_lines.push("subagent: true".to_string());
    }
    if !has_main_agent {
        out_lines.push("mainAgent: true".to_string());
    }
    out_lines.push(format!("tools: [{}]", final_tools.join(", ")));

    format!("---\n{}\n---\n{}", out_lines.join("\n"), fm.body)
}
