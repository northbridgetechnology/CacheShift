# CacheShift

**Keep games where they are. Place performance-sensitive data on faster storage.**

CacheShift is an offline-first, open-source Linux gaming storage and cache management utility built in Rust. It is designed for gamers with Steam libraries spanning mechanical hard drives, SSDs and NVMe drives, who want to manage compatibility data and caches without moving entire game installations.

**Status:** early development — M6.3a journaled configuration application fixture; live Steam configuration and game-data changes remain disabled. Native Steam on Arch Linux/CachyOS is the first target. A native egui desktop application is planned. MIT licensed.

## Why CacheShift exists

CacheShift began with a real troubleshooting session involving Path of Exile 2 installed in a secondary Steam library on a mechanical HDD. The game loaded very slowly and appeared to regenerate shaders frequently. Steam's Storage interface showed shader-cache usage for the primary drive, but no cache for the game in the secondary library.

Inspired by [ValveSoftware/steam-for-linux issue #11547](https://github.com/ValveSoftware/steam-for-linux/issues/11547), the investigation examined Steam's configuration, Proton compatibility data, game-specific caches, the running game's environment, GPU driver caches and actual disk performance.

Several important findings emerged:

- Steam's shader pre-caching was initially disabled. Even after re-enabling it, the expected Steam-managed cache directory for the game was absent at the time of inspection.
- The game's approximately 961 MiB Proton prefix, including application-specific caches, resided on the HDD.
- The HDD reached 100% utilization during two diagnostic samples, with average read request latency of approximately 390–500 ms. The NVMe showed much lower latency in those same samples.
- Dedicated NVIDIA and VKD3D cache directories on the NVMe persisted and grew across observed game launches.
- A manually copied and verified Proton prefix was linked from the original library to the NVMe, keeping the original prefix as a backup. The game launched successfully without moving its installation.

| Observed metric | Diagnostic results |
| --- | --- |
| HDD utilization | 100% in both captured samples |
| HDD average read latency | 390.45–500.32 ms |
| NVMe average read latency | 0.97–4.55 ms |
| Dedicated NVIDIA cache | Approximately 48 → 179 MiB |
| Dedicated VKD3D cache | Approximately 2.3 → 3.2 MiB |

These observations motivated a repeatable, safer workflow for other Linux gamers. They are not controlled before/after benchmarks. The investigation did not establish the cause of all loading delays, shader-cache hit rates, or a measured performance gain. Missing Steam shader-cache directories alone are not evidence of a defect.

**Read the full [original Path of Exile 2 case study](docs/CASE-STUDY-POE2.md)** for hardware configuration, diagnostic findings, the manual experiment and its limitations.

## The approach

CacheShift is designed to optimize the placement of selected gaming data, not automatically move your entire Steam library.

| Component | Intended policy |
| --- | --- |
| Game installation and assets | Leave in the current library by default |
| Proton compatibility prefix | Inspect first; eventually offer verified relocation to SSD/NVMe while retaining the source backup |
| NVIDIA driver cache | Inspect existing private cache settings; eventually offer compatible, per-game cache isolation |
| VKD3D pipeline cache | Treat separately from Steam and NVIDIA caches; configure only when applicable |
| Steam-managed shader cache | Inspect and preserve; never automatically toggle global Steam shader pre-caching |
| Backups and saves | Retain backups until explicit removal; preserve current data during rollback |

A Proton prefix is **not** simply a disposable cache. It may contain game saves, settings, installed components and other irreplaceable data. CacheShift does not promise to eliminate all loading bottlenecks while game assets remain on a slower drive.

## Current functionality

| Capability | Status |
| --- | --- |
| Native Steam and library discovery, including offline libraries | Implemented |
| Installed app and basic GPU/storage inventory | Implemented |
| Proton prefix and Steam shader-cache path inspection | Implemented |
| Existing symlink and supported literal cache launch-setting detection | Implemented, read-only |
| Individual optimization plan and advisory destination capacity | Implemented, preview only |
| JSON output | Implemented |
| Read-only candidate prefix preflight | Implemented in M3.1; no write authorization |
| Verified disposable-fixture copy | Implemented in M3.2; generated fixtures only, never live game data |
| Disposable transaction journal and recorded-state inspection | Implemented in M3.3; synthetic data only |
| Read-only fixture journal reconciliation | Implemented in M3.4a; no write authorization |
| Disposable backup rename and prefix switch | Implemented in M3.4b; new synthetic workspaces only |
| Disposable current-data rollback | Implemented in M3.4c; new synthetic round trip only |
| Read-only switch and rollback reconciliation | Implemented in M3.4d; retained generated fixture journals only |
| Steam library move location review | Implemented in M4.1; user-exported observational baseline only |
| Persistent game tracking | Implemented in M4.2; explicit private tracking state and reviewed observation rebind only |
| Shader-cache diagnostics | Implemented in M5.1; literal settings and bounded file metadata, no runtime verification |
| Selected-process shader environment comparison | Implemented in M5.2; explicit matching PID, initial environment only |
| Shader cache persistence observations | Implemented in M5.3; bounded metadata snapshots and read-only comparison |
| Per-game shader optimization preview | Implemented in M5.4; preserve configured paths and show eligible new path candidates |
| Launch-option edit and rollback | M5.5 generated disposable fixture only; exact scoped edit, backup and conflict refusal |
| Scoped launch patch preview | M5.6; reparse in memory, verify unaffected bytes and reobserve selected source; no write authorization |
| Launch configuration preflight | M5.7; repeated read-only runtime, configuration, capacity and library observations; no apply |
| Launch transaction preparation | M5.8 generated fixture only; synchronized backup/stage records, cooperative lock and read-only reconciliation |
| Private staging of real launch config | M6.1 explicit full-account-copy consent, current scoped proposal and private retained review; no live changes |
| Application gate and optional Steam exit | M6.2 repeated stage/source/runtime verification, exact offline acknowledgement and explicit normal exit request; no live apply |
| Existing manually optimized game adoption | Review only; no adoption writes |
| Manual library registration, batch planning, migration, launch-option editing | Planned |
| Native GUI, quick/advanced workflows, monitoring, recovery and rollback | Planned |

M1 and M2 have been compiled, formatted, linted, tested and run on a native Steam/CachyOS host. All 11 tests in the M2 baseline passed locally; GitHub Actions Rust checks also passed. Real-host M2 tests confirmed that a manually relocated Path of Exile 2 prefix was recognized without migration, an already-fast prefix was left alone, and a known Proton infrastructure app was excluded. This is validation of discovery and preview behavior, not transactional execution.

## Getting started

### Requirements

- Linux (initially tested on CachyOS, with Arch Linux as the first distribution target).
- Native Steam and access to your Steam library directories for discovery.
- Rust and Cargo to build from source; GNU coreutils for capacity measurements.
- Run as your normal desktop user, **not as root**.

Flatpak Steam, manually registered libraries and other distributions/storage configurations require further implementation or compatibility validation. The initial build requires dependency sources or a local Cargo cache. The CLI runtime does not require internet access. The copy-fixture test also uses GNU cp and sha256sum.

### Build and install the CLI

```sh
git clone https://github.com/northbridgetechnology/CacheShift.git
cd CacheShift
cargo install --path crates/cacheshift-cli --locked
cacheshift --help
```

If the installed binary is not found, ensure Cargo's bin directory (normally `$HOME/.cargo/bin`) is in your PATH, or use the development command `cargo run --locked -p cacheshift-cli --` followed by the desired arguments.

### Discover, analyze and preview

```sh
cacheshift scan
cacheshift libraries list
cacheshift games list
cacheshift analyze 2694490
cacheshift plan 2694490 --profile balanced
```

Replace `2694490` (Path of Exile 2's Steam AppID) with an installed title from your game list.

For structured output and an advisory storage reserve:

```sh
cacheshift doctor --format json
cacheshift plan 2694490 --profile conservative --format json
cacheshift plan 2694490 --profile balanced --reserve-gib 50 --format json
```

Use `--steam-root PATH` for a non-default native installation or multiple detected installations. `analyze` and `plan` accept `--library PATH` to disambiguate duplicate AppIDs. Planning accepts `--destination PATH` for the proposed managed data root and `--account ID` if the local Steam userdata account is ambiguous.

### Example: recognizing an existing manual optimization

A condensed, anonymized result from the real-host M2 preview of Path of Exile 2:

```text
Optimization plan: Path of Exile 2 (2694490)
Profile: Balanced | Decision: adoption_review | Preview only

Game assets:                 no_action
Proton prefix:               existing_fast_link
NVIDIA driver cache:         configured_review
VKD3D pipeline cache:        configured_review
Steam-managed shader cache:  no_action
Historical prefix backup:    review

No files modified. This is not an executable migration plan.
```

The existing NVMe prefix link and configured cache directories were recognized and left untouched. The historical backup's provenance and the cache settings' actual runtime usage were not assumed. The `plan` command has no apply mode.

### Read-only prefix preflight

```sh
cacheshift preflight 2694490 --profile balanced
cacheshift preflight 2694490 --profile balanced --format json
```

Preflight rebuilds a plan and checks only an eligible new HDD-to-SSD/NVMe prefix relocation. Existing links and already-fast prefixes return `not_applicable` without changing them. A candidate is checked for ordinary paths, destination conflicts, observed mount identity and writable supported filesystems, user ownership and access, visible Steam/Wine/Proton processes, and a source tree of supported entries with literal symlinks and no detected external regular-file hard links. It re-estimates capacity and rechecks mount/path identities and observable runtime activity.

Exit codes: `0` for `not_applicable` or `checks_passed` (point-in-time observations only), `2` for `runtime_unverified` or `blocked`, `1` for operational errors. An uninspectable process no longer prevents independent read-only filesystem checks when no gaming process is observed and structural checks pass; the result remains `runtime_unverified`, not clearance. An observed gaming runtime, failed process scan, or failed structural check still blocks. Preflight never creates files, sends signals, or authorizes migration. It cannot prove exclusive access, quotas, inode availability, ACL/xattr/immutable flag support, or a consistent future copy; all must be addressed before a write-capable release. See [preflight scope and testing](docs/PREFLIGHT.md).

### Verified disposable-fixture copy

M3.2 adds a development-only copy test that creates its own tiny private, synthetic prefix on an HDD and copies it to a new SSD/NVMe workspace. It does not use Steam discovery or accept a game/prefix source path.

```sh
cacheshift copy-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

Choose existing, ordinary user-owned directories outside Steam libraries on supported HDD and SSD/NVMe filesystems. The command creates new uniquely named fixture workspace directories; it will not remove them afterward. It verifies content hashes, tree layout, symlink target strings, hard-link topology and basic metadata, and compares source snapshots. It does **not** relocate, rename, back up or switch any live game prefix. See [M3.2 copy scope and validation](docs/COPY-FIXTURE.md).

The M3.2 fixture copy was validated on a CachyOS ext4 HDD and Btrfs NVMe: 27 automated tests passed and the generated cross-filesystem copy verified 8 directories, 5 regular files, 3 symlinks and 1 hard-link group, totaling 65,641 logical file bytes. The original fixture remained unchanged on observed fields. This is an integrity test, not a performance benchmark.

### Disposable transaction journal

```sh
cacheshift transaction-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
cacheshift journal-inspect --journal /path/to/generated-destination/journal
```

The journal records intent, copy start and verified copy in separate synchronized records; controlled interruption checkpoints leave incomplete records for examination. The inspector reports historical recorded state only, with no reconciliation or recovery action. See [transaction fixture and interruption tests](docs/TRANSACTION-FIXTURE.md).

On CachyOS, all 31 M3.3 automated tests and strict checks passed, and the ext4-to-Btrfs normal/after-intent/after-copy tests recorded exactly the expected verification/intent/start stages with exit codes 0/2/2. These were controlled interruptions, not power-loss tests.

### Read-only fixture reconciliation

```sh
cacheshift journal-reconcile --journal /path/to/generated-destination/journal \
  --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

M3.4a observes the recorded fixture workspaces and the current source/copy snapshots after checking their identities and mounts. It distinguishes a matching but unrecorded copy, a recorded matching copy, a missing copy, and conflicts. This is not historical data authentication or permission to recover. See [fixture reconciliation](docs/RECONCILIATION-FIXTURE.md).

The M3.4a real-host reconciliation passed all 36 automated tests, formatting and strict Clippy, and correctly distinguished the three previously generated ext4-to-Btrfs fixtures: recorded matching copy (0), intent only with no copy (2), and matching unrecorded copy (2).

### Disposable backup and prefix switch

```sh
cacheshift switch-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

M3.4b creates new synthetic workspaces, verifies the copy, records a separate switch intent/manifest, renames the original to a retained sibling backup and installs a non-replacing symbolic link. Controlled checkpoints exercise missing journal outcomes. It does not accept existing game paths or execute recovery or rollback. See [disposable prefix switch](docs/SWITCH-FIXTURE.md).

M3.4b was validated on CachyOS: all 41 automated tests, formatting and strict Clippy, plus all four ext4-to-Btrfs switch scenarios (normal and controlled stops after intent, rename and link).

### Disposable current-data rollback

```sh
cacheshift rollback-fixture --source-parent /path/to/hdd-parent \
  --destination-parent /path/to/ssd-parent
```

M3.4c creates and switches a new synthetic fixture, simulates a changed existing save and a newly created save, verifies the return copy of current data, retains the original backup and updated destination, retires the old link without replacement and restores an ordinary source prefix. The round-trip journal records separate namespace boundaries, with controlled interruption checkpoints. This does not recover a prior transaction or authorize live migration. See [disposable current-data rollback](docs/ROLLBACK-FIXTURE.md).

The M3.4c ext4-to-Btrfs and back round-trip test on CachyOS passed all 45 automated tests and all five controlled rollback scenarios. The completed and post-restore cases reported identical newer and restored save SHA-256 values, distinct from the historical save. The local Clippy invocation contained a lint-name typo; strict Clippy passed in CI.

### Read-only switch and rollback reconciliation

```sh
cacheshift recovery-reconcile --journal /path/to/nvme-parent/cacheshift-copy-dst.ABC123/rollback-journal \
  --source-parent /path/to/hdd-parent --destination-parent /path/to/nvme-parent
```

M3.4d reads retained generated switch or rollback journals, corroborates the copy/switch/rollback intents, validates observed manifest and namespace evidence, and distinguishes matching completion, interrupted boundaries and conflicts. It never resumes a transaction. See [reconciliation scope and test matrix](docs/RECOVERY-RECONCILIATION.md).

### Reviewing a Steam library move

When a user later moves a game from HDD to SSD through Steam, CacheShift should rediscover the new installation, preserve existing managed data and historical backups, detect divergent or missing prefixes, and re-evaluate whether optimization is still useful. It will not automatically move game assets, recreate links or overwrite saves. M4.1 adds a read-only, single-app observation:

```sh
umask 077
cacheshift move-snapshot 2694490 > "$HOME/poe2-move-baseline.json"
cacheshift move-review --snapshot "$HOME/poe2-move-baseline.json"
```

Export the baseline before moving and review after Steam finishes. Use a new filename and keep the snapshot private. Exit 0 means unchanged library binding; 2 means move candidate, ambiguity or unverified evidence; 1 means invalid input/operational error. A move candidate is not proof of data lineage. No managed identity, rebind or repair is performed by these commands. See [Steam library move handling](docs/STEAM-LIBRARY-MOVES.md).

The M3.4d CachyOS validation passed all 50 tests, strict Clippy, formatting and all nine retained ext4/Btrfs switch and rollback reconciliation scenarios. Both completed outcomes returned 0 and all seven controlled interruptions returned 2. No recovery writes were performed.

M4.1 was validated on CachyOS: all 57 tests, formatting and strict Clippy passed. Read-only review recognized the existing Path of Exile 2 NVMe prefix as the same observed directory, and all four generated ext4-to-Btrfs move observations matched expected status/prefix continuity (0/2/2/2). This does not establish how Steam actually moves a live Proton prefix.

### Persistent observational game tracking

```sh
STATE=$(mktemp -d "$HOME/.local/share/cacheshift-tracking.XXXXXXXX")
chmod 700 -- "$STATE"
cacheshift track-add 2694490 --state-dir "$STATE"
cacheshift track-list --state-dir "$STATE"
```

M4.2 preserves an opaque game tracking identity across an explicitly reviewed library-binding change. Tracking writes only to a dedicated private state directory; it does not adopt an existing manual optimization, transfer game data or authorize migration. Use the printed ID with `track-review`; `track-rebind` requires a confirmed exact revision and new library plus matching prefix evidence. M4.3 permits an explicit per-rebind acknowledgement for unrelated libraries observed offline both before and after the move; it never unregisters a library or permits a live data change. See [tracking and safety boundaries](docs/TRACKING.md).

The M4.2 real-host CachyOS validation passed all 62 tests, strict Clippy and formatting. The synthetic ext4-to-Btrfs move retained the same tracking ID, preserved revision zero, appended revision one, recognized the new binding, and refused stale revision and conflicting prefix scenarios.

## Safety and privacy

- Preview before mutation. Current discovery and planning commands do not change Steam files or configuration. The explicit copy-fixture, transaction-fixture, switch-fixture and rollback-fixture commands write only new isolated synthetic test trees and associated fixture journals; switch and rollback fixtures perform bounded non-replacing namespace operations.
- Preserve existing data, launch settings, user-created links and backups; uncertain or conflicting paths require review.
- Treat unavailable or ambiguously mounted libraries conservatively.
- Future migrations must verify copied data, confirm stopped processes and preserve newer saves during rollback.
- Future Steam shutdown must require user approval; backups must remain until explicitly removed.
- Offline-first design; no daemon or background telemetry. Optional update checks and community profiles are planned.
- Do not treat missing directories or cache file growth as evidence of shader-cache misses or hits.

See [test strategy and release gates](docs/TEST-STRATEGY.md) for the planned migration and recovery requirements.

## Known limitations

Discovery currently targets native Steam; external libraries in conventional mount directories without a dedicated observed mount are conservatively skipped. The planner uses observed GNU `df` capacity and a GNU `du` apparent-size estimate plus padding only for an eligible HDD-prefix candidate. These are advisory estimates, not transactional write preflight. Literal private NVIDIA/VKD3D cache paths are observations from supported Steam launch-option forms only, not runtime proof. Manifest sizes are metadata, not measured disk allocation. PCI device vendor/driver are observed, not evidence of the active game GPU. Actual renderer/tool detection, detailed cache measurements and complex storage topologies require further validation. Basic infrastructure AppID classification is not exhaustive. Built-in profiles are compiled policies for this preview; external TOML import is not implemented.

## Development

```sh
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p cacheshift-cli -- plan 2694490 --profile balanced
```

- [Development blueprint](docs/DEVELOPMENT-BLUEPRINT.md) — scope, interfaces and roadmap.
- [Architecture decisions](docs/DECISIONS.md) — design rationale.
- [Test strategy](docs/TEST-STRATEGY.md) — test matrix and release gates.
- [Changelog](CHANGELOG.md) — development changes.
- [README and media release checklist](docs/README-RELEASE-CHECKLIST.md) — documentation acceptance criteria, including real GUI screenshots, CLI demonstrations and migration/rollback GIFs.

Actual screenshots and demos will be added as the corresponding features are implemented and validated. No mockup is presented as a working feature.

### Journaled configuration application fixture (M6.3a)

`launch-commit-fixture` exercises the actual scoped staging and application
gate against a newly generated Steam root, records durable intent/replacement/
exchange evidence, and performs a non-destructive same-directory exchange.
Inspect interrupted or completed fixture transactions with
`launch-commit-inspect`. Never pass a real Steam root; live application remains
disabled. See [generated application executor](docs/LAUNCH-COMMIT-FIXTURE.md).

### Launch application gate (M6.2)

`launch-apply-check` revalidates the private stage with current discovery and
runtime. Known disconnected libraries require an exact explicit acknowledgement;
Steam Move Install or a returning drive invalidates the old stage. The optional
`steam-shutdown --approve-steam-shutdown` requests normal native Steam exit
only after explicit consent; manual Steam exit is always an alternative.
Even ObservedReady is not permission to write. See [launch application gate](docs/LAUNCH-GATE.md).

### Private launch optimization staging (M6.1)

```sh
STATE=$(mktemp -d "$HOME/.local/share/cacheshift-stage.XXXXXXXX")
chmod 700 "$STATE"
cacheshift launch-stage APP_ID --account ACCOUNT_ID --backend vkd3d --state-parent "$STATE" --approve-private-backup
```

This explicitly approved operation creates exact full-account configuration copies and a scoped proposed patch in a separate private workspace. **These files can contain sensitive account and unrelated app settings; never upload or share them.** No active Steam configuration or game files are edited, and no cache directories are created. Review uses fresh discovery and compares the retained evidence; stale or corrupt stages do not authorize application. See [private staging](docs/LAUNCH-STAGE.md).

### Disposable launch transaction preparation (M5.8)

```sh
PARENT=$(mktemp -d "$HOME/.local/share/cacheshift-prepare-test.XXXXXXXX")
cacheshift launch-prepare-fixture --parent "$PARENT"
# Use the exact Workspace path reported by the command:
cacheshift launch-prepare-inspect --workspace /absolute/generated/workspace
```

Six synthetic preparation boundaries distinguish a recorded intent, verified or unrecorded backup/stage, and completed preparation. Every generated file is retained; the original is never switched. The inspector uses a shared cooperative lock and independently verifies current file bytes, metadata, records and mount evidence. It refuses conflicting evidence and does not recover or apply changes. See [launch preparation](docs/LAUNCH-PREPARATION.md) and the reproducible cross-filesystem regression script.

### Read-only launch configuration preflight (M5.7)

```sh
cacheshift runtime-check
cacheshift launch-preflight 2694490 --backend vkd3d --nvidia
```

Preflight repeats current inventory, scoped in-memory patch verification, runtime observations and configuration-volume/access checks. Existing valid overrides are preserved; a no-op is reported as NotApplicable. Active Steam/Wine/Proton or unverified process observations, unavailable libraries, and hard safety blockers remain distinct. Even ObservedChecksPassed does not mean exclusive access or permission to write. See [launch preflight](docs/LAUNCH-PREFLIGHT.md).

### Read-only launch configuration patch preview (M5.6)

```sh
cacheshift launch-preview 2694490 --backend vkd3d --nvidia
```

This connects the shader planner to the tested pure configuration editor. It previews only eligible path additions, never changes an existing override, and supports an absent LaunchOptions field inside an existing unique app object. Existing option strings and unrelated account/app configuration are not printed. Observed duplicate installations, unsupported syntax, ambiguous identity, unsafe config files and changed evidence prevent a patch. The proposed patch is held only in memory and is not a write-authorizing artifact. See [launch preview](docs/LAUNCH-PREVIEW.md).

### Disposable launch-option configuration fixture (M5.5)

Run as an ordinary user, with a fresh private parent on the filesystem you want to test:

```sh
PARENT=$(mktemp -d "$HOME/.local/share/cacheshift-launch-test.XXXXXXXX")
cacheshift launch-fixture --parent "$PARENT"
cacheshift launch-fixture --parent "$PARENT" --scenario conflict
```

The harness creates only synthetic data in a newly reserved private workspace. It verifies that bytes outside the selected quoted launch value remain unchanged, retains an exact original backup, exercises atomic exchange and restoration, and refuses an observed intervening modification. Controlled stops and the conflict case exit 2. All fixture artifacts are retained. **No actual Steam configuration, runtime or cache is accessed.** See [launch configuration fixture](docs/LAUNCH-FIXTURE.md).

### Shader-cache diagnostics (M5.1–M5.4)

```sh
cacheshift shader-report 2694490
cacheshift --format json shader-report 2694490
# While the game is running, replace PID with its actual process ID:
cacheshift shader-runtime 2694490 --pid PID
# With the game closed, record a private baseline before an ordinary play session:
cacheshift shader-snapshot 2694490 > before.json
# After exiting the game normally:
cacheshift shader-compare 2694490 --snapshot before.json
# Preview; only select the backend and driver you have confirmed:
cacheshift shader-plan 2694490 --backend vkd3d --nvidia
```

Distinguish Steam, NVIDIA, VKD3D-Proton, version-dependent DXVK and known PoE2-specific caches. Report configured paths, logical file sizes and physical mount observations separately from possible default or historical artifacts. The selected-PID command compares allowlisted values in the initial process environment against scoped literal settings and discovered Steam paths; it does not read other process environments. Snapshot comparison reports logical-byte deltas and unique observed inode metadata changes only at comparable roots; incomplete or changed roots are kept distinct. The optimization preview preserves all literal overrides, detects possible fast defaults, and offers individual path candidates only after explicit graphics-layer selection and a suitable destination observation. No cache changes or conclusions about cache hits. See [shader diagnostics](docs/SHADER-DIAGNOSTICS.md).

## Contributing

Reports of storage layouts, cache configurations, compatibility problems and repeatable test cases are welcome through [GitHub Issues](https://github.com/northbridgetechnology/CacheShift/issues). Remove user paths, account identifiers, secrets and unrelated personal details before sharing logs. Test write operations only with disposable fixtures until migration safety gates are satisfied.

## License

[MIT](LICENSE). CacheShift is an independent community project and is not affiliated with Valve, Grinding Gear Games or GPU vendors.
