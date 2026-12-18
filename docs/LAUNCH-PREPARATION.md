# M5.8 — Durable synthetic launch transaction preparation

This milestone is **fixture-only**. No game or Steam root, existing configuration,
account, existing launch string or real cache path can be supplied to the
write-capable command. The inspector accepts only a retained generated
launch-preparation workspace, not a configuration filename. No active
configuration is ever switched, not even the fixture's original file.

Run as the ordinary user and select a fresh, private, owned parent directory.
The preparation workspace is reserved without reuse and explicitly mode 0700.
A cooperating exclusive flock on its directory descriptor prevents another
CacheShift preparation/inspection from acquiring that workspace. A later
inspector uses a nonblocking shared lock. Directory flock is **not** Steam
exclusion and does not prevent another program or same-UID writer from
changing files. It is released when the process exits.

```sh
PARENT=$(mktemp -d "$HOME/.local/share/cacheshift-prepare-test.XXXXXXXX")
cacheshift launch-prepare-fixture --parent "$PARENT" --stop prepared
# Use the exact Workspace path printed by the previous command:
cacheshift launch-prepare-inspect --workspace /absolute/generated/workspace
```

## Preparation sequence

1. Reserve the new workspace, obtain the exclusive lock, recheck parent and
   workspace identity and mount, synchronize the parent directory.
2. Generate original synthetic config with fixed fake AppID and cache path,
   then publish the intent record.
3. Independently read back and verify the exact original backup, then publish
   its completed checkpoint.
4. Independently read back and verify the fixed scoped proposed config,
   then publish its completed checkpoint.
5. Reobserve current original, backup, stage, records and mount before
   publishing preparation completion. Reconcile independently twice.

Each file and record is created exclusively relative to the open workspace
directory with mode 0600, synchronized, then the directory synchronized.
Records contain fixed schema, sequence, workspace device/inode and file
metadata stamps. They contain no launch strings. Incomplete/malformed records
or conflicting observations are not treated as successful preparation; any
remaining file is retained. A record is not proof of authenticity or an
atomic filesystem compare-and-swap. A crash before the intent record exists
is an unverified/conflicting fixture, not a resumable state.

| Stop option | Inspection status | Exit |
| --- | --- | --- |
| after-intent | IntentOnly | 2 |
| after-backup-before-record | BackupUnrecorded | 2 |
| after-backup | BackupVerified | 2 |
| after-stage-before-record | StageUnrecorded | 2 |
| after-stage | StageVerified | 2 |
| prepared | Prepared | 0 |
| malformed, changed, missing/gapped, unexpected data | Conflict | 2 |
| invalid workspace or busy lock | Error | 1 |

BackupUnrecorded/StageUnrecorded mean exact expected synthetic bytes are
currently observed, but the matching verification record is absent. Prepared
means the four records and currently observed payloads match; it is not
permission to switch files or proof of historical content. Inspection
compares exact independently regenerated synthetic bytes, recorded
metadata, current namespace and mount evidence, and two observations.
It refuses record gaps, unexpected entries, changed or replaced content,
unrecognized schema, nonprivate paths, special files, links and busy locks.
No raw config contents are emitted. Ordinary reads can update access times.

## Cross-filesystem regression

```sh
bash scripts/test-launch-preparation.sh /path/to/hdd "$HOME/.local/share"
```

The script creates six fresh fixture workspaces on each supplied filesystem,
checks all outcomes, reopens them using the inspector, compares pre/post
SHA-256 hashes, then intentionally corrupts only the final synthetic staged
file and verifies conflict retention. All workspaces remain for inspection.
Steam may remain open because this is isolated generated data.

## Limits and next gate

No production backup or live file mutation, no runtime exclusion, no
automatic resume/rollback/cleanup, no full ACL/xattr/security-label fidelity,
no guarantee against hostile concurrent changes or real power loss. File and
directory sync calls are verified for success, not tested by a power cut.
Native live optimization also needs reviewed destination creation, retained
backup and transaction identity, fresh discovery and runtime coordination,
safe commit boundaries, recovery observations and explicit consent. Offline
registered library policy remains unresolved for live config transactions.
