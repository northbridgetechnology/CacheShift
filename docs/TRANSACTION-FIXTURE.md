# M3.3 — Disposable transaction journal

**Development-only.** This is a journaled synthetic copy, not a prefix migration, publication, rollback or recovery command. No existing Steam prefix can be supplied. Use the same isolated HDD and SSD/NVMe test parents as [copy-fixture](COPY-FIXTURE.md).

```sh
cacheshift transaction-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

Fresh private workspaces are generated for every run. Both remain on all handled outcomes. The destination workspace contains a private `journal/` directory. The journal consists of individually published, versioned JSON records:

| Record | Meaning |
| --- | --- |
| `01-intent.json` | Generated source and workspace entries synchronized; exact workspace paths, observed mount/device/inode evidence, source prefix identity and current UID recorded. |
| `02-copy-started.json` | Intent to create the new fixture copy recorded before running the copy backend. |
| `03-copy-verified.json` | Copy and basic verification succeeded, target regular files and ordinary directories synchronized, source and copied snapshots rechecked. |

Each record is staged with mode 0600, synchronized, published without clobbering an existing record, and followed by file/directory synchronization. Newly created workspace directory entries and source/target directory entries are synchronized. A write or sync error stops subsequent steps; both workspaces are retained. A crash early in setup may leave workspaces without an intent record. A crash during record publication may leave a pending temporary file or uncertain persistence; no previous record is overwritten. There is no power-loss guarantee or tested hardware flush guarantee.

## Controlled interruption tests

```sh
cacheshift transaction-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-intent

cacheshift transaction-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent --stop-after after-copy
```

The first stops after recording intent without creating a copy; the second stops after the copy, synchronization and observed verification but before recording the successful outcome. Both intentionally return exit code 2. They simulate missing later journal records, not a real power loss. An actual error returns exit 1 with retained workspace paths when available. Successful recorded verification returns exit 0.

Inspect a returned journal path without writing:

```sh
cacheshift journal-inspect --journal /path/to/cacheshift-copy-dst.ABCDEF/journal
cacheshift journal-inspect --journal /path/to/cacheshift-copy-dst.ABCDEF/journal --format json
```

Exit 0 means the complete sequence is recorded, exit 2 means an incomplete sequence is recorded, exit 1 means no valid sequence could be read. The reader checks private directory and regular-file ownership/modes, bounded JSON, schema, sequence and identical intent across records. It reads only fixed journal record names; recorded paths are displayed as evidence, never used to perform filesystem operations. Inspection does not reconcile actual source/copy state or authenticate records against malicious same-user modification. It cannot tell whether a copy that has no verification record succeeded, failed or is missing. Even a complete record is historical evidence, not proof that the data remains unchanged.

## Remaining gates

A journal is not a live migration authorization. No symlink switch, backup rename, deletion, resume, rollback, runtime clearance or Steam configuration operation exists. Actual mount/identity reconciliation after a crash, descriptor-relative race-resistant operations, file/metadata fidelity beyond the copy fixture's observed fields, real crash/reboot tests and safe current-state rollback are required before a real prefix migration. Keep all workspaces until explicit cleanup.

## Subsequent development

All three controlled boundary scenarios and 31 automated tests passed on CachyOS using ext4 HDD and Btrfs NVMe fixture parents. M3.4a adds the separate read-only [journal-reconcile](RECONCILIATION-FIXTURE.md) command. The journal inspector retains its recorded-state-only behavior. No actual crash or recovery has been validated.
