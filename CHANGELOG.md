# Changelog

## Unreleased
- M0: design baseline, test strategy, example profiles and Rust workspace.
- M1 preview: read-only native Steam inventory, KeyValues parsing, mount awareness, GPU inventory, prefix and shader directory inspection, and CLI text/JSON output.
- No functional migration or configuration editing. M1 built and validated on native Steam/CachyOS.
- M2 preview: single-app read-only plans, known infrastructure exclusion, mount-aware destination/capacity estimates, existing symlink and historical backup review, conservative literal cache-path inspection, additional tests. M2 compiled and 11 tests passed in CI and on CachyOS; real-host preview behavior validated.
- M3.1 preview: read-only prefix preflight, mount writability and path checks, conservative process observation, source-tree inspection, capacity re-estimation and rechecks. No apply, shutdown, or migration authorization.
- M3.1 refinement: corroborate protected systemd user-session manager/PAM helper identity before excepting denied environment reads, report active and unknown PIDs together, and retain fail-closed behavior for other unknown processes.
- M3.1 runtime review: distinguish observed gaming activity from unverified process environments; allow independent read-only source/capacity diagnostics only if structural checks pass and no gaming process is observed. RuntimeUnverified remains exit 2; preflight JSON schema version 2. No write authorization.
- M3.1 real-host validation: independent structure, source-tree, capacity, mount and path rechecks passed on a disposable ext4 HDD to Btrfs NVMe fixture; inaccessible desktop process environments remained explicitly unverified.
- M3.2: generated disposable copy fixture, GNU archive-copy backend, independent SHA-256/tree/link/basic-metadata verification and observed source snapshot comparison. No live prefix copy, backup, link switch, or apply command.
- M3.2 refinement: request private mode 0700 during workspace creation (tempfile directory defaults are influenced by umask), verify the workspace mode explicitly, and return individual path/owner/mode/mount guard diagnostics.
- M3.2 real-host validation: all 27 tests passed on CachyOS and a generated ext4 HDD to Btrfs NVMe fixture verified 8 directories, 5 regular files, 3 symlinks and 1 hard-link group (65,641 logical bytes), including hashes and basic metadata. The earlier 0777/0755 workspace permission mismatch was confirmed; the explicit 0700 fix passed. No live Steam writes.
- M3.3 fixture preview: append-only, synchronized intent/start/verified records, controlled missing-outcome simulation and read-only journal inspection. No live migration or recovery actions.
- M3.3 real-host validation: all 31 tests, formatting and strict Clippy passed on CachyOS. The normal and two controlled-interruption ext4 HDD to Btrfs NVMe runs recorded CopyVerified (0), IntentRecorded (2), and CopyStarted (2), respectively, and retained their fixture workspaces.
- M3.4a preview: read-only reconciliation of v1 fixture records with current source/copy snapshots, explicitly selected parent/mount/identity guards and conflict reporting. No recovery, switching or rollback authorization.
- M3.4a real-host validation: all 36 tests, formatting and strict Clippy passed on CachyOS. The original ext4-to-Btrfs journal workspaces reconciled as MatchingCopyRecorded (0), IntentOnlyNoCopy (2), and MatchingCopyUnrecorded (2), with no recovery writes.
- M3.4b fixture preview: verified disposable copy, separate switch-intent manifest and append-only journal, descriptor-relative non-replacing backup rename and symbolic link creation, verified original backup and link, controlled missing-outcome checkpoints. No existing prefix inputs, live migration, recovery or rollback.
