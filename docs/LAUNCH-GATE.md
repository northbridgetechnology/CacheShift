# M6.2 — Final observational launch application gate

This milestone does **not** apply launch options, move any existing prefix,
or create cache directories. It revalidates an already prepared M6.1 stage
against current selected app/account/options, retained private copies, library
inventory and runtime. A later mutation executor needs its own consent,
exclusive coordination, fresh revalidation, metadata checks, durable recovery
and safely bounded commit. No gate result is a write authorization.

## Exact offline-library acknowledgement

Steam may remember removable libraries used on another computer. With the
same known-offline paths and unchanged staged inventory, repeat the option
once for each path. Do not acknowledge a library if its absence is unexpected.
Missing, additional or duplicate paths are refused. Inventory warnings or
unknown library availability cannot be acknowledged away. Returning drives,
new registrations, changed mount observations and Steam Move Install invalidate
the stage. Discover again and prepare a fresh stage; do not rewrite old records
or assume a same AppID has the same install identity. Tracked relocation has
its separate move review/rebind procedure; a launch gate does not rebind it.

```sh
cacheshift launch-apply-check APP_ID --account ACCOUNT_ID --backend vkd3d \
  --workspace /absolute/private/generated/workspace \
  --ack-offline-library /run/media/USER/OfflineDrive/SteamLibrary
```

Use exactly the same profile, destination, backend, NVIDIA choice and reserve
as staging. Omit the acknowledgement options when no offline paths are listed.
The acknowledgement covers only this invocation; no reusable permission is
recorded. The inventory field means that no unknown/warning was observed,
not that all registered libraries are online.

## Runtime and normal Steam exit

```sh
cacheshift runtime-check
# Only after game exit, saving work and finishing pending downloads/cloud sync:
cacheshift steam-shutdown --approve-steam-shutdown
cacheshift runtime-check
```

Manual Steam > Exit remains the recommended fallback. The optional shutdown
command checks for the native client, rejects observed non-client compatibility
processes, and attempts the packaged /usr/bin/steam -shutdown invocation only
with explicit approval. It never sends a termination signal, force-kills,
restarts Steam intentionally, or runs the gate/application automatically.
If the client disappears between observation and invocation the launcher may
behave differently; the bounded launcher wait and independent runtime recheck
are not guarantees of closure. RequestPending/RequestSent are not proof of
runtime clearance. No approved shutdown command is run by any regression.

M6.2.1 adds a special check for the native client pressure-vessel helper
observed on CachyOS. A pv-adverb is accepted **for shutdown-request selection
only** if its exact known executable, regular-file metadata, non-game
environment, same-user scope and process ancestry place it between an outer
and an inner native Steam client. A game wrapper in the same service does
not qualify. Every active process must be classified, and the active identities
must match a fresh recheck; the refusal includes unconfirmed PIDs. This is
not runtime clearance and no helper process is killed.

Runtime observation adds narrow corroboration of protected KDE compositor,
KDE authorization agent and document-portal FUSE helper identities using
expected UID, package path/invocation, service cgroup, ancestry and stable
process identity. Only denied environment reads are considered; an observed
gaming marker still blocks. Unknown/mismatched processes stay unknown, and
no name-only exception or elevation is used. For the privileged document
portal helper, M6.2.1 permits a bare fusermount3 argv0 only with a root-owned
setuid package, matching real/effective/saved/filesystem UIDs, exact expected
service and verified direct portal parent, expected document mount argument,
and exact visible fuse.portal mount. No other FUSE process qualifies. This remains a heuristic,
not authentication or a guarantee against concurrent processes.

## Outcomes

| Gate status | Exit | Meaning |
| --- | --- | --- |
| Conflict | 2 | Retained stage verification failed |
| Stale | 2 | Current source, install, inventory or proposal differs |
| Blocked | 2 | Hard blocker, active runtime, inventory warning or unknown library |
| RuntimeUnverified | 2 | Runtime could not be adequately observed |
| OfflineAcknowledgementRequired | 2 | Exact offline path list not supplied |
| ObservedReady | 0 | All current observational checks passed; no write permission |
| Error | 1 | Invalid input, unsafe state, discovery, I/O or locking error |

The gate holds a shared cooperative private-workspace lock; it cannot prevent
Steam or another process from starting or writing after observation. Raw
account configuration and unrelated environment values are not emitted.
Private backups remain private and retained.

## Validation

```sh
bash scripts/test-launch-gate.sh /path/to/hdd "$HOME/.local/share"
```

The script creates only new synthetic directories and private configuration
copies. It exercises missing/wrong/duplicate/exact acknowledgement, a returning
library, a simulated Steam install move, and source/stage/destination
preservation. Runtime activity can still block a correct acknowledgement;
rerun with Steam closed to test the ready outcome. Retain all fixtures.
Fast destination behavior requires a real supported non-rotational mount.

The next [generated-only M6.3a executor](LAUNCH-COMMIT-FIXTURE.md) consumes this gate for newly generated fixtures, then rechecks evidence under cooperative locks at the exchange boundary. Live application remains disabled.
