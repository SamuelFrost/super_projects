#!/bin/sh
# Host-side devcontainer.json initializeCommand (before the container starts).
# VS Code, Cursor, Antigravity IDE, `devcontainer up`, and `./not_devcontainer`
# invoke this automatically.
set -eu

cd "$(dirname "$0")/../../.."

sh .devcontainer/config/feature_config/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/agents/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/feature_config/automated_configuration_processes/write-compose-features
sh .devcontainer/config/t3-code/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/t3-code/automated_configuration_processes/write-compose-t3-code
sh .devcontainer/tools/agent-chat-sync/scripts/create_override_files_if_missing
sh .devcontainer/tools/agent-chat-sync/scripts/write-compose-agent-chat-sync

# Parse resolved-features.env as data without dot-sourcing a workspace-writable file.
resolved_features_file=.devcontainer/config/feature_config/automated_configuration_processes/resolved-features.env
if [ -r "$resolved_features_file" ] && [ ! -L "$resolved_features_file" ]; then
  while IFS='=' read -r _feature_key _feature_value || [ -n "$_feature_key" ]; do
    case "$_feature_value" in
      true | false) ;;
      *) continue ;;
    esac
    case "$_feature_key" in
      FEATURE_GIT) FEATURE_GIT=$_feature_value ;;
      FEATURE_GITHUB_CLI) FEATURE_GITHUB_CLI=$_feature_value ;;
      FEATURE_GOOGLE_CLOUD_CLI) FEATURE_GOOGLE_CLOUD_CLI=$_feature_value ;;
      FEATURE_HARNESS2) FEATURE_HARNESS2=$_feature_value ;;
      FEATURE_MISE) FEATURE_MISE=$_feature_value ;;
      FEATURE_CHROME) FEATURE_CHROME=$_feature_value ;;
      FEATURE_GEMINI_CLI) FEATURE_GEMINI_CLI=$_feature_value ;;
      FEATURE_ANTIGRAVITY_CLI) FEATURE_ANTIGRAVITY_CLI=$_feature_value ;;
      FEATURE_CODEX_CLI) FEATURE_CODEX_CLI=$_feature_value ;;
      FEATURE_CHATGPT_DESKTOP) FEATURE_CHATGPT_DESKTOP=$_feature_value ;;
      FEATURE_CLAUDE_CLI) FEATURE_CLAUDE_CLI=$_feature_value ;;
      FEATURE_CLAUDE_DESKTOP) FEATURE_CLAUDE_DESKTOP=$_feature_value ;;
      FEATURE_GROK_BUILD_CLI) FEATURE_GROK_BUILD_CLI=$_feature_value ;;
      FEATURE_CURSOR) FEATURE_CURSOR=$_feature_value ;;
      FEATURE_CURSOR_REMOTE) FEATURE_CURSOR_REMOTE=$_feature_value ;;
      FEATURE_VSCODE) FEATURE_VSCODE=$_feature_value ;;
      FEATURE_VSCODE_REMOTE) FEATURE_VSCODE_REMOTE=$_feature_value ;;
      FEATURE_ANTIGRAVITY) FEATURE_ANTIGRAVITY=$_feature_value ;;
      FEATURE_ANTIGRAVITY_REMOTE) FEATURE_ANTIGRAVITY_REMOTE=$_feature_value ;;
      FEATURE_AGENT_CHAT_SYNC) FEATURE_AGENT_CHAT_SYNC=$_feature_value ;;
      FEATURE_USE_AGENTS_PACKAGE) FEATURE_USE_AGENTS_PACKAGE=$_feature_value ;;
      FEATURE_T3_CODE) FEATURE_T3_CODE=$_feature_value ;;
      FEATURE_T3_CODE_DESKTOP) FEATURE_T3_CODE_DESKTOP=$_feature_value ;;
      FEATURE_CADDY) FEATURE_CADDY=$_feature_value ;;
    esac
  done <"$resolved_features_file"
fi

sh .devcontainer/config/naming/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/miscellaneous_overrides/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/lllm/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/caddy/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/automated_configuration_processes/ssh_agent_socket/write-compose-ssh-agent-socket
sh .devcontainer/config/automated_configuration_processes/architecture/write-compose-architecture
sh .devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids
sh .devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-project-directory
sh .devcontainer/config/automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings
sh .devcontainer/config/automated_configuration_processes/ssh_known_hosts/write-compose-ssh-known-hosts

# Create only the .devcontainer/persist/ mount-point directories needed by enabled features.
if [ -L ".devcontainer/persist" ]; then
  printf 'initializeCommand: refusing to create directories through symlink .devcontainer/persist\n' >&2
  exit 1
fi
create_persist_dir() {
  if [ -L ".devcontainer/persist/$1" ]; then
    printf 'initializeCommand: refusing to use symlink .devcontainer/persist/%s\n' "$1" >&2
    exit 1
  fi
  mkdir -p ".devcontainer/persist/$1"
}

[ "${FEATURE_GIT:-false}" = true ] && create_persist_dir git
[ "${FEATURE_GITHUB_CLI:-false}" = true ] && create_persist_dir gh
[ "${FEATURE_GOOGLE_CLOUD_CLI:-false}" = true ] && create_persist_dir gcloud
if [ "${FEATURE_HARNESS2:-false}" = true ]; then
  create_persist_dir harness2-dependencies
  create_persist_dir harness2-runs
fi
[ "${FEATURE_MISE:-false}" = true ] && create_persist_dir mise
[ "${FEATURE_CHROME:-false}" = true ] && create_persist_dir chrome
if [ "${FEATURE_GEMINI_CLI:-false}" = true ] || [ "${FEATURE_ANTIGRAVITY_CLI:-false}" = true ] || [ "${FEATURE_ANTIGRAVITY:-false}" = true ] || [ "${FEATURE_ANTIGRAVITY_REMOTE:-false}" = true ]; then
  create_persist_dir gemini
fi
if [ "${FEATURE_ANTIGRAVITY_CLI:-false}" = true ] || [ "${FEATURE_ANTIGRAVITY:-false}" = true ] || [ "${FEATURE_ANTIGRAVITY_REMOTE:-false}" = true ]; then
  create_persist_dir antigravity-config
fi
if [ "${FEATURE_CODEX_CLI:-false}" = true ] || [ "${FEATURE_CHATGPT_DESKTOP:-false}" = true ] ||
  [ "${FEATURE_VSCODE:-false}" = true ] || [ "${FEATURE_VSCODE_REMOTE:-false}" = true ] ||
  [ "${FEATURE_CURSOR:-false}" = true ] || [ "${FEATURE_CURSOR_REMOTE:-false}" = true ] ||
  [ "${FEATURE_ANTIGRAVITY:-false}" = true ] || [ "${FEATURE_ANTIGRAVITY_REMOTE:-false}" = true ]; then
  create_persist_dir codex
fi
[ "${FEATURE_CHATGPT_DESKTOP:-false}" = true ] && create_persist_dir chatgpt
if [ "${FEATURE_CLAUDE_CLI:-false}" = true ] || [ "${FEATURE_CLAUDE_DESKTOP:-false}" = true ]; then
  create_persist_dir claude-code
fi
[ "${FEATURE_CLAUDE_DESKTOP:-false}" = true ] && create_persist_dir claude-desktop
[ "${FEATURE_GROK_BUILD_CLI:-false}" = true ] && create_persist_dir grok
if [ "${FEATURE_GROK_BUILD_CLI:-false}" = true ] || [ "${FEATURE_CURSOR:-false}" = true ] || [ "${FEATURE_CURSOR_REMOTE:-false}" = true ]; then
  create_persist_dir cursor
  create_persist_dir cursor-config
fi
[ "${FEATURE_CURSOR:-false}" = true ] && create_persist_dir cursor-desktop
[ "${FEATURE_CURSOR_REMOTE:-false}" = true ] && create_persist_dir cursor-server
if [ "${FEATURE_VSCODE:-false}" = true ]; then
  create_persist_dir vscode-profile
  create_persist_dir vscode-extensions
fi
[ "${FEATURE_VSCODE_REMOTE:-false}" = true ] && create_persist_dir vscode-server
if [ "${FEATURE_VSCODE:-false}" = true ] || [ "${FEATURE_VSCODE_REMOTE:-false}" = true ]; then
  create_persist_dir copilot
fi
if [ "${FEATURE_ANTIGRAVITY:-false}" = true ]; then
  create_persist_dir antigravity-ide
  create_persist_dir antigravity-ide-profile
fi
[ "${FEATURE_ANTIGRAVITY_REMOTE:-false}" = true ] && create_persist_dir antigravity-ide-server
[ "${FEATURE_AGENT_CHAT_SYNC:-false}" = true ] && create_persist_dir agent-chat-sync
[ "${FEATURE_USE_AGENTS_PACKAGE:-false}" = true ] && create_persist_dir agent-config-sync
[ "${FEATURE_T3_CODE:-false}" = true ] && create_persist_dir t3
[ "${FEATURE_T3_CODE_DESKTOP:-false}" = true ] && create_persist_dir t3-desktop
[ "${FEATURE_CADDY:-false}" = true ] && create_persist_dir caddy
exit 0
