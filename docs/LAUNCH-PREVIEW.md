# M5.6 — Read-only launch patch preview

```sh
cacheshift launch-preview 2694490 --backend vkd3d --nvidia
cacheshift --format json launch-preview APPID --backend vkd3d --account LOCAL_USERDATA_ID
```

Accepts the same options as shader-plan. The backend is user-declared, not renderer detection. NVIDIA eligibility and modern/legacy DXVK selection have the same planner constraints. The command requires a unique observed AppID in the Steam installation because launch options are account/app-scoped, not library-scoped. Registered offline libraries cannot be inspected; no authorization follows even a successful preview.

The selected account configuration is derived from Steam root and local numeric userdata ID, not a caller-supplied config filename. Read-only observations require ordinary owned parent/file, a non-symlink path, one regular-file link, no group/world write or special file bits, supported UTF-8 and a bounded 8 MiB file. Identity, metadata and bytes are checked across observations. A repeated planner observation compares selected account, recommendation decisions, path and destination mount/reserve eligibility. This is not a filesystem lock or proof that no intervening changes occurred.

The shared pure editor handles a uniquely located quoted LaunchOptions value, or inserts just one quoted field before the parsed closing brace of an existing unique app object when absent. No missing parent/app records are created. Existing path assignments, disable controls, custom controls and arguments are preserved; unsupported syntax and other unreviewed assignments prevent additions. Multiple candidate assignments are handled together; if a requested layer needs review, no partial patch is returned. The resulting text is reparsed and all bytes outside the selected replacement/insertion are compared. No raw config or launch string is emitted, saved or executed. Only allowlisted candidate path variables and values are returned.

| Result | Exit | Meaning |
| --- | --- | --- |
| PatchVerified | 0 | A proposed in-memory patch passed scoped byte and reparse checks; source reobserved unchanged. |
| NoChangesProposed | 0 | No eligible new assignment; preserve observed configuration. |
| ReviewRequired | 2 | Account, requested layer, field or other evidence needs review. |
| ObservationChanged | 2 | Observed source, account or recommendation changed; no patch returned. |

Discovery or execution errors exit 1. None of these results authorizes write operations. No backups, launch changes, directory creation, Steam shutdown, actual cache allocation, recovery or game changes; ordinary reads may update access times. New settings may cause cold caches when eventually used. Future production operations still need independent fresh discovery, runtime exclusion, metadata and filesystem checks, durable journal/recovery and separately approved writes.

## End-to-end disposable fixture check

```sh
bash scripts/test-launch-preview-fixture.sh /path/to/hdd /path/to/ssd
```

The script generates a synthetic Steam root and empty managed destination. The two eligible cases cover a preexisting quoted field and absent field in an existing app; unknown assignment is refused, explicit disable and conservative profile propose no changes. Every run verifies the synthetic configuration hash is identical, no unreviewed value appears in output and no destination entries exist. All directories are retained.

The fixture script explicitly creates and verifies owner-only fixture directories (0700) and configuration (0600), even under permissive umasks or inherited default ACLs. Configuration observation reports the specific failed safety category without revealing configuration contents. It never changes permission bits on a real Steam account configuration.
