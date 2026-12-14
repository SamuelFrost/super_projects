# Domain context — available tools installed by the devcontainer

The devcontainer installs or configures these tools through `.devcontainer/Dockerfile`, `.devcontainer/compose.yaml`, `.devcontainer/devcontainer.json`, and workspace mise config.

#### Docker Compose

- One service (`devcontainer`) built from `.devcontainer/Dockerfile`; workspace at `/workspaces`, Docker socket mounted for docker-outside-of-docker.
- Host `initializeCommand` (`scripts/shell/initializeCommand.sh`) writes `.env` (`DEVELOPER_UID`, `DOCKER_GID`, `HOST_HOME_DIR`, `HOST_SSH_AUTH_SOCK`, `HOST_WORKSPACE_DIR`, `SUPER_PROJECTS_NAME`, mirrored `COMPOSE_PROJECT_NAME`) and may unlock SSH keys; startup then runs `ensure-auth`, VNC, and `mise install`; noVNC on host port `6080`.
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
- `az`: Azure CLI.
- `node`: Node.js 24 LTS from NodeSource in the base image.
- `npm`: bundled with the NodeSource Node.js install.
- `mise`: system-installed runtime/version manager; interactive terminals use mise shims.
- `gemini`: Google Gemini CLI installed globally with npm as `@google/gemini-cli`.
- `agent`: Cursor Agent CLI installed through the official native installer.
- `codex`: OpenAI Codex CLI installed globally with npm as `@openai/codex`.
- Native GUI apps: VS Code (with Copilot Chat), Cursor, and Antigravity IDE are installed by default (disable with `INSTALL_VSCODE`, `INSTALL_CURSOR`, or `INSTALL_ANTIGRAVITY`). ChatGPT and Claude Desktop install when `INSTALL_CHATGPT` or `INSTALL_CLAUDE_DESKTOP` is `true`. Gemini CLI, Codex CLI, Cursor CLI, and Claude Code install by default (disable with `INSTALL_GEMINI_CLI`, `INSTALL_CODEX_CLI`, `INSTALL_CURSOR_CLI`, or `INSTALL_CLAUDE_CLI`). Gemini's web app opens in Chrome. See `.devcontainer/persist/README.md` for storage and `.devcontainer/privacy/README.md` for privacy controls.
- `claude`: Claude Code CLI installed through the official native installer (stable channel).

#### mise-managed Workspace Runtimes

- `ruby`: workspace fallback version `4.0` from `.mise.toml`.
- `node`: workspace fallback version `24` from `.mise.toml`, installed into the persisted `mise-data` volume.
- `npm:chrome-devtools-mcp`: version `1.12.0` from `.mise.toml` (pinned for agent MCP configs).
- `conda:tesseract`: version `5.5.3` from `.mise.toml` (Tesseract OCR for virtual-desktop labels; conda-forge package name is `tesseract`).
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
