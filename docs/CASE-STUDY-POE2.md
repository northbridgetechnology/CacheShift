# Case study: Path of Exile 2 on an HDD-backed Steam library

This investigation motivated CacheShift. It describes a manual troubleshooting session, conducted before CacheShift implemented its planning engine. It is not a benchmark, a confirmed Steam bug reproduction, or a claim that CacheShift performed the migration.

## Initial symptoms

Path of Exile 2 (Steam AppID 2694490) was installed in a secondary Steam library on a mechanical hard drive. The player reported very slow game and area loading, with behavior that appeared to involve repeated shader compilation. Steam's Storage view showed shader cache usage for the primary library but not for this game in the secondary library.

[ValveSoftware/steam-for-linux issue #11547](https://github.com/ValveSoftware/steam-for-linux/issues/11547) prompted an investigation of secondary-library cache placement. Similar symptoms alone do not establish that the reported issue was the cause.

### Test environment

| Component | Observed configuration |
| --- | --- |
| OS | CachyOS (Arch-based Linux), native Steam |
| GPU | NVIDIA GeForce RTX 3070 |
| NVIDIA driver | 580.196.07 |
| Compatibility tool | Proton Experimental |
| Game renderer | DirectX 12, translated via VKD3D-Proton |
| System storage | Kingston NVMe SSD, Btrfs |
| Secondary library | Toshiba DT01ACA100 mechanical HDD, ext4 |
| Memory | 31 GiB visible to Linux |
| Game assets | Remained in the secondary Steam library throughout |

Paths and account identifiers have been omitted or generalized for public documentation.

## What the diagnostics showed

- Steam shader pre-caching was disabled in the initial configuration (`DisableShaderCache=1`). Steam's shader log also recorded deletion of the game's Steam shader-cache subdirectory.
- After pre-caching was re-enabled, neither library contained the expected `steamapps/shadercache/2694490` directory at the time of inspection. The running game nevertheless received `STEAM_COMPAT_SHADER_PATH` pointing to the secondary library.
- The game's Proton prefix (approximately 961 MiB) was on the HDD. The prefix contained game-specific D3D12 and Vulkan shader cache directories (approximately 7 MiB and 22 MiB respectively).
- A separate approximately 2 MiB VKD3D cache file existed inside the game's installation directory.
- These are distinct cache layers. The absence of Steam's managed shader cache did **not** establish that shaders were never cached or that the game recompiled every shader on every launch.

### Storage bottleneck

Two interval samples of extended disk statistics captured during troubleshooting:

| Metric | HDD sample 1 | HDD sample 2 | NVMe sample 1 | NVMe sample 2 |
| --- | ---: | ---: | ---: | ---: |
| Read throughput (MB/s) | 63.18 | 70.68 | 1.56 | 7.24 |
| Average read request latency (ms) | 390.45 | 500.32 | 0.97 | 4.55 |
| Average I/O queue length | 34.75 | 47.53 | 0.03 | 1.08 |
| Device utilization | 100% | 100% | 1.4% | 22.6% |

Both HDD samples reported zero writes. A separate memory snapshot showed 19 GiB available, 3.5 GiB of zram swap in use and near-zero recent memory pressure. These observations supported investigating storage contention rather than assuming lack of RAM or a single shader-cache defect. The samples are not a controlled before/after test.

## Manual experiment

1. Dedicated NVIDIA and VKD3D cache directories were created on the NVMe, outside the game installation.
2. Per-game Steam launch settings targeted those directories using the NVIDIA disk-cache enable, size and path variables and `VKD3D_SHADER_CACHE_PATH`. The effective variables were checked in the game process environment.
3. Cache file sizes, timestamps and filesystem inode identity were sampled across sessions.
4. With the game stopped, the Proton prefix was copied to the primary NVMe, the copy was verified, the original prefix was preserved as a backup, and the existing library prefix path was replaced by a symbolic link to the copy. Its resolved filesystem was confirmed as Btrfs on the NVMe.
5. The game launched successfully with its installation still on the HDD.

This sequence documents an experiment, not a recommended copy-and-paste migration procedure. Proton prefixes can contain saves and other irreplaceable state. Never delete a prefix on the assumption that it is only a cache.

### Observed cache persistence

| Observation | Recorded result |
| --- | --- |
| Dedicated NVIDIA cache directory | Approximately 48 → 79 → 137 → 179 MiB over successive observations |
| Dedicated VKD3D cache directory | Approximately 2.3 → 2.9 → 3.2 MiB over successive observations |
| NVIDIA files | Main binary and index retained the same inodes across observed launches and grew |
| VKD3D files | Executable-specific write file became a cache file with the same inode; another write file appeared |
| Proton prefix | Approximately 962 MiB at destination; symlink resolved to NVMe |
| Original prefix | Retained as a historical backup on the HDD |

The VKD3D directory totals included a copied legacy file; the measurements do not establish whether that file was used by the installed VKD3D version.

**What was established:** cache files persisted and grew across observed sessions; the chosen locations were on faster storage; the existing game launched with the relocated prefix.

**What was not established:** shader-cache hit rates, a confirmed cause of all loading delays, repeatable load-time improvement, or cache persistence after a reboot. An HDD can remain the bottleneck when the game assets still reside there. No FPS or loading-speed improvement is claimed.

## From troubleshooting to a product

The investigation suggested a general-purpose utility that can:

- map Steam games, compatibility prefixes and independent cache layers to their actual storage;
- identify existing manual optimizations without undoing them;
- present an informed, read-only plan before any filesystem or launch-setting changes;
- eventually relocate selected data with verification, explicit consent, preserved backups and safe rollback;
- distinguish observed file persistence from measured game performance.

In M2, CacheShift was subsequently tested against this same manually optimized configuration. Its read-only planner recognized the existing NVMe prefix symlink, configured NVIDIA and VKD3D cache directories, and a candidate historical backup. It recommended adoption review without changing files. This validates discovery and planning of this arrangement, not CacheShift's ability to execute or reverse a migration.

See the [project README](../README.md) for current capabilities and [test strategy](TEST-STRATEGY.md) for required migration, recovery and benchmark validation.
