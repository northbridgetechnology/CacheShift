# M6.3a — Journaled application executor (generated fixture only)

The first integrated write-capable configuration transaction accepts **new
private generated roots only**, not an existing Steam root or stage. It uses
the actual M6.1 scoped patch/staging engine and M6.2 application gate. This does
not enable live application, rollback, recovery writes or cache migration.

## Reproduction

Close Steam normally, then select existing owner-only mode-0700 fixture
parents on supported writable volumes. The fast volume must be observed as
non-rotational, with at least 1 GiB advisory reserve.

```bash
bash scripts/test-launch-commit.sh /path/to/hdd "$HOME/.local/share"
```

Or run a single generated transaction:
```sh
SOURCE=$(mktemp -d /path/to/hdd/cacheshift-test.XXXXXXXX)
FAST=$(mktemp -d "$HOME/.local/share/cacheshift-test.XXXXXXXX")
chmod 700 "$SOURCE" "$FAST"
cacheshift launch-commit-fixture --source-parent "$SOURCE" --fast-parent "$FAST" --approve-fixture-apply
```

Use the explicitly printed Source root, Stage and Journal to inspect:
```sh
cacheshift launch-commit-inspect --source-root /absolute/generated/source --stage /absolute/generated/stage --journal /absolute/generated/journal
```

The fixture command refuses --steam-root and accepts no existing config or
stage as a mutation input. Consent and a closed observed runtime are checked
before fixture creation. It creates a synthetic account and app, separate
private stage/journal and empty fast cache destination.

## Protocol

1. Stage the original and scoped proposal privately; verify the fresh
   application gate with no unavailable libraries and runtime observed closed.
2. Cooperatively lock the retained stage, journal and config directory.
   Re-observe current install, full source bytes/stamp, exact scoped patch,
   inventory and runtime. Bind intent to directory identities, mount
   evidence, stage record digest and original/proposal hashes.
3. Record and synchronize a non-replacing intent. Create and sync a mode-0600
   sibling replacement on the source config filesystem; verify bytes, identity,
   UID/GID and mode. Record its verified stamp and intent digest.
4. Repeat gate evidence, runtime, mount and namespace checks. Descriptor-relative
   Linux RENAME_EXCHANGE swaps the two entries without discarding either.
   No overwrite fallback. Synchronize the config directory.
5. Independently verify the exact proposed bytes/inode active and original
   bytes/inode retired, original basic observed metadata except ctime changed
   by rename, and mount/runtime observations. Record the verified outcome,
   bound to the previous record digest.

All three copies (original private backup, original inode at exchange name,
and staged proposal) are retained. The exchange is not a compare-and-swap;
cooperative locks cannot exclude Steam or a non-cooperating same-user writer.
No automatic repair is attempted after an uncertain exchange.

## Boundaries and expected observations

| Stop | Inspector status | Exit |
| --- | --- | --- |
| intent | IntentOnly | 2 |
| replacement-unrecorded | ReplacementUnrecorded | 2 |
| replacement-verified | ReplacementVerified | 2 |
| exchange-unrecorded | ExchangeUnrecorded | 2 |
| completed | Completed | 0 |
| changed/missing/conflicting evidence | Conflict | 2 |
| Invalid inputs, I/O or refusal before transaction | Error | 1 |

Inspection reads the explicitly selected paths, checks generated private
identity/prefixes and record chain, compares the retained scoped patch and
current namespace/bytes/stamps, and repeats current observation. An unrecorded
replacement is only a current matching observation, not proof of its history.
The inspector never resumes, restores, repairs or removes a file.

The regression exercises all five boundaries, consent refusal and an
intervening edit. It verifies active and retained bytes, unchanged hashes
during inspection, and empty cache destinations. Actual shutdown never
runs in CI or the script.

This is a fixture-only milestone. Full ACL/xattr/flags metadata fidelity,
multi-transaction account coordination, actual durable recovery actions,
namespace race mitigation and explicit live application consent remain
future requirements. Power-loss durability and historical authenticity are
not established by successful synchronization and current observations.
