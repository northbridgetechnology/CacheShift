#!/usr/bin/env bash
# Create a tiny isolated Steam-shaped fixture on two user-selected filesystems.
# No live Steam files are read or changed by the fixture setup.
set -euo pipefail

if [[ $# != 2 || $EUID == 0 ]]; then
    echo "Usage (as your normal user): bash scripts/test-preflight-fixture.sh HDD_PARENT SSD_PARENT" >&2
    exit 1
fi

repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo"
source_parent="$(realpath -e -- "$1")"
target_parent="$(realpath -e -- "$2")"
if [[ ! -d "$source_parent" || ! -d "$target_parent" || ! -w "$source_parent" || ! -w "$target_parent" ]]; then
    echo "Choose existing, user-writable parent directories." >&2
    exit 1
fi
if [[ "$(stat -c %d -- "$source_parent")" == "$(stat -c %d -- "$target_parent")" ]]; then
    echo "Choose different filesystems for the HDD and SSD fixture." >&2
    exit 1
fi

fixture="$(mktemp -d -- "$source_parent/cacheshift-preflight.XXXXXXXX")"
destination="$(mktemp -d -- "$target_parent/cacheshift-preflight.XXXXXXXX")"
app=999900001
prefix="$fixture/steamapps/compatdata/$app"
mkdir -p -- "$prefix/pfx/drive_c" "$prefix/pfx/dosdevices" "$fixture/steamapps/common/CacheShift Fixture"
printf 'CacheShift disposable fixture save\n' > "$prefix/pfx/drive_c/demo-save.txt"
ln -s ../drive_c "$prefix/pfx/dosdevices/c:"
ln -s / "$prefix/pfx/dosdevices/z:"
printf '"libraryfolders" { }\n' > "$fixture/steamapps/libraryfolders.vdf"
cat > "$fixture/steamapps/appmanifest_$app.acf" <<'MANIFEST'
"AppState"
{
    "appid" "999900001"
    "name" "CacheShift Preflight Fixture"
    "installdir" "CacheShift Fixture"
    "SizeOnDisk" "0"
}
MANIFEST

before="$(sha256sum -- "$prefix/pfx/drive_c/demo-save.txt")"
args=(--steam-root "$fixture" preflight "$app" --destination "$destination" --reserve-gib 1)
printf '\nFixture Steam root: %s\nFixture destination: %s\n\n' "$fixture" "$destination"

status=0
cargo run --locked -p cacheshift-cli -- "${args[@]}" || status=$?

if [[ -L "$prefix" || ! -d "$prefix" || "$(sha256sum -- "$prefix/pfx/drive_c/demo-save.txt")" != "$before" ||
      "$(readlink -- "$prefix/pfx/dosdevices/c:")" != "../drive_c" ||
      "$(readlink -- "$prefix/pfx/dosdevices/z:")" != "/" ||
      -n "$(find "$destination" -mindepth 1 -print -quit)" ]]; then
    echo "ERROR: Expected untouched fixture state changed!" >&2
    exit 1
fi
echo "Fixture save, literal symlinks and empty destination verified unchanged."
printf 'Preflight exit code: %s\n' "$status"
echo "Fixture directories retained for repeat testing."
printf 'Repeat: cargo run --locked -p cacheshift-cli --'
printf ' %q' "${args[@]}"
printf '\n'
exit "$status"
