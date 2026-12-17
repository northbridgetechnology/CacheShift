# Architecture decision record baseline

- **ADR-001: Native Rust with shared engine.** Accepted. CLI planned with Clap; GUI planned with egui/eframe. No duplicated migration logic.
- **ADR-002: Three initial crates.** Proposed implementation simplification: core, CLI, GUI. Keep subsystem interfaces modular; extract crates only as complexity warrants. This replaces the earlier nine-crate proposal without removing functionality.
- **ADR-003: Local, explicit operations.** Accepted. Offline-first, optional updates off by default, no telemetry/daemon, no root required. Read-only commands always safe previews.
- **ADR-004: Model migrations as transactions.** Accepted. Durable journal and verified staging, backup retention until explicit cleanup. Multi-filesystem changes are not atomic.
- **ADR-005: Protect newer saves during rollback.** Accepted; reverse-migrate live prefix rather than blindly restore old snapshot. Historical restore is distinct and explicit.
- **ADR-006: Narrow first write support.** Proposed MVP: native Steam on Arch/CachyOS, local compatible filesystems, confirmed Proton; NVIDIA/VKD3D validated against current tool versions. Broader support later.
- **ADR-007: Preserve global Steam settings.** Proposed safer default: diagnose global shader settings but leave them alone. Per-game private caches are distinct from Steam-managed shader data.
- **ADR-008: Reversible, scoped launch config.** Accepted. Preserve raw value, compare expected prior state, block unsupported shell grammar or ambiguous accounts, no arbitrary profile commands.
- **ADR-009: XDG and mount-aware storage.** Accepted. Prefixes in persistent data; disposable caches in cache tier; offline mounts never recreated; user-approved destination.
- **ADR-010: Evidence-based UX.** Accepted. Cache presence, persistence, actual runtime usage, and measured performance are distinct observations.
- **ADR-011: Adoption not ownership by guess.** Accepted. Existing optimized games can be tracked read-only or explicitly adopted; unknown origins cannot be rolled back.
- **ADR-012: MIT license and package metadata.** Accepted license; proposed copyright holder CacheShift contributors. Repository and AUR names pending verification.
- **ADR-013: Managed identity survives Steam library moves.** Accepted requirement. Track stable managed-game identity separately from current library bindings, retain original transaction/backup provenance, detect external moves on demand and require explicit reconciled rebind; ambiguous or divergent data blocks writes. Steam remains responsible for asset moves. See [Steam library moves](STEAM-LIBRARY-MOVES.md).
