use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::providers::{AssetKind, Provider, Scope};

#[derive(Debug, Clone)]
pub enum Command {
    InstallPackages {
        dry_run: bool,
        json: bool,
    },
    Inspect {
        scope: Option<Scope>,
        kind: Option<AssetKind>,
        providers: Option<BTreeSet<Provider>>,
        json: bool,
    },
    Diff {
        scope: Option<Scope>,
        kind: Option<AssetKind>,
        providers: Option<BTreeSet<Provider>>,
        json: bool,
    },
    Sync {
        from: Provider,
        to: Vec<Provider>,
        kinds: Vec<AssetKind>,
        only: BTreeSet<String>,
        scope: Scope,
        overwrite: bool,
        dry_run: bool,
        json: bool,
    },
    Localize {
        kind: AssetKind,
        name: String,
        from: Option<Provider>,
        providers: Option<BTreeSet<Provider>>,
        package_name: Option<String>,
        keep_workspace: bool,
        dry_run: bool,
        json: bool,
    },
    Promote {
        package_id: Option<String>,
        kind: Option<AssetKind>,
        name: Option<String>,
        to: Vec<Provider>,
        keep_local: bool,
        dry_run: bool,
        json: bool,
    },
    Help,
}

#[derive(Debug, Clone)]
pub struct ParsedCli {
    pub workspace: Option<PathBuf>,
    pub command: Command,
}

pub fn usage_text() -> &'static str {
    "agent-config-sync — Two-tier agent package installer and workspace config management CLI

USAGE:
  agent-config-sync [--workspace <path>] <subcommand> [options]

SUBCOMMANDS:
  install-packages [--dry-run] [--json]
      Install active packages from target_package.config(.override).yaml into
      user-global provider directories (~/.gemini/config, ~/.claude, ~/.codex,
      ~/.cursor, ~/.grok, ~/.gemini, ~/.copilot, ~/.vscode-server, ~/.t3).
      Never modifies Git-tracked workspace agent files.

  inspect [--scope workspace|user|all] [--kind instruction|rule|skill|agent|mcp|all]
          [--provider <p[,p...]>] [--json]
      Inventory instructions, scoped rules, skills, subagents, and MCP servers
      across workspace and user-global provider configurations.

  diff [--scope workspace|user] [--kind ...] [--provider ...] [--json]
      Show configuration items that are exclusive to a subset of providers or
      have diverged across providers (defaults to --scope workspace).

  sync --from <provider> --to <provider[,provider...]|all>
       [--kind <kind[,kind...]|all>] [--only <name[,name...]>]
       [--scope workspace|user] [--overwrite] [--dry-run] [--json]
      Translate and copy selected configuration items from one provider to others.
      Skips conflicting destinations unless --overwrite is specified.

  localize --kind <skill|rule|agent|mcp|instruction> --name <name>
           [--from <provider>] [--providers <p[,p...]|all>]
           [--package <pkg_name>] [--keep-workspace] [--dry-run] [--json]
      Move a workspace edit into a gitignored local package under
      .devcontainer/config/agents/packages/, enable it in
      target_package.config.override.yaml, install it into user-global provider
      dirs immediately (survives docker compose down -v), and remove the
      workspace copy so git diff clears.

  promote (--package <category>/<name> | --kind <kind> --name <name>)
          [--to <provider[,provider...]|all>] [--keep-local] [--dry-run] [--json]
      Promote a localized package back into Git-tracked workspace provider paths
      and remove it from target_package.config.override.yaml.

PROVIDERS:
  antigravity, claude, codex, cursor, grok, gemini, vscode, t3
"
}

fn parse_provider_csv(raw: &str) -> Result<Vec<Provider>, String> {
    let mut out = Vec::new();
    for tok in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if tok.eq_ignore_ascii_case("all") {
            for p in Provider::ALL {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        } else {
            let p = Provider::parse(tok)?;
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    if out.is_empty() {
        return Err("Provider list must not be empty".to_string());
    }
    Ok(out)
}

fn parse_kind_csv(raw: &str) -> Result<Vec<AssetKind>, String> {
    let mut out = Vec::new();
    for tok in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if tok.eq_ignore_ascii_case("all") {
            for k in AssetKind::ALL {
                if !out.contains(&k) {
                    out.push(k);
                }
            }
        } else {
            let k = AssetKind::parse(tok)?;
            if !out.contains(&k) {
                out.push(k);
            }
        }
    }
    if out.is_empty() {
        return Err("Kind list must not be empty".to_string());
    }
    Ok(out)
}

fn take_arg<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str, String> {
    *idx += 1;
    args.get(*idx)
        .map(String::as_str)
        .ok_or_else(|| format!("Flag '{flag}' requires a value"))
}

pub fn parse_args(args: &[String]) -> Result<ParsedCli, String> {
    let mut workspace: Option<PathBuf> = None;
    let mut idx = 0;

    while idx < args.len() {
        match args[idx].as_str() {
            "-h" | "--help" => {
                return Ok(ParsedCli {
                    workspace,
                    command: Command::Help,
                });
            }
            "--workspace" => {
                let v = take_arg(args, &mut idx, "--workspace")?;
                workspace = Some(PathBuf::from(v));
                idx += 1;
            }
            _ => break,
        }
    }

    let Some(subcmd) = args.get(idx).map(String::as_str) else {
        return Ok(ParsedCli {
            workspace,
            command: Command::Help,
        });
    };
    idx += 1;

    match subcmd {
        "help" | "-h" | "--help" => Ok(ParsedCli {
            workspace,
            command: Command::Help,
        }),
        "install-packages" => {
            let mut dry_run = false;
            let mut json = false;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--workspace" => {
                        workspace = Some(PathBuf::from(take_arg(args, &mut idx, "--workspace")?))
                    }
                    "--dry-run" => dry_run = true,
                    "--json" => json = true,
                    "-h" | "--help" => {
                        return Ok(ParsedCli {
                            workspace,
                            command: Command::Help,
                        });
                    }
                    other => return Err(format!("Unknown option for install-packages: {other}")),
                }
                idx += 1;
            }
            Ok(ParsedCli {
                workspace,
                command: Command::InstallPackages { dry_run, json },
            })
        }
        "inspect" | "diff" => {
            let is_diff = subcmd == "diff";
            let mut scope: Option<Scope> = if is_diff {
                Some(Scope::Workspace)
            } else {
                None
            };
            let mut kind: Option<AssetKind> = None;
            let mut providers: Option<BTreeSet<Provider>> = None;
            let mut json = false;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--workspace" => {
                        workspace = Some(PathBuf::from(take_arg(args, &mut idx, "--workspace")?))
                    }
                    "--scope" => {
                        let v = take_arg(args, &mut idx, "--scope")?;
                        if v.eq_ignore_ascii_case("all") {
                            scope = None;
                        } else {
                            scope = Some(Scope::parse(v)?);
                        }
                    }
                    "--kind" => {
                        let v = take_arg(args, &mut idx, "--kind")?;
                        if v.eq_ignore_ascii_case("all") {
                            kind = None;
                        } else {
                            kind = Some(AssetKind::parse(v)?);
                        }
                    }
                    "--provider" | "--providers" => {
                        let v = take_arg(args, &mut idx, "--provider")?;
                        let set = providers.get_or_insert_with(BTreeSet::new);
                        set.extend(parse_provider_csv(v)?);
                    }
                    "--json" => json = true,
                    "-h" | "--help" => {
                        return Ok(ParsedCli {
                            workspace,
                            command: Command::Help,
                        });
                    }
                    other => return Err(format!("Unknown option for {subcmd}: {other}")),
                }
                idx += 1;
            }
            Ok(ParsedCli {
                workspace,
                command: if is_diff {
                    Command::Diff {
                        scope,
                        kind,
                        providers,
                        json,
                    }
                } else {
                    Command::Inspect {
                        scope,
                        kind,
                        providers,
                        json,
                    }
                },
            })
        }
        "sync" => {
            let mut from: Option<Provider> = None;
            let mut to: Vec<Provider> = Vec::new();
            let mut kinds: Vec<AssetKind> = AssetKind::ALL.to_vec();
            let mut only: BTreeSet<String> = BTreeSet::new();
            let mut scope = Scope::Workspace;
            let mut overwrite = false;
            let mut dry_run = false;
            let mut json = false;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--workspace" => {
                        workspace = Some(PathBuf::from(take_arg(args, &mut idx, "--workspace")?))
                    }
                    "--from" => from = Some(Provider::parse(take_arg(args, &mut idx, "--from")?)?),
                    "--to" => {
                        for p in parse_provider_csv(take_arg(args, &mut idx, "--to")?)? {
                            if !to.contains(&p) {
                                to.push(p);
                            }
                        }
                    }
                    "--kind" => kinds = parse_kind_csv(take_arg(args, &mut idx, "--kind")?)?,
                    "--only" => {
                        let v = take_arg(args, &mut idx, "--only")?;
                        for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            only.insert(item.to_string());
                        }
                    }
                    "--scope" => scope = Scope::parse(take_arg(args, &mut idx, "--scope")?)?,
                    "--overwrite" => overwrite = true,
                    "--dry-run" => dry_run = true,
                    "--json" => json = true,
                    "-h" | "--help" => {
                        return Ok(ParsedCli {
                            workspace,
                            command: Command::Help,
                        });
                    }
                    other => return Err(format!("Unknown option for sync: {other}")),
                }
                idx += 1;
            }
            let from = from.ok_or("sync requires --from <provider>")?;
            if to.is_empty() {
                return Err("sync requires --to <provider[,provider...]|all>".to_string());
            }
            Ok(ParsedCli {
                workspace,
                command: Command::Sync {
                    from,
                    to,
                    kinds,
                    only,
                    scope,
                    overwrite,
                    dry_run,
                    json,
                },
            })
        }
        "localize" => {
            let mut kind: Option<AssetKind> = None;
            let mut name: Option<String> = None;
            let mut from: Option<Provider> = None;
            let mut providers: Option<BTreeSet<Provider>> = None;
            let mut package_name: Option<String> = None;
            let mut keep_workspace = false;
            let mut dry_run = false;
            let mut json = false;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--workspace" => {
                        workspace = Some(PathBuf::from(take_arg(args, &mut idx, "--workspace")?))
                    }
                    "--kind" => kind = Some(AssetKind::parse(take_arg(args, &mut idx, "--kind")?)?),
                    "--name" => name = Some(take_arg(args, &mut idx, "--name")?.to_string()),
                    "--from" => from = Some(Provider::parse(take_arg(args, &mut idx, "--from")?)?),
                    "--providers" | "--provider" => {
                        let v = take_arg(args, &mut idx, "--providers")?;
                        if v.eq_ignore_ascii_case("all") {
                            providers = None;
                        } else {
                            let set = providers.get_or_insert_with(BTreeSet::new);
                            set.extend(parse_provider_csv(v)?);
                        }
                    }
                    "--package" => {
                        package_name = Some(take_arg(args, &mut idx, "--package")?.to_string())
                    }
                    "--keep-workspace" => keep_workspace = true,
                    "--dry-run" => dry_run = true,
                    "--json" => json = true,
                    "-h" | "--help" => {
                        return Ok(ParsedCli {
                            workspace,
                            command: Command::Help,
                        });
                    }
                    other => return Err(format!("Unknown option for localize: {other}")),
                }
                idx += 1;
            }
            Ok(ParsedCli {
                workspace,
                command: Command::Localize {
                    kind: kind
                        .ok_or("localize requires --kind <skill|rule|agent|mcp|instruction>")?,
                    name: name.ok_or("localize requires --name <name>")?,
                    from,
                    providers,
                    package_name,
                    keep_workspace,
                    dry_run,
                    json,
                },
            })
        }
        "promote" => {
            let mut package_id: Option<String> = None;
            let mut kind: Option<AssetKind> = None;
            let mut name: Option<String> = None;
            let mut to: Vec<Provider> = Vec::new();
            let mut keep_local = false;
            let mut dry_run = false;
            let mut json = false;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--workspace" => {
                        workspace = Some(PathBuf::from(take_arg(args, &mut idx, "--workspace")?))
                    }
                    "--package" => {
                        package_id = Some(take_arg(args, &mut idx, "--package")?.to_string())
                    }
                    "--kind" => kind = Some(AssetKind::parse(take_arg(args, &mut idx, "--kind")?)?),
                    "--name" => name = Some(take_arg(args, &mut idx, "--name")?.to_string()),
                    "--to" => {
                        for p in parse_provider_csv(take_arg(args, &mut idx, "--to")?)? {
                            if !to.contains(&p) {
                                to.push(p);
                            }
                        }
                    }
                    "--keep-local" => keep_local = true,
                    "--dry-run" => dry_run = true,
                    "--json" => json = true,
                    "-h" | "--help" => {
                        return Ok(ParsedCli {
                            workspace,
                            command: Command::Help,
                        });
                    }
                    other => return Err(format!("Unknown option for promote: {other}")),
                }
                idx += 1;
            }
            Ok(ParsedCli {
                workspace,
                command: Command::Promote {
                    package_id,
                    kind,
                    name,
                    to,
                    keep_local,
                    dry_run,
                    json,
                },
            })
        }
        other => Err(format!(
            "Unknown subcommand '{other}'. Run 'agent-config-sync --help'."
        )),
    }
}
