#!/bin/sh
# Host-side devcontainer.json initializeCommand (before the container starts).
# VS Code, Cursor, Antigravity IDE, `devcontainer up`, and `./not_devcontainer`
# invoke this automatically.
set -eu

cd "$(dirname "$0")/../../.."

sh .devcontainer/config/feature_config/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/feature_config/automated_configuration_processes/write-compose-features
# shellcheck disable=SC1091
. .devcontainer/config/feature_config/automated_configuration_processes/resolved-features.env

sh .devcontainer/config/naming/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/miscellaneous_overrides/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/lllm/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/automated_configuration_processes/ssh_agent_socket/write-compose-ssh-agent-socket
sh .devcontainer/config/automated_configuration_processes/architecture/write-compose-architecture
sh .devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids
sh .devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-project-directory
sh .devcontainer/config/automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings
sh .devcontainer/config/automated_configuration_processes/ssh_known_hosts/write-compose-ssh-known-hosts

# Create only the .devcontainer/persist/ mount-point directories needed by enabled features.
create_persist_dir() {
  mkdir -p ".devcontainer/persist/$1"
}

[ "${FEATURE_GIT:-false}" = true ] && create_persist_dir git
[ "${FEATURE_GITHUB_CLI:-false}" = true ] && create_persist_dir gh
[ "${FEATURE_MISE:-false}" = true ] && create_persist_dir mise
[ "${FEATURE_CHROME:-false}" = true ] && create_persist_dir chrome
[ "${FEATURE_GEMINI_CLI:-false}" = true ] && create_persist_dir gemini
[ "${FEATURE_CODEX_CLI:-false}" = true ] && create_persist_dir codex
[ "${FEATURE_CHATGPT_DESKTOP:-false}" = true ] && create_persist_dir chatgpt
[ "${FEATURE_CLAUDE_CLI:-false}" = true ] && create_persist_dir claude-code
[ "${FEATURE_CLAUDE_DESKTOP:-false}" = true ] && create_persist_dir claude-desktop
if [ "${FEATURE_CURSOR_CLI:-false}" = true ] || [ "${FEATURE_CURSOR:-false}" = true ]; then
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
if [ "${FEATURE_ANTIGRAVITY:-false}" = true ]; then
  create_persist_dir antigravity-ide
  create_persist_dir antigravity-ide-profile
fi
[ "${FEATURE_ANTIGRAVITY_REMOTE:-false}" = true ] && create_persist_dir antigravity-ide-server
exit 0
