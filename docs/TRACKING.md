# M4.2: persistent observational tracking

A game can be tracked explicitly without adopting or managing its data. This is the persistent identity foundation required by ADR-013, not an optimization or live migration engine.

Select a new, dedicated, private (mode 0700), user-owned canonical state directory on a supported local ext4/Btrfs/XFS mount, outside Steam libraries. There is intentionally no automatic state directory creation or default global tracking store in this milestone. Example using a safely reserved private directory:

```sh
STATE=$(mktemp -d "$HOME/.local/share/cacheshift-tracking.XXXXXXXX")
chmod 700 -- "$STATE"
cacheshift track-add 2694490 --state-dir "$STATE"
cacheshift track-list --state-dir "$STATE"
# Use the tracking ID printed by track-add:
cacheshift track-review cs-track-XXXXXXXXXXXXXXXX --state-dir "$STATE"
```

`track-add` writes a new opaque identity and revision zero to the selected state directory. It captures current native Steam scope and app evidence itself; it does not import or claim an unauthenticated user-supplied move snapshot. It refuses a duplicate AppID in the same observed Steam root, even if the library has changed. The original library is preserved in revision zero; the latest library comes from the last observation. IDs do not encode the current library or AppID. Listing is independent of installed Steam and available game libraries; review uses fresh discovery and is read-only.

## Explicit observation rebinding

After a later library move, review the existing ID. A candidate is not proof of data lineage. The operator may explicitly append a new observed binding only when the source and destination observations are inspectable, a unique move candidate exists, the prefix resolves to the same observed directory, and the expected library and revision match:

```sh
cacheshift track-rebind cs-track-XXXXXXXXXXXXXXXX --state-dir "$STATE" \
  --expect-revision 0 --expect-library /path/to/new/SteamLibrary --confirm
```

No writes are made to Steam, the old/new game install, compatdata, launch options, shader caches or backup directories. Different, missing or unverified prefixes, unknown/unverified libraries, unacknowledged offline registrations, changed mount evidence, duplicates, stale revision, an unchanged binding, or an unexpected destination refuse the append. A rejected append does not change the tracking history. Keep all data for manual review.

### M4.3: explicitly acknowledge disconnected unrelated libraries

By default any unresolved library still blocks an observation binding append. A repeatable per-rebind option allows the operator to acknowledge only the exact unrelated registered paths positively classified offline in both the recorded and fresh observations:

```sh
cacheshift track-rebind cs-track-XXXXXXXXXXXXXXXX --state-dir "$STATE" \
  --expect-revision 0 --expect-library /path/to/new/SteamLibrary \
  --ack-offline-library /path/to/disconnected/library-one \
  --ack-offline-library /path/to/disconnected/library-two --confirm
```

Review output lists unresolved libraries and those observed offline in both snapshots. All offline paths must be explicitly listed exactly once; online, unknown, newly absent, newly connected or newly registered offline libraries cannot be waived. Missing or unverified source/destination and divergent prefixes remain blockers. Legacy observations without the explicit offline evidence cannot be used to authorize this exception; review remains available and previous fully observed histories remain readable. The accepted paths are appended to the new tracking record, not globally trusted or silently reused for subsequent moves. The exception changes only CacheShift observation metadata, never Steam registration, prefix contents or live migration authorization. Acknowledging offline libraries does not rule out duplicate games on them.

A new append uses an exclusive cooperative directory lock, private generated directory, non-replacing synchronized record publication, increasing revision and a re-read of prior records and current discovery immediately before publication. Older binding records remain immutable by this workflow. State files contain local paths and filesystem/inode information; keep them private. Readers reject unknown entries, gaps, unsafe file types/permissions, unsupported versions and inconsistent history. A partially published or malformed store requires review, not automatic cleanup. Limits are 512 tracking identities, 128 observations per identity and 64 KiB per record.

The tracking ID persists across normal invocations and library changes. Mount IDs/device evidence can change across reboot or remount; the observation may then be unverified even though the tracking ID persists. The store is not authenticated against same-user changes, and path-based checks do not eliminate all races or prove actual power-loss durability. Real Steam Move Install link handling, process exclusion, adoption/backup provenance, migration and rollback authorization remain outside this preview.

## Validation

The same generated library-move fixture script now also creates a dedicated isolated tracking store, captures revision zero, reviews the synthetic move, appends revision one only with exact expected evidence, checks the ID and origin record hash, refuses a stale revision, and tests explicit acknowledgement of an unrelated synthetic offline library while refusing the default unacknowledged append. It never modifies real Steam paths.

```sh
bash scripts/test-library-move-fixture.sh /path/to/hdd-parent /path/to/ssd-parent
```
