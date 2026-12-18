# M5.7: read-only launch configuration preflight

This is an observation milestone, not an apply command. It reuses the M5.6 pure
patch preview and repeats independent checks over current discovered state.
Run as the ordinary Steam user; do not use sudo.

```sh
cacheshift runtime-check
cacheshift launch-preflight 2694490 --backend vkd3d --nvidia
```

The launch command accepts the same profile, backend, NVIDIA, library, account,
destination and destination reserve selection as launch-preview. A selected
library path cannot override duplicate-app ambiguity. Existing valid cache
overrides are preserved. No eligible patch means no transaction is needed.

| Status | Exit | Interpretation |
|---|---:|---|
| NotApplicable | 0 | No eligible changes; initial runtime observation is informational |
| Blocked | 2 | Active runtime, changed evidence, invalid patch or structural/access/storage blocker |
| RuntimeUnverified | 2 | No hard blocker but runtime observation remains uncertain |
| InventoryUnverified | 2 | No hard blocker/runtime uncertainty, but registered libraries or discovery warnings remain unresolved |
| ObservedChecksPassed | 0 | Repeated observable checks passed, not clearance to write |

The standalone runtime-check returns 0 only for NoMatchingProcessObserved, and
2 for Active or Unverified. It observes the invoking user's visible processes;
it accepts no Steam root, emits no raw command lines or environments, never
signals processes, and bounds initial-environment reads at 1 MiB. Protected
systemd user-session identity corroboration is unchanged. Uninspectable or
oversized initial environments are not silently ignored. Process observation
is not a lock: other users, hidden processes, namespaces, newly started Steam
and unknown runtimes remain limitations. Exit Steam normally if desired and
repeat; never terminate desktop or system processes to obtain a passing result.

For a patch candidate, repeat library discovery and patch planning. Observe
the owned regular configuration, canonical ordinary install directory, owner
modes, effective access, same supported writable configuration mount, file
bytes and observed metadata, and recheck these after the second preview.
Capacity is advisory: 64 MiB plus twice the combined original and proposed
configuration lengths on the configuration volume. This is separate from the
cache destination reserve; quotas and actual allocation are not verified.
Offline libraries remain unverified for future config writes; the tracking
rebind acknowledgement policy does not authorize other transactions.

A read-only observation can update access times. No destination directories,
backup, journal, file lock, config change, process shutdown or game launch is
performed. JSON includes read_only=true and write_authorized=false.
Later milestones must implement coordination, guarded durable changes,
retained backups, recovery and explicit consent before allowing live apply.

## Real-host regression

Use the generated M5.6 synthetic library and compare its config hash and count
of entries under its destination before and after launch-preflight. Test a
candidate with Steam active and normally closed; runtime uncertainty can
persist even after normal closure. Test the real game's existing overrides
with the no-op case. None of these tests authorize migration or modification of
Steam data.
