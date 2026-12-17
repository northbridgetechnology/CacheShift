# M5.5 — Disposable launch-option edit and restoration

The command does not accept a Steam root, account, app ID, existing config file, launch option or cache path. It only generates a synthetic localconfig.vdf for AppID 999900001 and inserts a fake VKD3D cache assignment. The fake path is never created.

Run unprivileged and supply an existing canonical user-owned mode-0700 directory on the filesystem to test. For example:

```sh
PARENT=$(mktemp -d "$HOME/.local/share/cacheshift-launch-test.XXXXXXXX")
for SCENARIO in round-trip after-backup after-apply conflict; do
    cacheshift launch-fixture --parent "$PARENT" --scenario "$SCENARIO"
    echo "Exit code: $?"
done
```

Every command reserves a new mode-0700 workspace and retains it. Files are created exclusively with mode 0600. A specific, unique existing quoted LaunchOptions value is located using byte ranges from the shared bounded KeyValues parser; BOM, CRLF, neighboring apps, comments and all bytes outside that value are unchanged. The decoded original launch string and known existing controls are retained while inserting one literal assignment; unsupported or unknown assignments, disabled relevant controls, duplicate settings and ambiguous fields are refused. The selected quoted token is re-escaped, not guaranteed to retain its original encoded spelling. No shell command is executed.

| Scenario | Expected status | Exit |
| --- | --- | --- |
| round-trip | Restored; active file equals exact original backup | 0 |
| after-backup | BackupOnly; original still active | 2 |
| after-apply | AppliedOnly; edited active, original retained | 2 |
| conflict | ConflictRetained; simulated unrelated-app edit remains active | 2 |

The initial backup, staged files and checkpoints are individually synchronized. Linux renameat2 EXCHANGE swaps two existing names within the open workspace directory; no replacing-rename fallback. Both sides are verified after each exchange and retained. The active file and original backup are observed against earlier metadata and bytes before rollback. Any observed intervening configuration change blocks full-file restoration; no attempt to merge even an unrelated app's edit. Errors exit 1 and retain the workspace if reserved.

The files ending in .exchange.vdf retain the opposite side of the completed exchange (e.g. apply.exchange.vdf holds the retired original after apply, restore.exchange.vdf holds the edited version after successful restore). Checkpoint filenames describe completed observations, not independently sufficient recovery evidence. There is no restart/recovery executor.

Limitations: generated data only; no live localconfig.vdf edit, no application of shader-plan outputs, no actual cache-path creation, no Steam shutdown, no production concurrency exclusion, no complete metadata/ACL/xattr/mount/race or power-loss guarantee. The fresh private workspace and descriptor-relative operations reduce risk but do not provide compare-and-swap semantics for a hostile concurrent same-UID writer. No automatic cleanup.
