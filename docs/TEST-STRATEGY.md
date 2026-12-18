# Test strategy and release gates

## Fixture and unit tests

- Valve KeyValues: quoted spaces, escaped quotes/backslashes, nested keys, duplicate/unknown keys, comments, malformed and truncated files. Parse/serialize without silently changing unrelated fields.
- Library inventory: native root, multiple active/removable libraries, missing mount, stale directory at old mountpoint, manually registered path, duplicate app IDs, permission failure, unsupported FS.
- Game identity: scope across installations/libraries/account, unknown ID, multiple matches, moved library.
- Planner: deterministic operations, no writes, policy defaults, explicit opt-in, insufficient capacity, cache limit aggregation, unsupported API/tool, existing valid or unexpected symlink.
- Launch options: empty, already-managed, preexisting wrappers, quoted arguments, conflicts, invalid grammar, manual changes, multiple Steam accounts, unsupported syntax. Verify original value preserved.
- Prefix copy: nested files, spaces, non-ASCII, hardlinks, relative/absolute/dangling symlinks, permissions, timestamps and supported xattrs/ACLs. Verify no escaping the source tree; reject unsupported special files.
- Root/host-path rejection, path aliasing and containment, malformed profile, unsafe destination overlap.
- Runtime validation: environment inputs allowlisted; no missing-directory-as-bug inference; cache growth does not imply hit rate.

## Integration and fault injection

Use disposable trees and test mounts only; never a live Steam directory in CI. M3.2 fixture-only archive copying and verification exercises a generated tree; M3.3 tests append-only record transitions, synchronization and simulated missing outcomes in generated trees; live-copy/transaction tests are still gated. See [transaction fixture](TRANSACTION-FIXTURE.md). M3.4a adds read-only [reconciliation](RECONCILIATION-FIXTURE.md) tests of generated fixture observations and conflicts; all recovery writes remain gated. M3.4b adds [switch fixture](SWITCH-FIXTURE.md) tests of non-replacing namespace operations, intent/outcome gaps, backup integrity, collision and guard failures; no live switch or rollback. M3.4c adds [rollback fixture](ROLLBACK-FIXTURE.md) tests of updated and newly created saves, return-copy verification, preserved backup/target/link, interruption boundaries and collision refusal; previous transaction recovery remains gated. M3.4d adds [read-only switch/rollback reconciliation](RECOVERY-RECONCILIATION.md) across all nine controlled boundaries, with journal-gap, stage-conflict, changed-content and replaced-link tests. See [copy fixture](COPY-FIXTURE.md). M4.1 adds synthetic Steam library move observations, including missing/divergent prefixes, duplicate manifests, replaced/offline libraries, a newly registered destination, foreign roots and malformed snapshot refusal. M4.2 adds stable observational ID tests, duplicate prevention, preservation of origin records, exact revision/destination guards, missing/divergent prefix and offline-library refusal, private state directory locks and invalid-history rejection. M4.3 adds exact per-rebind acknowledgement of persistently offline unrelated registrations; missing/extra/duplicate flags, newly offline/returning libraries, and legacy unknown evidence must refuse. No actual Steam Move Install behavior has been validated. Mock process, mount and capacity adapters, supplement with real test filesystem in a controlled Linux VM.

| Test | Expected result |
|---|---|
| Dry run | No filesystem writes, no Steam shutdown, no config changes; compare snapshots. |
| Repeated apply | No duplicate options, links or backups; second apply is verified no-op. |
| Interrupted copy | Source unchanged; staging retained or safely cleaned by explicit recovery. |
| Interrupted after publishing target | Original untouched; both locations identified. |
| Interrupted after source rename | Journal locates backup; safe restoration or completion, no blind deletion. |
| Interrupted after linking | Validate resolved mount and other operations before recovery. |
| Steam starts mid-operation | Detect/recheck, stop further work, preserve valid data. Document residual process-race limitations. |
| Removable drive disconnects | Refuse writes to replacement/unmounted paths. |
| Capacity changes | Abort without clobbering source; preserve staging/recovery evidence. |
| Unexpected user symlink/config edit | Conflict; no overwrite. |
| Integrity failure | Refuse link switch; report mismatch. |
| Rollback after newer saves | Return current prefix, retain historical snapshot and NVMe copy; compare new save bytes. |
| Changed launch options after migration | Refuse blind overwrite; scoped conflict resolution. |
| Missing provenance for adoption | No historical rollback falsely offered. |
| Steam Move Install / external library relocation | Stable managed identity, explicit rebind, preserve original transaction and backup, no automatic overwrite of divergent prefixes. See [move scenarios](STEAM-LIBRARY-MOVES.md). |
| Batch mixed success | Per-game transaction states; no cross-game damage. |
| Reboot / crash mid-operation | Inspect journal and actual paths; recovery does not assume last recorded step completed. |

## Manual compatibility and UI test

- Arch/CachyOS, native Steam and a disposable Proton game prefix; ext4 -> Btrfs and Btrfs -> ext4 test cases, including insufficient space.
- Confirm effective runtime path and environment; launch normally, exit, relaunch same session, reboot and retest; record cache bytes, timestamps and inode identity; compare repeated same-area load timings without claiming causation.
- Observe HDD read latency/utilization and memory pressure separately; compare against baseline.
- Verify GUI keyboard access, system/light/dark themes, progress, cancellation at safe points, confirmation, stale plans and recovery screens.
- Validate actual PoE2 configuration read-only; only test adoption with user's explicit consent. Do not assume previously copied cache is usable.
- Package installation/uninstallation must not remove managed prefixes, backups or caches without explicit request.

## Release checklist

- [ ] Rust workspace formatting, Clippy and unit tests pass.
- [ ] Integration and failure injection pass on supported filesystems.
- [ ] Current Steam/Proton/cache variable behavior verified against upstream.
- [ ] Read-only inventory confirmed on two real systems if possible.
- [ ] Disposable real prefix migration and current-state rollback verified.
- [ ] Steam process and mount race checks tested/documented.
- [ ] Account-scoped config preservation and conflict detection tested.
- [ ] GUI and CLI execute same core plans.
- [ ] Backup cleanup explicit; preserve new saves during rollback.
- [ ] No daemon/telemetry; optional internet behavior off by default.
- [ ] README/support matrix, security reporting and troubleshooting current.
- [ ] Repository and package names checked; publishing approved by owner.

M5.1 adds tests for allowlisted literal cache controls including VKD3D disable, modern/legacy DXVK separation, missing and aliased paths, broad-root refusal, bounded metadata and skipping nested mount/link boundaries. See [shader diagnostics](SHADER-DIAGNOSTICS.md).

M5.2 tests explicit synthetic process evidence: matching UID and stat start time including parentheses in the process name, matching AppID and install path, conflicting markers, bounded environment and duplicated keys, invalid path masking, literal comparison, and unrelated variable exclusion. No running process is modified.

M5.3 tests unique inode/metadata/byte comparison, hard-link name-count versus inode-count differences, no deltas on partial/replaced/moved/missing roots, valid bounded imported snapshots and refusal of invalid schema, symlinks, oversized files and inconsistent byte summaries. Imported paths are not traversed.

M5.4 tests deterministic target naming across library moves and account/root scope, candidate previews without directory creation, collision and overlap refusal, offline destination refusal, explicit disable/fast override preservation, unrelated literal assignment review, profile/application gates, other DXVK generation conflicts and possible fast default preservation.

M5.5 tests scoped quoted-value spans with BOM, CRLF, Unicode, comments and escaped arguments, duplicate/missing path refusal, unsafe/disabled/conflicting assignment refusal, descriptor file guards, completed synthetic apply/restore, two controlled boundaries, and preservation of an intervening unrelated-app edit. No live config transaction or restart authorization.

M5.6 tests two simultaneous literal insertions, absent-field insertion and no-op, missing/duplicate app and unsafe field refusal, owned regular-file reads, changed-content and inode detection, symlink/hard-link/permission/size refusal. The synthetic HDD-to-SSD launch-preview script runs five end-to-end cases and compares the VDF SHA-256 and empty destination after every invocation.

M5.6 refinement explicitly tests rejection of group/world-writable configuration directories, then successful read-only observation after making the synthetic directory private. The integration fixture verifies its own modes/UID before running.


M5.7 tests bounded initial-environment reads and runtime status precedence, config-volume advisory capacity arithmetic, same supported writable mount and stale/external mount refusal, and the distinction between hard blocks, runtime uncertainty, inventory uncertainty and completed observations. On a real host, validate standalone runtime-check, existing PoE2 no-op and a synthetic candidate with Steam running and normally closed. No real configuration edits; compare pre/post synthetic hashes and empty destination.


M5.8 tests all six preparation boundaries, original retained byte-for-byte, tampered/recreated payloads, record gaps and malformed records, unexpected files and nonblocking cooperative-lock conflicts. The cross-filesystem script exercises all six CLI preparation/inspection statuses on each specified volume and verifies retained file SHA-256 integrity before and after inspection, plus an intentional corruption in a generated staged file. No live Steam data, source switch or recovery writes.


M6.1 tests SHA-256, bounded record encoding/decoding, overlap checks and private retained bundle verification including incomplete records, scoped exact patch reconstruction and tampering. The production-data staging CLI regression uses a newly generated synthetic Steam root on the HDD and separate fast destination/state on the SSD, verifies consent and no-op/refusal, mode-0700/0600 copies, current review, stale source and corrupt retained copy. It never applies changes to Steam or creates a proposed cache directory.

- M6.2: pure gate state/acknowledgement tests and protected desktop identity/no-shutdown-consent tests. Run `scripts/test-launch-gate.sh SOURCE_BASE FAST_BASE` on real supported volumes to verify acknowledgement, returning library, external install move and private-data preservation. No CI or regression invokes normal Steam shutdown.

- M6.2.1: synthetic process tests cover the portal mount/parent/UID checks, client wrapper versus game wrapper in the same service, missing inner client, changed ancestry and game marker refusal. The actual closed-runtime and consent-gated shutdown behaviors require renewed CachyOS validation; CI never sends a real shutdown request.

- M6.3a: unit test descriptor-relative exchange identity and consent refusal; run `scripts/test-launch-commit.sh SOURCE_BASE FAST_BASE` with closed Steam on real supported volumes for the integrated production-stage/gate fixture, five journal boundaries, inspection non-mutation and intervening edit preservation. No existing Steam root accepted.
