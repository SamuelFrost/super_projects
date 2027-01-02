# Domain context — available tools installed by the devcontainer

The devcontainer installs or configures tools through `.devcontainer/config/feature_config/feature_config.yaml` (and gitignored `feature_config.override.yaml`; see `feature_information.md` and `automated_configuration_processes/supported_features.tsv`), `.devcontainer/Dockerfile`, `.devcontainer/compose.yaml`, `.devcontainer/devcontainer.json`, and workspace mise config.

#### Docker Compose

- Core service (`devcontainer`) built from `.devcontainer/Dockerfile` (`minimal` or `devcontainer` target); workspace at `/workspaces`. Optional sidecars and init services (`localhost_forward_proxy`, `caddy`, `local-llm`, `editor-profile-init`, `devcontainer-init`) stay inactive unless enabled in `feature_config/feature_config.yaml` / `feature_config/feature_config.override.yaml`.
- Host `initializeCommand` (`scripts/shell/initializeCommand.sh`) resolves feature flags into `feature_config/automated_configuration_processes/compose.features.yaml` and `feature_config/automated_configuration_processes/resolved-features.env`, writes host/SSH/architecture Compose files, and may unlock SSH keys; container startup runs `super-projects-startup` (which skips eager `mise install` and starts Chrome lazily on demand unless `auto_start_chrome: true`).
- Do not mount whole `/home/developer` — that freezes image-owned installs after the first named-volume create.

#### Persisted files

- Tool **state** (auth, config, caches, profiles) uses named Docker volumes; tool **binaries** stay in the image.
- Each volume is dual-mounted: conventional home path + shortcut under `.devcontainer/persist/` (browse inside the container; host dirs are often empty mount points). See `.devcontainer/persist/README.md`.
- SSH: host agent socket only; passphrase unlock via `initializeCommand` (IDE / `devcontainer up`). Prefer Keychain, 1Password, or `gh auth login`. `known_hosts` is a read-only host file bind.

#### Base Terminal And System Tools

- `bash`: default shell used by the image, compose command, helper scripts, and devcontainer startup.
- `curl`: downloading packages and making general HTTP requests from the terminal.
- `git`: version control.
- `openssh-client`: SSH, `ssh-agent`, `ssh-add`, `ssh-keygen`, and Git-over-SSH support.
- `vim`: quick terminal edits.
- `procps`: process and system inspection utilities such as `ps`, `top`, and related tools.
- `ripgrep` / `rg`: fast recursive search. Follows the gitignore of the directory it is rooted in. A search rooted at the workspace skips nested project directories because the parent `.gitignore` rule is `*`. A search rooted inside a nested repo uses that repo's gitignore and finds its tracked files. `--no-ignore` skips `.gitignore`. Hidden directories such as `.devcontainer` also need `--hidden`. `-uu` is those two flags. An explicit file path overrides ignore rules.
- Glob: file-name search. Returns no files under a nested project directory ignored by the workspace `.gitignore`, including when that directory is the search root. An empty result does not mean the directory is missing. Read those paths directly.
- Grep: content search. Returns no matches under a nested project directory ignored by the workspace `.gitignore`, including when the file path is given directly. An empty result does not mean the file is missing. Read those paths directly.
- `poppler-utils`: PDF utilities such as `pdftotext`.
- `ffmpeg`: media probing and audio/video processing.
- `tzdata`: timezone data.
- `ca-certificates`: trusted CA certificates for HTTPS tooling.
- `gnupg` / `gpg`: package repository key handling and signature verification.
- `locales`: locale generation; the image generates `en_US.UTF-8`.
- `patch`: applies source patches during builds.
- `make`: Makefile build runner.
- `gcc`: C compiler.
- `g++`: C++ compiler.
- `autoconf`: generates configure scripts.
- `dumb-init`: PID 1 entrypoint for signal forwarding and zombie reaping.

#### Build Dependencies For mise-managed Runtimes

- `zlib1g-dev`: compression support for Ruby and Python builds.
- `libssl-dev`: TLS/SSL support for Ruby and Python builds.
- `libyaml-dev`: YAML parsing support, especially for Ruby.
- `libffi-dev`: foreign function interface support for Ruby and Python.
- `libreadline-dev`: interactive REPL line editing support.
- `libgmp-dev`: big integer math support.
- `libncurses5-dev`: terminal UI support.
- `libjemalloc-dev`: optional Ruby performance allocator support.
- `liblzma-dev`: XZ compression support.
- `libbz2-dev`: bzip2 compression support.
- `libsqlite3-dev`: SQLite support for language runtimes.

#### CLIs And Package Managers

- `gh`: GitHub CLI, with auth persisted in the `gh-data` Docker volume.
- `docker`: Docker CLI from `docker-ce-cli`, using the host Docker daemon through `/var/run/docker.sock`.
- `docker compose`: Docker Compose plugin from `docker-compose-plugin`.
- `docker buildx`: Docker Buildx plugin from `docker-buildx-plugin`.
- `az`: Azure CLI (`azure_cli: true`, off by default).
- `gcloud`: Google Cloud CLI (`google_cloud_cli: true`, off by default; auto-enabled by `harness2: true`, with auth persisted in the `gcloud-config` Docker volume).
- `cloudflared`: Cloudflare Tunnel CLI (dependency for T3 Connect; auto-enabled when `t3_code: true`, opt-in standalone).
- `node`: Node.js 24 LTS from NodeSource in the base image.
- `npm`: bundled with the NodeSource Node.js install.
- `mise`: system-installed runtime/version manager (`mise`); interactive terminals use mise shims and install tools lazily on first invocation.
- Remote IDE state volumes (`vscode_remote`, `cursor_remote`, `antigravity_remote`) are enabled by default (0 B image overhead). T3 Code (`t3_code`, `auto_start_t3_code`; settings in `.devcontainer/config/t3-code/t3-code.config.yaml`), `agent_chat_sync` (`/usr/local/bin/agent-chat-sync`; settings in `.devcontainer/config/agent-chat-sync/`), and `use_agents_package` (`/usr/local/bin/agent-config-sync`; targets in `.devcontainer/config/agents/target_package.config.yaml`, defaulting to `target_package: custom_packages/super_projects_default` installed into user-global provider directories) are enabled by default while workspace `AGENTS.md` and standard provider paths stay Git-tracked. Optional desktop IDEs, sidecars, AI tools, and control-plane options (off by default; enable in `feature_config/feature_config.override.yaml`): `vscode`, `cursor`, `antigravity`, `chatgpt_desktop`, `claude_desktop`, `gemini_cli`, `antigravity_cli`, `codex_cli`, `grok_build_cli`, `claude_cli`, `t3_code_desktop`, `harness2`, `caddy`, `localhost_forward_proxy`, and `local_llm`. See `.devcontainer/persist/README.md` for storage and `.devcontainer/privacy/README.md` for privacy controls.

#### mise-managed Workspace Runtimes (installed lazily on first use)

- `ruby`: workspace fallback version `4.0` from `.mise.toml`.
- `npm:chrome-devtools-mcp`: version `1.12.0` from `.mise.toml` (pinned for agent MCP configs; invoked via `mise exec -C <root> npm:chrome-devtools-mcp -- ...` so only this tool installs on first use).
- `npm:playwright`: version `1.64.0` from `.mise.toml`.
- `biome`: version `2.6.8` from `.mise.toml`.
- `conda:tesseract`: version `5.5.3` from `.mise.toml` (Tesseract OCR for virtual-desktop labels; conda-forge package name is `tesseract`).
- `node`: provided by the image when `nodejs` is `true` (subrepositories pin their own versions via `.mise.toml` / `.tool-versions`).
- `python`: supported by the image build dependencies and mise, but currently commented out in `.mise.toml`.
- `go`: supported by mise, but currently commented out in `.mise.toml`.
- `java`: supported by mise, but currently commented out in `.mise.toml`.

#### Browser, GUI, And VNC Stack

- `xfce4`: desktop environment.
- `xfce4-terminal`: GUI terminal emulator.
- `dbus-x11`: X11 D-Bus integration for the desktop session.
- `google-chrome-stable`: Chrome browser.
- `chrome`: wrapper script installed at `/usr/local/bin/chrome` with container-safe flags and remote debugging support.
- `fonts-liberation`: common browser fonts.
- `fonts-noto-cjk`: CJK font support.
- `libegl1`: EGL support for browser graphics.
- `libgbm1`: GBM support for browser graphics.
- `libgl1`: OpenGL library.
- `libgl1-mesa-dri`: Mesa OpenGL drivers.
- `xvfb`: virtual X display.
- `x11vnc`: VNC server for the X display.
- `libx11-6`: X11 client library for the virtual display.
- `libxtst6`: XTest pointer and keyboard injection (`XTestFakeMotionEvent`, `XTestFakeButtonEvent`, `XTestFakeKeyEvent`) on display `:99`.
- `novnc`: browser-based VNC client.
- `websockify`: WebSocket-to-TCP bridge for noVNC.
- `x11-xserver-utils`: X11 utilities.
- `xterm`: lightweight fallback terminal.
- noVNC is published on host port `6080` when the compose port mapping is enabled (by default).
- Chrome remote debugging is configured for container port `9223` (can be overridden by the `CHROME_REMOTE_DEBUGGING_PORT` environment variable); host publication is optional in compose (off by default).
