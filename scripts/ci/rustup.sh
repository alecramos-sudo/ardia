#!/usr/bin/env bash
# Runs a rustup download with retries, installing rustup first when the runner lacks it.
#
#   scripts/ci/rustup.sh                              install rustup if it is missing
#   scripts/ci/rustup.sh toolchain install [args]     any rustup command, retried
#   scripts/ci/rustup.sh component add clippy         the same for components and targets
#   scripts/ci/rustup.sh -h                           this text
#
# static.rust-lang.org and sh.rustup.rs time out now and then, so every download is tried three times, 5 and 15
# seconds apart (RUST_TOOLCHAIN_RETRY_DELAYS overrides the delays). A missing rustup comes from sh.rustup.rs, or from
# static.rust-lang.org's rustup-init for RUSTUP_INIT_HOST when that is set (Windows MSVC runners), and its bin
# directory is added to GITHUB_PATH for later steps. Sourcing the script defines with_retries and ensure_rustup
# without running anything. Workflows install Rust only through this script or .github/actions/rust-env;
# scripts/ci/rust-toolchain.test.mjs fails on any other `rustup toolchain install`, `component add`, `target add`,
# `rustup-init` or `sh.rustup.rs`.
set -euo pipefail

read -r -a retry_delays <<<"${RUST_TOOLCHAIN_RETRY_DELAYS-5 15}"

with_retries() {
  local attempt=0 code
  until "$@"; do
    code=$?
    if (( attempt >= ${#retry_delays[@]} )); then
      echo "::error::$* failed with exit code $code after $((attempt + 1)) attempts"
      return "$code"
    fi
    echo "::warning::$* failed with exit code $code on attempt $((attempt + 1)) of $((${#retry_delays[@]} + 1)); retrying in ${retry_delays[attempt]}s"
    sleep "${retry_delays[attempt]}"
    attempt=$((attempt + 1))
  done
}

install_rustup() {
  local dir="${RUNNER_TEMP:-${TMPDIR:-/tmp}}" host="${RUSTUP_INIT_HOST:-}" init suffix=""
  if command -v cygpath >/dev/null; then dir=$(cygpath -u "$dir"); fi
  if [ -z "$host" ]; then
    init="$dir/rustup-init.sh"
    curl --proto '=https' --tlsv1.2 -sSfL -o "$init" https://sh.rustup.rs && sh "$init" -y --profile minimal --default-toolchain none --no-modify-path
    return
  fi
  if [[ $host == *-windows-* ]]; then suffix=.exe; fi
  init="$dir/rustup-init$suffix"
  curl --proto '=https' --tlsv1.2 -sSfL -o "$init" "https://static.rust-lang.org/rustup/dist/$host/rustup-init$suffix" && chmod +x "$init" && "$init" -y --profile minimal --default-toolchain none --default-host "$host" --no-modify-path
}

ensure_rustup() {
  if ! command -v rustup >/dev/null; then
    if [ ! -x "$HOME/.cargo/bin/rustup" ]; then with_retries install_rustup; fi
    if [ -n "${GITHUB_PATH:-}" ]; then
      if [ "${RUNNER_OS:-}" = Windows ]; then cygpath -w "$HOME/.cargo/bin"; else echo "$HOME/.cargo/bin"; fi >>"$GITHUB_PATH"
    fi
  fi
  export PATH="$HOME/.cargo/bin:$PATH"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  case "${1:-}" in -h | --help) awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"; exit 0 ;; esac
  ensure_rustup
  if [ "$#" -gt 0 ]; then with_retries rustup "$@"; fi
fi
