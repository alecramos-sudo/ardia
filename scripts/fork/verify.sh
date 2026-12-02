#!/usr/bin/env bash
set -euo pipefail

usage="usage: scripts/fork/verify.sh <Ardia Fork.app> <bundle id> <team id | adhoc> [--signed-feed]
  Checks a packaged fork build: its seal, bundle id, signature (Developer ID of <team id> with a timestamp on every
  piece of code and its keychain groups, or ad hoc), no ARDIA_DATA_DIR or ARDIA_INSTANCE in LSEnvironment, the
  bundled uBlock Origin's phishing list, and with --signed-feed SURequireSignedFeed, SUVerifyUpdateBeforeExtraction,
  SUFeedURL and SUPublicEDKey."
app="${1:?$usage}"
bundle_id="${2:?$usage}"
team="${3:?$usage}"
signed_feed=0
[ "${4:-}" = --signed-feed ] && signed_feed=1
root="$(cd "$(dirname "$0")/../.." && pwd -P)"
die() { echo "error: $*" >&2; exit 1; }
[ "$team" = adhoc ] || [[ "$team" =~ ^[A-Z0-9]{10}$ ]] || die "the team id is ten capitals and digits, or adhoc"
[ -d "$app" ] || die "no $app"

info() { plutil -extract "$1" raw -o - "$app/Contents/Info.plist" 2>/dev/null; }
entitlements() { codesign -d --entitlements - --xml "$1" 2>/dev/null; }

codesign --verify --deep --strict "$app" || die "$app doesn't verify"
[ "$(info CFBundleIdentifier)" = "$bundle_id" ] || die "the bundle id is $(info CFBundleIdentifier), not $bundle_id"
[ "$(info CFBundleExecutable)" = Ardia ] || die "the executable is $(info CFBundleExecutable), not Ardia"
[ -n "$(info ACForkCommit)" ] || die "Info.plist has no ACForkCommit"
info LSEnvironment.ARDIA_DATA_DIR >/dev/null && die "LSEnvironment sets ARDIA_DATA_DIR, which turns the fork into a scratch instance"
info LSEnvironment.ARDIA_INSTANCE >/dev/null && die "LSEnvironment sets ARDIA_INSTANCE"
if [ "$signed_feed" = 1 ]; then
  [ "$(info SURequireSignedFeed)" = true ] || die "SURequireSignedFeed isn't on"
  [ "$(info SUVerifyUpdateBeforeExtraction)" = true ] || die "SUVerifyUpdateBeforeExtraction isn't on"
  [[ "$(info SUFeedURL)" == https://* ]] || die "SUFeedURL isn't https: $(info SUFeedURL)"
  [ -n "$(info SUPublicEDKey)" ] || die "Info.plist has no SUPublicEDKey"
fi
ublock="$app/Contents/Resources/Extensions/ublock"
[ -f "$ublock/manifest.json" ] || die "no uBlock Origin in the app"
node "$root/scripts/release/ubo-phishing.mjs" "$ublock" || die "the bundled uBlock Origin keeps its phishing list off"

details="$(codesign -dvv "$app" 2>&1)"
if [ "$team" = adhoc ]; then
  [[ "$details" == *"Signature=adhoc"* ]] || die "$app isn't signed ad hoc"
  echo "verified $app ($bundle_id, ad hoc)"
  exit 0
fi
designated="$(codesign -d -r- "$app" 2>&1 | sed -n 's/^designated => //p')"
[[ "$designated" == *"identifier \"$bundle_id\""* && "$designated" == *"subject.OU] = $team"* ]] \
  || die "designated requirement: $designated"
[ -f "$app/Contents/embedded.provisionprofile" ] || die "no Developer ID provisioning profile (the keychain groups need one)"
app_ents="$(entitlements "$app")"
for group in webauthn unexportable-keys secure-payment-confirmation; do
  [[ "$app_ents" == *"$team.$bundle_id.$group"* ]] || die "the app lacks the keychain group $team.$bundle_id.$group"
done
while IFS= read -r -d '' code; do
  details="$(codesign -dvv "$code" 2>&1)"
  [[ "$details" == *"TeamIdentifier=$team"* && "$details" == *"Authority=Developer ID Application"* \
    && "$details" == *"Timestamp="* ]] || die "$code isn't Developer ID-signed by $team with a timestamp"
  [[ "$(entitlements "$code")" != *get-task-allow* ]] || die "$code has get-task-allow"
done < <(find "$app" \( -name "*.app" -o -name "*.framework" -o -name "*.dylib" -o -name "*.xpc" \
  -o -path "*/Helpers/*" -type f -perm -u+x -o -path "*/MacOS/*" -type f \) -print0)
echo "verified $app ($bundle_id, Developer ID $team)"
