# syntax=docker/dockerfile:1
ARG UBUNTU_VERSION=24.04

# Independent installers share only download tools, not the desktop or host IDs.
FROM ubuntu:${UBUNTU_VERSION} AS installer-base
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq && apt-get install -y --no-install-recommends \
    ca-certificates curl gnupg \
  && rm -rf /var/lib/apt/lists/*
RUN install -m 0755 -d /etc/apt/keyrings

# Install the common Python and native build tools once for npm, ADK, and mise.
FROM installer-base AS build-toolchain
RUN apt-get update -qq && apt-get install -y --no-install-recommends \
    python3 python3-venv make gcc g++ \
  && rm -rf /var/lib/apt/lists/*

# Resolve Node once so npm installers and the final image use the same package.
FROM installer-base AS node-package
WORKDIR /tmp
RUN curl -fsSL https://deb.nodesource.com/gpgkey/nodesource-repo.gpg.key \
       | gpg --dearmor -o /etc/apt/keyrings/nodesource.gpg \
  && echo "deb [signed-by=/etc/apt/keyrings/nodesource.gpg] https://deb.nodesource.com/node_24.x nodistro main" \
       > /etc/apt/sources.list.d/nodesource.list \
  && apt-get update -qq \
  && apt-get download nodejs \
  && mv nodejs_*.deb nodejs.deb \
  && rm -rf /var/lib/apt/lists/*

FROM build-toolchain AS node-base
RUN --mount=from=node-package,source=/tmp/nodejs.deb,target=/tmp/nodejs.deb \
    apt-get update -qq \
  && apt-get install -y --no-install-recommends /tmp/nodejs.deb \
  && rm -rf /var/lib/apt/lists/*
# Keep the update repository, adding it after apt consumes the local package.
COPY --link --from=node-package /etc/apt/keyrings/nodesource.gpg /etc/apt/keyrings/nodesource.gpg
COPY --link --from=node-package /etc/apt/sources.list.d/nodesource.list /etc/apt/sources.list.d/nodesource.list

FROM node-base AS gemini-cli
ARG INSTALL_GEMINI_CLI=true
RUN if [ "$INSTALL_GEMINI_CLI" = "true" ]; then \
      npm install --global --prefix /home/developer/.npm-global @google/gemini-cli; \
    else \
      mkdir -p /home/developer/.npm-global; \
    fi

FROM node-base AS codex-cli
ARG INSTALL_CODEX_CLI=true
RUN if [ "$INSTALL_CODEX_CLI" = "true" ]; then \
      npm install --global --prefix /home/developer/.npm-global @openai/codex; \
    else \
      mkdir -p /home/developer/.npm-global; \
    fi

FROM node-base AS devcontainers-cli
RUN npm install --global --prefix /usr @devcontainers/cli

# Native installers use the final home path, with ownership applied at assembly.
FROM installer-base AS native-installer-base
RUN userdel --remove ubuntu 2>/dev/null || true
RUN useradd --uid 1000 --create-home --shell /bin/bash developer
USER developer

FROM native-installer-base AS cursor-cli
ARG INSTALL_CURSOR_CLI=true
RUN if [ "$INSTALL_CURSOR_CLI" = "true" ]; then \
      curl https://cursor.com/install -fsS | bash; \
    else \
      mkdir -p "$HOME/.local"; \
    fi

FROM native-installer-base AS claude-cli
ARG INSTALL_CLAUDE_CLI=true
RUN if [ "$INSTALL_CLAUDE_CLI" = "true" ]; then \
      curl -fsSL https://claude.ai/install.sh -o /tmp/install-claude.sh \
      && bash /tmp/install-claude.sh stable \
      && rm /tmp/install-claude.sh; \
    else \
      mkdir -p "$HOME/.local"; \
    fi

FROM build-toolchain AS google-adk
RUN python3 -m venv /opt/google-adk \
  && /opt/google-adk/bin/pip install --no-cache-dir --upgrade pip \
  && /opt/google-adk/bin/pip install --no-cache-dir "litellm>=1.84" "google-adk[mcp]"

FROM installer-base AS cursor-desktop-download
ARG TARGETARCH
ARG CURSOR_DESKTOP_VERSION=3.29
ARG INSTALL_CURSOR=true
RUN mkdir -p /opt/cursor-download \
  && if [ "$INSTALL_CURSOR" = "true" ]; then \
       case "$TARGETARCH" in \
         amd64) cursor_download_architecture=x64 ;; \
         arm64) cursor_download_architecture=arm64 ;; \
         *) echo "Unsupported target architecture: $TARGETARCH" >&2; exit 1 ;; \
       esac; \
       curl -fsSL "https://api2.cursor.sh/updates/download/golden/linux-${cursor_download_architecture}-deb/cursor/${CURSOR_DESKTOP_VERSION}" -o /opt/cursor-download/cursor.deb; \
     fi

FROM installer-base AS chatgpt-desktop-download
ARG TARGETARCH
ARG INSTALL_CHATGPT=false
RUN mkdir -p /opt/chatgpt-download \
  && if [ "$INSTALL_CHATGPT" = "true" ]; then \
       curl -fsSL "https://persistent.oaistatic.com/codex-app-prod/linux/deb/latest/chatgpt_${TARGETARCH}.deb" -o /opt/chatgpt-download/chatgpt.deb; \
     fi

# Antigravity IDE is published as a tarball; the version includes Google's build id.
FROM installer-base AS antigravity-ide-download
ARG TARGETARCH
ARG ANTIGRAVITY_IDE_VERSION=2.10.0-5643617398816768
ARG INSTALL_ANTIGRAVITY=true
RUN mkdir -p /opt/antigravity-download \
  && if [ "$INSTALL_ANTIGRAVITY" = "true" ]; then \
       case "$TARGETARCH" in \
         amd64) antigravity_download_architecture=x64 ;; \
         arm64) antigravity_download_architecture=arm ;; \
         *) echo "Unsupported target architecture: $TARGETARCH" >&2; exit 1 ;; \
       esac; \
       curl -fsSL "https://edgedl.me.gvt1.com/edgedl/release2/j0qc3/antigravity/stable/${ANTIGRAVITY_IDE_VERSION}/linux-${antigravity_download_architecture}/Antigravity%20IDE.tar.gz" \
         -o /opt/antigravity-download/antigravity-ide.tar.gz; \
     fi

# Apt installs run in the runtime filesystem to retain dependencies and package hooks.
FROM build-toolchain AS desktop-runtime
WORKDIR /workspaces

# Prevent interactive prompts during apt installs
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=en_US.UTF-8 \
    LC_ALL=en_US.UTF-8

# Install core development tools and mise build dependencies.
# curl:           downloading packages and general HTTP from the terminal
# git:            version control
# openssh-client: Git/SSH via host-forwarded ssh-agent (private keys stay on the host)
# vim:            quick terminal edits when SSH'd in
# procps:         top, free, ps — system monitoring
# ripgrep:        fast recursive search via the `rg` command
# socat:          extra TCP/UDP relay for one-off debugging
# poppler-utils:  pdftotext etc. — lets agents/scripts read PDFs as text
# ffmpeg:         probe/process video and audio (metadata, extract audio)
# tzdata:         timezone data (suppressed interactive prompt via ENV above)
# --- mise compile-from-source dependencies ---
# zlib1g-dev:     compression (Ruby, Python)
# libssl-dev:     TLS/SSL (Ruby, Python)
# libyaml-dev:    YAML parsing (Ruby)
# libffi-dev:     foreign function interface (Ruby, Python)
# libreadline-dev: interactive REPL line editing (Ruby, Python)
# libgmp-dev:     big integer math (Ruby)
# libncurses5-dev: terminal UI (Ruby)
# libjemalloc-dev: optional performance allocator (Ruby)
# liblzma-dev:    XZ compression (Python)
# libbz2-dev:     bzip2 compression (Python)
# libsqlite3-dev: embedded database (Python)
# patch:          applies source patches during ruby-build compilation
# autoconf:       generates ./configure scripts from Makefile.in templates
RUN apt-get update -qq && apt-get install -y --no-install-recommends \
  git \
  openssh-client \
  vim \
  procps \
  ripgrep \
  socat \
  poppler-utils \
  ffmpeg \
  tzdata \
  locales \
  zlib1g-dev \
  libssl-dev \
  libyaml-dev \
  libffi-dev \
  libreadline-dev \
  libgmp-dev \
  libncurses5-dev \
  libjemalloc-dev \
  liblzma-dev \
  libbz2-dev \
  libsqlite3-dev \
  patch \
  autoconf \
  && rm -rf /var/lib/apt/lists/*

# Route ssh/git clients to the host-forwarded agent even when SSH_AUTH_SOCK is unset.
RUN printf '%s\n' 'Host *' '  IdentityAgent /ssh-agent.sock' \
  > /etc/ssh/ssh_config.d/99-shared-agent.conf \
  && chmod 644 /etc/ssh/ssh_config.d/99-shared-agent.conf

# Generate the en_US.UTF-8 locale so tools that invoke perl (e.g. ruby-build) don't warn.
RUN locale-gen en_US.UTF-8

# Generate a stable machine-id so Chrome doesn't emit the "0 characters" warning.
RUN head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n' > /etc/machine-id

# ------------------------------------------------------------------------------
# GitHub CLI (gh)
# ------------------------------------------------------------------------------
RUN curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg \
       -o /etc/apt/keyrings/githubcli-archive-keyring.gpg \
  && chmod a+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
  && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
       > /etc/apt/sources.list.d/github-cli.list \
  && apt-get update -qq \
  && apt-get install -y --no-install-recommends gh \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# Docker CLI (outside-of-docker: uses the host daemon via mounted socket)
# Installs only the CLI + Compose plugin — no daemon.
# ------------------------------------------------------------------------------
RUN install -m 0755 -d /etc/apt/keyrings \
  && curl -fsSL --retry 5 --retry-delay 3 --retry-all-errors https://download.docker.com/linux/ubuntu/gpg \
       -o /etc/apt/keyrings/docker.asc \
  && chmod a+r /etc/apt/keyrings/docker.asc
# /etc/os-release provides VERSION_CODENAME (e.g. "noble" for 24.04)
RUN . /etc/os-release && \
  printf "Types: deb\nURIs: https://download.docker.com/linux/ubuntu\nSuites: %s\nComponents: stable\nSigned-By: /etc/apt/keyrings/docker.asc\n" \
    "${VERSION_CODENAME}" > /etc/apt/sources.list.d/docker.sources \
  && apt-get update -qq \
  && apt-get install -y --no-install-recommends \
       docker-ce-cli \
       docker-compose-plugin \
       docker-buildx-plugin \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# Azure CLI (az)
#   Installed from Microsoft's apt repository (deb822 format), matching the
#   manual install steps in the docs so the version is reproducible and the
#   layer stays cached.
#   Docs: https://learn.microsoft.com/en-us/cli/azure/install-azure-cli
# ------------------------------------------------------------------------------
RUN curl -fsSL https://packages.microsoft.com/keys/microsoft.asc \
       | gpg --dearmor -o /etc/apt/keyrings/microsoft.gpg \
  && chmod a+r /etc/apt/keyrings/microsoft.gpg
RUN . /etc/os-release && \
  printf "Types: deb\nURIs: https://packages.microsoft.com/repos/azure-cli/\nSuites: %s\nComponents: main\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/microsoft.gpg\n" \
    "${VERSION_CODENAME}" "$(dpkg --print-architecture)" \
    > /etc/apt/sources.list.d/azure-cli.sources \
  && apt-get update -qq \
  && apt-get install -y --no-install-recommends azure-cli \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# Desktop GUI: XFCE4
#   dbus-x11:    X11 dbus integration required by the XFCE session manager.
#   xfce4-terminal: default terminal emulator for the desktop.
# ------------------------------------------------------------------------------
RUN apt-get update -qq && apt-get install -y --no-install-recommends \
  xfce4 \
  xfce4-terminal \
  dbus-x11 \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# VNC server stack
#   Xvfb:        headless virtual X display (DISPLAY=:99)
#   x11vnc:      shares the Xvfb display over VNC (port 5900)
#   novnc + websockify: bridge VNC → WebSocket for browser access (port 6080)
#   x11-xserver-utils: xsetroot and other X utilities
#   xterm:       lightweight fallback terminal
# ------------------------------------------------------------------------------
ENV DISPLAY=:99 \
    VNC_PORT=5900 \
    NOVNC_PORT=6080 \
    NOVNC_RESOLUTION=1920x1080 \
    CHROME_REMOTE_DEBUGGING_PORT=9223 \
    LIBGL_ALWAYS_SOFTWARE=1

# --- VNC server stack dependencies ---
# libegl1:        EGL library, needed for WebGL support in Chrome.
# libgl1:         OpenGL library, needed for graphics in Chrome.
# libgl1-mesa-dri: Mesa OpenGL drivers, needed for graphics in Chrome.
# novnc:          noVNC web client, needed for VNC access.
# websockify:     WebSocket to TCP proxy, needed for noVNC.
# x11-xserver-utils: X11 utilities, needed for X11 display management.
# x11vnc:         VNC server, needed for VNC access.
# xterm:          lightweight fallback terminal, needed for debugging.
# xvfb:          virtual X display, needed for headless Chrome.
RUN apt-get update -qq && apt-get install -y --no-install-recommends \
  libegl1 \
  libgl1 \
  libgl1-mesa-dri \
  novnc \
  websockify \
  x11-xserver-utils \
  x11vnc \
  xterm \
  xvfb \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# Google Chrome
#   Official repository supplies amd64 and arm64 packages.
#   fonts-liberation: core fonts Chrome needs for proper text rendering.
#   A wrapper at /usr/local/bin/chrome applies the container-required flags:
#     --enable-unsafe-swiftshader  Software WebGL (no GPU in the container).
#     --no-first-run  Skip the first-run dialog, which blocks startup on a new profile.
#     --enable-features=WebMCP  WebMCP tools for chrome-devtools-mcp (Chrome 150+).
#   The namespace sandbox is enabled by .devcontainer/seccomp/desktop-sandboxes.json.
# ------------------------------------------------------------------------------
ARG TARGETARCH
RUN curl -fsSL https://dl.google.com/linux/linux_signing_key.pub \
       | gpg --dearmor -o /etc/apt/keyrings/google-chrome.gpg \
  && chmod a+r /etc/apt/keyrings/google-chrome.gpg \
  && echo "deb [arch=${TARGETARCH} signed-by=/etc/apt/keyrings/google-chrome.gpg] https://dl.google.com/linux/chrome/deb/ stable main" \
       > /etc/apt/sources.list.d/google-chrome.list \
  && apt-get update -qq \
  && apt-get install -y --no-install-recommends \
       google-chrome-stable \
       fonts-liberation \
       fonts-noto-cjk \
       dumb-init \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# mise — universal version manager for Ruby, Node, Python, Go, Java, etc.
#   Installed system-wide via apt; each developer's tool installs go in ~/.local.
#   Docs: https://mise.jdx.dev
# ------------------------------------------------------------------------------
RUN curl -fsSL https://mise.jdx.dev/gpg-key.pub \
       -o /etc/apt/keyrings/mise-archive-keyring.asc \
  && printf "deb [signed-by=/etc/apt/keyrings/mise-archive-keyring.asc] https://mise.jdx.dev/deb stable main\n" \
       > /etc/apt/sources.list.d/mise.list \
  && apt-get update -qq \
  && apt-get install -y --no-install-recommends mise \
  && rm -rf /var/lib/apt/lists/*

# Official Linux desktop applications. Each install is its own layer so one
# Compose build arg rebuilds only that application. Cursor uses its published
# Debian package. Antigravity IDE uses Google's published tarball. ChatGPT and
# Claude Desktop are off unless their args are true.
ARG INSTALL_CURSOR=true
RUN --mount=from=cursor-desktop-download,source=/opt/cursor-download,target=/tmp/cursor-download \
    if [ "$INSTALL_CURSOR" = "true" ]; then \
      apt-get update -qq \
      && apt-get install -y --no-install-recommends /tmp/cursor-download/cursor.deb \
      && rm -rf /var/lib/apt/lists/*; \
    fi

ARG INSTALL_CHATGPT=false
RUN --mount=from=chatgpt-desktop-download,source=/opt/chatgpt-download,target=/tmp/chatgpt-download \
    if [ "$INSTALL_CHATGPT" = "true" ]; then \
      apt-get update -qq \
      && apt-get install -y --no-install-recommends /tmp/chatgpt-download/chatgpt.deb \
      && rm -rf /var/lib/apt/lists/*; \
    fi

ARG INSTALL_CLAUDE_DESKTOP=false
RUN if [ "$INSTALL_CLAUDE_DESKTOP" = "true" ]; then \
      curl -fsSL https://downloads.claude.ai/claude-desktop/key.asc \
        -o /usr/share/keyrings/claude-desktop-archive-keyring.asc \
      && echo "deb [signed-by=/usr/share/keyrings/claude-desktop-archive-keyring.asc] https://downloads.claude.ai/claude-desktop/apt/stable stable main" \
        > /etc/apt/sources.list.d/claude-desktop.list \
      && apt-get update -qq \
      && apt-get install -y --no-install-recommends claude-desktop \
      && rm -rf /var/lib/apt/lists/*; \
    fi

# Official VS Code stable package from Microsoft's signed repository, using the
# signing key installed for Azure CLI. VSCODE_VERSION pins a Debian package version.
ARG VSCODE_VERSION
ARG INSTALL_VSCODE=true
RUN if [ "$INSTALL_VSCODE" = "true" ]; then \
      printf 'Types: deb\nURIs: https://packages.microsoft.com/repos/code\nSuites: stable\nComponents: main\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/microsoft.gpg\n' "$TARGETARCH" \
        > /etc/apt/sources.list.d/vscode.sources \
      && apt-get update -qq \
      && apt-get install -y --no-install-recommends "code${VSCODE_VERSION:+=$VSCODE_VERSION}" \
      && rm -rf /var/lib/apt/lists/*; \
    fi

# Extract Antigravity IDE, allowing setuid only on chrome-sandbox.
# The desktop entry runs the Electron binary directly; the PATH wrapper sets
# DONT_PROMPT_WSL_INSTALL so it does not prompt on WSL.
ARG INSTALL_ANTIGRAVITY=true
RUN --mount=from=antigravity-ide-download,source=/opt/antigravity-download,target=/tmp/antigravity-download \
    if [ "$INSTALL_ANTIGRAVITY" = "true" ]; then \
      mkdir -p /opt/antigravity-ide \
      && tar --extract --gzip --no-same-owner --file /tmp/antigravity-download/antigravity-ide.tar.gz \
           --directory /opt/antigravity-ide --strip-components=1 \
      && chmod -R u-s,g-s /opt/antigravity-ide \
      && chown root:root /opt/antigravity-ide/chrome-sandbox \
      && chmod 4755 /opt/antigravity-ide/chrome-sandbox \
      && install -d /usr/share/icons/hicolor/512x512/apps \
      && install -m 0644 /opt/antigravity-ide/resources/app/resources/linux/code.png \
           /usr/share/icons/hicolor/512x512/apps/antigravity-ide.png \
      && printf '%s\n' \
           '[Desktop Entry]' \
           'Name=Antigravity IDE' \
           'Comment=Google Antigravity IDE' \
           'Exec=/opt/antigravity-ide/antigravity-ide --disable-gpu --disable-telemetry --disable-crash-reporter --ozone-platform=x11 --extensions-dir /home/developer/.antigravity-ide-server/extensions --new-window /workspaces %F' \
           'Icon=/usr/share/icons/hicolor/512x512/apps/antigravity-ide.png' \
           'Type=Application' \
           'StartupWMClass=antigravity-ide' \
           'Categories=Development;IDE;' \
         > /usr/share/applications/antigravity-ide.desktop \
      && printf '%s\n' \
           '[Desktop Entry]' \
           'Name=Antigravity IDE URL Handler' \
           'Comment=Open antigravity-ide links' \
           'Exec=/opt/antigravity-ide/antigravity-ide --disable-gpu --disable-telemetry --disable-crash-reporter --ozone-platform=x11 --extensions-dir /home/developer/.antigravity-ide-server/extensions --open-url %U' \
           'Icon=/usr/share/icons/hicolor/512x512/apps/antigravity-ide.png' \
           'Type=Application' \
           'NoDisplay=true' \
           'StartupNotify=true' \
           'MimeType=x-scheme-handler/antigravity-ide;' \
         > /usr/share/applications/antigravity-ide-url-handler.desktop \
      && update-desktop-database /usr/share/applications \
      && printf '%s\n' \
           '#!/bin/sh' \
           'export DONT_PROMPT_WSL_INSTALL=1' \
           'exec /opt/antigravity-ide/bin/antigravity-ide "$@"' \
         > /usr/local/bin/antigravity-ide \
      && chmod 755 /usr/local/bin/antigravity-ide; \
    fi

FROM desktop-runtime AS devcontainer
# Install Node after the desktop so Node updates do not invalidate desktop packages.
RUN --mount=from=node-package,source=/tmp/nodejs.deb,target=/tmp/nodejs.deb \
    apt-get update -qq \
  && apt-get install -y --no-install-recommends /tmp/nodejs.deb \
  && rm -rf /var/lib/apt/lists/*
# Keep the update repository, adding it after apt consumes the local package.
COPY --link --from=node-package /etc/apt/keyrings/nodesource.gpg /etc/apt/keyrings/nodesource.gpg
COPY --link --from=node-package /etc/apt/sources.list.d/nodesource.list /etc/apt/sources.list.d/nodesource.list

# Host identity is applied after system packages, without invalidating installers.
# Build args: populated by initializeCommand with host `id -u` and `docker.sock` gid
ARG DEVELOPER_UID=501
ARG DOCKER_GID=1

# Ubuntu 24.04 ships a default `ubuntu` user at UID 1000; remove it before
# creating `developer` so there is no UID conflict when the host uid is 1000.
# Name the group that owns the mounted docker.sock unless the image already has
# that GID (Docker Desktop on macOS presents the socket with the root group).
RUN userdel --remove ubuntu 2>/dev/null || true && \
    { getent group "${DOCKER_GID}" >/dev/null || groupadd --gid "${DOCKER_GID}" docker; }

# Create the developer user with the UID supplied by host filesystem compatibility,
# as a member of the docker.sock group.
RUN groupadd --system developer && \
  useradd --uid ${DEVELOPER_UID} --gid developer --groups "${DOCKER_GID}" --create-home --shell /bin/bash developer

# Ensure developer owns their home directory.
# Pre-create directories that will be backed by named volumes so Docker
# initialises those volumes with developer ownership rather than root
# (Docker creates missing mount-point directories as root if they don't exist).
# Pre-creating ~/.config/git/config makes `git config --global` write into the
# persisted git-config volume instead of an ephemeral ~/.gitconfig.
# ~/.ssh holds only known_hosts (host file bind); private keys are not mounted.
RUN mkdir -p /home/developer/chrome-profile \
             /home/developer/.local/share/mise \
             /home/developer/.local/state/mise \
             /home/developer/.config/gh \
             /home/developer/.config/git \
             /home/developer/.gemini \
             /home/developer/.ssh && \
    touch /home/developer/.config/git/config \
          /home/developer/.ssh/known_hosts && \
    chmod 700 /home/developer/.ssh && \
    chown -R developer:developer /home/developer

# Tool layers are built in independent stages and assembled here.
COPY --from=gemini-cli --chown=developer:developer /home/developer/.npm-global/ /home/developer/.npm-global/
COPY --from=codex-cli --chown=developer:developer /home/developer/.npm-global/ /home/developer/.npm-global/
COPY --link --from=devcontainers-cli /usr/lib/node_modules/@devcontainers/ /usr/lib/node_modules/@devcontainers/
COPY --from=cursor-cli --chown=developer:developer /home/developer/.local/ /home/developer/.local/
COPY --from=claude-cli --chown=developer:developer /home/developer/.local/ /home/developer/.local/
COPY --link --from=google-adk /opt/google-adk/ /opt/google-adk/
RUN ln -sf /usr/lib/node_modules/@devcontainers/cli/devcontainer.js /usr/bin/devcontainer \
  && ln -sf /opt/google-adk/bin/adk /usr/local/bin/adk \
  && printf 'prefix=/home/developer/.npm-global\n' > /home/developer/.npmrc \
  && chown developer:developer /home/developer/.npmrc
ENV PATH="/home/developer/.npm-global/bin:/home/developer/.local/bin:${PATH}" \
    CLAUDE_CONFIG_DIR=/home/developer/.claude \
    DONT_PROMPT_WSL_INSTALL=1

# Idempotent Chrome launcher.
# Checks the remote debugging endpoint to detect a running instance;
# starts Chrome only if it is not already up.
# Binds the remote debugging port on 0.0.0.0 so Docker port-publishing can
# forward it to the host, allowing host-side MCP clients to connect via npx.
# --remote-allow-origins=* lets chrome-devtools-mcp open the CDP WebSocket
# (Chrome 111+ rejects cross-origin upgrades without this flag).
COPY --chmod=0755 .devcontainer/scripts/dockerfile/chrome /usr/local/bin/chrome

# Point the XFCE application menu launcher at the wrapper so it also picks up
# all the flags above (including remote-debugging-port for MCP connectivity).
RUN sed -i \
  's|Exec=/usr/bin/google-chrome-stable|Exec=/usr/local/bin/chrome|g' \
  /usr/share/applications/google-chrome.desktop

# Trust any mise config under /workspaces without interactive `mise trust`.
ENV MISE_TRUSTED_CONFIG_PATHS=/workspaces

# Source mise-shell-init without accessing credentials when a terminal opens.
RUN printf '%s\n' \
  '[ -r /workspaces/.devcontainer/scripts/shell/mise-shell-init.sh ] && . /workspaces/.devcontainer/scripts/shell/mise-shell-init.sh' \
  >> /home/developer/.bashrc

# ensure-auth: report host-forwarded SSH agent status and GitHub login instructions.
# Passphrase-protected keys: ssh-add once on the host against HOST_SSH_AUTH_SOCK.
COPY --chmod=0755 .devcontainer/scripts/dockerfile/ensure-auth /usr/local/bin/

# print-cursor-worker-hint: quick start for My Machines Cloud Agent workers.
COPY --chmod=0755 .devcontainer/scripts/dockerfile/print-cursor-worker-hint /usr/local/bin/print-cursor-worker-hint

# Ollama client only, same image tag as the local-llm service. `lllm` chats with that
# one server through OLLAMA_HOST. The runners stay in the local-llm container.
COPY --link --from=ollama/ollama:0.40.8 /usr/bin/ollama /usr/local/bin/ollama
COPY --chmod=0755 .devcontainer/scripts/dockerfile/lllm /usr/local/bin/lllm

# Create application mount points with the developer's ownership for fresh volumes.
RUN install -d -m 0700 -o developer -g developer \
    /home/developer/.codex \
    /home/developer/.config/Codex \
    /home/developer/.claude \
    /home/developer/.config/Claude \
    /home/developer/.cursor \
    /home/developer/.config/cursor \
    /home/developer/.config/Cursor

COPY .devcontainer/desktop/mimeapps.list /etc/xdg/mimeapps.list
# XFCE browser shortcuts use the same debugging-enabled wrapper as URL handlers.
RUN sed -i 's/^WebBrowser=.*/WebBrowser=google-chrome/' /etc/xdg/xfce4/helpers.rc \
  && sed -i 's/^X-XFCE-Binaries=.*/X-XFCE-Binaries=chrome;/' /usr/share/xfce4/helpers/google-chrome.desktop

# AI CLI shortcuts for the XFCE desktop and application menu.
COPY .devcontainer/desktop/icons/ /usr/local/share/icons/super-projects/
COPY .devcontainer/desktop/*.desktop /usr/local/share/applications/
COPY --chown=developer:developer --chmod=0755 .devcontainer/desktop/*.desktop /home/developer/Desktop/
# Codex uses the ChatGPT package icon when that package is installed.
ARG INSTALL_GEMINI_CLI=true
ARG INSTALL_CODEX_CLI=true
ARG INSTALL_CURSOR_CLI=true
ARG INSTALL_CLAUDE_CLI=true
RUN if [ ! -e /usr/share/applications/chatgpt.desktop ]; then \
      sed -i 's/^Icon=chatgpt$/Icon=utilities-terminal/' \
        /usr/local/share/applications/super-projects-codex.desktop \
        /home/developer/Desktop/super-projects-codex.desktop; \
    fi \
    && if [ "$INSTALL_GEMINI_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-gemini.desktop \
               /home/developer/Desktop/super-projects-gemini.desktop; \
       fi \
    && if [ "$INSTALL_CODEX_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-codex.desktop \
               /home/developer/Desktop/super-projects-codex.desktop; \
       fi \
    && if [ "$INSTALL_CURSOR_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-cursor.desktop \
               /home/developer/Desktop/super-projects-cursor.desktop; \
       fi \
    && if [ "$INSTALL_CLAUDE_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-claude.desktop \
               /home/developer/Desktop/super-projects-claude.desktop; \
       fi
# Open the workspace bind mount directly from the desktop file manager.
# Electron apps need software rendering on the virtual desktop (no GPU device).
# Preserve vendor names, icons, actions, and URL handlers while adding this flag.
RUN for desktop_entry in /usr/share/applications/cursor.desktop /usr/share/applications/chatgpt.desktop /usr/share/applications/com.anthropic.Claude.desktop /usr/share/applications/antigravity-ide.desktop; do \
      [ -f "$desktop_entry" ] || continue; \
      sed -i -E 's#^Exec=(/usr/share/cursor/cursor|chatgpt|claude-desktop) #Exec=\1 --disable-gpu #' "$desktop_entry"; \
      if [ "$desktop_entry" = /usr/share/applications/cursor.desktop ]; then \
        sed -i 's#^Exec=/usr/share/cursor/cursor --disable-gpu %F#Exec=/usr/share/cursor/cursor --disable-gpu --ozone-platform=x11 --new-window /workspaces %F#' "$desktop_entry"; \
      fi; \
      install -o developer -g developer -m 0755 "$desktop_entry" /home/developer/Desktop/; \
    done

# Image-owned controls apply to existing state volumes as well as fresh profiles.
# These disable optional local reporting, not provider account training consent.
COPY .devcontainer/privacy/codex/config.toml /etc/codex/config.toml
COPY .devcontainer/privacy/gemini-cli/settings.json /etc/gemini-cli/settings.json
ENV DO_NOT_TRACK=1 \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
    CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY=1 \
    GEMINI_TELEMETRY_ENABLED=false \
    GEMINI_TELEMETRY_TRACES_ENABLED=false \
    GEMINI_TELEMETRY_LOG_PROMPTS=false \
    OTEL_SDK_DISABLED=true
# Cursor shares the extension store of its remote server, so extensions installed
# from the host editor or the desktop editor are available in both.
RUN if dpkg -s cursor >/dev/null 2>&1; then \
      for desktop_entry in $(dpkg-query -L cursor | sed -n '\#^/usr/share/applications/.*\.desktop$#p') /home/developer/Desktop/cursor.desktop; do \
        [ -f "$desktop_entry" ] || continue; \
        sed -i 's#^Exec=/usr/share/cursor/cursor\( --disable-gpu\)\? #Exec=/usr/share/cursor/cursor --disable-gpu --disable-telemetry --disable-crash-reporter --extensions-dir /home/developer/.cursor-server/extensions #' "$desktop_entry"; \
      done; \
    fi


# Use the package's desktop IDs (current releases use reverse-domain names).
RUN install -d -m 0700 -o developer -g developer \
      /home/developer/.config/Code /home/developer/.config/Code/User \
      /home/developer/.config/Cursor/User /home/developer/.vscode \
      /home/developer/.vscode-server /home/developer/.cursor-server \
      /home/developer/.antigravity-ide /home/developer/.antigravity-ide-server \
      "/home/developer/.config/Antigravity IDE" "/home/developer/.config/Antigravity IDE/User" \
  && if dpkg -s code >/dev/null 2>&1; then \
       for desktop_entry in $(dpkg-query -L code | sed -n '\#^/usr/share/applications/.*\.desktop$#p'); do \
         sed -i 's#^Exec=/usr/share/code/code #Exec=/usr/share/code/code --disable-gpu --disable-telemetry --disable-crash-reporter --ozone-platform=x11 --extensions-dir /home/developer/.vscode-server/extensions #' "$desktop_entry"; \
         if grep -q '^Type=Application' "$desktop_entry" && ! grep -q '^NoDisplay=true' "$desktop_entry"; then \
           sed -i '0,/ %F/s# %F# --new-window /workspaces %F#' "$desktop_entry"; \
           install -o developer -g developer -m 0755 "$desktop_entry" /home/developer/Desktop/; \
         fi; \
       done; \
     fi

# Machine policy lives outside persisted profiles and also covers CLI launches.
COPY .devcontainer/privacy/vscode/policy.json /etc/vscode/policy.json
USER developer:developer
# ------------------------------------------------------------------------------
# start-vnc: launches Xvfb → XFCE4 → x11vnc → noVNC.
#   Safe to call repeatedly — kills stale processes first.
#   Uses nohup so background processes survive when postStartCommand's shell exits.
# ------------------------------------------------------------------------------
COPY --chmod=0755 .devcontainer/scripts/dockerfile/start-vnc \
    .devcontainer/scripts/dockerfile/report-desktop-launcher-errors \
    .devcontainer/scripts/dockerfile/start-desktop-browser /usr/local/bin/


# dumb-init is PID 1: properly forwards signals and reaps zombie child processes.
# compose's `command: tail -f /dev/null` becomes `dumb-init -- tail -f /dev/null`.
ENTRYPOINT ["/usr/bin/dumb-init", "--"]
CMD ["bash", "-c", "report-desktop-launcher-errors; start-vnc; start-desktop-browser; exec tail -f /dev/null"]
