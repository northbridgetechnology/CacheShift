# CacheShift

Linux gaming storage optimization and cache management. **Keep games where they are; place performance-sensitive data on faster storage.**

CacheShift is an offline-first Rust CLI and planned native egui desktop application. Arch Linux/CachyOS and native Steam are the first target. MIT licensed.

## Status: M2 planning preview

Read-only native Steam discovery, library and PCI GPU inventory, standard Proton prefix/Steam shader cache inspection, and JSON export. The M2 preview adds single-app optimization planning, basic infrastructure AppID classification, a destination capacity estimate, and read-only inspection of supported literal private cache launch assignments. Migrations, launch-option editing, batch plans, GUI, performance monitoring and rollback are not implemented yet. No Steam files or configuration are changed. Detected cache paths do not prove actual shader reuse. External libraries in conventional mount directories without a dedicated observed mount are conservatively skipped.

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
cargo run -p cacheshift-cli -- plan 2694490 --profile balanced
cargo run -p cacheshift-cli -- plan 2694490 --profile conservative --format json
```

Use `--steam-root PATH` for a non-default native Steam installation or multiple detected installations. `analyze` accepts `--library PATH` to disambiguate duplicate app IDs. The first build requires access to Rust dependency sources or a local dependency cache; the runtime does not require network access.

First validate output on an Arch/CachyOS host. Known limitations: Flatpak/other providers, manually registered paths, complex storage topologies, actual renderer/tool detection, and measured cache sizes are planned. The planner uses observed GNU df capacity and a GNU du apparent-size estimate plus padding only for an eligible HDD-prefix candidate; these are not transactional write preflight. Literal private NVIDIA/VKD3D cache paths are observations from supported Steam launch-option forms only, not runtime proof. Manifest sizes are metadata, not measured disk allocation. PCI device vendor/driver are observed, not evidence of the active game GPU.

## Safety policy

Do not run CacheShift as root. Never test migrations on a live prefix first. Keep all original data; refuse unavailable drives and conflicts. Prefixes may contain saves, and rollback must preserve newer data. Cache persistence does not prove cache hit rates or faster loading.

M1 was compiled, formatted, linted, tested and run successfully on a real native Steam/CachyOS host. M2 compiled and all 11 tests passed in GitHub Actions; Clippy completed successfully. Formatting was applied using CI output. Real-host validation of the planning commands remains pending.

The `plan` command is always a preview: it has no apply mode. Optional `--destination PATH` specifies the managed data root, `--reserve-gib N` changes the advisory free-space reserve (default 50 GiB), and `--account ID` selects a numeric local Steam userdata directory if ambiguous. Built-in profiles are compiled policies for this preview; external TOML import is not implemented. Existing symlinks and manual cache paths remain untouched. Do not use plan output as a migration script.
