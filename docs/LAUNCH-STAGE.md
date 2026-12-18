# M6.1 — Private staging of a real launch optimization

CacheShift can now prepare a scoped launch-option change against a real native
Steam installation, while leaving Steam's active configuration and all game
data unchanged. This is a production-data staging milestone, **not live
apply or migration**.

## Privacy and consent

The original and proposed files are **complete account localconfig.vdf
copies**. They can include private settings and other apps' launch arguments.
Do not upload them, attach them to issue reports, put them in a Git repository,
or share them. No raw VDF bytes or unrelated launch values are emitted by the
CLI. The explicit `--approve-private-backup` flag authorizes those private
copies only. The Steam account must be explicitly selected with `--account`.

Use a new mode-0700 user-owned state parent outside all Steam libraries and
proposed cache locations; state files are mode 0600. The state parent must be
on a supported writable ext4/Btrfs/XFS/F2FS filesystem with advisory
headroom: original size plus the maximum 8 MiB proposed file plus 64 MiB
reserve. The cache destination has its own independent planner reserve.
No destination tree is created. Retain all transaction files until a future
explicit user-approved cleanup operation.

```sh
STATE=$(mktemp -d "$HOME/.local/share/cacheshift-stage.XXXXXXXX")
chmod 700 "$STATE"
cacheshift launch-stage APP_ID --account ACCOUNT_ID --backend vkd3d \
    --state-parent "$STATE" --approve-private-backup
# Review the exact Workspace path printed by staging. Repeat the same app,
# account, backend, profile, destination and reserve options.
cacheshift launch-stage-review APP_ID --account ACCOUNT_ID --backend vkd3d \
    --workspace /absolute/private/generated/workspace
```

The root and library selection options mirror launch-preview. Existing valid
settings are preserved; no workspace is created for a no-op, unverified patch,
missing consent or missing account.

## Protocol

- Discover a unique current install, verify its ordinary canonical directory,
  regenerate the scoped proposal using the shared preview engine, and
  independently reobserve the complete source and recommendation before writing.
- Reserve a private mode-0700 workspace outside Steam and cache paths. Acquire
  a cooperative exclusive flock, validate its mount and synchronize the parent.
- Create non-replacing owner-only intent, original and proposed files. Each
  file and directory entry is synchronized and verified after creation.
- Reobserve the current user-selected installation, account config and plan
  before writing the completion record. Bind the record to the intent digest,
  file identity, SHA-256, size and metadata. Retain incomplete and failed copies.
- Review acquires a shared cooperative workspace lock and checks exactly four
  retained entries, the intent and completion, file identity and SHA-256,
  and independently regenerates the scoped patch from the retained original.
  It then compares with fresh user-selected discovery and patch observations.
  Recorded paths are evidence only, never treated as paths to open or execute.
- Bind the source evidence to the current Steam root/account/AppID/library,
  install identity, original config parent/file identity and mount, inventoried
  library evidence, declared graphics backend/profile and proposed destination
  ancestor/mount/reserve. A changed observation requires a new transaction.

| Status | Exit | Meaning |
| --- | --- | --- |
| NotApplicable | 0 | No eligible change, no workspace |
| ReviewRequired | 2 | No reliable candidate or source changed before staging |
| Prepared | 0 | Private files and completion recorded; no apply |
| PreparedMatchesCurrent | 0 | Retained stage matches current observations |
| Stale | 2 | Private bundle intact but current observations differ |
| Conflict | 2 | Missing/changed/malformed private evidence |
| Error | 1 | Invalid inputs, unsafe state, I/O/locking or late recheck failure |

Steam can be running for staging, and offline library observations are recorded,
because **only new private copies** are written. This is not runtime clearance
or inventory clearance. Future apply must refuse active/unverified runtime and
resolve offline registrations independently, revalidate all evidence, coordinate
independent writers as far as possible, durably retain original/recovery
material, and obtain its own separate consent. Cooperative workspace locks do
not prevent Steam from starting or changing configuration. Mount IDs and
metadata can change across boots; stale stages are conservatively refused.
No cache dirs, Steam edits, migrations, actual apply, rollback, cleanup or
shutdown are implemented by staging. See [M6.2 gate and optional normal exit](LAUNCH-GATE.md). Synchronization calls and observations do
not prove power-loss durability or authenticity against a same-user writer.

## Validation

```sh
bash scripts/test-launch-stage.sh /path/to/hdd "$HOME/.local/share"
```

This creates a synthetic Steam root (not a user's real Steam configuration),
a separate fast destination, and a private transaction state parent. It
exercises no-consent, disabled/no-op, conflicting options, prepared stage,
matching review, changed source, and corrupted retained proposal. It verifies
source bytes, private modes and retained hashes, and that the cache destination
remains empty. All fixtures are retained. The regular unit tests exercise
private bundle validation without requiring fast hardware.
