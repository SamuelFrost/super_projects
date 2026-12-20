#!/bin/sh
# Host-side devcontainer.json initializeCommand (before the container starts).
# VS Code, Cursor, and `devcontainer up` invoke this automatically.
set -eu

cd "$(dirname "$0")/../../.."

sh .devcontainer/config/naming/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/miscellaneous_overrides/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/lllm/automated_configuration_processes/create_override_file_if_missing
sh .devcontainer/config/automated_configuration_processes/ssh_agent_socket/write-compose-ssh-agent-socket
sh .devcontainer/config/automated_configuration_processes/architecture/write-compose-architecture
sh .devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids
sh .devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-project-directory
sh .devcontainer/config/automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings
sh .devcontainer/config/automated_configuration_processes/ssh_known_hosts/write-compose-ssh-known-hosts
mkdir -p \
	.devcontainer/persist/codex \
	.devcontainer/persist/chatgpt \
	.devcontainer/persist/claude-code \
	.devcontainer/persist/claude-desktop \
	.devcontainer/persist/cursor \
	.devcontainer/persist/cursor-config \
	.devcontainer/persist/cursor-desktop \
	.devcontainer/persist/cursor-server \
	.devcontainer/persist/vscode-profile \
	.devcontainer/persist/vscode-extensions \
	.devcontainer/persist/vscode-server \
	.devcontainer/persist/antigravity-ide \
	.devcontainer/persist/antigravity-ide-profile \
	.devcontainer/persist/antigravity-ide-server \
	.devcontainer/persist/gemini \
	.devcontainer/persist/gh \
	.devcontainer/persist/git \
	.devcontainer/persist/mise \
	.devcontainer/persist/chrome
