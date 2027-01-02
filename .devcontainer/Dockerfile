# syntax=docker/dockerfile:1
ARG UBUNTU_VERSION=24.04

# Global feature flags for conditional stage selection.
# BuildKit skips stages that are unreachable from the selected target, so
# disabled features neither download packages nor pull upstream images
# (such as the ~5 GB ollama/ollama image).
ARG INSTALL_CURL=false
ARG INSTALL_OPENSSH_CLIENT=false
ARG INSTALL_GIT=false
ARG INSTALL_CORE_CLI_TOOLS=false
ARG INSTALL_VIM=false
ARG INSTALL_POPPLER_UTILS=false
ARG INSTALL_FFMPEG=false
ARG INSTALL_GITHUB_CLI=false
ARG INSTALL_DOCKER_CLI=false
ARG INSTALL_DOCKER_BUILDX=false
ARG INSTALL_AZURE_CLI=false
ARG INSTALL_GOOGLE_CLOUD_CLI=false
ARG INSTALL_CLOUDFLARED=false
ARG INSTALL_MISE=false
ARG INSTALL_NODEJS=false
ARG INSTALL_DEVCONTAINERS_CLI=false
ARG INSTALL_PYTHON=false
ARG INSTALL_BUILD_TOOLCHAIN=false
ARG INSTALL_DESKTOP_GUI=false
ARG INSTALL_CHROME=false
ARG INSTALL_FONTS_NOTO_CJK=false
ARG INSTALL_LOCAL_LLM=false
ARG INSTALL_VSCODE=false
ARG INSTALL_CURSOR=false
ARG INSTALL_ANTIGRAVITY=false
ARG INSTALL_GEMINI_CLI=false
ARG INSTALL_ANTIGRAVITY_CLI=false
ARG INSTALL_CODEX_CLI=false
ARG INSTALL_GROK_BUILD_CLI=false
ARG INSTALL_CLAUDE_CLI=false
ARG INSTALL_CHATGPT=false
ARG INSTALL_CLAUDE_DESKTOP=false
ARG INSTALL_T3_CODE=false
ARG INSTALL_T3_CODE_DESKTOP=false
ARG INSTALL_AGENT_CHAT_SYNC=false
ARG INSTALL_USE_AGENTS_PACKAGE=false
ARG INSTALL_HARNESS2=false
ARG ENABLED_AGENT_PACKAGES=""
ARG ENABLED_NPM_AGENT_PACKAGES=""
ARG T3_CODE_VERSION=0.1.17
ARG T3_CODE_SHA256_AMD64=bf4f5fb427ccc44d980f67884252febc8f34f5902ac07734c1cac2b2b33f332e
ARG T3_CODE_SHA256_ARM64=16e3f22dcad0a3263d8c8908961ab085a7ccdfcbc69abd9400f262a7def0f931
ARG RUST_VERSION=1.100.1
ARG CLOUDFLARED_VERSION=2026.10.4
ARG CLOUDFLARED_SHA256_AMD64=ae5e8add7884b0531d66bbca4570d1de491ff6da51e4ebe7eb160cdf241d9e42
ARG CLOUDFLARED_SHA256_ARM64=2b7203b4fb0ba28a0c1e12f8855ce2c25f76d266a8d5edafac5540b6812acff6
ARG HARNESS2_REVISION=6868817518876de8fd170c6a8354daca273b6191
ARG UV_VERSION=0.14.0
ARG UV_SHA256_AMD64=5ef099434875a9c9178db4c6d058b829f9b0619aaf9258ee38dec848acc216b9
ARG UV_SHA256_ARM64=8c02faed8eca1fba99194a9ee56c4795ff78d894bb28559cc2898257d7a88fef

# ------------------------------------------------------------------------------
# Minimal target (< 100 MB total on Ubuntu 24.04).
# Selected automatically by write-compose-features when every optional feature
# is false. Uses Docker Compose `init: true` for PID 1 reaping and runs zero
# apt-get operations so both image size and BuildKit cache stay minimal.
# ------------------------------------------------------------------------------
FROM ubuntu:${UBUNTU_VERSION} AS minimal
WORKDIR /workspaces

ARG DEVELOPER_UID=501
ARG DOCKER_GID=""

RUN userdel --remove ubuntu 2>/dev/null || true \
  && groupadd --system developer \
  && if [ -n "${DOCKER_GID}" ]; then \
       { getent group "${DOCKER_GID}" >/dev/null || groupadd --gid "${DOCKER_GID}" docker; } \
       && useradd --uid "${DEVELOPER_UID}" --gid developer --groups "${DOCKER_GID}" --create-home --shell /bin/bash developer; \
     else \
       useradd --uid "${DEVELOPER_UID}" --gid developer --create-home --shell /bin/bash developer; \
     fi \
  && install -d -m 0700 -o developer -g developer \
       /home/developer/.ssh \
       /home/developer/.vscode-server \
       /home/developer/.cursor-server \
       /home/developer/.antigravity-ide-server \
       /home/developer/.gemini \
       /home/developer/.codex \
       /home/developer/.cursor \
       /home/developer/.config/cursor \
       /home/developer/.grok \
       /home/developer/.copilot \
       /home/developer/.config/antigravity \
       /home/developer/.t3 \
  && touch /home/developer/.ssh/known_hosts \
  && chown -R developer:developer /home/developer

ENV DONT_PROMPT_WSL_INSTALL=1

COPY --chmod=0755 \
  .devcontainer/scripts/dockerfile/ensure-auth \
  .devcontainer/scripts/dockerfile/super-projects-startup \
  /usr/local/bin/

USER developer:developer
CMD ["super-projects-startup"]

# ------------------------------------------------------------------------------
# Shared empty staging directory for disabled optional stages (0 bytes).
# ------------------------------------------------------------------------------
FROM ubuntu:${UBUNTU_VERSION} AS empty-stage
RUN mkdir -p /empty

FROM scratch AS empty-dir
COPY --from=empty-stage /empty /stage

# ------------------------------------------------------------------------------
# Common download base for parallel package and installer stages.
# ------------------------------------------------------------------------------
FROM ubuntu:${UBUNTU_VERSION} AS installer-base
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ENV DEBIAN_FRONTEND=noninteractive
# Build-only curl retry defaults (inherited by all parallel download and native-installer stages;
# never copied into the final runtime image) so transient HTTP/2 resets and timeouts self-heal.
ENV CURL_HOME=/etc/curl-build
RUN printf '%s\n' \
      'force-unsafe-io' \
      'path-exclude=/usr/share/doc/*' \
      'path-exclude=/usr/share/man/*' \
      'path-exclude=/usr/share/info/*' \
      'path-exclude=/usr/share/lintian/*' \
      'path-exclude=/usr/share/groff/*' \
      > /etc/dpkg/dpkg.cfg.d/01-container-optimize \
  && printf '%s\n' \
      'Acquire::Languages "none";' \
      'Acquire::Retries "3";' \
      > /etc/apt/apt.conf.d/99-container-optimize \
  && apt-get update -qq \
  && apt-get install -y --no-install-recommends ca-certificates curl gnupg \
  && rm -rf /var/lib/apt/lists/* \
  && install -m 0755 -d /etc/apt/keyrings /etc/curl-build \
  && printf '%s\n' \
      'retry = 5' \
      'retry-delay = 3' \
      'retry-all-errors' \
      > /etc/curl-build/.curlrc \
  && chmod 0644 /etc/curl-build/.curlrc

# Shared Python and C/C++ build toolchain for npm native addons and Google ADK.
FROM installer-base AS builder-toolchain
RUN apt-get update -qq \
  && apt-get install -y --no-install-recommends python3 python3-venv make gcc g++ \
  && rm -rf /var/lib/apt/lists/*

# ------------------------------------------------------------------------------
# Parallel external package download stages.
# Each stage runs only when its INSTALL_* flag is true; BuildKit downloads all
# enabled packages concurrently.
# ------------------------------------------------------------------------------

# Node.js 24 LTS package
FROM empty-dir AS node-package-false
FROM installer-base AS node-package-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://deb.nodesource.com/gpgkey/nodesource-repo.gpg.key \
      | gpg --dearmor -o /etc/apt/keyrings/nodesource.gpg \
  && echo "deb [signed-by=/etc/apt/keyrings/nodesource.gpg] https://deb.nodesource.com/node_24.x nodistro main" \
      > /etc/apt/sources.list.d/nodesource.list \
  && apt-get update -qq \
  && apt-get download nodejs \
  && mv nodejs_*.deb /stage/nodejs.deb \
  && cp /etc/apt/keyrings/nodesource.gpg /stage/nodesource.gpg \
  && cp /etc/apt/sources.list.d/nodesource.list /stage/nodesource.list \
  && rm -rf /var/lib/apt/lists/*
FROM node-package-${INSTALL_NODEJS} AS node-package

# GitHub CLI (gh) package
FROM empty-dir AS gh-package-false
FROM installer-base AS gh-package-true
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg \
      -o /etc/apt/keyrings/githubcli-archive-keyring.gpg \
  && chmod a+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
  && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
      > /etc/apt/sources.list.d/github-cli.list \
  && apt-get update -qq \
  && apt-get download gh \
  && mv gh_*.deb /stage/gh.deb \
  && cp /etc/apt/keyrings/githubcli-archive-keyring.gpg /stage/githubcli-archive-keyring.gpg \
  && cp /etc/apt/sources.list.d/github-cli.list /stage/github-cli.list \
  && rm -rf /var/lib/apt/lists/*
FROM gh-package-${INSTALL_GITHUB_CLI} AS gh-package

# Docker CLI, Compose plugin, and optional Buildx plugin packages
FROM empty-dir AS docker-package-false
FROM installer-base AS docker-package-true
ARG INSTALL_DOCKER_BUILDX=false
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL --retry 5 --retry-delay 3 --retry-all-errors https://download.docker.com/linux/ubuntu/gpg \
      -o /etc/apt/keyrings/docker.asc \
  && chmod a+r /etc/apt/keyrings/docker.asc \
  && . /etc/os-release \
  && printf "Types: deb\nURIs: https://download.docker.com/linux/ubuntu\nSuites: %s\nComponents: stable\nSigned-By: /etc/apt/keyrings/docker.asc\n" \
      "${VERSION_CODENAME}" > /etc/apt/sources.list.d/docker.sources \
  && apt-get update -qq \
  && if [ "$INSTALL_DOCKER_BUILDX" = "true" ]; then \
       apt-get download docker-ce-cli docker-compose-plugin docker-buildx-plugin; \
     else \
       apt-get download docker-ce-cli docker-compose-plugin; \
     fi \
  && cp /etc/apt/keyrings/docker.asc /stage/docker.asc \
  && cp /etc/apt/sources.list.d/docker.sources /stage/docker.sources \
  && rm -rf /var/lib/apt/lists/*
FROM docker-package-${INSTALL_DOCKER_CLI} AS docker-package

# Azure CLI (az) package
FROM empty-dir AS azure-package-false
FROM installer-base AS azure-package-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://packages.microsoft.com/keys/microsoft.asc \
      | gpg --dearmor -o /etc/apt/keyrings/microsoft.gpg \
  && chmod a+r /etc/apt/keyrings/microsoft.gpg \
  && . /etc/os-release \
  && printf "Types: deb\nURIs: https://packages.microsoft.com/repos/azure-cli/\nSuites: %s\nComponents: main\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/microsoft.gpg\n" \
      "${VERSION_CODENAME}" "$(dpkg --print-architecture)" \
      > /etc/apt/sources.list.d/azure-cli.sources \
  && apt-get update -qq \
  && apt-get download azure-cli \
  && mv azure-cli_*.deb /stage/azure-cli.deb \
  && cp /etc/apt/keyrings/microsoft.gpg /stage/microsoft.gpg \
  && cp /etc/apt/sources.list.d/azure-cli.sources /stage/azure-cli.sources \
  && rm -rf /var/lib/apt/lists/*
FROM azure-package-${INSTALL_AZURE_CLI} AS azure-package

# Google Cloud CLI (gcloud) package
FROM empty-dir AS gcloud-package-false
FROM installer-base AS gcloud-package-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL --retry 5 --retry-delay 3 --retry-all-errors https://packages.cloud.google.com/apt/doc/apt-key.gpg \
      | gpg --dearmor -o /etc/apt/keyrings/cloud.google.gpg \
  && chmod a+r /etc/apt/keyrings/cloud.google.gpg \
  && printf 'deb [signed-by=/etc/apt/keyrings/cloud.google.gpg] https://packages.cloud.google.com/apt cloud-sdk main\n' \
      > /etc/apt/sources.list.d/google-cloud-sdk.list \
  && apt-get update -qq \
  && apt-get download google-cloud-cli \
  && mv google-cloud-cli_*.deb /stage/google-cloud-cli.deb \
  && cp /etc/apt/keyrings/cloud.google.gpg /stage/cloud.google.gpg \
  && cp /etc/apt/sources.list.d/google-cloud-sdk.list /stage/google-cloud-sdk.list \
  && rm -rf /var/lib/apt/lists/*
FROM gcloud-package-${INSTALL_GOOGLE_CLOUD_CLI} AS gcloud-package

# Google Chrome package
FROM empty-dir AS chrome-package-false
FROM installer-base AS chrome-package-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ARG TARGETARCH
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://dl.google.com/linux/linux_signing_key.pub \
      | gpg --dearmor -o /etc/apt/keyrings/google-chrome.gpg \
  && chmod a+r /etc/apt/keyrings/google-chrome.gpg \
  && echo "deb [arch=${TARGETARCH} signed-by=/etc/apt/keyrings/google-chrome.gpg] https://dl.google.com/linux/chrome/deb/ stable main" \
      > /etc/apt/sources.list.d/google-chrome.list \
  && apt-get update -qq \
  && apt-get download google-chrome-stable \
  && mv google-chrome-stable_*.deb /stage/google-chrome-stable.deb \
  && cp /etc/apt/keyrings/google-chrome.gpg /stage/google-chrome.gpg \
  && cp /etc/apt/sources.list.d/google-chrome.list /stage/google-chrome.list \
  && rm -rf /var/lib/apt/lists/*
FROM chrome-package-${INSTALL_CHROME} AS chrome-package

# mise version manager package
FROM empty-dir AS mise-package-false
FROM installer-base AS mise-package-true
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://mise.jdx.dev/gpg-key.pub \
      -o /etc/apt/keyrings/mise-archive-keyring.asc \
  && printf "deb [signed-by=/etc/apt/keyrings/mise-archive-keyring.asc] https://mise.jdx.dev/deb stable main\n" \
      > /etc/apt/sources.list.d/mise.list \
  && apt-get update -qq \
  && apt-get download mise \
  && mv mise_*.deb /stage/mise.deb \
  && cp /etc/apt/keyrings/mise-archive-keyring.asc /stage/mise-archive-keyring.asc \
  && cp /etc/apt/sources.list.d/mise.list /stage/mise.list \
  && rm -rf /var/lib/apt/lists/*
FROM mise-package-${INSTALL_MISE} AS mise-package

# Cursor desktop package
FROM empty-dir AS cursor-desktop-download-false
FROM installer-base AS cursor-desktop-download-true
ARG TARGETARCH
ARG CURSOR_DESKTOP_VERSION=3.29
WORKDIR /stage
RUN case "$TARGETARCH" in \
      amd64) cursor_download_architecture=x64 ;; \
      arm64) cursor_download_architecture=arm64 ;; \
      *) echo "Unsupported target architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac \
  && curl -fsSL "https://api2.cursor.sh/updates/download/golden/linux-${cursor_download_architecture}-deb/cursor/${CURSOR_DESKTOP_VERSION}" \
      -o /stage/cursor.deb
FROM cursor-desktop-download-${INSTALL_CURSOR} AS cursor-desktop-download

# VS Code desktop package
FROM empty-dir AS vscode-package-false
FROM installer-base AS vscode-package-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ARG TARGETARCH
ARG VSCODE_VERSION
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://packages.microsoft.com/keys/microsoft.asc \
      | gpg --dearmor -o /etc/apt/keyrings/microsoft.gpg \
  && chmod a+r /etc/apt/keyrings/microsoft.gpg \
  && printf 'Types: deb\nURIs: https://packages.microsoft.com/repos/code\nSuites: stable\nComponents: main\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/microsoft.gpg\n' "$TARGETARCH" \
      > /etc/apt/sources.list.d/vscode.sources \
  && apt-get update -qq \
  && apt-get download "code${VSCODE_VERSION:+=$VSCODE_VERSION}" \
  && mv code_*.deb /stage/code.deb \
  && cp /etc/apt/keyrings/microsoft.gpg /stage/microsoft.gpg \
  && cp /etc/apt/sources.list.d/vscode.sources /stage/vscode.sources \
  && rm -rf /var/lib/apt/lists/*
FROM vscode-package-${INSTALL_VSCODE} AS vscode-package

# ChatGPT desktop package
FROM empty-dir AS chatgpt-desktop-download-false
FROM installer-base AS chatgpt-desktop-download-true
ARG TARGETARCH
WORKDIR /stage
RUN curl -fsSL "https://persistent.oaistatic.com/codex-app-prod/linux/deb/latest/chatgpt_${TARGETARCH}.deb" \
      -o /stage/chatgpt.deb
FROM chatgpt-desktop-download-${INSTALL_CHATGPT} AS chatgpt-desktop-download

# Claude Desktop package
FROM empty-dir AS claude-desktop-package-false
FROM installer-base AS claude-desktop-package-true
WORKDIR /stage
RUN rm -f /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources \
  && curl -fsSL https://downloads.claude.ai/claude-desktop/key.asc \
      -o /usr/share/keyrings/claude-desktop-archive-keyring.asc \
  && echo "deb [signed-by=/usr/share/keyrings/claude-desktop-archive-keyring.asc] https://downloads.claude.ai/claude-desktop/apt/stable stable main" \
      > /etc/apt/sources.list.d/claude-desktop.list \
  && apt-get update -qq \
  && apt-get download claude-desktop \
  && mv claude-desktop_*.deb /stage/claude-desktop.deb \
  && cp /usr/share/keyrings/claude-desktop-archive-keyring.asc /stage/claude-desktop-archive-keyring.asc \
  && cp /etc/apt/sources.list.d/claude-desktop.list /stage/claude-desktop.list \
  && rm -rf /var/lib/apt/lists/*
FROM claude-desktop-package-${INSTALL_CLAUDE_DESKTOP} AS claude-desktop-package

# Antigravity IDE tarball
FROM empty-dir AS antigravity-ide-download-false
FROM installer-base AS antigravity-ide-download-true
ARG TARGETARCH
ARG ANTIGRAVITY_IDE_VERSION=2.10.0-5643617398816768
WORKDIR /stage
RUN case "$TARGETARCH" in \
      amd64) antigravity_download_architecture=x64 ;; \
      arm64) antigravity_download_architecture=arm ;; \
      *) echo "Unsupported target architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac \
  && curl -fsSL "https://edgedl.me.gvt1.com/edgedl/release2/j0qc3/antigravity/stable/${ANTIGRAVITY_IDE_VERSION}/linux-${antigravity_download_architecture}/Antigravity%20IDE.tar.gz" \
      -o /stage/antigravity-ide.tar.gz
FROM antigravity-ide-download-${INSTALL_ANTIGRAVITY} AS antigravity-ide-download

# ------------------------------------------------------------------------------
# Optional CLI and runtime builder stages (skipped completely when disabled).
# ------------------------------------------------------------------------------

# Node runtime with C/C++ compilers (for AI CLIs that may build native modules).
FROM builder-toolchain AS node-native-builder
RUN --mount=from=node-package,source=/stage,target=/tmp/node-package \
    apt-get update -qq \
  && apt-get install -y --no-install-recommends /tmp/node-package/nodejs.deb \
  && rm -rf /var/lib/apt/lists/*

FROM empty-dir AS gemini-cli-false
FROM node-native-builder AS gemini-cli-true
RUN npm install --global --prefix /stage @google/gemini-cli \
  && npm cache clean --force
FROM gemini-cli-${INSTALL_GEMINI_CLI} AS gemini-cli

FROM empty-dir AS codex-cli-false
FROM node-native-builder AS codex-cli-true
RUN npm install --global --prefix /stage @openai/codex \
  && npm cache clean --force
FROM codex-cli-${INSTALL_CODEX_CLI} AS codex-cli

# Native installers expect /home/developer; ownership is applied on final COPY.
FROM installer-base AS native-installer-base
RUN userdel --remove ubuntu 2>/dev/null || true \
  && useradd --uid 1000 --create-home --shell /bin/bash developer
USER developer

FROM empty-dir AS grok-build-cli-false
FROM native-installer-base AS grok-build-cli-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
RUN curl -fsSL https://x.ai/cli/unified/install.sh | GROK_HOME=/home/developer/.local/share/grok-build-cli bash \
  && rm -rf /home/developer/.local/share/grok-build-cli/runtime \
            /home/developer/.local/share/grok-build-cli/docs \
            /home/developer/.local/share/grok-build-cli/logs \
  && mkdir -p /home/developer/stage \
  && mv /home/developer/.local/* /home/developer/stage/
FROM scratch AS grok-build-cli-stage-true
COPY --from=grok-build-cli-true /home/developer/stage /stage
FROM empty-dir AS grok-build-cli-stage-false
FROM grok-build-cli-stage-${INSTALL_GROK_BUILD_CLI} AS grok-build-cli

FROM empty-dir AS claude-cli-false
FROM native-installer-base AS claude-cli-true
RUN curl -fsSL https://claude.ai/install.sh -o /tmp/install-claude.sh \
  && bash /tmp/install-claude.sh stable \
  && rm -f /tmp/install-claude.sh \
  && mkdir -p /home/developer/stage \
  && mv /home/developer/.local/* /home/developer/stage/
FROM scratch AS claude-cli-stage-true
COPY --from=claude-cli-true /home/developer/stage /stage
FROM empty-dir AS claude-cli-stage-false
FROM claude-cli-stage-${INSTALL_CLAUDE_CLI} AS claude-cli

FROM empty-dir AS antigravity-cli-false
FROM native-installer-base AS antigravity-cli-true
RUN curl -fsSL https://antigravity.google/cli/install.sh -o /tmp/install-antigravity-cli.sh \
  && bash /tmp/install-antigravity-cli.sh \
  && rm -f /tmp/install-antigravity-cli.sh \
  && mkdir -p /home/developer/stage \
  && mv /home/developer/.local/* /home/developer/stage/
FROM scratch AS antigravity-cli-stage-true
COPY --from=antigravity-cli-true /home/developer/stage /stage
FROM empty-dir AS antigravity-cli-stage-false
FROM antigravity-cli-stage-${INSTALL_ANTIGRAVITY_CLI} AS antigravity-cli

# Google ADK Python venv for `lllm` (only built when INSTALL_LOCAL_LLM=true).
FROM empty-dir AS google-adk-false
FROM builder-toolchain AS google-adk-true
RUN python3 -m venv /opt/google-adk \
  && /opt/google-adk/bin/pip install --no-cache-dir --upgrade pip \
  && /opt/google-adk/bin/pip install --no-cache-dir "litellm>=1.84" "google-adk[mcp]" \
  && mkdir -p /stage/opt /stage/usr/local/bin \
  && mv /opt/google-adk /stage/opt/google-adk \
  && ln -sf /opt/google-adk/bin/adk /stage/usr/local/bin/adk
FROM google-adk-${INSTALL_LOCAL_LLM} AS google-adk

# Ollama client binary only (only pulls ollama/ollama when INSTALL_LOCAL_LLM=true).
FROM empty-dir AS ollama-bin-false
FROM ollama/ollama:0.40.8 AS ollama-raw
FROM empty-dir AS ollama-bin-true
COPY --from=ollama-raw /usr/bin/ollama /stage/usr/local/bin/ollama
FROM ollama-bin-${INSTALL_LOCAL_LLM} AS ollama-bin

# T3 Code CLI / server tarball (pinned SHA-256 verified).
FROM empty-dir AS t3-code-download-false
FROM installer-base AS t3-code-download-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ARG TARGETARCH
ARG T3_CODE_VERSION
ARG T3_CODE_SHA256_AMD64
ARG T3_CODE_SHA256_ARM64
WORKDIR /tmp/t3-download
RUN case "$TARGETARCH" in \
      amd64) t3_arch=x64; expected="${T3_CODE_SHA256_AMD64}" ;; \
      arm64) t3_arch=arm64; expected="${T3_CODE_SHA256_ARM64}" ;; \
      *) echo "Unsupported target architecture for T3 Code: $TARGETARCH" >&2; exit 1 ;; \
    esac \
  && archive="t3-${T3_CODE_VERSION}-linux-${t3_arch}.tar.gz" \
  && base_url="https://github.com/pingdotgg/t3code/releases/download/v${T3_CODE_VERSION}" \
  && curl -fsSL --retry 3 --retry-delay 2 "${base_url}/${archive}" -o "${archive}" \
  && test -n "$expected" \
  && actual="$(sha256sum "${archive}" | cut -d' ' -f1)" \
  && test "$actual" = "$expected" \
  && target_dir="/stage/opt/t3-code/runtime/versions/${T3_CODE_VERSION}" \
  && install -d -m 0755 "$target_dir" /stage/usr/local/bin \
  && tar -xzf "${archive}" -C "$target_dir" --strip-components=1 \
  && "${target_dir}/t3" --version >/dev/null \
  && printf '%s\n' "${T3_CODE_VERSION}" > "${target_dir}/.install-complete" \
  && printf '#!/bin/sh\nexec '\''/opt/t3-code/runtime/versions/%s/t3'\'' "$@"\n' "${T3_CODE_VERSION}" > /stage/usr/local/bin/t3 \
  && chmod 0755 /stage/usr/local/bin/t3 \
  && rm -rf /tmp/t3-download
FROM t3-code-download-${INSTALL_T3_CODE} AS t3-code-download

# Compiled Rust agent-chat-sync executable (bundled SQLite; independent of T3 Code and coding tools; zero Python runtime dependency).
# Built from .devcontainer/tools/agent-chat-sync/ (which also ships a standalone executable-only Dockerfile) and installed into `devcontainer`.
# Unreachable when INSTALL_AGENT_CHAT_SYNC=false so minimal builds stay < 100 MB without pulling Rust.
FROM empty-dir AS agent-chat-sync-build-false
FROM rust:${RUST_VERSION}-slim-bookworm AS agent-chat-sync-build-true
ARG TARGETARCH
WORKDIR /build/agent-chat-sync
COPY .devcontainer/tools/agent-chat-sync/Cargo.toml .devcontainer/tools/agent-chat-sync/Cargo.lock ./
COPY .devcontainer/tools/agent-chat-sync/src ./src
RUN --mount=type=cache,id=super-projects-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=super-projects-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=super-projects-agent-chat-sync-target-${TARGETARCH},target=/build/agent-chat-sync/target,sharing=locked \
    cargo build --release --locked \
  && install -d -m 0755 /stage/usr/local/bin \
  && install -m 0755 /build/agent-chat-sync/target/release/agent-chat-sync /stage/usr/local/bin/agent-chat-sync \
  && /stage/usr/local/bin/agent-chat-sync --help >/dev/null
FROM agent-chat-sync-build-${INSTALL_AGENT_CHAT_SYNC} AS agent-chat-sync-build

# Compiled Rust agent-config-sync executable (user-global package installer + workspace config inspect/sync/localize/promote CLI).
# Built from .devcontainer/tools/agent-config-sync/ with zero Python runtime dependency.
# Unreachable when INSTALL_USE_AGENTS_PACKAGE=false so minimal builds stay < 100 MB without pulling Rust.
FROM empty-dir AS agent-config-sync-build-false
FROM rust:${RUST_VERSION}-slim-bookworm AS agent-config-sync-build-true
ARG TARGETARCH
WORKDIR /build/agent-config-sync
COPY .devcontainer/tools/agent-config-sync/Cargo.toml .devcontainer/tools/agent-config-sync/Cargo.lock ./
COPY .devcontainer/tools/agent-config-sync/src ./src
RUN --mount=type=cache,id=super-projects-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=super-projects-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=super-projects-agent-config-sync-target-${TARGETARCH},target=/build/agent-config-sync/target,sharing=locked \
    cargo build --release --locked \
  && install -d -m 0755 /stage/usr/local/bin \
  && install -m 0755 /build/agent-config-sync/target/release/agent-config-sync /stage/usr/local/bin/agent-config-sync \
  && /stage/usr/local/bin/agent-config-sync --help >/dev/null
FROM agent-config-sync-build-${INSTALL_USE_AGENTS_PACKAGE} AS agent-config-sync-build

# T3 Code Linux desktop .deb package (SHA-512 verified against electron-builder metadata).
FROM empty-dir AS t3-code-desktop-download-false
FROM installer-base AS t3-code-desktop-download-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ARG TARGETARCH
ARG T3_CODE_VERSION
WORKDIR /tmp/t3-desktop-download
RUN case "$TARGETARCH" in \
      amd64) meta_file=latest-linux.yml ;; \
      arm64) meta_file=latest-linux-arm64.yml ;; \
      *) echo "Unsupported target architecture for T3 Code Desktop: $TARGETARCH" >&2; exit 1 ;; \
    esac \
  && archive="T3-Code-${T3_CODE_VERSION}-${TARGETARCH}.deb" \
  && base_url="https://github.com/pingdotgg/t3code/releases/download/v${T3_CODE_VERSION}" \
  && curl -fsSL --retry 3 --retry-delay 2 "${base_url}/${meta_file}" -o "${meta_file}" \
  && curl -fsSL --retry 3 --retry-delay 2 "${base_url}/${archive}" -o "${archive}" \
  && expected="$(awk -v target="${archive}" '$1 == "-" && $2 == "url:" && $3 == target { found=1; next } found && $1 == "sha512:" { print $2; exit }' "${meta_file}")" \
  && test -n "$expected" \
  && actual="$(openssl dgst -sha512 -binary "${archive}" | base64 -w0)" \
  && test "$actual" = "$expected" \
  && install -d -m 0755 /stage \
  && mv "${archive}" /stage/t3-code.deb \
  && rm -rf /tmp/t3-desktop-download
FROM t3-code-desktop-download-${INSTALL_T3_CODE_DESKTOP} AS t3-code-desktop-download

# Cloudflare Tunnel client (cloudflared, SHA-256 verified; dependency for T3 Connect).
FROM empty-dir AS cloudflared-download-false
FROM installer-base AS cloudflared-download-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ARG TARGETARCH
ARG CLOUDFLARED_VERSION
ARG CLOUDFLARED_SHA256_AMD64
ARG CLOUDFLARED_SHA256_ARM64
WORKDIR /tmp/cloudflared-download
RUN case "$TARGETARCH" in \
      amd64) expected="${CLOUDFLARED_SHA256_AMD64}" ;; \
      arm64) expected="${CLOUDFLARED_SHA256_ARM64}" ;; \
      *) echo "Unsupported target architecture for cloudflared: $TARGETARCH" >&2; exit 1 ;; \
    esac \
  && binary="cloudflared-linux-${TARGETARCH}" \
  && curl -fsSL --retry 3 --retry-delay 2 \
       "https://github.com/cloudflare/cloudflared/releases/download/${CLOUDFLARED_VERSION}/${binary}" \
       -o "${binary}" \
  && actual="$(sha256sum "${binary}" | cut -d' ' -f1)" \
  && test "$actual" = "$expected" \
  && install -d -m 0755 /stage/usr/local/bin \
  && install -m 0755 "${binary}" /stage/usr/local/bin/cloudflared \
  && /stage/usr/local/bin/cloudflared --version >/dev/null \
  && rm -rf /tmp/cloudflared-download
FROM cloudflared-download-${INSTALL_CLOUDFLARED} AS cloudflared-download

# Harness² CLI (Python 3.12 + uv venv, pinned commit SHA and uv SHA-256).
FROM scratch AS harness2-false
COPY --from=empty-stage /empty /stage/opt
COPY --from=empty-stage /empty /stage/usr
FROM builder-toolchain AS harness2-true
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
ARG TARGETARCH
ARG HARNESS2_REVISION
ARG UV_VERSION
ARG UV_SHA256_AMD64
ARG UV_SHA256_ARM64
RUN case "$TARGETARCH" in \
      amd64) uv_arch=x86_64-unknown-linux-gnu; uv_expected="${UV_SHA256_AMD64}" ;; \
      arm64) uv_arch=aarch64-unknown-linux-gnu; uv_expected="${UV_SHA256_ARM64}" ;; \
      *) echo "Unsupported target architecture for uv: $TARGETARCH" >&2; exit 1 ;; \
    esac \
  && curl -fsSL --retry 3 --retry-delay 2 \
       "https://github.com/astral-sh/uv/releases/download/${UV_VERSION}/uv-${uv_arch}.tar.gz" \
       -o /tmp/uv.tar.gz \
  && test "$(sha256sum /tmp/uv.tar.gz | cut -d' ' -f1)" = "$uv_expected" \
  && mkdir -p /tmp/uv-extract \
  && tar -xzf /tmp/uv.tar.gz -C /tmp/uv-extract --strip-components=1 \
  && install -m 0755 /tmp/uv-extract/uv /usr/local/bin/uv \
  && install -m 0755 /tmp/uv-extract/uvx /usr/local/bin/uvx \
  && rm -rf /tmp/uv.tar.gz /tmp/uv-extract \
  && mkdir -p /opt/harness2/src \
  && curl -fsSL --retry 3 --retry-delay 2 \
       "https://github.com/google-research/harness2/archive/${HARNESS2_REVISION}.tar.gz" \
       -o /tmp/harness2.tar.gz \
  && tar -xzf /tmp/harness2.tar.gz -C /opt/harness2/src --strip-components=1 \
  && rm -f /tmp/harness2.tar.gz \
  && uv venv --python python3 /opt/harness2/venv \
  && uv pip install --no-cache --python /opt/harness2/venv/bin/python -e "/opt/harness2/src[render,bridge]" \
  && install -d -m 0755 /opt/harness2/src/runs \
  && install -d -m 0755 /stage/opt /stage/usr/local/bin \
  && mv /opt/harness2 /stage/opt/harness2 \
  && cp -a /usr/local/bin/uv /usr/local/bin/uvx /stage/usr/local/bin/ \
  && for bin in harness2 harness2-judge harness2-report harness2-setup harness2-check harness2-demo harness2-bridge; do \
       ln -sf "/opt/harness2/venv/bin/${bin}" "/stage/usr/local/bin/${bin}"; \
     done
FROM harness2-${INSTALL_HARNESS2} AS harness2

# Pinned external agent packages (fetched generically from package.yaml manifests).
FROM installer-base AS agent-packages
ARG ENABLED_AGENT_PACKAGES=""
COPY .devcontainer/config/agents/packages/ /src/packages/
COPY --chmod=0755 .devcontainer/config/agents/automated_configuration_processes/fetch-agent-packages /usr/local/bin/fetch-agent-packages
RUN --mount=type=cache,id=super-projects-agent-packages-cache,target=/tmp/agent-pkg-cache,sharing=locked \
    ENABLED_AGENT_PACKAGES="${ENABLED_AGENT_PACKAGES}" \
    PACKAGES_DIR=/src/packages \
    STAGE_DIR=/stage \
    CACHE_DIR=/tmp/agent-pkg-cache \
    /usr/local/bin/fetch-agent-packages

# Short-lived environment initialization container running feature-gated setup tasks.
# Reuses ubuntu:${UBUNTU_VERSION} (already pulled for runtime) with zero apt-get runs
# and zero Python dependency — runs the compiled Rust `agent-config-sync` binary.
FROM ubuntu:${UBUNTU_VERSION} AS devcontainer-init
ARG DEVELOPER_UID=501
RUN userdel --remove ubuntu 2>/dev/null || true \
  && groupadd --system developer \
  && useradd --uid "${DEVELOPER_UID}" --gid developer --create-home --shell /bin/sh developer \
  && install -d -m 0700 -o developer -g developer \
       /home/developer/.gemini \
       /home/developer/.claude \
       /home/developer/.codex \
       /home/developer/.cursor \
       /home/developer/.grok \
       /home/developer/.copilot \
       /home/developer/.config/Code/User \
       /home/developer/.vscode-server/data/User \
       /home/developer/.t3 \
       /home/developer/.local/share/agent-config-sync \
  && chown -R developer:developer /home/developer
ENV CLAUDE_CONFIG_DIR=/home/developer/.claude
COPY --from=agent-packages /stage/ /
COPY --from=agent-config-sync-build /stage/ /
COPY --chmod=0755 \
  .devcontainer/scripts/dockerfile/super-projects-init \
  /usr/local/bin/
USER developer:developer
WORKDIR /workspaces
CMD ["super-projects-init"]

# ------------------------------------------------------------------------------
# Modular Ubuntu 24.04 runtime image.
# Every feature is its own independent conditional layer; shared BuildKit
# apt-lists cache avoids repeating `apt-get update` across layers.
# ------------------------------------------------------------------------------
FROM ubuntu:${UBUNTU_VERSION} AS runtime
ARG UBUNTU_VERSION
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
WORKDIR /workspaces

ENV DEBIAN_FRONTEND=noninteractive

RUN printf '%s\n' \
      'force-unsafe-io' \
      'path-exclude=/usr/share/doc/*' \
      'path-exclude=/usr/share/man/*' \
      'path-exclude=/usr/share/info/*' \
      'path-exclude=/usr/share/lintian/*' \
      'path-exclude=/usr/share/groff/*' \
      > /etc/dpkg/dpkg.cfg.d/01-container-optimize \
  && printf '%s\n' \
      'Acquire::Languages "none";' \
      'Acquire::Retries "3";' \
      > /etc/apt/apt.conf.d/99-container-optimize \
  && install -m 0755 -d /etc/apt/keyrings

# Core Ubuntu packages — each optional feature flag controls its own package set.
ARG INSTALL_CURL=false
ARG INSTALL_OPENSSH_CLIENT=false
ARG INSTALL_GIT=false
ARG INSTALL_CORE_CLI_TOOLS=false
ARG INSTALL_VIM=false
ARG INSTALL_POPPLER_UTILS=false
ARG INSTALL_PYTHON=false

RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    set --; \
    if [ "$INSTALL_CURL" = "true" ]; then set -- "$@" ca-certificates curl gnupg; fi; \
    if [ "$INSTALL_OPENSSH_CLIENT" = "true" ]; then set -- "$@" openssh-client; fi; \
    if [ "$INSTALL_GIT" = "true" ]; then set -- "$@" git; fi; \
    if [ "$INSTALL_CORE_CLI_TOOLS" = "true" ]; then set -- "$@" procps ripgrep socat tzdata locales; fi; \
    if [ "$INSTALL_VIM" = "true" ]; then set -- "$@" vim; fi; \
    if [ "$INSTALL_POPPLER_UTILS" = "true" ]; then set -- "$@" poppler-utils; fi; \
    if [ "$INSTALL_PYTHON" = "true" ]; then set -- "$@" python3 python3-venv; fi; \
    if [ "$#" -gt 0 ]; then \
      apt-get update -qq \
      && apt-get install -y --no-install-recommends "$@"; \
    fi \
  && if [ "$INSTALL_OPENSSH_CLIENT" = "true" ]; then \
       mkdir -p /etc/ssh/ssh_config.d \
       && printf '%s\n' 'Host *' '  IdentityAgent /ssh-agent.sock' \
            > /etc/ssh/ssh_config.d/99-shared-agent.conf \
       && chmod 644 /etc/ssh/ssh_config.d/99-shared-agent.conf; \
     fi \
  && if [ "$INSTALL_CORE_CLI_TOOLS" = "true" ]; then \
       locale-gen en_US.UTF-8; \
     fi

ENV LANG=C.UTF-8 \
    LC_ALL=C.UTF-8

# Native compiler toolchain and source-build libraries (separate layer for cache reuse).
ARG INSTALL_BUILD_TOOLCHAIN=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    if [ "$INSTALL_BUILD_TOOLCHAIN" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends \
        make gcc g++ \
        zlib1g-dev libssl-dev libyaml-dev libffi-dev libreadline-dev \
        libgmp-dev libncurses5-dev libjemalloc-dev liblzma-dev libbz2-dev \
        libsqlite3-dev patch autoconf; \
    fi

# Media processing and virtual-desktop capture (ffmpeg, separate layer for cache reuse).
ARG INSTALL_FFMPEG=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    if [ "$INSTALL_FFMPEG" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends ffmpeg; \
    fi

# GitHub CLI (gh)
ARG INSTALL_GITHUB_CLI=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=gh-package,source=/stage,target=/tmp/gh-package \
    if [ "$INSTALL_GITHUB_CLI" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/gh-package/gh.deb \
      && cp /tmp/gh-package/githubcli-archive-keyring.gpg /etc/apt/keyrings/githubcli-archive-keyring.gpg \
      && cp /tmp/gh-package/github-cli.list /etc/apt/sources.list.d/github-cli.list; \
    fi

# Docker CLI + Compose + optional Buildx
ARG INSTALL_DOCKER_CLI=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=docker-package,source=/stage,target=/tmp/docker-package \
    if [ "$INSTALL_DOCKER_CLI" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/docker-package/*.deb \
      && cp /tmp/docker-package/docker.asc /etc/apt/keyrings/docker.asc \
      && cp /tmp/docker-package/docker.sources /etc/apt/sources.list.d/docker.sources; \
    fi

# Azure CLI (az)
ARG INSTALL_AZURE_CLI=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=azure-package,source=/stage,target=/tmp/azure-package \
    if [ "$INSTALL_AZURE_CLI" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/azure-package/azure-cli.deb \
      && cp /tmp/azure-package/microsoft.gpg /etc/apt/keyrings/microsoft.gpg \
      && cp /tmp/azure-package/azure-cli.sources /etc/apt/sources.list.d/azure-cli.sources; \
    fi

# Desktop GUI (XFCE4 + Xvfb + x11vnc + noVNC + software OpenGL)
ARG INSTALL_DESKTOP_GUI=false
ENV DISPLAY=:99 \
    VNC_PORT=5900 \
    NOVNC_PORT=6080 \
    NOVNC_RESOLUTION=1920x1080 \
    CHROME_REMOTE_DEBUGGING_PORT=9223 \
    LIBGL_ALWAYS_SOFTWARE=1

RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    if [ "$INSTALL_DESKTOP_GUI" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends \
        xfce4 \
        xfce4-terminal \
        dbus-x11 \
        libegl1 \
        libgl1 \
        libgl1-mesa-dri \
        librsvg2-common \
        novnc \
        websockify \
        x11-xserver-utils \
        x11vnc \
        xterm \
        xvfb; \
    fi

# Google Chrome + fonts
ARG INSTALL_CHROME=false
ARG INSTALL_FONTS_NOTO_CJK=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=chrome-package,source=/stage,target=/tmp/chrome-package \
    if [ "$INSTALL_CHROME" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && { \
        set -- /tmp/chrome-package/google-chrome-stable.deb fonts-liberation; \
        if [ "$INSTALL_FONTS_NOTO_CJK" = "true" ]; then set -- "$@" fonts-noto-cjk; fi; \
        apt-get install -y --no-install-recommends "$@" \
        && cp /tmp/chrome-package/google-chrome.gpg /etc/apt/keyrings/google-chrome.gpg \
        && cp /tmp/chrome-package/google-chrome.list /etc/apt/sources.list.d/google-chrome.list \
        && head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n' > /etc/machine-id; \
      }; \
    elif [ "$INSTALL_FONTS_NOTO_CJK" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends fonts-noto-cjk; \
    fi

# mise version manager
ARG INSTALL_MISE=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=mise-package,source=/stage,target=/tmp/mise-package \
    if [ "$INSTALL_MISE" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/mise-package/mise.deb \
      && cp /tmp/mise-package/mise-archive-keyring.asc /etc/apt/keyrings/mise-archive-keyring.asc \
      && cp /tmp/mise-package/mise.list /etc/apt/sources.list.d/mise.list; \
    fi

# Optional Linux desktop applications (each in its own layer for cache reuse).
ARG INSTALL_CURSOR=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=cursor-desktop-download,source=/stage,target=/tmp/cursor-download \
    if [ "$INSTALL_CURSOR" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/cursor-download/cursor.deb; \
    fi

ARG INSTALL_CHATGPT=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=chatgpt-desktop-download,source=/stage,target=/tmp/chatgpt-download \
    if [ "$INSTALL_CHATGPT" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/chatgpt-download/chatgpt.deb; \
    fi

ARG INSTALL_CLAUDE_DESKTOP=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=claude-desktop-package,source=/stage,target=/tmp/claude-desktop \
    if [ "$INSTALL_CLAUDE_DESKTOP" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/claude-desktop/claude-desktop.deb \
      && install -m 0755 -d /usr/share/keyrings \
      && cp /tmp/claude-desktop/claude-desktop-archive-keyring.asc /usr/share/keyrings/claude-desktop-archive-keyring.asc \
      && cp /tmp/claude-desktop/claude-desktop.list /etc/apt/sources.list.d/claude-desktop.list; \
    fi

ARG INSTALL_VSCODE=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=vscode-package,source=/stage,target=/tmp/vscode-package \
    if [ "$INSTALL_VSCODE" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/vscode-package/code.deb \
      && cp /tmp/vscode-package/microsoft.gpg /etc/apt/keyrings/microsoft.gpg \
      && cp /tmp/vscode-package/vscode.sources /etc/apt/sources.list.d/vscode.sources; \
    fi

ARG INSTALL_ANTIGRAVITY=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=antigravity-ide-download,source=/stage,target=/tmp/antigravity-download \
    if [ "$INSTALL_ANTIGRAVITY" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends libnss3 libasound2t64 \
      && mkdir -p /opt/antigravity-ide \
      && tar --extract --gzip --no-same-owner --file /tmp/antigravity-download/antigravity-ide.tar.gz \
           --directory /opt/antigravity-ide --strip-components=1 \
      && chmod -R u-s,g-s /opt/antigravity-ide \
      && chown root:root /opt/antigravity-ide/chrome-sandbox \
      && chmod 4755 /opt/antigravity-ide/chrome-sandbox \
      && install -d /usr/share/icons/hicolor/512x512/apps /usr/share/applications \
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
      && { ! command -v update-desktop-database >/dev/null 2>&1 || update-desktop-database /usr/share/applications; } \
      && printf '%s\n' \
           '#!/bin/sh' \
           'export DONT_PROMPT_WSL_INSTALL=1' \
           'exec /opt/antigravity-ide/bin/antigravity-ide "$@"' \
         > /usr/local/bin/antigravity-ide \
      && chmod 755 /usr/local/bin/antigravity-ide; \
    fi

# Node.js 24 LTS (installed after desktop apps so Node updates do not bust desktop cache).
ARG INSTALL_NODEJS=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=node-package,source=/stage,target=/tmp/node-package \
    if [ "$INSTALL_NODEJS" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/node-package/nodejs.deb \
      && cp /tmp/node-package/nodesource.gpg /etc/apt/keyrings/nodesource.gpg \
      && cp /tmp/node-package/nodesource.list /etc/apt/sources.list.d/nodesource.list; \
    fi

# T3 Code desktop application (optional Linux GUI app).
ARG INSTALL_T3_CODE_DESKTOP=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=t3-code-desktop-download,source=/stage,target=/tmp/t3-code-desktop \
    if [ "$INSTALL_T3_CODE_DESKTOP" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends /tmp/t3-code-desktop/t3-code.deb; \
    fi

# Dev Containers CLI (pure JS; installed directly on the runtime Node.js without a duplicate builder stage).
ARG INSTALL_DEVCONTAINERS_CLI=false
RUN if [ "$INSTALL_DEVCONTAINERS_CLI" = "true" ]; then \
      npm install --global --prefix /usr @devcontainers/cli \
      && npm cache clean --force; \
    fi

# Pinned npm CLIs declared by enabled agent packages (for example modern-web-guidance@1.0.5).
ARG ENABLED_NPM_AGENT_PACKAGES=""
RUN if [ -n "$ENABLED_NPM_AGENT_PACKAGES" ]; then \
      for pkg_spec in $ENABLED_NPM_AGENT_PACKAGES; do \
        case "$pkg_spec" in \
          -* | *[!A-Za-z0-9@._/:+-]*) echo "Invalid npm package spec: $pkg_spec" >&2; exit 1 ;; \
        esac; \
      done \
      && npm install --global --prefix /usr $ENABLED_NPM_AGENT_PACKAGES \
      && npm cache clean --force; \
    fi

# Google Cloud CLI (gcloud), placed late so toggling it keeps desktop and Node layers cached.
# Skip postinst's multi-process .pyc recompilation (Google's postinst supports
# CLOUDSDK_SKIP_PY_COMPILATION=1 to avoid BrokenProcessPool OOM crashes on constrained VMs).
ARG INSTALL_GOOGLE_CLOUD_CLI=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    --mount=from=gcloud-package,source=/stage,target=/tmp/gcloud-package \
    if [ "$INSTALL_GOOGLE_CLOUD_CLI" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && CLOUDSDK_SKIP_PY_COMPILATION=1 apt-get install -y --no-install-recommends /tmp/gcloud-package/google-cloud-cli.deb \
      && cp /tmp/gcloud-package/cloud.google.gpg /etc/apt/keyrings/cloud.google.gpg \
      && cp /tmp/gcloud-package/google-cloud-sdk.list /etc/apt/sources.list.d/google-cloud-sdk.list; \
    fi

# Harness² benchmark system tools (official docs/SETUP.md: unzip and pandoc for LAB).
ARG INSTALL_HARNESS2=false
RUN --mount=type=cache,id=super-projects-apt-lists-ubuntu-${UBUNTU_VERSION},target=/var/lib/apt/lists,sharing=locked \
    if [ "$INSTALL_HARNESS2" = "true" ]; then \
      { [ -n "$(find /var/lib/apt/lists -maxdepth 1 -type f -mmin -60 -print -quit 2>/dev/null)" ] || apt-get update -qq; } \
      && apt-get install -y --no-install-recommends unzip pandoc; \
    fi

# ------------------------------------------------------------------------------
# Final user-assembly stage.
# Host UID/GID changes rebuild only this fast final section while all package
# and installer layers above remain cached.
# ------------------------------------------------------------------------------
FROM runtime AS devcontainer
SHELL ["/bin/bash", "-o", "pipefail", "-c"]

ARG DEVELOPER_UID=501
ARG DOCKER_GID=""

RUN userdel --remove ubuntu 2>/dev/null || true \
  && groupadd --system developer \
  && if [ -n "${DOCKER_GID}" ]; then \
       { getent group "${DOCKER_GID}" >/dev/null || groupadd --gid "${DOCKER_GID}" docker; } \
       && useradd --uid "${DEVELOPER_UID}" --gid developer --groups "${DOCKER_GID}" --create-home --shell /bin/bash developer; \
     else \
       useradd --uid "${DEVELOPER_UID}" --gid developer --create-home --shell /bin/bash developer; \
     fi \
  && install -d -m 0700 -o developer -g developer \
       /home/developer/.ssh \
       /home/developer/chrome-profile \
       /home/developer/.local/share/mise \
       /home/developer/.local/state/mise \
       /home/developer/.config/gh \
       /home/developer/.config/git \
       /home/developer/.config/gcloud \
       /home/developer/.gemini \
       /home/developer/.codex \
       /home/developer/.config/Codex \
       /home/developer/.claude \
       /home/developer/.config/Claude \
       /home/developer/.cursor \
       /home/developer/.config/cursor \
       /home/developer/.grok \
       /home/developer/.copilot \
       /home/developer/.config/antigravity \
       /home/developer/.t3 \
       /home/developer/.config/Cursor \
       /home/developer/.config/Cursor/User \
       /home/developer/.cursor-server \
       /home/developer/.config/Code \
       /home/developer/.config/Code/User \
       /home/developer/.vscode \
       /home/developer/.vscode-server \
       /home/developer/.antigravity-ide \
       /home/developer/.antigravity-ide-server \
       "/home/developer/.config/Antigravity IDE" \
       "/home/developer/.config/Antigravity IDE/User" \
       /home/developer/.config/t3code-v2 \
       /home/developer/.local/share/agent-chat-sync \
       /home/developer/.local/share/agent-config-sync \
  && touch /home/developer/.config/git/config /home/developer/.ssh/known_hosts \
  && chown -R developer:developer /home/developer

# Assemble optional CLI and local-LLM stages (0-byte no-ops when disabled).
COPY --from=gemini-cli --chown=developer:developer /stage/ /home/developer/.npm-global/
COPY --from=codex-cli --chown=developer:developer /stage/ /home/developer/.npm-global/
COPY --from=grok-build-cli --chown=developer:developer /stage/ /home/developer/.local/
COPY --from=claude-cli --chown=developer:developer /stage/ /home/developer/.local/
COPY --from=antigravity-cli --chown=developer:developer /stage/ /home/developer/.local/
COPY --link --from=google-adk /stage/ /
COPY --link --from=ollama-bin /stage/ /
COPY --link --from=t3-code-download /stage/ /
COPY --link --from=agent-chat-sync-build /stage/ /
COPY --link --from=agent-config-sync-build /stage/ /
COPY --link --from=cloudflared-download /stage/ /
COPY --from=harness2 --chown=developer:developer /stage/opt/ /opt/
COPY --link --from=harness2 /stage/usr/ /usr/
COPY --link --from=agent-packages /stage/ /

ARG INSTALL_NODEJS=false
ARG INSTALL_MISE=false
ARG INSTALL_CHROME=false
ARG INSTALL_DESKTOP_GUI=false
ARG INSTALL_LOCAL_LLM=false
ARG INSTALL_T3_CODE=false
ARG INSTALL_HARNESS2=false
ARG INSTALL_GEMINI_CLI=false
ARG INSTALL_ANTIGRAVITY_CLI=false
ARG INSTALL_CODEX_CLI=false
ARG INSTALL_GROK_BUILD_CLI=false
ARG INSTALL_CLAUDE_CLI=false

ENV PATH="/home/developer/.npm-global/bin:/home/developer/.local/bin:${PATH}" \
    CLAUDE_CONFIG_DIR=/home/developer/.claude \
    DONT_PROMPT_WSL_INSTALL=1 \
    MISE_TRUSTED_CONFIG_PATHS=/workspaces/.mise.toml \
    DO_NOT_TRACK=1 \
    CLOUDSDK_CORE_DISABLE_USAGE_REPORTING=true \
    T3CODE_TELEMETRY_ENABLED=false \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
    CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY=1 \
    GEMINI_TELEMETRY_ENABLED=false \
    GEMINI_TELEMETRY_TRACES_ENABLED=false \
    GEMINI_TELEMETRY_LOG_PROMPTS=false \
    OTEL_SDK_DISABLED=true

RUN if [ "$INSTALL_NODEJS" = "true" ]; then \
      printf 'prefix=/home/developer/.npm-global\n' > /home/developer/.npmrc \
      && chown developer:developer /home/developer/.npmrc; \
    fi \
  && if [ "$INSTALL_MISE" = "true" ]; then \
       printf '%s\n' \
         '[ -r /workspaces/.devcontainer/scripts/shell/mise-shell-init.sh ] && . /workspaces/.devcontainer/scripts/shell/mise-shell-init.sh' \
         >> /home/developer/.bashrc; \
     fi

COPY --chmod=0755 \
  .devcontainer/scripts/dockerfile/ensure-auth \
  .devcontainer/scripts/dockerfile/super-projects-startup \
  .devcontainer/scripts/dockerfile/super-projects-init \
  /usr/local/bin/

# Optional helper scripts copied only when their feature is enabled.
COPY --chmod=0755 \
  .devcontainer/scripts/dockerfile/chrome \
  .devcontainer/scripts/dockerfile/lllm \
  .devcontainer/scripts/dockerfile/print-grok-build-worker-hint \
  .devcontainer/scripts/dockerfile/start-vnc \
  .devcontainer/scripts/dockerfile/start-t3-code \
  .devcontainer/scripts/dockerfile/report-desktop-launcher-errors \
  .devcontainer/scripts/dockerfile/start-desktop-browser \
  /usr/local/bin/

RUN if [ "$INSTALL_CHROME" != "true" ]; then rm -f /usr/local/bin/chrome /usr/local/bin/start-desktop-browser; fi \
  && if [ "$INSTALL_LOCAL_LLM" != "true" ]; then rm -f /usr/local/bin/lllm; fi \
  && if [ "$INSTALL_T3_CODE" != "true" ]; then rm -f /usr/local/bin/start-t3-code; fi \
  && if [ "$INSTALL_GROK_BUILD_CLI" != "true" ]; then rm -f /usr/local/bin/print-grok-build-worker-hint; fi \
  && if [ "$INSTALL_DESKTOP_GUI" != "true" ]; then rm -f /usr/local/bin/start-vnc /usr/local/bin/report-desktop-launcher-errors; fi

# Privacy defaults outside persisted profiles (tiny config files).
COPY .devcontainer/privacy/codex/config.toml /etc/codex/config.toml
COPY .devcontainer/privacy/gemini-cli/settings.json /etc/gemini-cli/settings.json
COPY .devcontainer/privacy/vscode/policy.json /etc/vscode/policy.json

# Virtual desktop shortcuts and browser/editor launcher wiring.
COPY .devcontainer/desktop/mimeapps.list /etc/xdg/mimeapps.list
COPY .devcontainer/desktop/icons/ /usr/local/share/icons/super-projects/
COPY .devcontainer/desktop/*.desktop /usr/local/share/applications/
COPY --chown=developer:developer --chmod=0755 .devcontainer/desktop/*.desktop /home/developer/Desktop/

RUN if [ "$INSTALL_CHROME" = "true" ] && [ -f /usr/share/applications/google-chrome.desktop ]; then \
      sed -i 's|Exec=/usr/bin/google-chrome-stable|Exec=/usr/local/bin/chrome|g' \
        /usr/share/applications/google-chrome.desktop; \
    fi \
  && if [ "$INSTALL_DESKTOP_GUI" = "true" ]; then \
       if [ -f /etc/xdg/xfce4/helpers.rc ]; then \
         sed -i 's/^WebBrowser=.*/WebBrowser=google-chrome/' /etc/xdg/xfce4/helpers.rc; \
       fi; \
       if [ -f /usr/share/xfce4/helpers/google-chrome.desktop ]; then \
         sed -i 's/^X-XFCE-Binaries=.*/X-XFCE-Binaries=chrome;/' /usr/share/xfce4/helpers/google-chrome.desktop; \
       fi; \
       if [ ! -e /usr/share/applications/chatgpt.desktop ]; then \
         sed -i 's/^Icon=chatgpt$/Icon=utilities-terminal/' \
           /usr/local/share/applications/super-projects-codex.desktop \
           /home/developer/Desktop/super-projects-codex.desktop; \
       fi; \
       if [ "$INSTALL_CHROME" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-gemini-app.desktop \
               /home/developer/Desktop/super-projects-gemini-app.desktop; \
       fi; \
       if [ "$INSTALL_GEMINI_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-gemini.desktop \
               /home/developer/Desktop/super-projects-gemini.desktop; \
       fi; \
       if [ "$INSTALL_ANTIGRAVITY_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-antigravity-cli.desktop \
               /home/developer/Desktop/super-projects-antigravity-cli.desktop; \
       fi; \
       if [ "$INSTALL_CODEX_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-codex.desktop \
               /home/developer/Desktop/super-projects-codex.desktop; \
       fi; \
       if [ "$INSTALL_GROK_BUILD_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-grok-build.desktop \
               /home/developer/Desktop/super-projects-grok-build.desktop; \
       fi; \
       if [ "$INSTALL_CLAUDE_CLI" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-claude.desktop \
               /home/developer/Desktop/super-projects-claude.desktop; \
       fi; \
       if [ "$INSTALL_LOCAL_LLM" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-lllm*.desktop \
               /home/developer/Desktop/super-projects-lllm*.desktop; \
       fi; \
       if [ "$INSTALL_T3_CODE" != "true" ] || [ "$INSTALL_CHROME" != "true" ]; then \
         rm -f /usr/local/share/applications/super-projects-t3-code-web.desktop \
               /home/developer/Desktop/super-projects-t3-code-web.desktop; \
       fi; \
       for desktop_entry in /usr/share/applications/cursor.desktop /usr/share/applications/chatgpt.desktop /usr/share/applications/com.anthropic.Claude.desktop /usr/share/applications/antigravity-ide.desktop /usr/share/applications/t3code.desktop; do \
         [ -f "$desktop_entry" ] || continue; \
         sed -i -E 's#^Exec=(/usr/share/cursor/cursor|chatgpt|claude-desktop) #Exec=\1 --disable-gpu #' "$desktop_entry"; \
         if [ "$desktop_entry" = /usr/share/applications/t3code.desktop ]; then \
           sed -i 's#^Exec="/opt/T3 Code (Beta)/t3code" #Exec=env -u T3CODE_PORT -u T3CODE_HOST T3CODE_HOME=/home/developer/.config/t3code-v2/t3-home "/opt/T3 Code (Beta)/t3code" --disable-gpu --ozone-platform=x11 #' "$desktop_entry"; \
         fi; \
         if [ "$desktop_entry" = /usr/share/applications/cursor.desktop ]; then \
           sed -i 's#^Exec=/usr/share/cursor/cursor --disable-gpu %F#Exec=/usr/share/cursor/cursor --disable-gpu --disable-telemetry --disable-crash-reporter --ozone-platform=x11 --extensions-dir /home/developer/.cursor-server/extensions --new-window /workspaces %F#' "$desktop_entry"; \
         fi; \
         install -o developer -g developer -m 0755 "$desktop_entry" /home/developer/Desktop/; \
       done; \
       if dpkg -s cursor >/dev/null 2>&1; then \
         for desktop_entry in $(dpkg-query -L cursor | sed -n '\#^/usr/share/applications/.*\.desktop$#p'); do \
           [ -f "$desktop_entry" ] || continue; \
           [ "$desktop_entry" != /usr/share/applications/cursor.desktop ] || continue; \
           sed -i 's#^Exec=/usr/share/cursor/cursor\( --disable-gpu\)\? #Exec=/usr/share/cursor/cursor --disable-gpu --disable-telemetry --disable-crash-reporter --ozone-platform=x11 --extensions-dir /home/developer/.cursor-server/extensions #' "$desktop_entry"; \
         done; \
       fi; \
       if dpkg -s code >/dev/null 2>&1; then \
         for desktop_entry in $(dpkg-query -L code | sed -n '\#^/usr/share/applications/.*\.desktop$#p'); do \
           sed -i 's#^Exec=/usr/share/code/code #Exec=/usr/share/code/code --disable-gpu --disable-telemetry --disable-crash-reporter --ozone-platform=x11 --extensions-dir /home/developer/.vscode-server/extensions #' "$desktop_entry"; \
           if grep -q '^Type=Application' "$desktop_entry" && ! grep -q '^NoDisplay=true' "$desktop_entry"; then \
             sed -i '0,/ %F/s# %F# --new-window /workspaces %F#' "$desktop_entry"; \
             install -o developer -g developer -m 0755 "$desktop_entry" /home/developer/Desktop/; \
           fi; \
         done; \
       fi; \
     else \
       rm -rf /etc/xdg/mimeapps.list /usr/local/share/icons/super-projects /usr/local/share/applications/super-projects-*.desktop /home/developer/Desktop; \
     fi

USER developer:developer
CMD ["super-projects-startup"]
