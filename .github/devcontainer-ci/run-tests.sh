#!/bin/sh
# Run .github/devcontainer-ci/tests/*.sh in name order against the container
# started in this job. The argument is "linux" or "macos". A test may exit 0
# immediately when the platform does not apply to it.
set -eu

platform=${1:?platform}
script_dir=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
tests_dir=$script_dir/tests
[ -d "$tests_dir" ] || exit 0

for test_script in "$tests_dir"/*.sh; do
  [ -f "$test_script" ] || continue
  echo "==> $(basename "$test_script")"
  sh "$test_script" "$platform"
done
