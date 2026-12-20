# Changelog

All notable changes to `super_projects` are documented in this file.

This project follows [Semantic Versioning](https://semver.org/) and the [Keep a Changelog](https://keepachangelog.com/) format. While on `0.x.y`, minor version increments (`0.x.0`) may include breaking configuration changes with upgrade steps documented below.

## [0.2.0]

### Breaking Changes

- **Configuration directory renamed and reorganized:** `.devcontainer/docker_compose_configuration_customizations/` moved to `.devcontainer/config/`. Automated scripts and generated files now live under `automated_configuration_processes/` directories rather than alongside user-edited YAML files.
- **Opt-in features by default:** Desktop IDEs (`vscode`, `cursor`, `antigravity`), remote IDE volumes (`vscode_remote`, `cursor_remote`, `antigravity_remote`), AI CLIs (`gemini_cli`, `codex_cli`, `cursor_cli`, `claude_cli`), AI desktop apps (`chatgpt_desktop`, `claude_desktop`), `azure_cli`, `localhost_forward_proxy`, and `local_llm` are now `false` in `.devcontainer/config/feature_config/feature_config.yaml` and must be enabled explicitly in `.devcontainer/config/feature_config/feature_config.override.yaml` (or in your team's `feature_config.yaml`).
- **Lazy `mise` and local LLM model installs:** Container startup no longer runs `mise install` eagerly, and `local-llm` sets `OLLAMA_PULL_ON_START=false` so `lllm` pulls `GEMMA_MODEL` lazily on first use.

### Upgrade Guide (from `0.1.0`)

Existing checkouts with local gitignored override files under `.devcontainer/docker_compose_configuration_customizations/` will not be migrated automatically. After pulling `0.2.0`:

1. **Move your existing local Compose overrides** into `.devcontainer/config/` (skip any file you do not have):
   ```sh
   mv .devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.yaml \
      .devcontainer/config/naming/compose.naming.override.yaml
   mv .devcontainer/docker_compose_configuration_customizations/miscellaneous_overrides/compose.miscellaneous.override.yaml \
      .devcontainer/config/miscellaneous_overrides/compose.miscellaneous.override.yaml
   mv .devcontainer/docker_compose_configuration_customizations/lllm/compose.lllm.override.yaml \
      .devcontainer/config/lllm/compose.lllm.override.yaml
   ```
2. **Remove the leftover legacy directory** (which may still contain old generated `compose.*.yaml` files):
   ```sh
   rm -rf .devcontainer/docker_compose_configuration_customizations
   ```
3. **Re-enable any opt-in features you use** (IDEs, AI tools, `azure_cli`, `localhost_forward_proxy`, or `local_llm`):
   ```sh
   cp .devcontainer/config/feature_config/feature_config.override.example.yaml \
      .devcontainer/config/feature_config/feature_config.override.yaml
   ```
   Uncomment the features you want in `.devcontainer/config/feature_config/feature_config.override.yaml` (see [`.devcontainer/config/feature_config/feature_information.md`](.devcontainer/config/feature_config/feature_information.md)).
4. **Rebuild the devcontainer** with `devcontainer up` (or reopen in your IDE).

### Added

- Centralized feature configuration under `.devcontainer/config/feature_config/`:
  - Flat single-level `feature_config.yaml` and `feature_config.override.example.yaml` (gitignored `feature_config.override.yaml`; omitted keys stay `false`).
  - Categorized human reference (`feature_information.md`) and authoritative programmatic catalog (`automated_configuration_processes/supported_features.tsv`).
  - Pure POSIX `sh` host generator (`write-compose-features`) producing `compose.features.yaml` and `resolved-features.env` with no Python or YAML parser required on the host.
- Zero-`apt-get` Ubuntu 24.04 `minimal` Dockerfile build target (~78 MB unpacked rootfs; selected automatically when all build-time features are `false`).
- Semantic versioning (`VERSION`) and release notes (`CHANGELOG.md`).
- Runtime shared-library dependencies (`libnss3`, `libasound2t64`) installed with `antigravity` so Antigravity IDE launches independently of Chrome or media packages.
- CI feature-set shorthand mappings (`minimal`, `tracked`, `all`) and storage-driver-aware minimal size checks across Linux and macOS Docker Desktop.

### Changed

- Made all 29 Dockerfile tool installations individually optional via `INSTALL_*` build arguments and gated `ollama/ollama:0.40.8` and Google ADK behind conditional BuildKit stages so disabled features are never pulled or built.
- Accelerated fresh Dockerfile builds with parallel external `.deb` download stages, shared BuildKit `/var/lib/apt/lists` cache mounts (auto-refreshed when older than 60 minutes), `dpkg` `force-unsafe-io` with doc/man/info exclusions, and direct runtime installation of `@devcontainers/cli`.
- Profile-gated `localhost_forward_proxy`, `editor-profile-init`, and `local-llm` sidecars in Docker Compose so unused sidecars are neither built nor started.
- Replaced boot-time `mise install` with lazy on-demand installs, disabled `mise` `download_cache`, removed duplicate `node = "24"` from `.mise.toml`, and scoped `chrome-devtools-mcp` to install only `npm:chrome-devtools-mcp`.
- Updated nested-container path resolution (`write-compose-project-directory`, `write-compose-ssh-agent-socket`, `write-compose-ssh-known-hosts`) to fall back to the enclosing container's exported `HOST_*` environment variables when no enclosing Compose file is present at the current path.

## [0.1.0]

Initial unversioned baseline prior to modular `.devcontainer/config/` and opt-in feature flags:

- Monolithic Ubuntu 24.04 devcontainer image with desktop GUI (XFCE + VNC + noVNC), Google Chrome, Chrome DevTools MCP servers, `mise`, Docker-outside-of-Docker, `localhost_forward_proxy`, Ollama + `lllm`, and desktop IDEs / AI CLIs installed by default.
- Host initialization hooks under `.devcontainer/docker_compose_configuration_customizations/` for SSH agent forwarding, `known_hosts`, architecture detection, host UID/GID matching, and read-only host IDE user settings sharing.
