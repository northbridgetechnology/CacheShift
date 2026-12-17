# M3.4b — Disposable prefix switch

This command generates a new small synthetic prefix using the established HDD and SSD/NVMe fixture parents. It does not accept an existing journal, prefix or Steam root as a write input. It is not a real game migration.

```sh
cacheshift switch-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

Fresh workspaces are retained on every handled outcome. The verified destination is `prefix` inside the generated destination workspace. The original source starts as `prefix` inside the generated source workspace, and is renamed on the same source filesystem to the fixed sibling `prefix.backup`. The source `prefix` name is then a literal absolute symlink to the verified destination `prefix`. The original is not deleted. Both workspaces must be user-owned, private and on the observed supported mounts.

The existing copy journal is completed and observed source and destination snapshots rechecked before switching. A separate private `switch-journal/` records switch intent, observed backup rename, intent to link, observed link installation and final observed verification. Each record contains the original manifest of observed relative entries, SHA-256 regular-file content hashes, literal link targets, hard-link topology, basic metadata, original copy intent and target root device/inode. This is historical observed evidence, not authenticated against malicious same-user changes.

The source workspace is opened as a directory descriptor with final-component no-follow; Linux `renameat2` with `RENAME_NOREPLACE` and descriptor-relative symlink creation use fixed sibling names. Unsupported non-replacing rename is an error; there is no replacing fallback or removal. The source workspace directory is synchronized after each namespace change. The program verifies the renamed original's inodes and content, verifies the literal link target and resolved destination identity, and rechecks the destination's current snapshot and workspace mount/identity guards. The backup root change time may change on rename; non-root inode identities and change times are checked. Both copies remain.

## Controlled stops

```sh
cacheshift switch-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-intent
cacheshift switch-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-rename
cacheshift switch-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-link
```

| Stop | Last recorded stage | Observed state | Exit |
| --- | --- | --- | --- |
| none | SwitchVerified | LinkInstalled | 0 |
| after-intent | SwitchIntentRecorded | OriginalIntact | 2 |
| after-rename | SwitchIntentRecorded | BackupOnly | 2 |
| after-link | LinkIntentRecorded | LinkInstalled | 2 |

After-rename stops after the rename, source-directory sync and observation, but before recording its outcome. After-link stops after creating and checking the link but before recording its outcome. These are controlled stops, not crashes or power-loss tests. Operational errors return exit 1 and retain the generated workspaces when known. Never infer the observed namespace solely from the last recorded stage.

The earlier copy journal remains unchanged. Its v1 journal inspector reads only recorded copy stages; its reconciliation command intentionally treats a missing original or substituted symlink as a conflict. Switch-journal recovery/reconciliation and rollback are future development. No automatic rollback or deletion occurs, even after an error.

## Limits before live migration

Only generated, bounded synthetic fixtures are accepted. Backup and link namespace operations are individually non-replacing but the multi-operation migration is not atomic. Guards and a source workspace descriptor reduce risks but do not exclude same-user path replacement or concurrent data changes; current snapshot observation and synchronized records do not prove crash durability. Full descriptor-relative read/copy and journal handling, persistent mount identities, runtime clearance, real crash/reboot tests, current-state rollback and broader metadata fidelity remain required. Never point the test parents into Steam libraries and never run as root.

Tests cover all four switch boundaries, retained original inode identities and contents, non-replacing collisions, a guard failure after backup rename, destination modification after intent, and source workspace descriptor substitution.

## Subsequent development

M3.4b passed all 41 automated tests and the four real-host CachyOS switch scenarios on ext4 and Btrfs. M3.4c adds a separate [disposable current-data rollback fixture](ROLLBACK-FIXTURE.md) that creates a new switch and simulates newer saves, without accepting prior journals as recovery inputs.
