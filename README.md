# CacheShift

Linux gaming storage optimization and cache management. **Keep games where they are; place performance-sensitive data on faster storage.**

CacheShift is an offline-first Rust CLI and planned native egui desktop application. Arch Linux/CachyOS and native Steam are the first target. MIT licensed.

## Status: M1 discovery preview

Read-only native Steam discovery, library and PCI GPU inventory, standard Proton prefix/Steam shader cache inspection, and JSON export. Migrations, launch-option editing, private driver caches, GUI, performance monitoring and rollback are not implemented yet. No Steam files or configuration are changed. Detected cache paths do not prove actual shader reuse. External libraries in conventional mount directories without a dedicated observed mount are conservatively skipped.

## Start here

- [Development blueprint](docs/DEVELOPMENT-BLUEPRINT.md): scope, interfaces, migration safety and roadmap.
- [Test strategy](docs/TEST-STRATEGY.md): tests and release gates.
- [Architecture decisions](docs/DECISIONS.md): decision log.

## Local development

On a Rust-equipped Linux host, from the repository root:

```sh
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p cacheshift-cli -- scan
cargo run -p cacheshift-cli -- libraries list
cargo run -p cacheshift-cli -- games list
cargo run -p cacheshift-cli -- analyze 2694490
cargo run -p cacheshift-cli -- doctor --format json
```

Use `--steam-root PATH` for a non-default native Steam installation or multiple detected installations. `analyze` accepts `--library PATH` to disambiguate duplicate app IDs. The first build requires access to Rust dependency sources or a local dependency cache; the runtime does not require network access.

First validate output on an Arch/CachyOS host. Known limitations: Flatpak/other providers, manually registered paths, complex storage topologies, free-capacity calculation, actual renderer/tool detection, private shader-cache paths and cache sizes are planned, not yet supported. Manifest sizes are metadata, not measured disk allocation. PCI device vendor/driver are observed, not evidence of the active game GPU.

## Safety policy

Do not run CacheShift as root. Never test migrations on a live prefix first. Keep all original data; refuse unavailable drives and conflicts. Prefixes may contain saves, and rollback must preserve newer data. Cache persistence does not prove cache hit rates or faster loading.

The M1 implementation was authored in a workspace without a Rust toolchain: compilation, formatting and lint verification are pending on a Rust-equipped host. The intended behavior above must be validated before treating the milestone as complete.
