#!/bin/sh
# GitHub-hosted Intel runners sometimes cannot resolve desktop.docker.com.
# The setup action downloads Docker.dmg with one curl, so that lookup failure
# stops the job before the image build. Point the host at public resolvers
# and retry the download, then install and start Docker Desktop.
set -eu

if [ "$(uname -s)" != Darwin ]; then
  echo "Docker Desktop install is only for macOS runners." >&2
  exit 1
fi

: "${USER:?USER is required for the Docker Desktop installer}"

if command -v networksetup >/dev/null 2>&1; then
  networksetup -listallnetworkservices 2>/dev/null | tail -n +2 | while IFS= read -r service; do
    case $service in
      \* | "") continue ;;
    esac
    sudo networksetup -setdnsservers "$service" 8.8.8.8 1.1.1.1 || true
  done
  sudo dscacheutil -flushcache || true
  sudo killall -HUP mDNSResponder || true
fi

case $(uname -m) in
  x86_64) dmg_url=https://desktop.docker.com/mac/main/amd64/Docker.dmg ;;
  arm64) dmg_url=https://desktop.docker.com/mac/main/arm64/Docker.dmg ;;
  *)
    echo "Unsupported macOS architecture: $(uname -m)" >&2
    exit 1
    ;;
esac

dmg=${TMPDIR:-/tmp}/docker-desktop.dmg
rm -f "$dmg"
trap 'rm -f "$dmg"' EXIT

attempt=1
while [ "$attempt" -le 5 ]; do
  echo "Downloading Docker Desktop (attempt ${attempt} of 5)"
  if curl -fL --connect-timeout 20 --retry 3 --retry-delay 5 -o "$dmg" "$dmg_url"; then
    break
  fi
  rm -f "$dmg"
  if [ "$attempt" -eq 5 ]; then
    echo "Could not download Docker Desktop from ${dmg_url}" >&2
    exit 1
  fi
  attempt=$((attempt + 1))
  sleep 5
done

sudo hdiutil attach "$dmg"
install_status=0
sudo /Volumes/Docker/Docker.app/Contents/MacOS/install --accept-license --user="$USER" || install_status=$?
sudo hdiutil detach /Volumes/Docker || true
if [ "$install_status" -ne 0 ]; then
  exit "$install_status"
fi

docker_app=/Applications/Docker.app
if [ ! -d "$docker_app" ]; then
  docker_app=$HOME/Applications/Docker.app
fi
if [ ! -d "$docker_app" ]; then
  echo "Docker.app not found." >&2
  ls -la /Applications || true
  ls -la "$HOME/Applications" || true
  exit 1
fi

attempt=1
opened=0
while [ "$attempt" -le 60 ]; do
  if open "$docker_app"; then
    opened=1
    break
  fi
  attempt=$((attempt + 1))
  sleep 5
done
if [ "$opened" -ne 1 ]; then
  echo "Docker Desktop could not be launched." >&2
  exit 1
fi

attempt=1
while [ "$attempt" -le 60 ]; do
  if docker desktop status && docker info; then
    exit 0
  fi
  attempt=$((attempt + 1))
  sleep 5
done

echo "Final Docker socket state:"
ls -l "$HOME/.docker/run" || true
echo "Docker Desktop did not become ready in time." >&2
exit 1
