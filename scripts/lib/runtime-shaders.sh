# shellcheck shell=bash disable=SC2034
runtime_shaders_state=""

runtime_shaders_needed() {
  if [ -z "$runtime_shaders_state" ]; then
    case "${GPUI_CHECKS_RUNTIME_SHADERS:-}" in
      1) runtime_shaders_state=yes ;;
      0) runtime_shaders_state=no ;;
      *)
        runtime_shaders_state=no
        if [ -z "${CI:-}" ] && [ "$(uname -s)" = Darwin ] && ! xcrun -sdk "${SDKROOT:-macosx}" metal --version >/dev/null 2>&1; then runtime_shaders_state=yes; fi
        ;;
    esac
    if [ "$runtime_shaders_state" = yes ]; then
      echo "==> this Mac has no Metal compiler (xcrun metal fails): GPUI compiles its shaders at run time (runtime_shaders); the precompiled-shader build is left to CI" >&2
    fi
  fi
  [ "$runtime_shaders_state" = yes ]
}

runtime_shader_features() {
  "${CARGO:-cargo}" metadata --locked --no-deps --format-version 1 | python3 -I -c '
import json, sys
packages = {package["name"]: package for package in json.load(sys.stdin)["packages"]}
selected = list(packages) if sys.argv[1:] == ["--workspace"] else sys.argv[1:]
def has_runtime_shaders(name):
    return "runtime_shaders" in packages.get(name, {}).get("features", {})
features = set()
for name in selected:
    if has_runtime_shaders(name):
        features.add(name)
    for dependency in packages.get(name, {}).get("dependencies", []):
        if has_runtime_shaders(dependency["name"]):
            features.add(dependency.get("rename") or dependency["name"])
if features:
    print("--features " + ",".join(sorted(feature + "/runtime_shaders" for feature in features)))
' "$@"
}

shader_flags=()

set_shader_flags() {
  local found caller="${0##*/}"
  shader_flags=()
  runtime_shaders_needed || return 0
  found="$(runtime_shader_features "$@")" || { echo "${caller%.sh}: cargo metadata failed, so the runtime_shaders features for $* are unknown" >&2; return 1; }
  [ -z "$found" ] || read -r -a shader_flags <<<"$found"
}
