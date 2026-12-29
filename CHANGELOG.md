# Changelog

Follows [Semantic Versioning](https://semver.org/) and [Keep a Changelog](https://keepachangelog.com/). During `0.x`, minor bumps (`0.x.0`) may include breaking config changes.

## [0.3.0]

### Breaking Changes

- **Agent source files moved:** `.agents/agent_profiles/` and `.agents/attributes/` moved into `.devcontainer/config/agents/packages/agent_profiles/` (with `attributes/` nested under `packages/agent_profiles/attributes/`). Tracked duplicate tool configs (`.agents/plugins/`, `.codex/config.toml`, `.cursor/mcp.json`, `.gemini/settings.json`, `.vscode/mcp.json`) were replaced by auto-generated outputs from `.devcontainer/config/agents/packages/`.
- **Generated workspace agent configs are gitignored:** `.agents/`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`, `.mcp.json`, and `.vscode/mcp.json` are now generated on container startup by the short-lived `devcontainer-init` service and excluded from Git. `.vscode/settings.json` and `.vscode/extensions.json` stay tracked.
- **Default feature changes:** `feature_config.yaml` now exposes only two agent boolean flags: `copy_agent_profile_to_workspace: true` and `use_agents_package: true`, both configured in `.devcontainer/config/agents/target_package.config.yaml` (`agent_profile: default_super_projects_agent`, `target_package: super_projects_default`). `figma_mcp` is opt-in (not in `super_projects_default`), and `t3_code` / `auto_start_t3_code` are now `true` by default.

### Upgrade Guide (from `0.2.0`)

1. **Back up and clear edits to removed tracked configs before switching branches:** Local changes to previously tracked `.cursor/mcp.json`, `.codex/config.toml`, `.gemini/settings.json`, `.vscode/mcp.json`, or `.agents/plugins/*` will block `git checkout` / `git pull` until backed up or discarded. Untracked local files such as `.cursor/plans/` and an existing `/workspaces/agents.md`, `CLAUDE.md`, or `GEMINI.md` are preserved (`CLAUDE.md` and `GEMINI.md` are no longer tracked in Git; startup creates symlinks to `agents.md` only when nothing exists at those paths). Existing unmanaged user entries in `.mcp.json`, `.cursor/mcp.json`, `.gemini/settings.json`, and `.vscode/mcp.json` are merged rather than wiped.
2. **Update stale `.agents/attributes/` paths in existing `/workspaces/agents.md`:** Startup never overwrites an existing `agents.md`, so any references to `.agents/attributes/...` (for example `emulate_user_input_on_the_virtual_desktop.md`) break after upgrading until updated to `.devcontainer/config/agents/packages/agent_profiles/attributes/...`.
3. **Move personal assets and select your target profile/package:** Place any personal profiles, skills, subagents, plugins, or MCP servers under `.devcontainer/config/agents/packages/<category>/<package_name>/` (`agent_profiles/`, `mcps/`, `skills/`, `agents/`, `custom_packages/` — gitignored by default; add `!` exceptions in `.gitignore` to commit shared packages) and select them in `.devcontainer/config/agents/target_package.config.override.yaml` using block YAML lists (inline `[...]` lists are not supported by the POSIX parser). For example, on a meta-development wrapper or when enabling Figma MCP:
   ```yaml
   agent_profile: meta_development_super_projects_agent
   target_package:
     custom_packages:
       - super_projects_meta_development
     mcps:
       - figma_mcp
   ```
4. **Add T3 Code ports inside `compose.miscellaneous.override.yaml` if it uses `ports: !override`:** Because `compose.miscellaneous.override.yaml` loads *after* `compose.t3-code.yaml`, a `ports: !override` block discards `publish_port` from `t3-code.config(.override).yaml`. Add `"127.0.0.1:3773:3773"` (or `"127.0.0.1:3774:3773"` for a side-by-side wrapper, or `"0.0.0.0:3773:3773"` for LAN access) under `ports: !override` as well as in `.devcontainer/config/t3-code/t3-code.config.override.yaml`.
5. **Check `remote_connect_email` when enabling `auto_request_remote_connect: true`:** `remote_connect_email: "git"` reads repo-local `.git/config` before global git config. If the repository uses a GitHub noreply address (`*@users.noreply.github.com`), set an explicit `remote_connect_email` in `.devcontainer/config/t3-code/t3-code.config.override.yaml`.
6. **Rebuild the container (do not just reopen/reload):** Switching to `0.3.0` removes the old tracked `.agents/`, `.codex/`, `.gemini/`, and `.vscode/mcp.json` files from the working tree immediately; they remain absent until the host runs `initializeCommand.sh` and rebuilds the container (creating `devcontainer-init`, installing `t3` and `cloudflared`, mounting `.devcontainer/persist/t3/` and `t3-data`, and running `devcontainer-init` plus `postStartCommand`):
   ```sh
   devcontainer up --remove-existing-container --workspace-folder .
   ```
   (Or run **Rebuild Container** in your IDE.) Note: if you are migrating a running wrapper from inside the container, run the rebuild from the host or IDE so the host `initializeCommand.sh` writes host bind paths properly.
7. **Rolling back to `0.2.0` (if needed):** Remove any `0.3.0`-only keys from `.devcontainer/config/feature_config/feature_config.override.yaml` (such as `t3_code`, `auto_start_t3_code`, `t3_code_desktop`, `cloudflared`, `caddy`, `google_cloud_cli`, `harness2`, `copy_agent_profile_to_workspace`, or `use_agents_package`) before switching back to `0.2.0`, because `0.2.0`'s `write-compose-features` rejects unknown feature keys. Also remove any generated gitignored configs if they conflict with `0.2.0`'s tracked `.cursor/mcp.json`, `.codex/config.toml`, `.gemini/settings.json`, or `.vscode/mcp.json`.

### Added

- **Categorized agent packages (`.devcontainer/config/agents/packages/`):**
  - Organized into `agent_profiles/`, `mcps/`, `skills/`, `agents/`, and `custom_packages/` (new package folders inside each category are gitignored by default with explicit `.gitignore` exceptions for tracked packages).
  - Each package can combine `agent_profile:` / inline `agents.md`, `skills/`, `agents/` (subagents), `plugins/`, `mcp.json`, and category-grouped `inherits:` (with per-entry options such as `autoload:`, `namespace:`, `include:`, and `disable_model_invocation:`) — later entries overwrite earlier ones. Folder names only need to be unique within their category.
  - External packages sharing `(source, revision)` download/extract only once during Docker build, and identical `(source, revision, path)` entries reuse one staged image directory (`/opt/super-projects/agent-packages/<sha256>/`).
  - Projected skills and subagents are automatically namespaced (`<namespace>-<name>`, 64-char cap, frontmatter `name:` synced; `namespace: none` opts out), and relative Markdown links are automatically rewritten while copying referenced package assets into `.agents/packages/<asset_dir>/` (with a `.claude/packages` symlink).
  - Build-time package fetcher (`fetch-agent-packages`) and generalized short-lived Alpine `devcontainer-init` service (`super-projects-init`), currently running `sync-agent-tooling.py` to project enabled skills, subagents (`.agents/agents/`, `.claude/agents/`, `.cursor/agents/`), docs, plugins, and MCP configs into all 7 supported AI tools (Claude Code, Codex, Gemini CLI, Cursor, Antigravity, VS Code, and T3 Code) and extensible for future init tasks.
  - Startup root symlinks `CLAUDE.md -> agents.md` and `GEMINI.md -> agents.md` created automatically by `sync-agent-tooling.py` alongside `AGENTS.md -> agents.md` only when nothing already exists at each path (never overwriting user-owned files during `git pull` or startup).
- **Built-in packages:** `agent_profiles/{default_super_projects_agent,meta_development_super_projects_agent}` (with reference `attributes/`), `custom_packages/{super_projects_default,super_projects_meta_development,pstack}`, `skills/{build_customized_agent_profile_from_attributes,sync_agent_chats,pstack,modern_web_guidance,chrome_extensions_guidance}`, `agents/pstack`, and `mcps/{chrome_devtools_web_mcp,chrome_devtools_dev_mcp,chrome_devtools_pwa_mcp,chrome_devtools_mcp,figma_mcp}`.
- **T3 Code container features and config:** `t3_code` (CLI/server, default `true`, pinned SHA-256 verified, auto-enabling `cloudflared` and `curl`), `auto_start_t3_code` (default `true`, auto-enabling `t3_code`), and `t3_code_desktop` (Linux GUI app, launched with `env -u T3CODE_PORT -u T3CODE_HOST` so it runs cleanly beside `t3 serve`), plus dedicated runtime/Compose config in `.devcontainer/config/t3-code/` (`t3-code.config.yaml` and `t3-code.config.override.yaml` generating `automated_configuration_processes/compose.t3-code.yaml` for `publish_port`, `host`, `port`, `start_command`, `environment_name`, `remote_connect_hint`, `auto_request_remote_connect`, `remote_connect_email` defaulting to git `user.email`, `extra_ca_certs`, `t3_auto_sync_agent_chat_histories_on_startup` with per-provider toggles for Claude Code, Codex, Cursor, and Antigravity, and volumes). `sync-agent-tooling.py` also seeds T3 Code's built-in **Grok Build** (`driver: "cursor"`, `@cursor/sdk`) provider and **Antigravity CLI (ACP)** (`source: "registry"`, `agentId: "antigravity-acp"`, `commandPath: "agy"`, displaying the official `antigravity-acp.svg` icon while executing the container's `agy` binary when `antigravity_cli: true`) once into `~/.t3/userdata/settings.json` (preserving mode `0600` and later user edits/toggles). `start-t3-code` checks `t3 connect status --json` (and skips retrying rejected/cancelled enrollment requests), supports `--connect-status` in `postStartCommand` and `--sync-chats` in `postAttachCommand`, keeps `/tmp/t3-code.log` mode `0600` without leaking `umask 077` into `t3 serve`, and runs bounded `t3-chat-sync sync --providers <enabled> --create-projects --quiet` on boot and IDE attach when `t3_auto_sync_agent_chat_histories_on_startup: true`.
- **Chat synchronization and cross-provider handoff (`t3-chat-sync` & `skills/sync_agent_chats`):** Installed with `t3_code: true` as a compiled Rust binary (`.devcontainer/tools/t3-chat-sync/` with bundled SQLite and zero Python runtime dependency) and included in `super_projects_default`. Performs same-provider chat sync (`--direction two-way|to-t3|from-t3`, `--time-budget <seconds>` with graceful `SIGTERM`/`SIGINT` handling so in-flight imports finish cleanly before flushing state and revoking bearer tokens, serialized with an internal `flock`, stat + SQLite change-counter caching, parallel DB hashing, local pre-filtering to skip RPC when already up to date, skipping active/running conversations, and preserving both branches under distinct UUIDs whenever two copies diverge) — Claude/Codex → T3 via official `t3 auth session issue` + WebSocket RPC (`agentSessions.scan` / `agentSessions.import`, updating progressed threads in place without `thread.delete`, with T3 → Claude/Codex already native), non-destructive two-way `store.db` sync between Cursor Agent CLI (`~/.cursor/chats`) and Cursor Agent ACP (`~/.cursor/acp-sessions`) plus native T3 sidebar import via T3's official ACP registry RPCs (`server.importAcpRegistrySession`, prioritizing `nativeHistoryPending` threads and skipping empty 0-turn stubs by default), non-destructive store sync across all local Antigravity variants (`~/.gemini/antigravity`, `~/.gemini/antigravity-ide`, `~/.gemini/antigravity-cli`, and T3 Antigravity ACP stores) via in-place SQLite online backup using deterministic paired UUIDs (preventing `agy --hub` cross-store reconciliation from marking IDE chats as CLI/external) with workspace project UUID normalization, and native Antigravity CLI/IDE sidebar import into T3 Code via T3's official ACP registry RPCs (scanning `conversations/*.db` even when missing summary rows, prioritizing `nativeHistoryPending` threads, skipping 0-step stubs by default, reporting progressed ACP sidebar threads as `out_of_date` by default, and replacing idle threads only when `--refresh-acp-threads` is passed, never deleting running threads) — plus cross-provider `list`, parallel `search`, `show`, and official CLI/API `handoff` across T3 Code, Antigravity, Cursor (CLI, ACP, Grok Build SDK, and agent transcripts), Claude Code, and Codex. `./ide` also triggers opt-in `start-t3-code --sync-chats --time-budget 15` (with a late `45s` safety backstop) before attaching to an already-running container so IDE hubs see synced chats immediately without cutting off in-flight imports.
- **Cloudflare Tunnel CLI (`cloudflared`):** opt-in `cloudflared` feature (`cloudflared: false` standalone, automatically enabled when `t3_code: true` as the dependency for T3 Connect), installing pinned SHA-256-verified `2026.10.4` to `/usr/local/bin/cloudflared` so `t3 connect` uses `PATH` instead of downloading a binary into `~/.t3`.
- **Inline dependency comments:** `feature_config.yaml` and the opt-in examples in `feature_config.override.example.yaml` now append `# auto-enables: ...` comments showing direct and transitive flags enabled by each feature.
- **Caddy HTTPS reverse-proxy sidecar:** opt-in `caddy` feature (`caddy: false` by default) configured in `.devcontainer/config/caddy/` (`compose.caddy.yaml`, `Caddyfile`, and gitignored overrides). Shares the devcontainer's network namespace, defaults to proxying T3 Code over HTTPS (`3774` → `127.0.0.1:3773`), and exports only the public root CA certificate to `.devcontainer/persist/caddy/root.crt`.
- **Google Cloud CLI (`google_cloud_cli`):** opt-in `google_cloud_cli` feature (`google_cloud_cli: false` standalone, automatically enabled by `harness2: true`), installing `gcloud` from Google's official APT repository with `CLOUDSDK_CORE_DISABLE_USAGE_REPORTING=true` and persisted `~/.config/gcloud` (`gcloud-config` volume).
- **Harness² container feature:** `harness2` (opt-in Google Research CLI installed editably with `[render,bridge]` extras in `/opt/harness2` via pinned `uv`, owned by `developer`, plus `unzip` and `pandoc`, auto-enabling official `docs/SETUP.md` dependencies `python`, `git`, `curl`, `nodejs`, `poppler_utils`, `docker_cli`, and `google_cloud_cli`, with persisted `harness2-dependencies` and `harness2-runs` volumes).

### Changed

- Updated `write-compose-features` to keep `feature_config.yaml` strictly limited to `supported_features.tsv` (including `copy_agent_profile_to_workspace` and `use_agents_package`), read `.devcontainer/config/agents/target_package.config.yaml` / `.override.yaml`, discover packages across the 5 category directories, deduplicate external package staging by `(source, revision, path)`, and resolve transitive `inherits:` and `requires:`.
- Added `super-projects-init` inside `devcontainer` (and as the `devcontainer-init` entrypoint) for running feature-gated init steps and re-projecting local package changes without restarting.
- **Tool directories organized under `.devcontainer/tools/`:** Moved `.devcontainer/scripts/localhost_forward_proxy/` and `.devcontainer/lllm/` under `.devcontainer/tools/` alongside `.devcontainer/tools/t3-chat-sync/` (updating Compose build context, `/usr/local/bin/lllm` `PYTHONPATH`, `agent.py` workspace path resolution, `.gitignore`, and docs).
- Updated `devcontainer-up.yml` and `startup-checks.sh` to cover auto-discovered packages, generated tool configs, `pstack`, `modern-web-guidance`, T3 Code, and Harness².

## [0.2.0]

### Breaking Changes

- **Config directory moved:** `.devcontainer/docker_compose_configuration_customizations/` → `.devcontainer/config/`, with scripts and generated files under `automated_configuration_processes/`.
- **Opt-in features:** Desktop IDEs, AI CLIs/apps, `azure_cli`, `localhost_forward_proxy`, and `local_llm` now default to `false` in `.devcontainer/config/feature_config/feature_config.yaml` (remote IDE state volumes `vscode_remote`, `cursor_remote`, and `antigravity_remote` stay `true` by default). Enable what you need in `feature_config.override.yaml`.
- **Lazy installs:** Startup no longer runs `mise install` or pulls `GEMMA_MODEL` (`OLLAMA_PULL_ON_START=false`); both install on first use.

### Upgrade Guide (from `0.1.0`)

Local overrides are not migrated automatically. Run these steps **before** rebuilding:

1. **Stop the `0.1.0` stack** (`./not_devcontainer down`, or `docker compose -p <old_name> down` if already on `0.2.0`).
2. **Move local overrides and remove the legacy directory** (`mv -f` overwrites empty placeholders from an accidental start; skip missing files; do not run `git add` before deleting the legacy directory because its paths are no longer gitignored):
   ```sh
   mv -f .devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.yaml \
         .devcontainer/config/naming/compose.naming.override.yaml
   mv -f .devcontainer/docker_compose_configuration_customizations/miscellaneous_overrides/compose.miscellaneous.override.yaml \
         .devcontainer/config/miscellaneous_overrides/compose.miscellaneous.override.yaml
   mv -f .devcontainer/docker_compose_configuration_customizations/lllm/compose.lllm.override.yaml \
         .devcontainer/config/lllm/compose.lllm.override.yaml
   rm -rf .devcontainer/docker_compose_configuration_customizations
   ```
3. **Update moved overrides if needed:**
   - `compose.lllm.override.yaml`: remove any `profiles:` line (it overrides `compose.features.yaml`).
   - `compose.naming.override.yaml`: keep the `super_projects_default` key and change only its `name`, or use `networks: !override` to replace networks (mirror on `local-llm` if enabled).
4. **Enable opt-in features** in `.devcontainer/config/feature_config/feature_config.override.yaml` (copy from `feature_config.override.example.yaml`; see [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md)). To restore all `0.1.0` defaults:
   ```yaml
   azure_cli: true
   localhost_forward_proxy: true
   local_llm: true
   vscode: true
   cursor: true
   antigravity: true
   gemini_cli: true
   codex_cli: true
   grok_build_cli: true
   claude_cli: true
   ```
5. **Recreate the container** (or run **Rebuild Container** in your IDE):
   ```sh
   devcontainer up --remove-existing-container --workspace-folder .
   ```

**Recovery & verification:**
- Container named `super_projects-devcontainer-1`, `Git identity: not set`, or 0-byte override files mean migration was skipped—re-run steps 1–5 to reattach your original `<name>_*` volumes.
- Leave unused empty `super_projects_*` volumes untouched unless confirmed unused by another clone.
- Verify container name, volume prefix / Git identity, enabled tools and sidecars, and expected network attachment.

### Added

- `.devcontainer/config/feature_config/`: flat `feature_config.yaml` / `feature_config.override.example.yaml`, `feature_information.md`, `automated_configuration_processes/supported_features.tsv`, and POSIX `sh` generator (`write-compose-features`).
- Zero-`apt-get` Ubuntu 24.04 `minimal` Dockerfile target (~78 MB unpacked rootfs) when all build-time features are `false`.
- **Unified Grok Build CLI (`grok_build_cli`):** Replaced the legacy Cursor Agent CLI feature (`cursor_cli` / `INSTALL_CURSOR_CLI`) with `grok_build_cli` (`INSTALL_GROK_BUILD_CLI`), installing the official unified Grok Build CLI (`grok`, with `agent` and `cursor-agent` symlinks) from `https://x.ai/cli/unified/install.sh`, persisting `~/.grok` in the `grok-data` volume (and seeding its `unified` update channel `config.toml` on first start), renaming `print-cursor-worker-hint` → `print-grok-build-worker-hint` and `super-projects-cursor.desktop` → `super-projects-grok-build.desktop` with the official `grok-build.svg` icon, and removing T3 Code auto-seeding of the superseded local `agent acp` provider in favor of T3 Code's built-in **Grok Build** (`driver: "cursor"`) provider.
- **Semantic versioning (`VERSION`) and `CHANGELOG.md`.**
- Standalone `antigravity` runtime deps (`libnss3`, `libasound2t64`).
- CI feature profiles (`minimal`, `tracked`, `all`) and storage-driver-aware minimal size checks (Linux and macOS).

### Changed

- Made all 29 Dockerfile installs optional via `INSTALL_*` args and conditional BuildKit stages (skipping `ollama/ollama` and Google ADK when unused).
- Sped up fresh builds with parallel `.deb` download stages, 60-minute shared apt-list cache mounts, `dpkg` `force-unsafe-io` + doc exclusions, and direct `@devcontainers/cli` install.
- Profile-gated `localhost_forward_proxy`, `editor-profile-init`, and `local-llm` sidecars.
- Made `mise` installs lazy, disabled `mise` `download_cache`, removed duplicate `node = "24"` from `.mise.toml`, and scoped `chrome-devtools-mcp`.
- Added enclosing `HOST_*` env fallbacks for nested-container path scripts.

## [0.1.0]

Initial baseline before modular `.devcontainer/config/` and opt-in feature flags: monolithic Ubuntu 24.04 devcontainer with desktop GUI, Chrome, MCP servers, `mise`, Docker, `localhost_forward_proxy`, Ollama + `lllm`, desktop IDEs, AI CLIs, and `.devcontainer/docker_compose_configuration_customizations/` host hooks.
