# Steam library moves and managed-game continuity

## Scenario

A game is installed on a mechanical drive and its Proton prefix and compatible private caches are hosted on faster storage by CacheShift. The user later adds an SSD and moves the game using Steam's own Move Install workflow. CacheShift must recognize that the installation location has changed rather than treat it as a new game, duplicate managed data, or silently discard the old backup.

Steam owns game-asset moves. CacheShift's handling is reconciliation after redistribution, not interception of Steam or implementation of an asset mover. The precise behavior of Steam's move workflow for ordinary directories, symbolic links and compatibility data must be tested on supported clients; the application must not assume that Steam preserves, follows, moves, or recreates a managed link.

## Persistent identities

The existing preview scopes proposed target paths to the current library and AppID. This prevents accidental cross-library collisions but is not a permanent managed identity. Before live writes are enabled:

- Give every explicitly managed/adopted installation an opaque persistent managed-game ID. Scope discovery by native Steam installation identity, AppID, and observed library; scope launch settings by account as well.
- Record the original source library, path, filesystem/device evidence and transaction ID permanently. Track the current library and discovered install/compatdata/shadercache locations separately, with a history of verified binding changes.
- Managed destination paths should be stable across a Steam asset move. Never silently rename or copy an existing managed target merely because the library-dependent preview key changed.
- Match a move candidate only after a fresh scan shows sufficient evidence of the prior and current installations. AppID alone is not proof; multiple manifests, offline old libraries, active or incomplete moves, inconsistent links, and ambiguous Steam roots must be reported without writes.
- Keep the original transaction and historical backup immutable as provenance. Rebinding a managed game to a new library is an explicit, journaled action distinct from rewriting its historical migration record.

## On-demand workflow

1. Optional pre-move preview: identify managed data, backups, active runtime, destination space and current launch settings. Do not require CacheShift to be running while Steam moves the game.
2. The user moves assets in Steam.
3. On the next scan, report a candidate location change, rescan existing and new paths, inspect actual prefix/link targets and observe cache settings; never infer the current runtime path from the manifest alone.
4. If the game and current prefix already reside on fast storage, offer to leave them unchanged (optimization may now be unnecessary). If the moved installation still references the valid managed prefix, offer to retain it and explicitly rebind inventory/transaction association. If the new library contains a fresh ordinary prefix, missing link, changed target or duplicate/divergent prefix, report a conflict and require review; do not overwrite or merge saves automatically.
5. If the user wants to consolidate prefix and caches on the new SSD, plan and confirm a separate verified current-data transfer with adequate capacity and independent backups, subject to the same runtime/mount/metadata/journal safeguards. Do not use the historical HDD snapshot as the current data source or default rollback destination. Offer rollback against the verified current install location, not an obsolete Steam library path; restoring a historical snapshot is a distinct explicit operation.
6. Preserve applicable per-account launch settings and cache paths when valid. Treat different Steam-managed shader-cache paths, missing files, incompatible driver/API/Proton versions and uncertain runtime routing as observations; no automatic global shader toggling, cache deletion, cache-hit claims or reset of user options.

## Required release tests

| Observation after Steam move | Expected CacheShift behavior |
| --- | --- |
| HDD -> SSD, existing managed link resolves to unchanged managed data | Detect move candidate, retain data and backup, review/rebind association |
| HDD -> SSD, newly local ordinary prefix with current data | Reinspect; no unnecessary relocation or overwrite |
| New prefix missing or new link broken | Diagnose; no implicit link creation |
| New prefix and previous managed copy both contain divergent saves | Conflict; preserve both, explicit current-data resolution |
| Old library disconnected or duplicate app manifests | Unverified/ambiguous; no writes or assumptions of deletion |
| Different Steam installation or account | No cross-installation/account adoption by AppID alone |
| Already-fast game moved between SSDs | Re-evaluate policy and link destinations without duplicate managed data |
| Move between mountpoints or remount at a new path | Re-identify mount and lineage; no writes at stale directory |
| Steam move interrupted or still in progress | Defer rebind and migration |
| Stable private cache path and account-scoped launch options | Preserve unless independently approved change |
| Rollback after a confirmed move and newer saves | Fresh current-data plan at verified current install; retain original historical backup |

Use generated fixtures for identity/state transitions, then test Steam's actual move workflow on disposable game data and supported storage combinations before permitting live actions. No live move reconciliation or managed-data adoption is implemented. M4.1 adds the location review below; M4.2 adds [persistent observation tracking](TRACKING.md) and an explicit metadata-only binding append.

## M4.1: read-only location snapshot and review

Export a single-app JSON observation to a private user-selected file and review it after a later scan:

```sh
umask 077
cacheshift move-snapshot 2694490 > "$HOME/poe2-move-baseline.json"
# After Steam's own Move Install finishes and Steam is idle:
cacheshift move-review --snapshot "$HOME/poe2-move-baseline.json"
```

The snapshot command always writes JSON to stdout, not a managed state directory. Use a new filename to avoid overwriting an older observation. Snapshots contain local installation paths and filesystem/inode evidence; do not publish an unredacted file. The review re-observes a single explicitly selected/detected native Steam root and its registered libraries twice. It compares root/library identities, unique observed manifests, ordinary installation paths, old-folder absence, observed prefix target identity, and Steam shader-cache locations. Offline libraries are reported, not opened. A new registered library can appear after capture.

Statuses: `Unchanged` means the observed library binding remains the same (not proof of unchanged content); `MoveCandidate` means the old registered library was observed with absent former manifest/install and a unique new ordinary install was observed; `Ambiguous` means multiple valid observed manifests; `Unverified` means evidence was missing, unstable or conflicting. Exit 0 means unchanged, 2 means review required (including a move candidate), 1 means operational/invalid snapshot error.

Prefix continuity is reported separately: same observed resolved directory identity, different observed directory, missing, or unverified. It is not evidence of the current save content, cache hits, runtime routing, or Steam's precise Move Install behavior. A missing old mount, changed identity or a discovery warning prevents a positive move classification; offline unrelated libraries may still hide duplicates. Mount IDs may change after reboot. A baseline is user-provided unauthenticated evidence: it is not a stable managed identity, adoption, rebind transaction, or backup index. No repairs, launch-option changes, runtime exclusion, or persistent managed records are enabled by this preview.

For a repeatable synthetic cross-filesystem validation (not Steam's actual move implementation), run:

```sh
bash scripts/test-library-move-fixture.sh /path/to/hdd-parent /path/to/ssd-parent
```

It creates fresh retained workspaces, exports a baseline, simulates registering a new library and moving the synthetic install, preserves a generated link, then observes missing and divergent prefix cases. It refuses obvious Steam library paths and does not invoke Steam. The expected exit codes from the individual reviews are 0, 2, 2, 2; the script returns success only if the named states also match.

M4.2 extends the fixture harness with an observational stable-ID tracking round trip. It does not adopt game data, relocate a prefix or alter Steam settings. See [tracking](TRACKING.md).

M4.3 permits a metadata-only tracking rebind to explicitly acknowledge unrelated registrations observed offline in both snapshots, while unknown/newly unavailable and actual source/destination evidence remain blocking. Offline duplicates cannot be ruled out and live migration remains disabled. See [tracking](TRACKING.md).
