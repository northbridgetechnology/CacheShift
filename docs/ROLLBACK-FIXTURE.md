# M3.4c — Disposable current-data rollback

This development command generates new synthetic workspaces, completes the verified switch, simulates game progress in the destination, and returns **the current destination data**, not the historical backup, to the original source filesystem. Never supply live Steam paths. No prior journal or switched prefix is accepted for writes.

```sh
cacheshift rollback-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

The synthetic original starts at the source `prefix/`. The switch retains `prefix.backup/` and creates a link to the destination `prefix/`. Using fixed descriptor-relative directory components in the generated destination, the test appends new content to the existing hard-linked synthetic save and exclusively creates another save file; it synchronizes and rechecks these updates. The historical backup is not used as the return-copy source.

The rollback copies the current destination into the absent source-side `prefix.rollback-staging/`, verifies observed content, metadata, symlinks and hard-link topology, synchronizes the copy and records verification. The existing exact source link is renamed without replacement to `prefix.retired-link`; the staging directory is renamed without replacement to the absent `prefix/`. The old link, historical backup and current NVMe copy are retained. The restored prefix is an ordinary directory on the source filesystem, with both newer save hashes and current hard-link topology verified.

A separate private `rollback-journal/` records:
1. Intent with historical and current observed manifests and namespace identities.
2. Verified return copy (including staging inode/device).
3. Intent to retire the original link.
4. Observed retired link.
5. Intent to restore the ordinary directory.
6. Observed restored directory.
7. Final verified rollback.

Each record is separately published without replacement and synchronized. The source workspace descriptor is used for both non-replacing namespace renames; its directory is synced after each. Workspace mounts, namespace identities, historical backup and current destination snapshots are rechecked. No cleanup or deletion occurs. Reported save SHA-256 hashes distinguish original, updated and restored content. The updated original save and its hard-linked alias are checked, including a newly created save file. Record hashes are observed evidence, not authenticated data.

## Controlled interruption tests

```sh
cacheshift rollback-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-intent
cacheshift rollback-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-return-copy
cacheshift rollback-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-link-retired
cacheshift rollback-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-restore
```

| Stop | Last recorded stage | Observed state | Exit |
| --- | --- | --- | --- |
| none | RollbackVerified | PrefixRestored | 0 |
| after-intent | RollbackIntentRecorded | LinkActive | 2 |
| after-return-copy | ReturnCopyVerified | LinkActive | 2 |
| after-link-retired | RetireLinkIntentRecorded | LinkRetired | 2 |
| after-restore | RestoreIntentRecorded | PrefixRestored | 2 |

The last two stops deliberately omit the next outcome record. A missing original path during a retired-link boundary is expected inside the synthetic workspace only. Both copies and the historical backup remain. Errors return exit 1 and retain known generated paths. Never infer an operation's observed result solely from its recorded stage. These checkpoints do not simulate hardware power loss.

## Remaining release gates

This is not recovery of previously interrupted transactions and cannot apply a rollback to a prior switch. The switch and rollback journals need dedicated read-only reconciliation and persistent device identity before recovery execution; the v1 copy reconciliation command does not interpret later journal types. Complete metadata fidelity, descriptor-relative copy and verification throughout, concurrency protection, runtime clearance, real crash/reboot tests and live-game validation are still required. The return operation is not a single atomic transaction, and synchronization does not prove crash durability. Do not run as root or select Steam libraries as test parents.

The automated fixture tests cover all five boundaries, backup and current-data retention, updated/open-file and new-save verification, hard links, refusal after current destination mutation, guard failure after retired link, and non-replacing namespace collisions.
