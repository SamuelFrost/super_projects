#!/bin/bash
# Verify the unprivileged devcontainer SSH server, Compose customization options,
# host loopback binding, persisted host keys, authentication policy, and session environment.
set -euo pipefail

ssh_custom_dir=".devcontainer/docker_compose_configuration_customizations/ssh_server"

# Confirm the published SSH port is bound to 127.0.0.1 (not 0.0.0.0).
container_id=$(docker ps --filter "label=devcontainer.local_folder=$(pwd)" --format '{{.ID}}' | head -n 1)
if [ -z "$container_id" ]; then
	container_id=$(docker ps --filter "label=com.docker.compose.service=devcontainer" --format '{{.ID}}' | head -n 1)
fi
test -n "$container_id"

ssh_port_binding=$(docker port "$container_id" 2222/tcp | head -n 1)
case "$ssh_port_binding" in
127.0.0.1:*) ;;
*)
	echo "Expected SSH port 2222/tcp to bind to 127.0.0.1, got: ${ssh_port_binding}" >&2
	exit 1
	;;
esac
host_ssh_port=${ssh_port_binding#127.0.0.1:}

# Verify sshd process, host key persistence, stop-ssh / start-ssh behavior, and permissions.
# shellcheck disable=SC2016
devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
attempt=0
while [ "$attempt" -lt 20 ] && [ ! -f /tmp/super-projects-sshd/sshd.pid ]; do
  sleep 0.5
  attempt=$((attempt + 1))
done
sshd_pid=$(cat /tmp/super-projects-sshd/sshd.pid)
test "$(ps -p "$sshd_pid" -o user= | tr -d "[:space:]")" = developer
test "$(ps -p "$sshd_pid" -o comm= | tr -d "[:space:]")" = sshd
test "$(stat -c "%a" /home/developer/.ssh-server)" = 700
test "$(stat -c "%a" /home/developer/.ssh-server/ssh_host_ed25519_key)" = 600
before_fp=$(ssh-keygen -lf /home/developer/.ssh-server/ssh_host_ed25519_key.pub | awk "{print \$2}")

# Verify stop-ssh stops sshd and start-ssh restarts it cleanly with the same host key.
stop-ssh >/dev/null
test ! -f /tmp/super-projects-sshd/sshd.pid
start-ssh >/dev/null
test -f /tmp/super-projects-sshd/sshd.pid

after_fp=$(ssh-keygen -lf /home/developer/.ssh-server/ssh_host_ed25519_key.pub | awk "{print \$2}")
test "$before_fp" = "$after_fp"
'

# Test end-to-end SSH login from the host using an ephemeral keypair.
temp_dir=$(mktemp -d)
staging_backup="${temp_dir}/staged_backup"
had_staging_file=false
if [ -f .devcontainer/.ssh-server-host-authorized-keys ]; then
	cp .devcontainer/.ssh-server-host-authorized-keys "$staging_backup"
	had_staging_file=true
fi
cleanup() {
	if [ "$had_staging_file" = true ] && [ -f "$staging_backup" ]; then
		cp "$staging_backup" .devcontainer/.ssh-server-host-authorized-keys
	fi
	rm -rf "$temp_dir"
	devcontainer exec --workspace-folder . bash -c '
		if [ -f /home/developer/.ssh-server/authorized_keys.ci-backup ]; then
			mv /home/developer/.ssh-server/authorized_keys.ci-backup /home/developer/.ssh-server/authorized_keys
			chmod 600 /home/developer/.ssh-server/authorized_keys
		fi
	' >/dev/null 2>&1 || true
}
trap cleanup EXIT

ssh-keygen -q -t ed25519 -N "" -f "${temp_dir}/ci_test_key" -C "ci-ssh-test"
test_pubkey=$(cat "${temp_dir}/ci_test_key.pub")

# shellcheck disable=SC2016
devcontainer exec --workspace-folder . bash -c '
set -euo pipefail
cp /home/developer/.ssh-server/authorized_keys /home/developer/.ssh-server/authorized_keys.ci-backup
printf "%s\n" "$1" >> /home/developer/.ssh-server/authorized_keys
chmod 600 /home/developer/.ssh-server/authorized_keys
' -- "$test_pubkey"

ssh_opts=(
	-i "${temp_dir}/ci_test_key"
	-p "$host_ssh_port"
	-o BatchMode=yes
	-o IdentitiesOnly=yes
	-o StrictHostKeyChecking=no
	-o UserKnownHostsFile=/dev/null
	-o ConnectTimeout=10
)

# 1. Password auth must be rejected when no key is offered.
if ssh -p "$host_ssh_port" \
	-o BatchMode=yes \
	-o PubkeyAuthentication=no \
	-o StrictHostKeyChecking=no \
	-o UserKnownHostsFile=/dev/null \
	-o ConnectTimeout=10 \
	developer@127.0.0.1 true 2>/dev/null; then
	echo "Expected SSH login without public key to fail" >&2
	exit 1
fi

# 2. Non-interactive command must run as developer with devcontainer environment.
ssh "${ssh_opts[@]}" developer@127.0.0.1 'bash -c '\''
set -euo pipefail
test "$(id -un)" = developer
case ":$PATH:" in
  *":/home/developer/.local/share/mise/shims:"*) ;;
  *) echo "mise shims missing from PATH: $PATH" >&2; exit 1 ;;
esac
case ":$PATH:" in
  *":/home/developer/.npm-global/bin:"*) ;;
  *) echo ".npm-global/bin missing from PATH: $PATH" >&2; exit 1 ;;
esac
case ":$PATH:" in
  *":/home/developer/.local/bin:"*) ;;
  *) echo ".local/bin missing from PATH: $PATH" >&2; exit 1 ;;
esac
test "$SSH_AUTH_SOCK" = "/ssh-agent.sock"
test "$DISPLAY" = ":99"
test "$MISE_TRUSTED_CONFIG_PATHS" = "/workspaces"
docker info >/dev/null
'\'''

# 3. Interactive login shell must land in /workspaces (matching devcontainer exec bash).
login_pwd=$(ssh -tt "${ssh_opts[@]}" developer@127.0.0.1 'bash -li -c "pwd"' 2>/dev/null | tr -d '\r' | grep -E '^/workspaces$' | tail -n 1)
test "$login_pwd" = "/workspaces"

# 4. Unit-check host public key collector (CRLF stripping, deduplication, invalid line filtering).
fake_home="${temp_dir}/fake_home"
mkdir -p "${fake_home}/.ssh"
printf '%s\r\n%s\nnot-a-valid-key\n# comment\n' "$test_pubkey" "$test_pubkey" >"${fake_home}/.ssh/id_test.pub"
HOME="$fake_home" SSH_AUTH_SOCK="" sh "${ssh_custom_dir}/write-host-ssh-authorized-keys"
test "$(grep -Fc "$test_pubkey" .devcontainer/.ssh-server-host-authorized-keys)" -eq 1
if grep -Fq 'not-a-valid-key' .devcontainer/.ssh-server-host-authorized-keys; then
	echo "Invalid line was not filtered from staged host public keys" >&2
	exit 1
fi

echo "SSH server checks passed (127.0.0.1:${host_ssh_port})"
