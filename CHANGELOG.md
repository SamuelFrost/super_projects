# Changelog

Follows [Semantic Versioning](https://semver.org/) and [Keep a Changelog](https://keepachangelog.com/). During `0.x`, minor bumps (`0.x.0`) may include breaking config changes.

## [0.2.0]

### Breaking Changes

- **Config directory moved:** `.devcontainer/docker_compose_configuration_customizations/` → `.devcontainer/config/`, with scripts and generated files under `automated_configuration_processes/`.
- **Opt-in features:** IDEs, remote IDE volumes, AI CLIs/apps, `azure_cli`, `localhost_forward_proxy`, and `local_llm` now default to `false` in `.devcontainer/config/feature_config/feature_config.yaml`. Enable what you need in `feature_config.override.yaml`.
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
4. **Enable opt-in features** in `.devcontainer/config/feature_config/feature_config.override.yaml` (copy from `feature_config.override.example.yaml`; see [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md)). For host-attached remote IDEs without installing desktop binaries, enable `vscode_remote`, `cursor_remote`, or `antigravity_remote` (each also mounts its shared agent/conversation state volumes). To restore all `0.1.0` defaults:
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
- Semantic versioning (`VERSION`) and `CHANGELOG.md`.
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
