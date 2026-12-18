#!/usr/bin/env bash
# Exercise the real read-only planner/editor against newly generated Steam-shaped files.
set -euo pipefail
umask 077
if [[ $# != 2 || $EUID == 0 ]]; then
    echo "Usage (normal user): bash scripts/test-launch-preview-fixture.sh HDD_PARENT SSD_PARENT" >&2
    exit 1
fi
repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo"
source_parent="$(realpath -e -- "$1")"
target_parent="$(realpath -e -- "$2")"
if [[ ! -d "$source_parent" || ! -d "$target_parent" || ! -w "$source_parent" || ! -w "$target_parent" ]]; then
    echo "Choose existing, user-writable parents." >&2
    exit 1
fi
if [[ "$(stat -c %d -- "$source_parent")" == "$(stat -c %d -- "$target_parent")" ]]; then
    echo "Choose different filesystems." >&2
    exit 1
fi
fixture="$(mktemp -d -- "$source_parent/cacheshift-launch-preview.XXXXXXXX")"
destination="$(mktemp -d -- "$target_parent/cacheshift-launch-preview.XXXXXXXX")"
mkdir -p -- "$fixture/steamapps/common" "$fixture/userdata/123/config"
# Default ACLs or permissive creation modes can override umask assumptions.
# These paths were created by this invocation, not a live Steam installation.
chmod 700 -- "$fixture" "$destination" "$fixture/userdata" \
    "$fixture/userdata/123" "$fixture/userdata/123/config" \
    "$fixture/steamapps" "$fixture/steamapps/common"
config="$fixture/userdata/123/config/localconfig.vdf"
printf '"libraryfolders" { }\n' > "$fixture/steamapps/libraryfolders.vdf"
for app in 999900001 999900002 999900003 999900004; do
    mkdir -p -- "$fixture/steamapps/common/Fixture-$app"
    printf '"AppState" { "appid" "%s" "name" "CacheShift Preview %s" "installdir" "Fixture-%s" "SizeOnDisk" "0" }\n' "$app" "$app" "$app" > "$fixture/steamapps/appmanifest_$app.acf"
done
cat > "$config" <<'VDF'
"UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
    "999900001" { "LaunchOptions" "%command% --example" }
    "999900002" { "Name" "No launch field" }
    "999900003" { "LaunchOptions" "SECRET=synthetic-unrelated-value %command%" }
    "999900004" { "LaunchOptions" "VKD3D_SHADER_CACHE_PATH=0 %command%" }
} } } } }
VDF
chmod 600 -- "$config"
for private in "$fixture" "$destination" "$fixture/userdata" "$fixture/userdata/123" "$fixture/userdata/123/config"; do
    if [[ "$(stat -c '%a %u' -- "$private")" != "700 $EUID" ]]; then
        echo "Generated fixture directory ownership or mode verification failed: $private" >&2
        exit 1
    fi
done
if [[ "$(stat -c '%a %u' -- "$config")" != "600 $EUID" ]]; then
    echo "Generated configuration ownership or mode verification failed." >&2
    exit 1
fi
stat -c 'Fixture permissions: %a %U %n' -- "$fixture/userdata/123/config" "$config"
before="$(sha256sum -- "$config")"
printf 'Synthetic Steam root: %s\nEmpty destination: %s\n' "$fixture" "$destination"
run_case() {
    local app="$1" profile="$2" expected="$3" expected_code="$4" actual_code=0 output
    echo
    echo "=== $app | $profile | expect $expected ($expected_code) ==="
    output="$(cargo run --locked -p cacheshift-cli -- --steam-root "$fixture" launch-preview "$app" --account 123 --backend vkd3d --profile "$profile" --destination "$destination" --reserve-gib 1)" || actual_code=$?
    printf '%s\nExit code: %s\n' "$output" "$actual_code"
    if [[ "$actual_code" != "$expected_code" || "$output" != *"| $expected"* || "$output" == *synthetic-unrelated-value* ]]; then
        echo "Unexpected result or unrelated config value exposed." >&2
        exit 1
    fi
    if [[ "$(sha256sum -- "$config")" != "$before" || -n "$(find "$destination" -mindepth 1 -print -quit)" ]]; then
        echo "ERROR: Source contents or destination changed." >&2
        exit 1
    fi
}
run_case 999900001 balanced PatchVerified 0
run_case 999900002 balanced PatchVerified 0
run_case 999900003 balanced ReviewRequired 2
run_case 999900004 balanced NoChangesProposed 0
run_case 999900001 conservative NoChangesProposed 0
echo "All five cases passed; original VDF hash identical and destination empty. Fixture directories retained."
