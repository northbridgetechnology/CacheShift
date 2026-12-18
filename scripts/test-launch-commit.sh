#!/usr/bin/env bash
# Generated Steam roots only. Steam must be closed; no shutdown is invoked.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if (( $# != 2 )); then
    echo 'Usage: bash scripts/test-launch-commit.sh SOURCE_BASE FAST_BASE' >&2
    exit 1
fi
source_base=$(realpath -e -- "$1")
fast_base=$(realpath -e -- "$2")
source_parent=$(mktemp -d -- "$source_base/cacheshift-commit-test-src.XXXXXXXX")
fast_parent=$(mktemp -d -- "$fast_base/cacheshift-commit-test-fast.XXXXXXXX")
chmod 700 -- "$source_parent" "$fast_parent"
run() { cargo run --locked -p cacheshift-cli -- "$@"; }
args=(--source-parent "$source_parent" --fast-parent "$fast_parent")
if run launch-commit-fixture "${args[@]}"; then
    echo 'FAIL: missing consent accepted'; exit 1
fi
[[ -z $(find "$source_parent" "$fast_parent" -mindepth 1 -print -quit) ]]
echo 'PASS: missing consent creates no fixture'
for pair in 'intent IntentOnly 2' 'replacement-unrecorded ReplacementUnrecorded 2' 'replacement-verified ReplacementVerified 2' 'exchange-unrecorded ExchangeUnrecorded 2' 'completed Completed 0'; do
    read -r stop expected expected_rc <<< "$pair"
    if output=$(run launch-commit-fixture "${args[@]}" --approve-fixture-apply --stop "$stop"); then rc=0; else rc=$?; fi
    printf '%s\n' "$output"
    [[ $rc == "$expected_rc" ]]
    grep -Fxq "Generated launch commit: $expected" <<< "$output"
    root=$(sed -n 's/^Source root: //p' <<< "$output")
    stage=$(sed -n 's/^Stage: //p' <<< "$output")
    journal=$(sed -n 's/^Journal: //p' <<< "$output")
    [[ $root == "$source_parent"/cacheshift-commit-source.* && -d $root && ! -L $root ]]
    [[ $stage == "$fast_parent"/cacheshift-commit-state.*/cacheshift-launch-stage.* && -d $stage && ! -L $stage ]]
    [[ $journal == "$(dirname -- "$stage")"/cacheshift-commit-journal.* && -d $journal && ! -L $journal ]]
    config="$root/userdata/123/config"
    active="$config/localconfig.vdf"
    exchange="$config/cacheshift-apply.exchange.vdf"
    case "$stop" in
        intent) cmp -- "$active" "$stage/original.private.vdf"; [[ ! -e $exchange ]];;
        replacement-*) cmp -- "$active" "$stage/original.private.vdf"; cmp -- "$exchange" "$stage/proposed.private.vdf";;
        *) cmp -- "$active" "$stage/proposed.private.vdf"; cmp -- "$exchange" "$stage/original.private.vdf";;
    esac
    before=$(find "$root" "$stage" "$journal" -type f -print0 | sort -z | xargs -0 sha256sum --)
    if observed=$(run launch-commit-inspect --source-root "$root" --stage "$stage" --journal "$journal"); then rc=0; else rc=$?; fi
    printf '%s\n' "$observed"
    [[ $rc == "$expected_rc" ]]
    grep -Fxq "Generated launch commit: $expected" <<< "$observed"
    [[ $before == "$(find "$root" "$stage" "$journal" -type f -print0 | sort -z | xargs -0 sha256sum --)" ]]
    echo "PASS: $stop and read-only inspection"
done
# Simulate an independent edit in the final generated source only.
printf '\n// synthetic intervening edit\n' >> "$active"
before=$(find "$root" "$stage" "$journal" -type f -print0 | sort -z | xargs -0 sha256sum --)
if output=$(run launch-commit-inspect --source-root "$root" --stage "$stage" --journal "$journal"); then rc=0; else rc=$?; fi
printf '%s\n' "$output"
[[ $rc == 2 ]]
grep -Fxq 'Generated launch commit: Conflict' <<< "$output"
[[ $before == "$(find "$root" "$stage" "$journal" -type f -print0 | sort -z | xargs -0 sha256sum --)" ]]
cmp -- "$exchange" "$stage/original.private.vdf"
echo 'PASS: intervening edit detected and preserved'
for cache in "$fast_parent"/cacheshift-commit-cache.*; do
    [[ -d $cache && ! -L $cache && -z $(find "$cache" -mindepth 1 -print -quit) ]]
done
echo "All seven commit fixture checks passed; all fixtures retained:"
printf '%s\n' "$source_parent" "$fast_parent"
