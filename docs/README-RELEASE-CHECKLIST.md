# Public documentation and media release checklist

The README is a product artifact and a release gate. Keep current capabilities separate from planned functionality and use actual captured output rather than promotional mockups. The original [Path of Exile 2 case study](CASE-STUDY-POE2.md) must remain linked.

## README content

- [x] Ground the project in its original problem statement and anonymized diagnostic evidence.
- [x] Explain the different cache layers, Proton prefix risk and limits of the HDD/NVMe approach.
- [x] Include tested development/install commands, current feature status and safety caveats.
- [ ] Add a genuine application hero screenshot and a concise first-run walkthrough.
- [ ] Publish the supported distro, Steam packaging, GPU, renderer, filesystem and storage matrix; separate tested from experimental combinations.
- [ ] Document CLI help, quick/advanced GUI workflows, profile selection, manual library registration, mount handling, privilege requirements and optional update checks.
- [ ] Document migration, Steam shutdown consent, retained backups, adoption, rollback of current data, interrupted-transaction recovery and troubleshooting.
- [ ] Add uninstall instructions that do not remove managed data or backups.
- [ ] Link real releases/packages, issue templates, contribution and security reporting instructions; ensure license and install steps are accurate.
- [ ] Verify all relative links and media at the release commit and update limitations/roadmap.

## Media capture plan

These are planned filenames relative to the repository root, not existing assets. Embed them in the README only after the corresponding workflow works and the file has been captured and reviewed.

| Asset | Capture and caption |
| --- | --- |
| `docs/media/dashboard-dark.png` | Real GUI overview in dark theme showing detected SSD/HDD libraries and game data placement |
| `docs/media/dashboard-light.png` | Same real screen in system/light theme |
| `docs/media/game-analysis.png` | Game's asset, prefix and cache paths with actual storage and unknown states visible |
| `docs/media/quick-optimization.gif` | Select a test game, review a proposed plan, provide consent, run and verify an actual supported migration |
| `docs/media/advanced-plan.png` | Advanced choices, destination capacity, risks, skip reasons and backup policy |
| `docs/media/offline-library.png` | A disconnected test library detected and never selected for writes |
| `docs/media/cache-monitoring.png` | Real on-demand samples of persistence, sizes and timestamps; do not suggest a derived hit rate |
| `docs/media/rollback.gif` | Real disposable-prefix rollback preserving a deliberately newer test file, with backups still retained |
| `docs/media/cli-plan.gif` | Terminal scan, game selection, read-only plan and outcome |
| `docs/media/recovery.png` | Real interrupted-transaction recovery state from a controlled test |

For the README hero, use one legible static image, then a short quick-start GIF, then smaller screenshots alongside their relevant explanations. Put detailed media in this document or a user guide if the README becomes too long.

## Capture rules

1. Use a dedicated demo Steam installation or disposable fixture prefix for all mutation, rollback and recovery recordings. Confirm validation before recording. Never risk a personal live game save for a demo.
2. Capture the actual running build at the documented commit/release, with a consistent window size and readable terminal font. Record approximately 8–20-second GIFs where feasible. Include meaningful alt text, caption and a static alternative for animated workflows.
3. Use a generic demo username and paths or redact personal usernames, Steam account IDs, library inventories unrelated to the demo, device serials, hostnames, secrets and notifications. Do not upload raw private troubleshooting logs.
4. Do not portray unimplemented behavior, simulate faster load times, or label cache file growth as cache-hit measurements. Mark any fixture-only demo as such.
5. Verify media files render on GitHub, preserve important text when compressed, and avoid unnecessarily large GIFs. Do not add empty files or broken links before capture.
6. Review the README at the exact release commit. The first public release is not documentation-complete until the supported workflows are captured, linked and verified.

## Evidence gates for performance claims

If a future release includes a performance comparison, document the game build, Proton/runtime, GPU driver, storage devices, exact repeatable scene, cold versus warm run conditions, measurements over multiple runs, and variance. Preserve the raw measurements privately and publish a sanitized summary. Do not infer performance solely from cache size or the original investigation's two I/O samples.
