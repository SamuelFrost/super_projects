# Changelog

Follows [Semantic Versioning](https://semver.org/) and [Keep a Changelog](https://keepachangelog.com/). During `0.x`, minor bumps (`0.x.0`) may include breaking config changes.

## [0.3.0]

### Breaking Changes

- **Default feature & naming changes:** `t3_code` / `auto_start_t3_code` / `agent_chat_sync` are `true` by default, and `cursor_cli` (`INSTALL_CURSOR_CLI`) was renamed to `grok_build_cli` (`INSTALL_GROK_BUILD_CLI`).

### Upgrade Guide (from `0.2.0`)

1. **Add T3 Code ports inside `compose.miscellaneous.override.yaml` if it uses `ports: !override`:** Because `compose.miscellaneous.override.yaml` loads *after* `compose.t3-code.yaml`, a `ports: !override` block discards `publish_port` from `t3-code.config(.override).yaml`. Add `"127.0.0.1:3773:3773"` (or `"127.0.0.1:3774:3773"` for a side-by-side wrapper, or `"0.0.0.0:3773:3773"` for LAN access) under `ports: !override` as well as in `.devcontainer/config/t3-code/t3-code.config.override.yaml`.
2. **Check `remote_connect_email` when enabling `auto_request_remote_connect: true`:** `remote_connect_email: "git"` reads repo-local `.git/config` before global git config. If the repository uses a GitHub noreply address (`*@users.noreply.github.com`), set an explicit `remote_connect_email` in `.devcontainer/config/t3-code/t3-code.config.override.yaml`.
3. **Rebuild the container (do not just reopen/reload):** Switching to `0.3.0` installs `t3` and `cloudflared`, mounts `.devcontainer/persist/t3/` and `t3-data`, and runs `postStartCommand`:
   ```sh
   devcontainer up --remove-existing-container --workspace-folder .
   ```
   (Or run **Rebuild Container** in your IDE.) Note: if you are migrating a running wrapper from inside the container, run the rebuild from the host or IDE so the host `initializeCommand.sh` writes host bind paths properly.
4. **Rolling back to `0.2.0` (if needed):** Remove any `0.3.0`-only keys from `.devcontainer/config/feature_config/feature_config.override.yaml` (such as `agent_chat_sync`, `t3_code`, `auto_start_t3_code`, `t3_code_desktop`, `cloudflared`, `caddy`, `google_cloud_cli`, or `harness2`) before switching back to `0.2.0`, because `0.2.0`'s `write-compose-features` rejects unknown feature keys.

### Added

- **T3 Code container features and config:**
  - `t3_code` (CLI/server, default `true`, pinned SHA-256 verified, auto-enabling `cloudflared`, `curl`, and `agent_chat_sync`), `auto_start_t3_code` (default `true`, auto-enabling `t3_code`), and opt-in `t3_code_desktop` (Linux GUI app launched with its own `T3CODE_HOME` so it runs cleanly beside `t3 serve`).
  - Dedicated runtime/Compose config under `.devcontainer/config/t3-code/` (`t3-code.config.yaml` and gitignored override generating `compose.t3-code.yaml`) for `publish_port`, `host`, `port`, `start_command`, `environment_name`, `remote_connect_hint`, `auto_request_remote_connect`, `remote_connect_email` (defaulting to git `user.email`), `extra_ca_certs`, and volumes.
  - Hardened `start-t3-code` with `--connect-status` in `postStartCommand`, JSON `t3 connect status` detection (skipping rejected/cancelled auto-enrollment retries), and mode `0600` `/tmp/t3-code.log` without leaking `umask 077`.
- **Standalone cross-product chat synchronization (`agent_chat_sync` / `agent-chat-sync`):**
  - Independent feature flag `agent_chat_sync` (default `true`, decoupled from `t3_code`, 0 B impact on `minimal` builds) backed by `.devcontainer/tools/agent-chat-sync/` (Rust crate with bundled SQLite, zero Python runtime dependency, and standalone executable-only `Dockerfile` bundling zero coding tools).
  - User-editable config under `.devcontainer/config/agent-chat-sync/` (`agent-chat-sync.config.yaml` with `auto_sync: true` and directed `source -> destination` `sync-targets.yaml`, each with `.override.example.yaml` and auto-created gitignored `.override.yaml`). Runs once on container startup inside `devcontainer` via `super-projects-startup` (never on IDE attach or `./ide`).
  - Persisted SQLite WAL hub (`~/.local/share/agent-chat-sync/sync.sqlite`, `agent-chat-sync-data` volume) behind POSIX `flock` with graceful `SIGTERM`/`SIGINT` + `--time-budget` handling across three phases: (1) lossless same-family sync for Antigravity IDE/CLI/T3 ACP and Cursor CLI ↔ ACP; (2) deterministic zero-LLM cross-product conversion across Claude Code, Codex, Grok Build CLI, Cursor (IDE transcripts, Desktop `state.vscdb`, SDK, CLI, ACP), Antigravity IDE/CLI, Gemini CLI, and optional T3 Code with embedded provenance and safe continuation forking; and (3) optional T3 Code import enforcing at most one T3 thread per logical conversation (bridging `cursor`/`grok`/`gemini -> t3` cleanly). Also provides cross-provider `list`, parallel `search`, `show`, and `handoff`.
- **Unified Grok Build CLI (`grok_build_cli`):** Replaced `cursor_cli` (`INSTALL_CURSOR_CLI`) with `grok_build_cli` (`INSTALL_GROK_BUILD_CLI`), installing the official unified Grok Build CLI (`grok`, plus `agent`, `cursor-agent`, `agent-host`, and `gork` symlinks) from `https://x.ai/cli/unified/install.sh`, persisting `~/.grok` in `grok-data` (seeding `config.toml` on first start), and updating launcher/hint/icon assets to `grok-build`.
- **Cloudflare Tunnel CLI (`cloudflared`):** opt-in `cloudflared` feature (`cloudflared: false` standalone, automatically enabled when `t3_code: true` as the dependency for T3 Connect), installing pinned SHA-256-verified `2026.10.4` to `/usr/local/bin/cloudflared` so `t3 connect` uses `PATH` instead of downloading a binary into `~/.t3`.
- **Inline dependency comments:** `feature_config.yaml` and the opt-in examples in `feature_config.override.example.yaml` now append `# auto-enables: ...` comments showing direct and transitive flags enabled by each feature.
- **Caddy HTTPS reverse-proxy sidecar:** opt-in `caddy` feature (`caddy: false` by default) configured in `.devcontainer/config/caddy/` (`compose.caddy.yaml`, `Caddyfile`, and gitignored overrides). Shares the devcontainer's network namespace, defaults to proxying T3 Code over HTTPS (`3774` → `127.0.0.1:3773`), and exports only the public root CA certificate to `.devcontainer/persist/caddy/root.crt`.
- **Google Cloud CLI (`google_cloud_cli`):** opt-in `google_cloud_cli` feature (`google_cloud_cli: false` standalone, automatically enabled by `harness2: true`), installing `gcloud` from Google's official APT repository with `CLOUDSDK_CORE_DISABLE_USAGE_REPORTING=true` and persisted `~/.config/gcloud` (`gcloud-config` volume).
- **Harness² container feature:** `harness2` (opt-in Google Research CLI installed editably with `[render,bridge]` extras in `/opt/harness2` via pinned `uv`, owned by `developer`, plus `unzip` and `pandoc`, auto-enabling official `docs/SETUP.md` dependencies `python`, `git`, `curl`, `nodejs`, `poppler_utils`, `docker_cli`, and `google_cloud_cli`, with persisted `harness2-dependencies` and `harness2-runs` volumes).

### Changed

- **Tool directories organized under `.devcontainer/tools/`:** Moved `.devcontainer/scripts/localhost_forward_proxy/` and `.devcontainer/lllm/` under `.devcontainer/tools/` alongside `.devcontainer/tools/agent-chat-sync/` (updating Compose build context, `/usr/local/bin/lllm` `PYTHONPATH`, `agent.py` workspace path resolution, `.gitignore`, and docs).
- Updated `devcontainer-up.yml` and `startup-checks.sh` to cover T3 Code, `agent-chat-sync`, and Harness².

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
   cursor_cli: true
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
