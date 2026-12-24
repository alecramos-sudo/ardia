#!/usr/bin/env bash
# Frees about 30 GB on a GitHub-hosted Ubuntu runner whose / has under FREE_DISK_MIN_GB (default 40) free, by deleting
# the toolchains no Ardia Linux job uses (.NET, the Android SDK, GHC, CodeQL, Swift, PowerShell, Julia), all at once.
# Deleting them takes about 90 seconds, so a runner with room enough keeps them.
#
#   scripts/ci/free-disk.sh        delete them if needed; does nothing off GitHub-hosted Linux (Blacksmith, macOS, Windows)
#   scripts/ci/free-disk.sh -h     this text
#
# Then deletes the commands in /usr/bin and /usr/local/bin left pointing at nothing (dotnet, pwsh), so a test that
# links every command on PATH doesn't trip over them. Prints the free space on / before and after. Exits 0 even when
# a folder is already gone.
set -uo pipefail
case "${1:-}" in -h | --help) awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"; exit 0 ;; esac

[ "$(uname -s)" = Linux ] && [ "${RUNNER_ENVIRONMENT:-}" = github-hosted ] || exit 0
free_gb() { df -BG --output=avail / | awk 'NR == 2 { gsub(/G/, ""); print }'; }
before=$(free_gb)
if [ "$before" -ge "${FREE_DISK_MIN_GB:-40}" ]; then
  echo "free-disk: / has ${before} GB free, enough already"
  exit 0
fi
started=$SECONDS
sudo mount -o remount,nodiscard / 2>/dev/null || true
for dir in /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup /opt/hostedtoolcache/CodeQL \
  /usr/share/swift /usr/local/share/powershell /usr/local/julia*; do
  [ -e "$dir" ] && sudo rm -rf "$dir" &
done
wait
sudo find /usr/bin /usr/local/bin -maxdepth 1 -xtype l -delete 2>/dev/null || true
echo "free-disk: / had ${before} GB free, now $(free_gb) GB, in $((SECONDS - started))s"
