#!/bin/sh
# Checks that run once the devcontainer is up, before tests/*.sh.
# The argument is "linux" or "macos".
set -eu

platform=${1:?platform}

# shellcheck disable=SC2016
devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
test "$(id -un)" = developer
test -d /workspaces/.devcontainer
test -S /ssh-agent.sock
docker info >/dev/null
socket_group=$(stat -c "%g" /var/run/docker.sock)
id -G | tr " " "\n" | grep -qx "$socket_group"
set +e
ssh-add -l >/dev/null 2>&1
ssh_add_status=$?
set -e
# 0 means the agent has keys. 1 means the agent is reachable and empty.
test "$ssh_add_status" -eq 0 -o "$ssh_add_status" -eq 1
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

socket_file=.devcontainer/docker_compose_configuration_customizations/ssh_agent_socket/compose.ssh-agent-socket.yaml
if [ "$platform" = macos ]; then
  grep -F '/run/host-services/ssh-auth.sock' "$socket_file"
else
  if grep -F '/run/host-services/ssh-auth.sock' "$socket_file"; then
    echo "Linux selected the Docker Desktop SSH bridge" >&2
    exit 1
  fi
  grep -F '/ssh-agent.sock' "$socket_file"
fi
