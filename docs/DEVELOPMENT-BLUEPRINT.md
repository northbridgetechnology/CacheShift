# CacheShift — Development blueprint

Baseline **1.0** · 2026-12-17 · Product design approved; implementation not yet validated

## 1. Product requirements

**Purpose:** make performance-sensitive Linux gaming data portable across storage tiers without forcing a game reinstall or wholesale asset migration.

**Primary user:** a Linux gamer with a large HDD-backed Steam library and an SSD/NVMe suitable for selected cache and compatibility data. The application is also useful with multiple SSDs and removable libraries.

**Approved decisions**

- Product and executable: CacheShift / `cacheshift`, MIT, open source.
- Rust CLI (Clap planned) and native egui/eframe GUI sharing one core.
- Arch/CachyOS first; native Steam is the first supported provider. Other distributions and Flatpak Steam require compatibility validation.
- General gaming utility; Steam is the first provider, not a permanent architectural constraint.
- System-following light/dark themes; explicit override; quick and advanced optimization.
- Discover libraries automatically and support manual registration; never reconnect or mount media without the user.
- Graceful Steam shutdown offered only with user approval; no forced termination.
- Backups retained until explicit removal. No automatic save deletion.
- Local built-in profiles first; community profiles later. Offline-first; optional update checks off by default.
- On-demand monitoring only; no service, background collection, or telemetry.
- Routine operation as logged-in user, never sudo.

### User stories

| ID | Story | Acceptance condition |
|---|---|---|
| U01 | Inspect all registered libraries and installed games | Online, offline, invalid and unknown items distinguished; no writes during scanning. |
| U02 | Optimize a game without moving its assets | Preview lists exact operations, destinations, required space, and skipped capabilities. |
| U03 | Preserve existing setup | Prefix data, launch options, external links and backups are not silently overwritten. |
| U04 | Use either CLI or GUI | Same planner, executor, journal, validation and recovery behavior. |
| U05 | Re-run an optimization | No extra links, backups, duplicate launch arguments, or unneeded copying. |
| U06 | Undo a migration safely | Newer saves/settings survive round trip; old original and current data are not confused. |
| U07 | See evidence of cache persistence | Show paths, sample times, sizes, inode observations and runtime evidence without claiming hit rates. |
| U08 | Batch optimize a library | Explicit selection and per-game results; each game has an independent transaction. |
| U09 | Adopt a manually optimized game | Inspect and propose ownership; no migration or rollback invented from unknown history. |
| U10 | Recover after interruption | Journal identifies last durable state, verifies filesystem reality and offers safe recovery. |

### Non-goals for the first release

No modifying game binaries, kernel tuning, GPU overclocking, shader injection, remote shader downloads, game-level FPS boosting guarantees, forced Steam resets, automatic cache deletion, or automatic movement of game assets. Do not enable or disable Steam shader pre-caching globally on behalf of users in the MVP. Diagnose the setting and provide manual guidance instead.

A missing Steam shadercache directory does not itself establish a malfunction. File survival and growth do not establish cache reuse or a performance gain. Storage-tiering cannot bypass a bottleneck when game assets remain on HDD.

## 2. MVP and support matrix

The initial supported write path is native Steam on Arch/CachyOS, an online local POSIX-compatible library, a stable writable SSD/NVMe destination, and a confirmed Proton game. Start with the NVIDIA + DirectX 12 + Proton Experimental case.

| Operation | MVP policy |
|---|---|
| Discovery and analysis | All discovered Steam games; unknown or offline reported without writes. |
| Proton compatibility prefix relocation | Supported once source, identity, mount, stopped processes and destination are validated. |
| NVIDIA driver cache isolation | Opt-in through profile; only with detected NVIDIA driver and compatible runtime; verify effective variables and writes. |
| VKD3D cache relocation | Opt-in only with confirmed applicable game/API and validated installed version behavior. Preserve old data and verify actual filenames; do not assume a legacy cache is consumed. |
| Steam launch-option handling | P0; account-scoped and reversible; only supported syntax/configuration forms modified. |
| Manual optimization adoption | Read-only inspection P0; explicit adoption P0; rollback unavailable for unknown original state. |
| Existing Steam-managed shadercache migration | P1 experimental, independent of driver cache; verify Steam runtime compatibility before enabling. |
| Mesa / DXVK / native games | P1; version-aware validation; conservative read-only or prefix-only behavior when unknown. |
| Flatpak Steam | P1; discovery alone does not establish permission to access/link destination. |
| Alternative providers / actual game relocation | Later, separate design and safety review. |

Profiles:
- **Conservative:** supported Proton prefix relocation; no graphics launch changes.
- **Balanced:** conservative plus applicable, confirmed NVIDIA and VKD3D options with explicit preview.
- **Advanced:** user chooses components; unsupported operations remain blocked regardless of profile.
- **Custom:** local TOML selection, never arbitrary commands or downloaded executable logic.

Quick mode shows recommendations plus a compact preview and explicit Apply. Advanced mode exposes destination, eligible components, reserve, cache ceiling, path conflicts, accounts and backup policy. Both use the same validations; Quick never bypasses safety.

## 3. Architecture

Three initial crates minimize coupling and compile overhead. The larger subsystem names remain modules inside core until each has a reason to become an independent crate.

```
cacheshift-cli (Clap planned)    cacheshift-gui (eframe planned)
             \                  /
              cacheshift-core
        domain / discovery / providers
        steam / storage / graphics
        profiles / planner / preflight
        migration / journal / recovery
        diagnostics / state
             operating system + Steam files
```

- **Domain:** game identity, library/device descriptors, evidence level, capabilities, plan, operations, transaction record and error types.
- **Provider:** read installed games, inspect runtime metadata, describe supported operations. Implement Steam first; avoid exposing Steam-specific details as universal game fields.
- **Steam adapter:** parse Valve KeyValues and ACF (not regex); handle all user-account configurations, launch options, app manifests and library registration.
- **Storage adapter:** mount identity, canonical paths, available bytes, media classification, filesystem feature checks, link/copy semantics; never infer a physical device solely from pathname.
- **Graphics adapter:** versioned capability matrix; collect detected GPU and runtime evidence separately; no API inference solely from use of Proton.
- **Planner:** pure calculation based on a scan snapshot, selected game(s), decisions and profile. No side effects.
- **Preflight/executor:** revalidate the current snapshot, serialize mutations under a local process lock, perform explicitly approved operations.
- **Journal/recovery:** durable intent and step state before mutations, observed outcome after; recovery only after inspecting real filesystem state.
- **Diagnostics:** pure read-only scans plus opt-in timed sampling; sensitive environment variables are allowlisted, never dump credentials.
- **State:** SQLite for structured local inventory, transactions, samples and metadata; TOML for user settings. Durable on-disk transaction manifests with schema versions, not only transient UI state.
- **CLI/GUI:** no direct filesystem mutation; delegate to core. Long-running copies use progress/cancellation at safe boundaries. GUI uses worker jobs, not UI-thread blocking I/O.

### Identity and layouts

Identity is scoped to provider + canonical installation identity + library identity + app ID. Account-specific launch settings additionally include a Steam account identifier. Resolve duplicates, filesystem moves and manually registered libraries before planning; do not assume App ID alone is globally unique. For explicitly managed games, add an opaque persistent identity independent of the current library, with immutable transaction origin and verified library-binding history. External Steam moves require explicit reconciliation before new writes; see [Steam library moves](STEAM-LIBRARY-MOVES.md).

Default XDG locations (overrideable):
```
$XDG_DATA_HOME/cacheshift/                 # defaults to ~/.local/share
  state.db
  games/<managed-game-key>/compatdata/   # never under cache; saves may be present
  transactions/<transaction-id>.json
$XDG_CACHE_HOME/cacheshift/                # defaults to ~/.cache
  games/<managed-game-key>/nvidia/
  games/<managed-game-key>/vkd3d/
$XDG_CONFIG_HOME/cacheshift/               # defaults to ~/.config
  config.toml
  profiles/
$XDG_STATE_HOME/cacheshift/                # defaults to ~/.local/state
  logs/
  recovery/
```

Cache content is replaceable and may be removed by external cache cleanup policies; prefix and recovery data are not. Backups are folder siblings on the source filesystem where feasible, with transaction-specific names, indexed in the persistent state. Managed data may be placed on a different approved filesystem; paths and mount identity are recorded. Report SSD classification as unknown when device mapping is ambiguous (RAID, LVM, encrypted, network or virtual filesystems).

### Plan contract

Plan ID/version; game identity; source snapshot and actual mount IDs; destination root; selected profile/version; expected bytes by filesystem (logical, allocated and conservative copy allowance); predicted reserve; operations in order; per-operation requirements, conflict policy, validation and compensating action; launch-option change preview; skipped operations and reasons; risk flags; user acknowledgement; expiration/revalidation criteria.

Plan is preview-only. Applying a stale plan must fail or require review of a new plan. Paths must be validated again immediately before any mutation. Never execute arbitrary command strings from a profile.

### CLI contract

```
cacheshift scan [--format json]
cacheshift libraries list
cacheshift libraries add <path>
cacheshift games list
cacheshift analyze <appid-or-key>
cacheshift plan <appid-or-key> --profile balanced
cacheshift optimize <appid-or-key> --profile balanced --dry-run
cacheshift optimize <appid-or-key> --profile balanced --apply
cacheshift optimize --library <id> --all --dry-run
cacheshift adopt <appid-or-key> --dry-run
cacheshift status <appid-or-key>
cacheshift monitor <appid-or-key> --interval 2
cacheshift doctor [--format json]
cacheshift backups list
cacheshift rollback <appid-or-key> --dry-run
cacheshift cleanup --dry-run
cacheshift gui
```

CLI's default for mutations is preview; explicit `--apply` plus confirmation when appropriate; machine-readable results and stable exit codes documented before release. Destructive backup removal is a separately named, explicitly confirmed operation, never an automatic side effect. Account or library ambiguities require a qualified key instead of guessing. Commands above are interface targets, not implemented features in the scaffold.

## 4. Safety and detailed migration protocol

### Preflight

1. Validate same user ownership, permission and canonical path containment. Refuse root, unexpected links, overlapping source/destination trees, broken links, ambiguity and destination collisions. Do not traverse links during copy or size estimation unless specifically resolving a validated top-level managed link.
2. Verify registered media is genuinely mounted: compare current mount info, stable filesystem/device identifiers where available and expected relative path. An empty directory at an old mount path is not an online library. Never create or write in an offline mountpoint.
3. Test supported filesystem semantics (symlinks, case sensitivity, metadata, locking); block unsupported environments rather than degrade safety.
4. Verify space for both staging and final copy, rollback, source backup and ongoing cache growth. Initial reserve policy: 50 GiB on performance destination, configurable; report low space separately and explicitly review overrides. Cache ceilings are limits, not reservations; think in aggregate per-game capacity.
5. Detect active Steam, game, Wine/Proton processes and conflicting CacheShift operations; offer graceful shutdown on explicit approval. Wait for processes to exit; fail closed if unreadable or still active. Recheck just before switching.
6. Verify all configuration changes are supported for the selected Steam account and tool. Back up relevant settings, preserve existing raw values, detect modifications since preview.

### Transaction: prefix migration

1. Save durable intent with unique transaction ID, exact paths, device/mount evidence, source identity, backup path, selected user and preflight snapshot. Flush journal and directory metadata at commit boundaries.
2. Copy source to unique staging destination on target filesystem using a metadata-preserving copier. Preserve symbolic links as links, hardlink relationships, permissions, timestamps, and supported xattrs/ACLs. Do not traverse Windows drive mappings or external symlinks. Fail on unsupported special files or semantic mismatch. Verify configuration, file trees, hashes (BLAKE3 planned), link text and relevant metadata; confine the operation to the tree. Check source hasn't changed during copy.
3. Publish verified staging by same-filesystem rename. Never overwrite an existing target. Record durable completion.
4. Rename original source to its unique backup sibling. Install link at original location without replacing unrelated objects. Each rename is atomic where supported; the complete multi-filesystem sequence is **not** atomic, so use recovery records for the gaps.
5. Validate resolved link, target mount, prefix completeness and backup existence. Validate Steam runtime access to the actual target (especially sandbox/container cases); if unable, mark pending runtime validation and keep backup.
6. Commit only applied operations; report pending runtime validation separately. Keep the backup indefinitely until explicitly removed.
7. On failure, stop, do not continue with later writes, reconcile journal against current filesystem, and attempt safe compensation only if identities still match. If uncertain, retain both locations and require guided recovery.

### Transaction: launch options and dedicated caches

- Determine exact per-account app setting, not global configuration. Use version-validated KeyValues editing with raw backup and compare-and-swap; write temp file and replace atomically within the same filesystem.
- Preserve the original string exactly for recovery; do not split arbitrary shell grammar into whitespace tokens. Support only known option forms initially. Detect existing managed keys/wrappers, quoting, conflicting variables, multiple/no launch placeholders and user edits; refuse unsupported cases rather than normalize or overwrite them.
- Prefix a verified environment assignment sequence or owned wrapper only if safe for the existing options; preview raw before/after. Preserve wrappers, arguments, quoting and %command% semantics. No shell evaluation of profiles or metadata.
- Keep Steam shader pre-caching global policy unchanged by default. Inspect runtime environment via selected game PID and actually generated cache paths. If variable support is not confirmed, skip.
- Start NVIDIA cache fresh where appropriate, preserve previous cache data if existing, and use a configurable 20 GiB per-game ceiling initial default. Do not override unrelated environment values without explicit approval.
- For VKD3D, verify current installed version's filename/location semantics and only preserve compatible old caches. A copied legacy file can remain unused; show provenance rather than claim reuse.
- External shader cache relocation (later) is a separate operation; not a prerequisite for private driver cache isolation.

### Rollback and recovery

**Normal rollback is a migration of the current live prefix back to the original filesystem, not simply restoring the old backup.** Stop all conflicting processes, check space and mount, copy current target into source-side staging, verify, preserve the historical backup and current target, switch link to staged current directory, and validate. Old snapshots may be explicitly restored as a separate recovery operation only with clear warning about newer saves. Keep both copies until verified. Launch-option rollback restores the original scoped value only if the current setting still matches CacheShift's recorded applied value; otherwise preserve user changes and show conflict/diff. Do not overwrite the entire Steam configuration file if unrelated settings changed.

For failure before commit, restore source backup only if subsequent live writes have not happened and filesystem state confirms this is safe. Otherwise use current-state rollback or guided recovery. Crash recovery must handle interruption after copying, after backup rename, after symlink creation, during config write and after data changes. Never blindly remove a directory/symlink from a stale journal. Every recovery action checks object identity and mount availability.

### Manual adoption

Detect existing prefix link, actual target, private NVIDIA/VKD3D cache paths, effective launch strings and old backup. Present evidence and exceptions. Offer read-only tracking or explicit adoption of approved components. Do not invent original launch options, prior cache settings or backup lineage. Historical rollback disabled unless exact originals are supplied/verified; a fresh relocation-back plan may still be possible. Never move the user's already working PoE2 setup merely to standardize names.

## 5. GUI design specification

Use a restrained desktop utility style: dark/light follow system, configurable override; cyan accent and neutral surfaces. Text labels accompany status colors and keyboard navigation is supported. Accessibility: visible focus, readable font scaling, no color-only warnings. Native egui UI, not a browser shell.

- Overview: connected/offline libraries, managed vs detected games, storage capacities, warnings and recent transactions.
- Games: searchable inventory, filters by status/provider/library/drive; selected game's source, target, API confidence, component list and Quick Optimize/Advanced/Status.
- Libraries: canonical path, device, filesystem, online status, free space; manual add/remove registration (registration removal is not deletion).
- Caches: separate driver, pipeline, Steam and application data; logical vs allocated size where measurable; observed changes and history.
- Profiles: built-ins and local editable declarative presets.
- Diagnostics: read-only evidence, explicit monitoring start/stop, interval, I/O, memory pressure, GPU/runtime settings and redacted export.
- Backups: source, current location, time, associated transaction, rollback impact, explicit cleanup.
- Activity: plan/transaction timeline, progress, recoverable failures, per-game batch summary.
- Settings: theme, destination, reserve, cache limits, opt-in update check.

States must distinguish detected, managed, partial, optimized/pending runtime validation, healthy, unsupported, offline, conflict and recovery required. No "optimized" label based solely on size, symlink or device class. User selects a game and sees changes before Apply; all failures offer diagnostics, not a blind retry.

## 6. Security and privacy

Offline-first, no telemetry; optional update checks later, disabled by default. No network required for core operations. Built-in profiles are local and declarative; community profile import in a later release must be validated against an allowlisted schema and never execute arbitrary commands. No privileged helpers in the first release; no automatic mounts. Local logs should redact tokens, credentials, unrelated launch environment, account identifiers when exported, and optionally home paths. Validate untrusted ACF/VDF/profile inputs, path traversal, shell quoting and symlinks. Use bounded reads and clear errors on malformed inputs. Explicitly exclude logs and real user paths from public fixtures. Document responsible vulnerability reporting before public release.

## 7. Development milestones

| Milestone | Deliverable | Exit gate |
|---|---|---|
| M0: scaffold | Workspace, docs, fixtures, CI skeleton, initial models | Build/test on Rust-equipped Arch host; no writes. |
| M1: read-only foundation | Native Steam discovery, KeyValues/ACF parsing, offline library handling, storage/GPU evidence, CLI scan | Fixture tests and manual scan of real system agree; no filesystem/config writes. |
| M2: planner & preflight | Profiles, scoped identity, deterministic plans, mount/path/process/space checks | Dry-run proves no writes; stale and unsafe plans blocked. |
| M3: prefix transaction | Journal, staging, integrity verification, symlink, rollback, recovery | Failure-injection suite passes; round-trip preserves new saves; disposable real Proton prefix test. |
| M4: graphics & launch config | NVIDIA/VKD3D opt-in, scoped safe launch-option editing, adoption | Reproduce PoE2 case in controlled test, including cache persistence and manual adoption; no global setting changes. |
| M5: GUI | egui system themes, inventory, quick/advanced, plan confirmation, recovery | GUI and CLI share engine and safety gates; no fake telemetry. |
| M6: diagnostics | On-demand monitor, evidence summaries, export | Recording stops on request; results label observations accurately. |
| M7: distribution | Arch package test, CI, public docs, tagged release | Native Steam on Arch/CachyOS tested; package install/uninstall safe; user explicitly decides release/publishing. |
| Post-MVP | Mesa/DXVK, Flatpak, further filesystems/providers | Compatibility and safety gates per support surface. |

Recommended first sprint: M0/M1. Read-only scanning is first because conversion, launch option editing and migration cannot be made safe until identities and mount status are correct. Do not test writes on the live PoE2 prefix first.

## 8. Acceptance baseline: PoE 2

Reference test scenario: Steam AppID **2694490**, native Steam, Proton Experimental, DirectX 12, NVIDIA GPU, secondary ext4 HDD, primary Btrfs NVMe. A real installation may already have a valid prefix symlink, an old backup and dedicated driver/pipeline caches. File persistence and growth do not prove cache hit rates or improved loading. HDD asset reads can remain a separate bottleneck.

Acceptance: scan recognizes game and valid link, reports actual resolved filesystems, distinguishes cache presence from hit-rate/performance, previews adoption without moving data, validates approved cache paths and runtime variables when implemented, and offers only safe operations with documented rollback limitations. Reproduce migration and rollback on synthetic fixtures and a disposable test prefix.

## 9. Release limitations and pending technical validation

This is a design baseline, not a release or endorsement of any Steam workaround. Before implementation, verify official/current sources or upstream source behavior for Steam launch option syntax and account config format, Proton / pressure-vessel bind access, supported NVIDIA cache environment controls, version-specific VKD3D and DXVK cache behavior, Mesa support and Steam shadercache semantics. Pin and audit dependency versions when Rust is installed. Start with the narrow support matrix rather than blindly applying a flag to every game.

The project repository has been created. AUR package name availability remains unverified; packaging and release are later milestones.
