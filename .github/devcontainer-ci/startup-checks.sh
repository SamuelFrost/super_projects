#!/bin/sh
# Checks that run once the devcontainer is up, before tests/*.sh.
# The argument is "linux" or "macos".
set -eu

platform=${1:?platform}

resolved_features=.devcontainer/config/feature_config/automated_configuration_processes/resolved-features.env
if [ -r "$resolved_features" ] && [ ! -L "$resolved_features" ]; then
  while IFS='=' read -r _feature_key _feature_value || [ -n "$_feature_key" ]; do
    if [ "$_feature_key" = FEATURE_BUILD_TARGET ]; then
      case "$_feature_value" in
        minimal | devcontainer) FEATURE_BUILD_TARGET=$_feature_value ;;
      esac
      continue
    fi
    if [ "$_feature_key" = FEATURE_ACTIVE_AGENT_PACKAGES ]; then
      FEATURE_ACTIVE_AGENT_PACKAGES=$_feature_value
      continue
    fi
    case "$_feature_value" in
      true | false) ;;
      *) continue ;;
    esac
    case "$_feature_key" in
      FEATURE_DOCKER_CLI) FEATURE_DOCKER_CLI=$_feature_value ;;
      FEATURE_OPENSSH_CLIENT) FEATURE_OPENSSH_CLIENT=$_feature_value ;;
      FEATURE_DESKTOP_GUI) FEATURE_DESKTOP_GUI=$_feature_value ;;
      FEATURE_MISE) FEATURE_MISE=$_feature_value ;;
      FEATURE_CHROME) FEATURE_CHROME=$_feature_value ;;
      FEATURE_AUTO_START_CHROME) FEATURE_AUTO_START_CHROME=$_feature_value ;;
      FEATURE_LOCAL_LLM) FEATURE_LOCAL_LLM=$_feature_value ;;
      FEATURE_VSCODE_REMOTE) FEATURE_VSCODE_REMOTE=$_feature_value ;;
      FEATURE_CURSOR_REMOTE) FEATURE_CURSOR_REMOTE=$_feature_value ;;
      FEATURE_ANTIGRAVITY_REMOTE) FEATURE_ANTIGRAVITY_REMOTE=$_feature_value ;;
      FEATURE_T3_CODE) FEATURE_T3_CODE=$_feature_value ;;
      FEATURE_AUTO_START_T3_CODE) FEATURE_AUTO_START_T3_CODE=$_feature_value ;;
      FEATURE_AGENT_CHAT_SYNC) FEATURE_AGENT_CHAT_SYNC=$_feature_value ;;
      FEATURE_CLOUDFLARED) FEATURE_CLOUDFLARED=$_feature_value ;;
      FEATURE_GOOGLE_CLOUD_CLI) FEATURE_GOOGLE_CLOUD_CLI=$_feature_value ;;
      FEATURE_CADDY) FEATURE_CADDY=$_feature_value ;;
      FEATURE_HARNESS2) FEATURE_HARNESS2=$_feature_value ;;
      FEATURE_USE_AGENTS_PACKAGE) FEATURE_USE_AGENTS_PACKAGE=$_feature_value ;;
    esac
  done <"$resolved_features"
fi

# Always verify core container identity, workspace mount, and SSH socket bind.
# shellcheck disable=SC2016
devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test "$(id -un)" = developer
test -d /workspaces/.devcontainer
test -S /ssh-agent.sock
'

if [ "${FEATURE_DOCKER_CLI:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
docker info >/dev/null
socket_group=$(stat -c "%g" /var/run/docker.sock)
id -G | tr " " "\n" | grep -qx "$socket_group"
'
fi

if [ "${FEATURE_OPENSSH_CLIENT:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
set +e
ssh-add -l >/dev/null 2>&1
ssh_add_status=$?
set -e
# 0 means the agent has keys. 1 means the agent is reachable and empty.
test "$ssh_add_status" -eq 0 -o "$ssh_add_status" -eq 1
'
fi

if [ "${FEATURE_DESKTOP_GUI:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
ready=0
attempt=0
while [ "$attempt" -lt 12 ]; do
  if curl -fsS -o /dev/null http://127.0.0.1:6080/vnc.html; then
    ready=1
    break
  fi
  attempt=$((attempt + 1))
  sleep 5
done
test "$ready" -eq 1
'
fi

if [ "${FEATURE_MISE:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
command -v mise >/dev/null
if [ -d "$HOME/.local/share/mise/installs" ]; then
  installed_count=$(find "$HOME/.local/share/mise/installs" -mindepth 1 -maxdepth 1 ! -name ".mise-installs.toml" | wc -l)
  test "$installed_count" -eq 0
fi
'
fi

if [ "${FEATURE_CHROME:-false}" = true ] && [ "${FEATURE_AUTO_START_CHROME:-false}" != true ]; then
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if pgrep -f google-chrome >/dev/null 2>&1; then
  echo "Chrome should not auto-start when auto_start_chrome is false" >&2
  exit 1
fi
'
fi

if [ "${FEATURE_LOCAL_LLM:-false}" != true ]; then
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if command -v ollama >/dev/null 2>&1; then
  echo "ollama should not be installed when local_llm is false" >&2
  exit 1
fi
if command -v lllm >/dev/null 2>&1; then
  echo "lllm should not be installed when local_llm is false" >&2
  exit 1
fi
'
fi

# Verify tracked root AGENTS.md is a regular file (never overwritten by devcontainer-init).
# shellcheck disable=SC2016
devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test -f /workspaces/AGENTS.md
test ! -L /workspaces/AGENTS.md
'

if [ "${FEATURE_USE_AGENTS_PACKAGE:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
agent-config-sync --help >/dev/null
agent-config-sync inspect --json >/dev/null
agent-config-sync diff --json >/dev/null
test -f "$HOME/.local/share/agent-config-sync/managed-user-packages.json"
'
else
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if command -v agent-config-sync >/dev/null 2>&1; then
  echo "agent-config-sync should not be installed when use_agents_package is false" >&2
  exit 1
fi
'
fi

case " ${FEATURE_ACTIVE_AGENT_PACKAGES:-} " in
  *" custom_packages/pstack "*)
    # shellcheck disable=SC2016
    devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test -f "$HOME/.gemini/config/skills/pstack-poteto-mode/SKILL.md"
grep -Fq "name: pstack-poteto-mode" "$HOME/.gemini/config/skills/pstack-poteto-mode/SKILL.md"
test -f "$HOME/.gemini/config/agents/pstack-poteto-agent.md"
grep -Fq "name: pstack-poteto-agent" "$HOME/.gemini/config/agents/pstack-poteto-agent.md"
test -f "$HOME/.codex/agents/pstack-poteto-agent.toml"
grep -Fq "name = \"pstack-poteto-agent\"" "$HOME/.codex/agents/pstack-poteto-agent.toml"
test -f "$HOME/.cursor/skills/pstack-poteto-mode/SKILL.md"
test -f "$HOME/.copilot/skills/pstack-poteto-mode/SKILL.md"
test -f "$HOME/.gemini/config/packages/pstack/README.md"
test -f "$HOME/.gemini/config/skills/pstack-poteto-help/../../packages/pstack/docs/guide/01-setup.md"
test -f "$HOME/.gemini/config/skills/pstack-poteto-help/../pstack-poteto-mode/SKILL.md"
'
    ;;
esac

case " ${FEATURE_ACTIVE_AGENT_PACKAGES:-} " in
  *" skills/modern_web_guidance "*)
    # shellcheck disable=SC2016
    devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test -f "$HOME/.gemini/config/skills/modern-web-guidance/SKILL.md"
modern-web-guidance search "light dismiss dialog" >/dev/null
'
    ;;
esac

case " ${FEATURE_ACTIVE_AGENT_PACKAGES:-} " in
  *" mcps/chrome_devtools_web_mcp "*)
    # shellcheck disable=SC2016
    devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
grep -Fq "\"chrome-devtools-web\"" "$HOME/.cursor/mcp.json"
grep -Fq "[mcp_servers.chrome-devtools-web]" "$HOME/.codex/config.toml"
test -f "$HOME/.gemini/config/plugins/chrome-devtools-web/mcp_config.json"
'
    ;;
esac

case " ${FEATURE_ACTIVE_AGENT_PACKAGES:-} " in
  *" skills/sync_agent_chats "*)
    # shellcheck disable=SC2016
    devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test -f "$HOME/.gemini/config/skills/sync-agent-chats/SKILL.md"
test -f "$HOME/.cursor/skills/sync-agent-chats/SKILL.md"
'
    ;;
esac

case " ${FEATURE_ACTIVE_AGENT_PACKAGES:-} " in
  *" skills/manage_agent_configs "*)
    # shellcheck disable=SC2016
    devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test -f "$HOME/.gemini/config/skills/manage-agent-configs/SKILL.md"
test -f "$HOME/.cursor/skills/manage-agent-configs/SKILL.md"
'
    ;;
esac

if [ "${FEATURE_AGENT_CHAT_SYNC:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
agent-chat-sync --help >/dev/null
agent-chat-sync sync --dry-run --config-dir /workspaces/.devcontainer/config/agent-chat-sync >/dev/null
'
else
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if command -v agent-chat-sync >/dev/null 2>&1; then
  echo "agent-chat-sync should not be installed when agent_chat_sync is false" >&2
  exit 1
fi
'
fi

if [ "${FEATURE_T3_CODE:-false}" = true ] && [ "${FEATURE_AUTO_START_T3_CODE:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
t3 --version >/dev/null
ready=0
attempt=0
while [ "$attempt" -lt 12 ]; do
  if curl -fsS -o /dev/null http://127.0.0.1:3773/; then
    ready=1
    break
  fi
  attempt=$((attempt + 1))
  sleep 2
done
test "$ready" -eq 1
if [ -f /tmp/t3-code.log ]; then
  test "$(stat -c "%a" /tmp/t3-code.log)" = 600
fi
t3_pid=$(pgrep -f "t3 serve" | head -n 1 || true)
if [ -n "$t3_pid" ] && [ -r "/proc/${t3_pid}/status" ]; then
  ! grep -Eq "^Umask:[[:space:]]*0077$" "/proc/${t3_pid}/status"
fi
'
fi

if [ "${FEATURE_CADDY:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
ready=0
attempt=0
while [ "$attempt" -lt 15 ]; do
  if [ -r /workspaces/.devcontainer/persist/caddy/root.crt ]; then
    ready=1
    break
  fi
  attempt=$((attempt + 1))
  sleep 2
done
test "$ready" -eq 1
'
  if [ "${FEATURE_T3_CODE:-false}" = true ] && [ "${FEATURE_AUTO_START_T3_CODE:-false}" = true ]; then
    # shellcheck disable=SC2016
    devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
curl -fsS --cacert /workspaces/.devcontainer/persist/caddy/root.crt -o /dev/null https://localhost:3774/
'
  fi
fi

if [ "${FEATURE_CLOUDFLARED:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
cloudflared --version >/dev/null
'
else
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if command -v cloudflared >/dev/null 2>&1; then
  echo "cloudflared should not be installed when cloudflared is false" >&2
  exit 1
fi
'
fi

if [ "${FEATURE_GOOGLE_CLOUD_CLI:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
gcloud --version >/dev/null
test -d /home/developer/.config/gcloud
'
else
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if command -v gcloud >/dev/null 2>&1; then
  echo "gcloud should not be installed when google_cloud_cli is false" >&2
  exit 1
fi
'
fi

if [ "${FEATURE_HARNESS2:-false}" = true ]; then
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
command -v uv >/dev/null
command -v pandoc >/dev/null
command -v unzip >/dev/null
command -v pdftoppm >/dev/null
command -v gcloud >/dev/null
test -w /opt/harness2/src
test -w /opt/harness2/src/dependencies
test -w /opt/harness2/src/runs
/opt/harness2/venv/bin/python -c "import openpyxl, pptx, litellm, fastapi, google.auth, harness2.config as c; assert c.ROOT == c.Path(\"/opt/harness2/src\") and c.THIRD_PARTY.is_dir()"
setup_plan=$(harness2-setup lab --dry-run)
printf "%s\n" "$setup_plan" | grep -Fq "/opt/harness2/src/third_party/patches/opencode-compat.diff"
rm -rf /tmp/ci-harness2-demo
harness2-demo --output /tmp/ci-harness2-demo --k 1
test -d /tmp/ci-harness2-demo
rm -rf /tmp/ci-harness2-demo
'
else
  # shellcheck disable=SC2016
  devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
if command -v harness2 >/dev/null 2>&1; then
  echo "harness2 should not be installed when harness2 is false" >&2
  exit 1
fi
'
fi

if [ "${FEATURE_BUILD_TARGET:-}" = minimal ]; then
  container_id=$(docker ps --filter "label=devcontainer.local_folder=$(pwd)" --format '{{.ID}}' | head -n 1)
  if [ -z "$container_id" ]; then
    container_id=$(docker ps --filter "label=com.docker.compose.service=devcontainer" --format '{{.ID}}' | head -n 1)
  fi
  test -n "$container_id"

  # Check logical unpacked rootfs bytes inside the container (consistent across overlay2 and containerd).
  rootfs_size_bytes=$(devcontainer exec --workspace-folder . bash -c 'du -sb --one-file-system / 2>/dev/null | cut -f1')
  echo "Minimal devcontainer rootfs size: ${rootfs_size_bytes} bytes"
  test "$rootfs_size_bytes" -lt 100000000

  image_id=$(docker inspect --format '{{.Image}}' "$container_id")
  test -n "$image_id"
  image_size_bytes=$(docker image inspect --format '{{.Size}}' "$image_id")
  echo "Minimal devcontainer image size: ${image_size_bytes} bytes"

  # Docker Desktop's containerd image store counts both 4 KB unpacked blocks and compressed OCI blobs
  # (~117 MB for stock ubuntu:24.04), whereas classic overlay2 counts logical unpacked bytes (~78 MB).
  if docker info --format '{{.DriverStatus}}' | grep -Fq 'io.containerd.snapshotter.v1'; then
    test "$image_size_bytes" -lt 130000000
  else
    test "$image_size_bytes" -lt 100000000
  fi

  # Verify the minimal target adds negligible overhead (< 5 MB) over the base ubuntu:24.04 image.
  if base_size_bytes=$(docker image inspect --format '{{.Size}}' ubuntu:24.04 2>/dev/null); then
    overhead_bytes=$((image_size_bytes - base_size_bytes))
    echo "Minimal overhead over ubuntu:24.04: ${overhead_bytes} bytes"
    test "$overhead_bytes" -lt 5000000
  fi

  if [ "${FEATURE_VSCODE_REMOTE:-false}" != true ] &&
    [ "${FEATURE_CURSOR_REMOTE:-false}" != true ] &&
    [ "${FEATURE_ANTIGRAVITY_REMOTE:-false}" != true ]; then
    volume_mounts=$(docker inspect --format '{{range .Mounts}}{{if eq .Type "volume"}}{{.Name}}{{"\n"}}{{end}}{{end}}' "$container_id")
    test -z "$volume_mounts"
  fi
fi

socket_file=.devcontainer/config/automated_configuration_processes/ssh_agent_socket/compose.ssh-agent-socket.yaml
if [ "$platform" = macos ]; then
  grep -F '/run/host-services/ssh-auth.sock' "$socket_file"
else
  if grep -F '/run/host-services/ssh-auth.sock' "$socket_file"; then
    echo "Linux selected the Docker Desktop SSH bridge" >&2
    exit 1
  fi
  grep -F '/ssh-agent.sock' "$socket_file"
fi
