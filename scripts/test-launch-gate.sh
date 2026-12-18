#!/usr/bin/env bash
# New disposable Steam fixtures only; no shutdown or live Steam changes.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if (( $# != 2 )); then
    echo 'Usage: bash scripts/test-launch-gate.sh SOURCE_BASE FAST_BASE' >&2
    exit 1
fi
source_base=$(realpath -e -- "$1")
fast_base=$(realpath -e -- "$2")
for path in "$source_base" "$fast_base"; do
    case "$path" in *'"'*|*\\*|*$'\n'*|*$'\r'*) echo 'Unsupported fixture path'; exit 1;; esac
done
root=$(mktemp -d -- "$source_base/cacheshift-gate-test-root.XXXXXXXX")
destination=$(mktemp -d -- "$fast_base/cacheshift-gate-test-cache.XXXXXXXX")
state=$(mktemp -d -- "$fast_base/cacheshift-gate-test-state.XXXXXXXX")
move=$(mktemp -d -- "$fast_base/cacheshift-gate-test-move.XXXXXXXX")
chmod 700 -- "$root" "$destination" "$state" "$move"
offline="$root/disconnected"
config_dir="$root/userdata/123/config"
mkdir -p -- "$config_dir" "$root/steamapps/common/GateCandidate" "$move/steamapps/common"
chmod 700 -- "$config_dir"
printf '"libraryfolders" { "1" { "path" "%s" } "2" { "path" "%s" } }\n' "$offline" "$move" > "$root/steamapps/libraryfolders.vdf"
printf '"AppState" { "appid" "999900001" "name" "GateCandidate" "installdir" "GateCandidate" }\n' > "$root/steamapps/appmanifest_999900001.acf"
config="$config_dir/localconfig.vdf"
printf '"UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" { "999900001" { "LaunchOptions" "%%command%%" } } } } } }\n' > "$config"
chmod 600 -- "$config"
before=$(sha256sum -- "$config")
options=(--account 123 --backend vkd3d --destination "$destination" --reserve-gib 1)
run() { cargo run --locked -p cacheshift-cli -- --steam-root "$root" "$@"; }
echo "Synthetic root: $root"
echo "Cache destination: $destination"
echo "Private state: $state"
echo "Synthetic move destination: $move"
output=$(run launch-stage 999900001 "${options[@]}" --state-parent "$state" --approve-private-backup)
printf '%s\n' "$output"
grep -Fxq 'Private launch stage: 999900001 | Prepared' <<< "$output"
workspace=$(sed -n 's/^Workspace: //p' <<< "$output")
[[ $workspace == "$state"/cacheshift-launch-stage.* && -d $workspace && ! -L $workspace ]]
bundle_before=$(sha256sum -- "$workspace"/*)
gate() {
    if output=$(run launch-apply-check 999900001 "${options[@]}" --workspace "$workspace" "$@"); then rc=0; else rc=$?; fi
    printf '%s\n' "$output"
}
assert_current() {
    grep -Fxq 'Retained copy verified: true' <<< "$output"
    grep -Fxq 'Current source verified: true' <<< "$output"
    grep -Fxq 'Inventory verified: true' <<< "$output"
    grep -Fxq "Known offline library: $offline" <<< "$output"
}
for variant in missing wrong duplicate exact; do
    case "$variant" in
        missing) ack=();;
        wrong) ack=(--ack-offline-library "$offline/wrong");;
        duplicate) ack=(--ack-offline-library "$offline" --ack-offline-library "$offline");;
        exact) ack=(--ack-offline-library "$offline");;
    esac
    gate "${ack[@]}"
    assert_current
    if [[ $variant == exact ]]; then
        grep -Fxq 'Exact offline acknowledgement: true' <<< "$output"
        if [[ $rc == 0 ]]; then
            grep -Fxq 'Launch application gate: 999900001 | ObservedReady' <<< "$output"
        else
            [[ $rc == 2 ]]
            grep -Eq 'Launch application gate: 999900001 \| (Blocked|RuntimeUnverified)$' <<< "$output"
        fi
    else
        [[ $rc == 2 ]]
        grep -Fxq 'Exact offline acknowledgement: false' <<< "$output"
        grep -Eq 'Launch application gate: 999900001 \| (Blocked|RuntimeUnverified|OfflineAcknowledgementRequired)$' <<< "$output"
    fi
    echo "PASS: $variant offline acknowledgement"
done
mkdir -p -- "$offline/steamapps"
gate --ack-offline-library "$offline"
[[ $rc == 2 ]]
grep -Fxq 'Launch application gate: 999900001 | Stale' <<< "$output"
rmdir -- "$offline/steamapps" "$offline"
echo 'PASS: returning library invalidates stage'
# Simulate Steam Move Install for the disposable app only. Registration existed
# at staging time and its account-config location remains unchanged.
mv -- "$root/steamapps/common/GateCandidate" "$move/steamapps/common/"
mv -- "$root/steamapps/appmanifest_999900001.acf" "$move/steamapps/"
gate --ack-offline-library "$offline"
[[ $rc == 2 ]]
grep -Fxq 'Launch application gate: 999900001 | Stale' <<< "$output"
echo 'PASS: game installation move invalidates stage'
[[ $before == "$(sha256sum -- "$config")" ]]
[[ $bundle_before == "$(sha256sum -- "$workspace"/*)" ]]
[[ -z $(find "$destination" -mindepth 1 -print -quit) ]]
echo 'PASS: source configuration and retained stage unchanged; cache destination empty'
echo 'All seven gate checks passed. Synthetic data retained.'
