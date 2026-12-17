#!/usr/bin/env bash
# Create and retain tiny synthetic Steam library views; never operate on real game paths.
set -euo pipefail
umask 077

if [[ $# != 2 ]]; then
    echo "Usage: bash scripts/test-library-move-fixture.sh HDD_PARENT SSD_PARENT" >&2
    exit 1
fi

check_parent() {
    local p
    p=$(realpath -e -- "$1")
    [[ -d "$p" && -O "$p" && -w "$p" && "$p" != / ]] || return 1
    [[ "$p" != *\"* && "$p" != *\\* && "$p" != *$'\n'* && "$p" != *$'\r'* ]] || return 1
    local ancestor="$p"
    while [[ "$ancestor" != / ]]; do
        [[ "${ancestor##*/}" != steamapps && "${ancestor##*/}" != compatdata && ! -d "$ancestor/steamapps" ]] || return 1
        ancestor=$(dirname -- "$ancestor")
    done
    printf '%s\n' "$p"
}

HDD_PARENT=$(check_parent "$1") || { echo "Unsafe source fixture parent" >&2; exit 1; }
SSD_PARENT=$(check_parent "$2") || { echo "Unsafe destination fixture parent" >&2; exit 1; }
if [[ "$HDD_PARENT" == "$SSD_PARENT" || "$HDD_PARENT/" == "$SSD_PARENT/"* || "$SSD_PARENT/" == "$HDD_PARENT/"* ]]; then
    echo "Choose separate non-overlapping fixture parents" >&2
    exit 1
fi

HDD=$(mktemp -d -- "$HDD_PARENT/cacheshift-move-src.XXXXXXXX")
SSD=$(mktemp -d -- "$SSD_PARENT/cacheshift-move-dst.XXXXXXXX")
chmod 700 -- "$HDD" "$SSD"
echo "Retained source workspace: $HDD"
echo "Retained destination workspace: $SSD"

ROOT="$SSD/fixture-steam"
OLD="$HDD/fixture-library"
NEW="$SSD/fixture-library"
TARGET="$SSD/managed-prefix"
BASELINE="$SSD/move-baseline.json"
STATE="$SSD/tracking-state"
OFFLINE="$SSD/fixture-offline-library"
APP=999900002
GAME="CacheShift Move Fixture"
mkdir -p -- "$ROOT/steamapps" "$OLD/steamapps/common/$GAME" \
    "$OLD/steamapps/compatdata" "$NEW/steamapps/common" "$NEW/steamapps/compatdata" "$TARGET/pfx"
printf '"libraryfolders" { "0" { "path" "%s" } "2" { "path" "%s" } }\n' "$OLD" "$OFFLINE" > "$ROOT/steamapps/libraryfolders.vdf"
printf '"AppState" { "appid" "%s" "name" "%s" "installdir" "%s" }\n' "$APP" "$GAME" "$GAME" > "$OLD/steamapps/appmanifest_$APP.acf"
printf 'Synthetic save\n' > "$TARGET/pfx/save.txt"
ln -s -- "$TARGET" "$OLD/steamapps/compatdata/$APP"

cd -- "$(dirname -- "$(realpath -e -- "$0")")/.."
cli() {
    cargo run --quiet --locked -p cacheshift-cli -- --steam-root "$ROOT" "$@"
}
review() {
    local code output expected_code="$1" state="$2" prefix="$3"
    if output=$(cli move-review --snapshot "$BASELINE"); then
        code=0
    else
        code=$?
    fi
    printf '\n%s\nExit code: %s\n' "$output" "$code"
    [[ "$code" == "$expected_code" ]]
    grep -Fxq -- "Steam library move review: $state" <<< "$output"
    grep -Fxq -- "Prefix continuity: $prefix" <<< "$output"
}

cli move-snapshot "$APP" > "$BASELINE"
review 0 Unchanged SameObservedDirectory

mkdir -m 700 -- "$STATE"
TRACKED=$(cli track-add "$APP" --state-dir "$STATE")
printf '\n%s\n' "$TRACKED"
ID=$(sed -n 's/^Tracking ID: //p' <<< "$TRACKED")
[[ "$ID" =~ ^cs-track-[[:alnum:]]{16}$ ]]
ORIGIN="$STATE/$ID/binding-00000000.json"
ORIGIN_HASH=$(sha256sum -- "$ORIGIN")


# Simulate adding a new registered library and moving only synthetic entries.
printf '"libraryfolders" { "0" { "path" "%s" } "1" { "path" "%s" } "2" { "path" "%s" } }\n' "$OLD" "$NEW" "$OFFLINE" > "$ROOT/steamapps/libraryfolders.vdf"
mv -- "$OLD/steamapps/common/$GAME" "$NEW/steamapps/common/$GAME"
mv -- "$OLD/steamapps/appmanifest_$APP.acf" "$NEW/steamapps/appmanifest_$APP.acf"
mv -- "$OLD/steamapps/compatdata/$APP" "$NEW/steamapps/compatdata/$APP"
review 2 MoveCandidate SameObservedDirectory

if cli track-review "$ID" --state-dir "$STATE"; then
    echo "Expected tracking move review exit 2" >&2
    exit 1
else
    [[ $? == 2 ]]
fi
# No blind exception: the exact persistent offline registration must be acknowledged.
if cli track-rebind "$ID" --state-dir "$STATE" --expect-revision 0 --expect-library "$NEW" --confirm; then
    echo "Offline tracking rebind without acknowledgement unexpectedly accepted" >&2
    exit 1
fi
BOUND=$(cli track-rebind "$ID" --state-dir "$STATE" --expect-revision 0 --expect-library "$NEW" --ack-offline-library "$OFFLINE" --confirm)
printf '\n%s\n' "$BOUND"
grep -Fxq -- "Tracking ID: $ID" <<< "$BOUND"
grep -Fxq -- "Tracking revision: 1" <<< "$BOUND"
grep -Fxq -- "Acknowledged offline library: $OFFLINE" <<< "$BOUND"
grep -Fxq -- "Original library: $OLD" <<< "$BOUND"
grep -Fxq -- "Recorded library: $NEW" <<< "$BOUND"
[[ "$(sha256sum -- "$ORIGIN")" == "$ORIGIN_HASH" ]]
cli track-review "$ID" --state-dir "$STATE"

# Retain the link while simulating a missing and then a divergent new prefix.
mv -- "$NEW/steamapps/compatdata/$APP" "$NEW/steamapps/compatdata/$APP.retained-link"
review 2 MoveCandidate Missing
mkdir -- "$NEW/steamapps/compatdata/$APP"
printf 'Other synthetic save\n' > "$NEW/steamapps/compatdata/$APP/save.txt"
review 2 MoveCandidate DifferentObservedDirectory

# A stale revision cannot overwrite the earlier observation.
if cli track-rebind "$ID" --state-dir "$STATE" --expect-revision 0 --expect-library "$NEW" --confirm; then
    echo "Stale tracking revision was unexpectedly accepted" >&2
    exit 1
fi
[[ "$(sha256sum -- "$ORIGIN")" == "$ORIGIN_HASH" ]]
echo "All four synthetic library-move observations matched expectations."
echo "Stable tracking identity, original record and reviewed binding preserved."
echo "Unacknowledged offline rebind refused; exact acknowledged offline path recorded."
echo "Fixture workspaces retained. No real Steam library or game was modified."
