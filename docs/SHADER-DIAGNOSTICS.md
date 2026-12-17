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

No software version, configuration outside the scoped launch settings, effective runtime environment, global Steam shader preference, cache-hit ratio, persistence across restarts or renderer has been verified. Later M5 work should verify effective runtime assignments and compare bounded before/after observations, then preview changes without replacing user launch settings.

No cache generation, clearing, relocation, Steam writes or process termination.
