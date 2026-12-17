# M3.2 — Verified disposable-fixture copy

This is a development test, not a migration command. It writes only newly generated synthetic data, does not call Steam discovery or accept an AppID or existing prefix, and never renames, removes, replaces or symlinks a real game installation or compatibility prefix.

## Run the fixture test

```sh
cargo run --locked -p cacheshift-cli -- copy-fixture \
    --source-parent /path/to/hdd-parent \
    --destination-parent /path/to/ssd-parent
```

Use two **existing ordinary user-owned directories** outside Steam libraries, on distinct observed writable, supported ext4/Btrfs/XFS HDD and non-rotational filesystems. If a drive root is not owned by your user, create an isolated private test parent with mktemp inside a writable directory on that drive. Do not use root or sudo. The fixture command requires at least 16 MiB observed available bytes per parent. It rejects unconfirmed media, external offline mounts, paths with symlink aliases, overlapping/wrong storage tiers and Steam-shaped parents. It requests mode 0700 at directory creation (rather than relying on the umask) and verifies the actual mode before work. It creates two uniquely named private `cacheshift-copy-src.*` and `cacheshift-copy-dst.*` workspaces and retains both on success or error. On abrupt interruption the directories may remain partly populated; nothing is published as a managed prefix. Paths are printed on normal completion or handled copy failures.

The fixture includes nested and empty directories, spaces and Unicode names, regular and empty files, a hard-link pair, relative, absolute and dangling symlinks, differing file modes and known modification timestamps. The absolute link is copied literally, never traversed. The command does not launch Steam or Wine, and is independent of the runtime preflight status because it only creates its own private disposable data. It is not a workaround for runtime clearance of real games.

## Copy and verification

- Check observed selected parent identities and mounts, private workspace ownership and boundaries; recheck at copy/verification boundaries.
- Capture source relative-path tree and entry types, regular-file SHA-256 digests/lengths, literal symlink targets, hard-link topology, UID/GID, mode and mtime (nanoseconds where supported). Reject special files, foreign owners/devices and observed external hard links.
- Use GNU archive cp with explicit preservation of modes, ownership, timestamps, links and xattrs, one-filesystem and no-clobber options into the absent fixture destination. Non-zero exit prevents verification success.
- Independently capture the destination and compare the relative-path entries, hashes, types, logical link relationships and basic metadata. Compare source snapshots including inode identities and ctime to detect observed source changes. Neither comparison depends on inode numbers matching across devices.
- Report the verified observations and the exact fixture directories. A copy mismatch or guard failure returns an error and preserves partial fixtures for investigation. Workspace checks distinguish owner, permission, inode identity, mount identity and nested-mount failures. Never delete or replace a pre-existing directory.

## Limitations before live migration

The fixture engine is path-based and uses GNU cp/sha256sum, not a descriptor-relative transaction executor. Private generated workspaces minimize risk during test runs but do not eliminate same-user races, mount changes or interrupted writes. A source comparison is an observation, not proof of an exclusive snapshot; reads can update filesystem-managed atime. Complete xattr/ACL/security-context verification, sparse allocation, file flags, quota/inode checks, race-resistant path and mount handling, durable synchronization, runtime safety, backup name reservation, journaling, recovery, publishing/link switch and rollback are still required. Preserve all data and do not use the fixture result as live migration authorization.

## Tests

Unit tests cover private workspace reservation and individual guard failures, successful fixture copy, literal drive-letter symlinks, regular content and metadata mismatch, hard-link topology, an already-existing target, external links, special files, pre-copy guard failure, and retained fixture data after simulated post-copy guard failure. CI uses private temporary trees on its own filesystem; the CLI requires distinct HDD and SSD/NVMe parents for the real-device cross-filesystem test. No live Steam data participates.

## Real-host validation

CachyOS: ext4 HDD → Btrfs NVMe, 27 automated tests passed and the generated fixture verified 8 directories, 5 regular files, 3 symlinks, 1 hard-link group and 65,641 logical regular-file bytes. The original failed workspaces had modes 0777 and 0755; explicit 0700 reservation corrected the workspace guard failure. No live data was used. This is not a performance measurement. M3.3 adds a separate [journaled fixture test](TRANSACTION-FIXTURE.md).
