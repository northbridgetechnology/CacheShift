#!/usr/bin/env bash
# Run from the repository with one or more existing base directories.
# Creates and retains private synthetic workspaces only.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

if (( $# == 0 )); then
    printf 'Usage: bash scripts/test-launch-preparation.sh BASE [BASE ...]\n' >&2
    exit 1
fi

stops=(after-intent after-backup-before-record after-backup after-stage-before-record after-stage prepared)
statuses=(IntentOnly BackupUnrecorded BackupVerified StageUnrecorded StageVerified Prepared)
exits=(2 2 2 2 2 0)

for base in "$@"; do
    base=$(realpath -e -- "$base")
    parent=$(mktemp -d -- "$base/cacheshift-prepare-test.XXXXXXXX")
    chmod 700 -- "$parent"
    printf '\n=== Private fixture parent: %s ===\n' "$parent"
    for i in "${!stops[@]}"; do
        stop=${stops[i]}
        expected=${statuses[i]}
        expected_rc=${exits[i]}
        printf '\n=== %s | expect %s (%s) ===\n' "$stop" "$expected" "$expected_rc"
        if output=$(cargo run --locked -p cacheshift-cli -- launch-prepare-fixture --parent "$parent" --stop "$stop"); then rc=0; else rc=$?; fi
        printf '%s\n' "$output"
        [[ $rc == "$expected_rc" ]]
        grep -Fxq "Disposable launch preparation: $expected" <<< "$output"
        workspace=$(sed -n 's/^Workspace: //p' <<< "$output")
        [[ $workspace == "$parent"/cacheshift-launch-prepare.* && -d $workspace && ! -L $workspace ]]
        [[ $(stat -c %a -- "$workspace") == 700 ]]
        before=$(sha256sum -- "$workspace"/*)
        if [[ -f $workspace/original.backup.vdf ]]; then
            cmp -- "$workspace/localconfig.vdf" "$workspace/original.backup.vdf"
        fi
        if observed=$(cargo run --locked -p cacheshift-cli -- launch-prepare-inspect --workspace "$workspace"); then rc=0; else rc=$?; fi
        printf '%s\n' "$observed"
        [[ $rc == "$expected_rc" ]]
        grep -Fxq "Disposable launch preparation: $expected" <<< "$observed"
        [[ $before == "$(sha256sum -- "$workspace"/*)" ]]
        printf 'PASS: %s; retained file hashes unchanged\n' "$stop"
    done
    # Tamper only with the final newly generated synthetic stage to verify conflict retention.
    printf '\n=== Controlled staged-file corruption ===\n'
    printf 'synthetic corruption for inspection test\n' > "$workspace/proposed.staged.vdf"
    before=$(sha256sum -- "$workspace"/*)
    if observed=$(cargo run --locked -p cacheshift-cli -- launch-prepare-inspect --workspace "$workspace"); then rc=0; else rc=$?; fi
    printf '%s\n' "$observed"
    [[ $rc == 2 ]]
    grep -Fxq 'Disposable launch preparation: Conflict' <<< "$observed"
    [[ $before == "$(sha256sum -- "$workspace"/*)" ]]
    cmp -- "$workspace/localconfig.vdf" "$workspace/original.backup.vdf"
    printf 'PASS: conflict preserved; original and backup unchanged\n'
    printf 'All six boundaries and conflict inspection passed; workspaces retained: %s\n' "$parent"
done
