# Changelog

## Unreleased
- M0: design baseline, test strategy, example profiles and Rust workspace.
- M1 preview: read-only native Steam inventory, KeyValues parsing, mount awareness, GPU inventory, prefix and shader directory inspection, and CLI text/JSON output.
- No functional migration or configuration editing. M1 built and validated on native Steam/CachyOS.
- M2 preview: single-app read-only plans, known infrastructure exclusion, mount-aware destination/capacity estimates, existing symlink and historical backup review, conservative literal cache-path inspection, additional tests. M2 compiled and 11 tests passed in CI and on CachyOS; real-host preview behavior validated.
- M3.1 preview: read-only prefix preflight, mount writability and path checks, conservative process observation, source-tree inspection, capacity re-estimation and rechecks. No apply, shutdown, or migration authorization.
