# M3.4a — Read-only fixture reconciliation

This development command compares an existing generated transaction journal with the current filesystem. It supports the v1 records from [M3.3](TRANSACTION-FIXTURE.md). It does not write to the journal, rename a prefix, create a backup, resume, switch a symlink, restore data, or authorize recovery. It is separate from journal-inspect, which only displays recorded state.

Supply both of the original fixture parents explicitly, outside Steam libraries:

```sh
cacheshift journal-reconcile --journal /path/to/cacheshift-copy-dst.ABCDEF/journal \
  --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

The real-device CLI requires distinct observed HDD and SSD/NVMe storage tiers on supported ext4, Btrfs or XFS filesystems. It checks the selected parent identities and mounts, the exact generated direct-child workspace layout, private owned directories, workspace device/inode and recorded mount evidence, source prefix identity, and nested mount absence before reading fixture trees. It refuses unexpected symlinks and special files, foreign owners/devices, external hard links, and expanded fixtures (limited to 64 entries and 4 MiB logical regular bytes). It rechecks journal records, paths, mounts and source/copy snapshots across the observation. Mount IDs can change across remounts/reboots, so a mismatch is conservatively refused; persistent device identity and actual crash/reboot recovery remain future work.

| Status | Meaning | Exit code |
| --- | --- | --- |
| MatchingCopyRecorded | Current copy matches current source on observed fields and recorded summary; verified outcome recorded. | 0 |
| MatchingCopyUnrecorded | Current copy matches current source on observed fields, but successful verification was never recorded. Preserve both. | 2 |
| IntentOnlyNoCopy | Intent recorded; source observed, no destination prefix observed. | 2 |
| CopyStartedNoCopy | Copy started; source observed, no destination prefix observed. | 2 |
| Conflict | Recorded and observed states disagree, identity changes, or a safe observation could not complete. | 2 |
| Operational error | Invalid journal, unsafe selection, source or destination parent unavailable, or other initial inspection error. | 1 |

JSON output (`--format json`) includes recorded stage, observation status, optional matching-copy summary, and explicit false values for historical content proof, recovery authorization and live migration.

## Limits

V1 journal intent contains identities, not a historical content hash manifest. Matching two current snapshots cannot prove that either matches its historical state, especially if both were altered identically. A verified record with equal counts does not authenticate the present bytes. Records can be modified by the same user. The path-based implementation does not exclude racing changes or prove crash durability; filesystem reads may update atime. No recovery actions are exposed even for a matching copy. Preserve all workspaces and records.

Tests use generated temporary trees to check all three original journal scenarios, absent copy after start, missing verified copy, unexpected target after intent, content changes, substituted symlinks, wrong parent, mount evidence mismatch, replaced source identity and oversized tree rejection. Actual ext4-to-Btrfs observations are tested separately. M3.4b will exercise backup and prefix switch in newly generated fixtures; M3.4c will test current-state rollback and newer data preservation. Live Steam migrations stay disabled.

## Subsequent development

M3.4a passed real-host CachyOS reconciliation for the three earlier controlled scenarios and all 36 automated tests. M3.4b adds a separate [disposable switch fixture](SWITCH-FIXTURE.md); v1 copy reconciliation intentionally does not interpret that switch journal or authorize recovery.
