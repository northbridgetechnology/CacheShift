#!/usr/bin/env bash
# Synthetic source exercise of the production-data staging API.
# Requires a supported fast volume as destination. Retains all new data.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if (( $# != 2 )); then
    printf 'Usage: bash scripts/test-launch-stage.sh SOURCE_BASE FAST_BASE\n' >&2
    exit 1
fi
source_base=$(realpath -e -- "$1")
fast_base=$(realpath -e -- "$2")
root=$(mktemp -d -- "$source_base/cacheshift-stage-test-root.XXXXXXXX")
destination=$(mktemp -d -- "$fast_base/cacheshift-stage-test-cache.XXXXXXXX")
state=$(mktemp -d -- "$fast_base/cacheshift-stage-test-state.XXXXXXXX")
chmod 700 -- "$root" "$destination" "$state"
config_dir="$root/userdata/123/config"
mkdir -p -- "$config_dir" "$root/steamapps/common/StageCandidate" "$root/steamapps/common/StageDisabled" "$root/steamapps/common/StageConflict"
chmod 700 -- "$config_dir"
printf '"libraryfolders" {}\n' > "$root/steamapps/libraryfolders.vdf"
for pair in '999900001 StageCandidate' '999900002 StageDisabled' '999900003 StageConflict'; do
    read -r id name <<< "$pair"
    printf '"AppState" { "appid" "%s" "name" "%s" "installdir" "%s" }\n' "$id" "$name" "$name" > "$root/steamapps/appmanifest_$id.acf"
done
config="$config_dir/localconfig.vdf"
cat > "$config" <<'VDF'
"UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
    "999900001" { "LaunchOptions" "%command%" }
    "999900002" { "LaunchOptions" "VKD3D_SHADER_CACHE_PATH=0 %command%" }
    "999900003" { "LaunchOptions" "SYNTHETIC_SECRET=fixture %command%" }
} } } } }
VDF
chmod 600 -- "$config"
before=$(sha256sum -- "$config")
options=(--account 123 --backend vkd3d --destination "$destination" --reserve-gib 1)
run() { cargo run --locked -p cacheshift-cli -- --steam-root "$root" "$@"; }
echo "Synthetic source: $root"
echo "Cache destination: $destination"
echo "Private state: $state"
if run launch-stage 999900001 "${options[@]}" --state-parent "$state"; then
    echo "FAIL: unapproved staging accepted"; exit 1
fi
[[ -z $(find "$state" -mindepth 1 -print -quit) ]]
echo "PASS: no consent, no workspace"
for pair in '999900002 NotApplicable 0' '999900003 ReviewRequired 2'; do
    read -r app expected expected_rc <<< "$pair"
    if output=$(run launch-stage "$app" "${options[@]}" --state-parent "$state" --approve-private-backup); then rc=0; else rc=$?; fi
    printf '%s\n' "$output"
    [[ $rc == "$expected_rc" ]]
    grep -Fxq "Private launch stage: $app | $expected" <<< "$output"
    [[ -z $(find "$state" -mindepth 1 -print -quit) ]]
    echo "PASS: $expected, no workspace"
done
output=$(run launch-stage 999900001 "${options[@]}" --state-parent "$state" --approve-private-backup)
printf '%s\n' "$output"
grep -Fxq 'Private launch stage: 999900001 | Prepared' <<< "$output"
workspace=$(sed -n 's/^Workspace: //p' <<< "$output")
[[ $workspace == "$state"/cacheshift-launch-stage.* && -d $workspace && ! -L $workspace ]]
[[ $(stat -c %a -- "$workspace") == 700 ]]
for file in "$workspace"/*; do [[ $(stat -c %a -- "$file") == 600 ]]; done
cmp -- "$config" "$workspace/original.private.vdf"
[[ $before == "$(sha256sum -- "$config")" ]]
[[ -z $(find "$destination" -mindepth 1 -print -quit) ]]
bundle_before=$(sha256sum -- "$workspace"/*)
echo "PASS: private stage prepared; source unchanged and cache destination empty"
output=$(run launch-stage-review 999900001 "${options[@]}" --workspace "$workspace")
printf '%s\n' "$output"
grep -Fxq 'Private launch stage: 999900001 | PreparedMatchesCurrent' <<< "$output"
[[ $bundle_before == "$(sha256sum -- "$workspace"/*)" ]]
echo "PASS: read-only review matches current source"
# Simulate an unrelated Steam edit in the disposable source only.
sed -i 's/SYNTHETIC_SECRET=fixture/SYNTHETIC_SECRET=changed/' "$config"
chmod 600 -- "$config"
changed=$(sha256sum -- "$config")
if output=$(run launch-stage-review 999900001 "${options[@]}" --workspace "$workspace"); then rc=0; else rc=$?; fi
printf '%s\n' "$output"
[[ $rc == 2 ]]
grep -Fxq 'Private launch stage: 999900001 | Stale' <<< "$output"
[[ $changed == "$(sha256sum -- "$config")" && $bundle_before == "$(sha256sum -- "$workspace"/*)" ]]
echo "PASS: unrelated synthetic source change retained; stale stage refused"
printf 'synthetic corruption\n' > "$workspace/proposed.private.vdf"
corrupted=$(sha256sum -- "$workspace"/*)
if output=$(run launch-stage-review 999900001 "${options[@]}" --workspace "$workspace"); then rc=0; else rc=$?; fi
printf '%s\n' "$output"
[[ $rc == 2 ]]
grep -Fxq 'Private launch stage: 999900001 | Conflict' <<< "$output"
[[ $corrupted == "$(sha256sum -- "$workspace"/*)" && $changed == "$(sha256sum -- "$config")" ]]
[[ -z $(find "$destination" -mindepth 1 -print -quit) ]]
echo "PASS: corrupted stage retained without source/destination edits"
echo "All seven stage checks passed. Synthetic data retained."
