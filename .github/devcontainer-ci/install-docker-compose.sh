#!/bin/sh
# Install a Compose release that grants BuildKit access to a Dockerfile path
# outside the build context. The Dev Containers CLI writes that file under /tmp.
set -eu

compose_version=v5.8.1
case "$(uname -s)-$(uname -m)" in
Linux-x86_64)
  asset=docker-compose-linux-x86_64
  expected_sha256=cf2713394ca63900da5d00e0be12045634cea93a504e1ab2f2ae24eed7f2d359
  ;;
Linux-aarch64 | Linux-arm64)
  asset=docker-compose-linux-aarch64
  expected_sha256=e169103deb35aa6633a78eca0a2a0658275d573dd689a33c839c71badfa00cce
  ;;
Darwin-x86_64)
  asset=docker-compose-darwin-x86_64
  expected_sha256=59ddcb7f6a077b2b11b361fca4c62a1de20fd44054ec6c98188c9bb993db4fbb
  ;;
Darwin-arm64)
  asset=docker-compose-darwin-aarch64
  expected_sha256=775ddf9cfad37b21a29dd83707481d3806c2a83ed2139bc5f19543857d341d81
  ;;
*)
  echo "unsupported runner: $(uname -s) $(uname -m)" >&2
  exit 1
  ;;
esac

plugin_dir=${DOCKER_CONFIG:-$HOME/.docker}/cli-plugins
mkdir -p "$plugin_dir"
tmp_binary=$(mktemp "${plugin_dir}/.docker-compose.XXXXXX")
trap 'rm -f "$tmp_binary"' EXIT HUP INT TERM

curl -fsSL -o "$tmp_binary" \
  "https://github.com/docker/compose/releases/download/${compose_version}/${asset}"

if command -v sha256sum >/dev/null 2>&1; then
  actual_sha256=$(sha256sum "$tmp_binary" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  actual_sha256=$(shasum -a 256 "$tmp_binary" | awk '{print $1}')
else
  echo "missing sha256sum/shasum to verify $asset" >&2
  exit 1
fi

if [ "$actual_sha256" != "$expected_sha256" ]; then
  echo "checksum mismatch for ${asset}: expected ${expected_sha256}, got ${actual_sha256}" >&2
  exit 1
fi

chmod +x "$tmp_binary"
mv -f "$tmp_binary" "$plugin_dir/docker-compose"
docker compose version
