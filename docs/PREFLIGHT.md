# M3.1 — Read-only prefix preflight

Preflight is an observation gate, not a runnable migration plan. It covers only new HDD-to-non-rotational prefix relocation candidates. Existing valid links, missing prefixes and already-fast prefixes are left alone. Known infrastructure, invalid or unconfirmed source paths, or a blocked preview are refused. GPU caches and Steam launch settings are not edited.

## Interface

```sh
cacheshift preflight APP_ID --profile balanced
cacheshift preflight APP_ID --profile balanced --format json
```

The command accepts the same destination, reserve, account and library arguments as `plan`. It refuses root and mismatched real/effective/saved/filesystem UIDs. The JSON is schema version 2 (adds runtime_unverified status) and contains a `preview_only: true` flag and `write_authorized: false` regardless of outcome.

| Result | Exit code | Interpretation |
| --- | ---: | --- |
| not_applicable | 0 | No new prefix relocation proposed; no recursive inspection |
| checks_passed | 0 | Implemented observational checks passed in one invocation, **not safe-to-apply authorization** |
| runtime_unverified | 2 | No matching gaming process observed, but some processes could not be inspected; independent read-only checks may complete, **no runtime clearance** |
| blocked | 2 | A known check failed, a gaming runtime was observed, or the process snapshot could not be taken |
| operational error | 1 | Unable to return a complete report, such as unavailable mount inventory |

## Checks

- Fresh M2 preview; standard Steam library/app identity, ordinary canonical installation and prefix paths, ordinary pfx directory.
- No target or ancestor symlinks, no existing target, no overlapping registered library or Steam root, no historical manual backup collision. A future executor must allocate and reserve a unique backup name.
- Source and parent owned by the current user, required owner bits and non-mutating GNU test access checks; same for the nearest destination ancestor. No root or elevation.
- Mount identity from Linux mountinfo, supported ext4/Btrfs/XFS, observed HDD to non-rotational, mount and superblock rw flags, no nested/source mount boundaries. Target mount must agree with preview.
- Point-in-time /proc snapshot checks visible same-user Steam and Wine/Proton process-name prefixes and selected Steam environment variable names. The scanner reports observed active processes and remaining unknown PIDs rather than stopping on the first unknown process. Permission-denied environments are excepted only for a corroborated systemd user manager (matching UID set, name, parent PID 1, expected absolute executable argument and --user argument, exact user init.scope cgroup) or its corroborated sd-pam helper (matching UID, name, parent manager, scope and command line). This exception is disclosed in the result. It is not a generic name allowlist, and a readable Steam environment marker still blocks. Other uninspectable processes produce runtime_unverified when no harder blocker exists; only confirmed disappearance or zombie/dead state is skipped. M6.2 also narrowly corroborates permission-denied KDE compositor, KDE authorization agent and document-portal FUSE-helper identities using exact package invocation, service cgroup, UID, ancestry and repeated process identity; unmatched processes remain unknown. M6.2.1 narrows privileged FUSE corroboration to the document portal’s exact observed fuse.portal mount, setuid package, UID set, helper mount argument and trusted direct parent; a bare helper invocation alone is insufficient. Unverified runtime is not itself evidence Steam is running. See [launch gate](LAUNCH-GATE.md). No generic desktop process name allowlist or environment permission bypass is used. Reports PIDs only, never command lines or environment values. No process is signaled. This heuristic is conservative and is not exclusive access or comprehensive runtime detection.
- If structural checks pass and the runtime snapshot completes without an observed gaming process, inspect the source tree using symlink metadata even when individual runtime observations are unknown. These are independent read-only checks, not a consistent snapshot or permission to copy. Count apparent bytes conservatively, require owner readability, reject foreign ownership/device, special files and observed external regular-file hard links. Inspect literal symlink targets without recursing into them under stable path conditions; Wine drive-letter symlinks are expected.
- Re-estimate capacity with apparent bytes + 10% + 256 MiB + the chosen reserve and fresh GNU df available bytes. This counts hard-linked names separately, which can overestimate. Recheck path identities, mounts, absence of target/known backup collision and runtime snapshot. A runtime_unverified result persists even if the second snapshot is clear; a hard blocker at any point overrides it.
- Existing data and configurations remain untouched. Read-only inspection may update filesystem-managed access timestamps.

## Deferred safety gates

The report does not grant write authorization. It does not check actual read/write/copy fidelity for all entries, ACLs, xattrs, immutable flags, quotas, free inodes, filesystem-specific metadata, symlink semantics after relocation or a stable byte-for-byte source snapshot. Enumeration and path-based checks are subject to races; future execution must use race-resistant path handling, verify process/mount state and source data again, handle disconnects and interruption, preserve literal symlinks and metadata, journal each step, verify copies, and retain original data. A failed or unresolved runtime check must never be silently bypassed by an executor. The preflight process heuristic does not establish complete runtime exclusion; future write authorization needs an explicit, target-scoped runtime safety design. DO NOT use this report as a shell migration script.

## Validation

Unit tests exercise capacity limits/overflow, ordinary files, internal and external hard links, symlinks (including a link to / and a dangling link), special files, refused paths, nested/read-only mounts and mocked process evidence (including permission-denied session-manager and PAM-helper identification, incorrect scope/command line, active plus unknown processes, and missing environment on a still-visible PID). Tests also verify that runtime uncertainty permits independent read-only metadata inspection, but a hard blocker prevents entry, and a later clear snapshot does not erase earlier uncertainty. Tests use disposable directories only. Real-device candidate checks, process/mount races and all write-capable operations require additional validation before implementation of apply. Follow [the test strategy](TEST-STRATEGY.md).

### Real-device disposable fixture

From the repository root, choose an existing user-writable parent on the HDD and another on the SSD/NVMe (not the live game directory):

```sh
bash scripts/test-preflight-fixture.sh /path/to/hdd /path/to/ssd
```

The script creates unique, tiny directories, a synthetic AppID, one test save and Wine-shaped literal links. It invokes CacheShift against the isolated Steam-shaped root, then verifies the save, links and empty destination are unchanged. It prints a repeat command and retains the fixture directories for explicit later cleanup. Run once with Steam open to observe a conservative block, and again after voluntarily exiting Steam to test the remaining gates. Uninspectable processes produce runtime_unverified (exit 2) if the independent checks succeed; observed gaming runtimes and unsupported storage remain blocked (exit 2). The test does not launch a game, create a real Proton prefix, or execute a migration.

### CachyOS host validation

A disposable ext4 HDD to Btrfs NVMe fixture on the original investigation host passed the source and destination identity, permission, mount, tree, capacity, mount recheck and path recheck observations (four directories, one regular file and two literal symlinks). Runtime remained explicitly unverified due to protected desktop process environments. This validates the independent read-only checks, not migration authorization.
