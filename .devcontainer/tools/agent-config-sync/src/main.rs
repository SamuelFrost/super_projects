use agent_config_sync::cli::{Command, parse_args, usage_text};
use agent_config_sync::inspect::{format_inspect_human, run_inspect};
use agent_config_sync::localize::{LocalizeRequest, PromoteRequest, run_localize, run_promote};
use agent_config_sync::providers::RuntimeContext;
use agent_config_sync::sync::{SyncRequest, format_sync_human, run_sync};
use agent_config_sync::user_install::run_install_packages;
use std::process::ExitCode;

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = parse_args(&args)?;

    if matches!(parsed.command, Command::Help) {
        print!("{}", usage_text());
        return Ok(());
    }

    let ctx = RuntimeContext::from_env(parsed.workspace)?;

    match parsed.command {
        Command::Help => {}
        Command::InstallPackages { dry_run, json } => {
            let summary = run_install_packages(&ctx, dry_run)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "agent-config-sync: {} {} package(s) into user-global dirs ({}) — {} skill(s), {} subagent(s), {} rule(s), {} MCP server(s), {} plugin(s)",
                    summary.action,
                    summary.resolved_packages.len(),
                    if summary.enabled_providers.is_empty() {
                        "no enabled providers".to_string()
                    } else {
                        summary.enabled_providers.join(",")
                    },
                    summary.installed_skills,
                    summary.installed_agents,
                    summary.installed_rules,
                    summary.installed_mcps,
                    summary.installed_plugins,
                );
            }
        }
        Command::Inspect {
            scope,
            kind,
            providers,
            json,
        } => {
            let report = run_inspect(&ctx, scope, kind, providers.as_ref(), false)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!("{}", format_inspect_human(&report));
            }
        }
        Command::Diff {
            scope,
            kind,
            providers,
            json,
        } => {
            let report = run_inspect(&ctx, scope, kind, providers.as_ref(), true)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!("{}", format_inspect_human(&report));
            }
        }
        Command::Sync {
            from,
            to,
            kinds,
            only,
            scope,
            overwrite,
            dry_run,
            json,
        } => {
            let report = run_sync(
                &ctx,
                &SyncRequest {
                    from,
                    to,
                    kinds,
                    only_names: only,
                    scope,
                    overwrite,
                    dry_run,
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!("{}", format_sync_human(&report));
            }
        }
        Command::Localize {
            kind,
            name,
            from,
            providers,
            package_name,
            keep_workspace,
            dry_run,
            json,
        } => {
            let report = run_localize(
                &ctx,
                &LocalizeRequest {
                    kind,
                    name,
                    from,
                    providers,
                    package_name,
                    keep_workspace,
                    dry_run,
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "agent-config-sync: {} {} '{}' -> {} (providers: {}; removed workspace: {})",
                    report.action,
                    report.kind,
                    report.name,
                    report.package_id,
                    report.target_providers.join(", "),
                    if report.removed_workspace_paths.is_empty() {
                        "none".to_string()
                    } else {
                        report.removed_workspace_paths.join(", ")
                    }
                );
            }
        }
        Command::Promote {
            package_id,
            kind,
            name,
            to,
            keep_local,
            dry_run,
            json,
        } => {
            let report = run_promote(
                &ctx,
                &PromoteRequest {
                    package_id,
                    kind,
                    name,
                    to,
                    keep_local,
                    dry_run,
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "agent-config-sync: {} {} ({} '{}') -> {} (removed local package: {})",
                    report.action,
                    report.package_id,
                    report.kind,
                    report.name,
                    report.written_workspace_paths.join(", "),
                    report.removed_local_package
                );
            }
        }
    }

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("agent-config-sync: ERROR: {err}");
            ExitCode::FAILURE
        }
    }
}
