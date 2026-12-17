# M5.1: shader-cache observations

```sh
cacheshift shader-report 2694490
cacheshift --format json shader-report 2694490
# Only when discovery reports multiple matches or accounts:
cacheshift shader-report 2694490 --library "/path/to/SteamLibrary" --account 12345678
```

Run as the ordinary desktop user; no Steam shutdown is required for this read-only observation. Successful reporting exits 0 even if locations are absent, disabled, ambiguous or partial; discovery errors and excluded known infrastructure exit 1. The result is **not** a preflight or permission to change anything.

| Evidence | Interpretation |
| --- | --- |
| Current Steam-library shader-cache path | Location convention; absence isn't evidence of failure |
| Literal account-scoped NVIDIA and VKD3D paths, enable/disable and NVIDIA size controls | Configuration only; not proof the runtime sees these values |
| DXVK shader and legacy state cache settings | Separate, version-dependent mechanisms; neither is assumed active |
| Install-directory VKD3D cache file | Possible default or historical artifact, not proof of current use |
| Prefix-local DXVK folder | Possible version-dependent Wine default |
| PoE2 DirectX 12 and Vulkan directories | Built-in AppID 2694490 observations; no renderer assumption |

The parser permits basic literal assignments followed by a single `%command%` and literal arguments. No shell evaluation, full launch string, unrelated environment value, or arbitrary game-profile path discovery. Dynamic shell syntax, ambiguous accounts and unsupported controls require manual review. `VKD3D_SHADER_CACHE_PATH=0` is a literal disable control, not a directory. Missing override does not imply any specific fallback or caching status. A global or inherited cache isn't attributed to one game.

Sampling is metadata-only with a maximum of 4,096 entries per observation and depth 12. Logical regular-file lengths (including each hard link name) and newest observed file mtime are reported; no shader data is read or hashed. Directory aliases are identified but not traversed, nested links and mount crossings are skipped, and known broad roots/unsupported mounts/other-owner entries are not sampled. Partial samples are not directory totals; overlapping paths must not be summed. These are best-effort host-namespace observations, not race-resistant consistency snapshots or runtime namespace evidence. Missing paths are only missing in the observed host namespace. The report may include local absolute paths and account ID; redact before publishing.

## Upstream setting references

- [NVIDIA Linux driver OpenGL environment variables](https://download.nvidia.com/XFree86/Linux-x86_64/550.54.14/README/openglenvvariables.html): documented disk-cache controls; this document describes OpenGL, not proof of Vulkan behavior on a particular driver.
- [VKD3D-Proton shader cache](https://github.com/HansKristian-Work/vkd3d-proton#shader-cache): path override/disable setting and working-directory default.
- [DXVK readme](https://github.com/doitsujin/dxvk): newer internal shader-cache controls and version-dependent defaults.
- [Valve DXVK tree](https://github.com/ValveSoftware/dxvk): legacy state-cache controls; availability depends on the bundled version.

No software version, configuration outside the scoped launch settings, effective runtime environment, global Steam shader preference, cache-hit ratio, persistence across restarts or renderer has been verified. M5.2 adds a separate selected-process initial-environment observation below. Later M5 work should compare bounded before/after observations, then preview changes without replacing user launch settings.

No cache generation, clearing, relocation, Steam writes or process termination.


## M5.2: selected running process initial environment

While the game is running, locate its PID using your ordinary process viewer or `ps -u "$USER" -o pid,comm`. Select the actual game process rather than Steam, a shell or an unrelated wrapper.

```sh
cacheshift shader-runtime 2694490 --pid PID
cacheshift --format json shader-runtime 2694490 --pid PID
```

Replace PID with the numeric process ID. An exact library/account selection is available with the same flags as shader-report. No other process environments are scanned. The selected process must have matching same-user credentials, Steam compatibility AppID and discovered install path. Optional Steam identity/client markers must not conflict. Start ticks and observable executable/mount-namespace links and allowlisted values are checked repeatedly. A wrapper can inherit the markers; they do not prove executable identity. Errors, mismatches, over-limit or changing evidence cause refusal (exit 1); a completed observation exits 0 even where individual settings are missing, invalid, different or unverified.

Only fixed shader and association keys are parsed from up to 1 MiB of initial process environment per read. The complete environment is never emitted or stored; invalid allowlisted values are not printed. Unrelated variable values are ignored. No command lines, process memory, signals, elevation or writes. The mount namespace is compared to that of the observer, without resolving paths through the process root. This distinguishes a literal path match from proven runtime accessibility; neither a same nor a different mount namespace establishes such accessibility.

[Linux proc_pid_environ(5)](https://man7.org/linux/man-pages/man5/proc_pid_environ.5.html) explains that the file reflects the initial environment at execution, not necessarily subsequent changes. This report cannot establish that a particular graphics API consumed a value or that a cache is actively being read. Compare a stopped-game shader-report, an in-game shader-runtime observation and a later stopped-game shader-report; M5.3 introduces structured persistence observations below. No shader-cache cleanup or changes are performed. Redact user paths/account IDs if sharing results.


## M5.3: before/after cache metadata observations

With the game normally closed, create a private directory and export a baseline (the command always emits JSON on stdout). Play normally, exit normally, then compare:

```sh
BASELINE_DIR=$(mktemp -d)
chmod 700 "$BASELINE_DIR"
(umask 077; cacheshift shader-snapshot 2694490 > "$BASELINE_DIR/before.json")
# Launch the game normally, play, and exit normally.
cacheshift shader-compare 2694490 --snapshot "$BASELINE_DIR/before.json"
cacheshift --format json shader-compare 2694490 --snapshot "$BASELINE_DIR/before.json"
```

The optional library/account selection remains available. The snapshot includes local path, account, device/inode, regular-file size and nanosecond modification/change times (no file names within cache directories and no cache contents). Do not publish raw snapshots. They are local, user-managed observations, not authenticated transaction records. A 16 MiB bounded ordinary-file import refuses symlinks, malformed schema and inconsistent evidence. Imported paths are never opened: comparison selects current observations independently. The baseline and current Steam app/root/install/library/account and launch inspection status must match; if a game moves through Steam, take a fresh baseline rather than comparing distinct library bindings. Changes to recognized literal controls are indicated separately.

Comparable roots must have the same requested and resolved paths, provenance, observed type, storage mapping and root device/inode; both samples must be complete. The root is rechecked after sampling and conflicting hard-link observations are partial. For comparable roots, report logical summed file lengths (including hard-link names), signed logical-byte delta, unique matching device/inode pairs whose observed metadata is unchanged or changed, newly observed pairs, and no-longer observed pairs. A complete sample with zero differences is not proof of cache hits; inodes can be reused and unchanged metadata is not proof of identical bytes. Missing, relocated, replaced, alias-only or partial observations do not produce deltas. Neither elapsed time nor game execution is proven by a pair of snapshots. The snapshot captures host metadata only; use it on the same host, preferably after normal game exit. No frozen snapshot or cross-reboot device identity is established.

Successful comparison exits 0 even if individual paths cannot be compared; import, discovery or identity refusal exits 1. No shader-cache files or Steam settings are modified.


## M5.4: per-game optimization preview

```sh
cacheshift shader-plan 2694490
# Only after independently confirming the backend and applicable driver:
cacheshift shader-plan 2694490 --backend vkd3d --nvidia
# Advanced mode requires explicit modern/legacy DXVK version selection.
cacheshift shader-plan APPID --profile advanced --backend dxvk-shader --destination /absolute/managed-cache --reserve-gib 50
```

The default backend is unknown. A backend declaration is user-provided, not detected from the running renderer or installed translation layer version. NVIDIA path proposals require explicit opt-in and an observed proprietary NVIDIA driver; NVIDIA documentation describes the OpenGL cache controls, not proof that they will be consumed by a particular Vulkan stack. DXVK modern/legacy path candidates are advanced-mode only; do not select a version before confirming the bundled DXVK supports the chosen setting. Conservative mode does not propose a new path. Existing literal overrides and disable controls always win, regardless of profile, and possible fast default artifacts require review before adding an override. Unrelated literal assignments (including potential graphics controls) are not exposed and cause manual review before adding any new path. No full launch option is generated; existing arguments, assignments and cache limits are preserved.

A proposed private location defaults to the user's XDG cache directory (or HOME/.cache) under cacheshift/games/steam-APPID-ROOT_HASH-account-ACCOUNT/LAYER. Stable naming is independent of the game library but is not a managed identity, proof of ownership or authorization to adopt data. The target must not exist, overlap Steam libraries/current game data/existing configured caches, or have unverified/symlink/non-directory ancestors. A supported, observed writable non-rotational local filesystem and user-owned accessible nearest ancestor are required; available capacity must exceed the selected free-space reserve (default 50 GiB). Existing NVIDIA literal size limit must not exceed the observed headroom for a new candidate. Unknown cache demand and shared space remain unverified; no allocation or guarantee. A new empty path can introduce initial cold-cache compilation; old data is preserved. Existing HDD overrides get review, not replacement.

The command always previews only: it does not create paths, move or delete cache files, edit Steam, close processes, adopt data or authorize a future write. The preview reports valid candidate variable names and path values, not a script or command to execute. Use shader-report, shader-runtime and shader-compare to corroborate observations. Source documentation links are above.
