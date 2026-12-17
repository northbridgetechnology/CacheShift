//! Advisory per-game shader path proposals. Never edit launch options, create paths or move caches.
use crate::{
    launch, planner, preflight, shader_report, storage, Game, Inventory, Mount, Profile,
    ShaderObservation, ShaderReport,
};
use serde::Serialize;
use std::{
    env, fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const GIB: u64 = 1024 * 1024 * 1024;
const DEFAULT_RESERVE_GIB: u64 = 50;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsBackend {
    Unknown,
    Vkd3d,
    DxvkShader,
    DxvkLegacy,
    Native,
}

#[derive(Debug, Clone)]
pub struct ShaderPlanOptions {
    pub profile: Profile,
    pub backend: GraphicsBackend,
    pub nvidia: bool,
    pub destination: Option<PathBuf>,
    pub reserve_gib: Option<u64>,
    pub account: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct ShaderTarget {
    pub root: PathBuf,
    pub existing_ancestor: Option<PathBuf>,
    pub mount: Option<Mount>,
    pub available_bytes: Option<u64>,
    pub reserve_bytes: u64,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct ShaderPlanStep {
    pub component: String,
    pub status: String,
    pub reason: String,
    pub configured_path: Option<PathBuf>,
    pub observed_mount: Option<Mount>,
    pub variable: Option<String>,
    pub proposed_path: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct ShaderPlan {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub library: PathBuf,
    pub profile: Profile,
    pub user_declared_backend: GraphicsBackend,
    pub nvidia_requested: bool,
    pub nvidia_driver_observed: bool,
    pub account: Option<u64>,
    pub launch_inspection: String,
    pub destination: ShaderTarget,
    pub steps: Vec<ShaderPlanStep>,
    pub notes: Vec<String>,
    pub preview_only: bool,
}

fn path_ok(path: &Path) -> bool {
    path.is_absolute()
        && path != Path::new("/")
        && !path.components().any(|c| matches!(c, Component::ParentDir))
        && path
            .to_str()
            .is_some_and(|s| !s.chars().any(char::is_control) && s.len() <= 4096)
}

fn default_root() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(path.join("cacheshift"));
    }
    Ok(
        PathBuf::from(env::var_os("HOME").ok_or("HOME unavailable; specify --destination")?)
            .join(".cache/cacheshift"),
    )
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

// Root/AppID/account scoped, intentionally independent of the current library.
// Naming is not proof of ownership or collision freedom.
fn target_path(root: &Path, game: &Game, account: u64, leaf: &str) -> PathBuf {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in game.steam_root.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    root.join("games")
        .join(format!(
            "steam-{}-{hash:016x}-account-{account}",
            game.app_id
        ))
        .join(leaf)
}

fn protected_paths(inventory: &Inventory, game: &Game, report: &ShaderReport) -> Vec<PathBuf> {
    let mut protected = vec![
        game.steam_root.clone(),
        game.install_dir.clone(),
        game.prefix.path.clone(),
        game.steam_shader_cache.path.clone(),
    ];
    protected.extend(game.prefix.resolved_path.iter().cloned());
    protected.extend(inventory.libraries.iter().map(|l| l.path.clone()));
    protected.extend(
        inventory
            .libraries
            .iter()
            .filter_map(|l| l.resolved_path.clone()),
    );
    for row in &report.observations {
        if row.provenance == "literal_launch_path" || row.provenance == "literal_disable_setting" {
            protected.extend(row.path.iter().cloned());
            protected.extend(row.resolved_path.iter().cloned());
        }
    }
    protected
}

fn inspect_target(
    root: PathBuf,
    reserve_bytes: u64,
    uid: u32,
    mounts: &[Mount],
    protected: &[PathBuf],
) -> ShaderTarget {
    let mut result = ShaderTarget {
        root,
        existing_ancestor: None,
        mount: None,
        available_bytes: None,
        reserve_bytes,
        status: "destination_unverified".into(),
    };
    if !path_ok(&result.root) || protected.iter().any(|p| overlaps(p, &result.root)) {
        result.status = "unsafe_or_overlapping_destination".into();
        return result;
    }
    if storage::stale_external_mount(&result.root, storage::for_path(mounts, &result.root)) {
        result.status = "destination_offline_or_unverified".into();
        return result;
    }
    let Ok(ancestor) = planner::existing_ancestor(&result.root) else {
        return result;
    };
    let mount = storage::for_path(mounts, &ancestor).cloned();
    result.existing_ancestor = Some(ancestor.clone());
    result.mount = mount;
    let Some(mount) = &result.mount else {
        return result;
    };
    if mount.rotational != Some(false)
        || !mount.writable
        || !matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs" | "f2fs")
    {
        result.status = "destination_not_confirmed_fast_writable_local_storage".into();
        return result;
    }
    if !fs::symlink_metadata(&ancestor)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o300 == 0o300)
    {
        result.status = "destination_owner_or_access_unverified".into();
        return result;
    }
    result.available_bytes = planner::available(&ancestor);
    result.status = match result.available_bytes {
        Some(n) if n > reserve_bytes => "reserve_observed_preview_only",
        Some(_) => "insufficient_reserve",
        None => "available_capacity_unverified",
    }
    .into();
    result
}

fn row<'a>(report: &'a ShaderReport, label: &str) -> Option<&'a ShaderObservation> {
    report
        .observations
        .iter()
        .find(|row| row.component == label)
}

fn observed_fast(row: &ShaderObservation) -> bool {
    matches!(
        row.state.as_str(),
        "directory" | "regular_file" | "partial_sample"
    ) && row.mount.as_ref().and_then(|m| m.rotational) == Some(false)
}

struct Candidate<'a> {
    label: &'a str,
    variable: &'a str,
    leaf: &'a str,
    selected: bool,
    alternative: Option<&'a str>,
    other_version: Option<&'a str>,
}

struct Preview<'a> {
    report: &'a ShaderReport,
    game: &'a Game,
    opts: &'a ShaderPlanOptions,
    dest: &'a ShaderTarget,
    mounts: &'a [Mount],
    protected: &'a [PathBuf],
    uid: u32,
}

impl Preview<'_> {
    fn candidate(&self, candidate: Candidate<'_>) -> ShaderPlanStep {
        let observed = row(self.report, candidate.label);
        let mut step = ShaderPlanStep {
            component: candidate.label.into(),
            status: "review".into(),
            reason: "Cache observation unavailable.".into(),
            configured_path: observed.and_then(|r| r.path.clone()),
            observed_mount: observed.and_then(|r| r.mount.clone()),
            variable: None,
            proposed_path: None,
        };
        let Some(observed) = observed else {
            return step;
        };
        if observed.provenance == "literal_disable_setting" {
            step.status = "preserve_disabled".into();
            step.reason =
                "Explicit disable setting observed; do not enable or override it automatically."
                    .into();
            return step;
        }
        if observed.provenance == "literal_launch_path" {
            step.status = if observed_fast(observed) {
                "preserve_existing_fast"
            } else {
                "preserve_existing_review"
            }
            .into();
            step.reason = if observed_fast(observed) {
                "Existing literal path is observed on non-rotational storage. Preserve its configuration and files."
            } else {
                "Existing literal override may be slow, missing, aliased or unverified. Preserve it; manual review before considering a replacement."
            }.into();
            return step;
        }
        if !self.report.launch_settings_parsed || self.report.account.is_none() {
            step.status = "launch_settings_unverified".into();
            step.reason = "Require a uniquely selected, supported account-scoped literal launch configuration.".into();
            return step;
        }
        if !candidate.selected {
            step.status = "applicability_unconfirmed".into();
            step.reason = "No explicit confirmation of the applicable graphics layer/driver setting; do not propose an override.".into();
            return step;
        }
        if let Some(other) = candidate
            .other_version
            .and_then(|label| row(self.report, label))
        {
            if matches!(
                other.provenance.as_str(),
                "literal_launch_path" | "literal_disable_setting"
            ) {
                step.status = "version_configuration_conflict".into();
                step.reason = "Other DXVK cache generation has an existing literal setting; verify the installed DXVK version before changing anything.".into();
                return step;
            }
        }
        if self.opts.profile == Profile::Conservative {
            step.status = "conservative_no_change".into();
            step.reason =
                "Conservative profile preserves defaults; no private path proposal.".into();
            return step;
        }
        if self.report.other_launch_assignments {
            step.status = "other_launch_assignments_review".into();
            step.reason = "Other literal assignments exist; their values are not exposed. Review potential overrides before adding a cache setting.".into();
            return step;
        }
        if let Some(default) = candidate
            .alternative
            .and_then(|label| row(self.report, label))
        {
            if observed_fast(default) {
                step.status = "possible_fast_default_review".into();
                step.reason = "Possible default or historical cache is already observed on fast storage. Verify actual use before introducing isolation.".into();
                return step;
            }
        }
        if self.dest.status != "reserve_observed_preview_only" || !self.game.install_present {
            step.status = "destination_or_install_unverified".into();
            step.reason = "Require observed installation and a suitable fast destination with free-space reserve.".into();
            return step;
        }
        let target = target_path(
            &self.dest.root,
            self.game,
            self.report.account.unwrap(),
            candidate.leaf,
        );
        let safe = path_ok(&target)
            && !self.protected.iter().any(|p| overlaps(p, &target))
            && matches!(fs::symlink_metadata(&target), Err(e) if e.kind() == ErrorKind::NotFound)
            && planner::existing_ancestor(&target).is_ok_and(|ancestor| {
                fs::symlink_metadata(&ancestor)
                    .is_ok_and(|m| m.is_dir() && m.uid() == self.uid && m.mode() & 0o300 == 0o300)
                    && storage::for_path(self.mounts, &ancestor).map(|m| m.id)
                        == self.dest.mount.as_ref().map(|m| m.id)
            });
        if !safe {
            step.status = "target_collision_or_unverified".into();
            step.reason = "Target exists, overlaps existing data, or has an unsafe ancestor or mount. No adoption or overwrite.".into();
            return step;
        }
        if candidate.variable == launch::NVIDIA_PATH {
            if let Some(limit) = self.report.literal_controls.get(launch::NVIDIA_SIZE) {
                if *limit
                    > self
                        .dest
                        .available_bytes
                        .unwrap_or_default()
                        .saturating_sub(self.dest.reserve_bytes)
                {
                    step.status = "configured_limit_exceeds_headroom_review".into();
                    step.reason = "Existing configured NVIDIA maximum exceeds observed free-space headroom; preserve limit, review capacity.".into();
                    return step;
                }
            }
        }
        step.status = "private_path_candidate".into();
        step.reason = "User-selected graphics layer and suitable observed destination; preview a new per-game path only. Existing cache data would remain untouched; runtime compatibility and space demand are unverified.".into();
        step.variable = Some(candidate.variable.into());
        step.proposed_path = Some(target);
        step
    }
}

fn preserve(label: &str, observation: Option<&ShaderObservation>, reason: &str) -> ShaderPlanStep {
    ShaderPlanStep {
        component: label.into(),
        status: "preserve_observed_or_default".into(),
        reason: reason.into(),
        configured_path: observation.and_then(|r| r.path.clone()),
        observed_mount: observation.and_then(|r| r.mount.clone()),
        variable: None,
        proposed_path: None,
    }
}

pub fn shader_plan(
    inventory: &Inventory,
    game: &Game,
    options: ShaderPlanOptions,
) -> Result<ShaderPlan, String> {
    let report = shader_report(inventory, game, options.account)?;
    let root = options.destination.clone().map_or_else(default_root, Ok)?;
    let reserve = options
        .reserve_gib
        .unwrap_or(DEFAULT_RESERVE_GIB)
        .checked_mul(GIB)
        .ok_or("reserve too large")?;
    let mounts = storage::read()?;
    let uid = preflight::current_uid()?;
    let protected = protected_paths(inventory, game, &report);
    let destination = inspect_target(root, reserve, uid, &mounts, &protected);
    let nvidia_observed = inventory
        .gpus
        .iter()
        .any(|gpu| gpu.vendor == "NVIDIA" && gpu.driver.as_deref() == Some("nvidia"));
    let preview = Preview {
        report: &report,
        game,
        opts: &options,
        dest: &destination,
        mounts: &mounts,
        protected: &protected,
        uid,
    };
    let mut steps = vec![
        preserve(
            "Steam-managed shader cache",
            row(&report, "Steam-managed shader cache"),
            "Steam owns this path. Do not redirect, clear or change global shader pre-caching.",
        ),
        preview.candidate(Candidate {
            label: "NVIDIA driver cache",
            variable: launch::NVIDIA_PATH,
            leaf: "nvidia",
            selected: options.nvidia && nvidia_observed,
            alternative: None,
            other_version: None,
        }),
        preview.candidate(Candidate {
            label: "VKD3D-Proton cache",
            variable: launch::VKD3D_PATH,
            leaf: "vkd3d",
            selected: options.backend == GraphicsBackend::Vkd3d,
            alternative: Some("VKD3D install-directory cache file"),
            other_version: None,
        }),
        preview.candidate(Candidate {
            label: "DXVK shader cache",
            variable: launch::DXVK_PATH,
            leaf: "dxvk-shader",
            selected: options.backend == GraphicsBackend::DxvkShader
                && options.profile == Profile::Advanced,
            alternative: Some("DXVK prefix cache directory"),
            other_version: Some("DXVK legacy state cache"),
        }),
        preview.candidate(Candidate {
            label: "DXVK legacy state cache",
            variable: launch::DXVK_LEGACY_PATH,
            leaf: "dxvk-state",
            selected: options.backend == GraphicsBackend::DxvkLegacy
                && options.profile == Profile::Advanced,
            alternative: None,
            other_version: Some("DXVK shader cache"),
        }),
    ];
    for r in &report.observations {
        if matches!(
            r.provenance.as_str(),
            "built_in_game_profile"
                | "possible_default_or_historical_file"
                | "possible_version_dependent_default"
        ) {
            steps.push(preserve(&r.component, Some(r), "Preserve observed files or absence; default and historical artifacts are not assigned to an active renderer or automatically relocated."));
        }
    }
    Ok(ShaderPlan {
        schema_version: 1, app_id: game.app_id, name: game.name.clone(), library: game.library.clone(),
        profile: options.profile, user_declared_backend: options.backend, nvidia_requested: options.nvidia,
        nvidia_driver_observed: nvidia_observed, account: report.account, launch_inspection: report.launch_inspection,
        destination, steps,
        notes: vec![
            "The selected backend and NVIDIA request are user declarations, not detection of the running renderer or driver version. DXVK proposals require advanced mode and explicit modern/legacy selection.".into(),
            "Target naming is scoped by Steam root, AppID, and account, not library; it is a non-cryptographic naming convention, not a managed identity or permission to adopt data.".into(),
            "Only individual candidate path assignments are shown; no complete shell command is generated and no existing assignment, cache-enable flag, size limit or launch argument is replaced.".into(),
            "Free-space reserve is a point-in-time host observation, not a quota or estimate of future cache growth. Multiple proposals share capacity; no allocation is reserved.".into(),
            "Existing private caches, game-owned caches, historical files, Steam shader cache and Proton data are preserved. A new private path may initially be cold.".into(),
            "No mkdir, copying, cache clearing, Steam shutdown, config write, adoption, or live migration. Runtime path accessibility and graphics compatibility remain unverified.".into(),
        ], preview_only: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CachePresence, ShaderReport};
    use std::collections::BTreeMap;
    fn game() -> Game {
        let absent = |p: &str| CachePresence {
            path: p.into(),
            state: "missing".into(),
            resolved_path: None,
            mount: None,
        };
        Game {
            app_id: 42,
            name: "fixture".into(),
            install_dir: "/steam/library/common/game".into(),
            install_present: true,
            manifest_size_bytes: None,
            library: "/steam/library".into(),
            steam_root: "/steam".into(),
            prefix: absent("/steam/library/compatdata/42"),
            steam_shader_cache: absent("/steam/library/shadercache/42"),
        }
    }
    fn mount(root: &Path) -> Mount {
        Mount {
            id: 1,
            device: "1:1".into(),
            target: root.into(),
            source: "/dev/fixture".into(),
            filesystem: "ext4".into(),
            rotational: Some(false),
            writable: true,
        }
    }
    fn report(provenance: &str, mount: Option<Mount>) -> ShaderReport {
        ShaderReport {
            schema_version: 1,
            app_id: 42,
            name: "fixture".into(),
            library: "/steam/library".into(),
            launch_inspection: "fixture".into(),
            launch_settings_parsed: true,
            other_launch_assignments: false,
            account: Some(123),
            literal_controls: BTreeMap::new(),
            observations: vec![ShaderObservation {
                component: "VKD3D-Proton cache".into(),
                provenance: provenance.into(),
                path: mount.as_ref().map(|_| "/existing".into()),
                resolved_path: mount.as_ref().map(|_| "/existing".into()),
                mount,
                state: "directory".into(),
                sample: None,
            }],
            notes: vec![],
            runtime_verified: false,
            read_only: true,
        }
    }
    fn options(profile: Profile) -> ShaderPlanOptions {
        ShaderPlanOptions {
            profile,
            backend: GraphicsBackend::Vkd3d,
            nvidia: false,
            destination: None,
            reserve_gib: None,
            account: None,
        }
    }
    fn candidate() -> Candidate<'static> {
        Candidate {
            label: "VKD3D-Proton cache",
            variable: launch::VKD3D_PATH,
            leaf: "vkd3d",
            selected: true,
            alternative: None,
            other_version: None,
        }
    }

    #[test]
    fn target_name_survives_library_move_but_is_scoped_by_root_and_account() {
        let mut g = game();
        let root = Path::new("/cache/cacheshift");
        let first = target_path(root, &g, 123, "vkd3d");
        g.library = "/new/library".into();
        assert_eq!(first, target_path(root, &g, 123, "vkd3d"));
        assert_ne!(first, target_path(root, &g, 124, "vkd3d"));
        g.steam_root = "/other/steam".into();
        assert_ne!(first, target_path(root, &g, 123, "vkd3d"));
    }

    #[test]
    fn previews_new_path_without_creation_and_preserves_explicit_settings() {
        let t = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(t.path()).unwrap();
        let mounts = [mount(&root)];
        let dest = ShaderTarget {
            root: root.join("managed"),
            existing_ancestor: Some(root.clone()),
            mount: Some(mounts[0].clone()),
            available_bytes: Some(100 * GIB),
            reserve_bytes: 50 * GIB,
            status: "reserve_observed_preview_only".into(),
        };
        let g = game();
        let opts = options(Profile::Balanced);
        let uid = fs::metadata(&root).unwrap().uid();
        let r = report("no_literal_path_override", None);
        let p = Preview {
            report: &r,
            game: &g,
            opts: &opts,
            dest: &dest,
            mounts: &mounts,
            protected: &[],
            uid,
        };
        let proposed = p.candidate(candidate());
        assert_eq!(proposed.status, "private_path_candidate");
        assert_eq!(proposed.variable.as_deref(), Some(launch::VKD3D_PATH));
        let path = proposed.proposed_path.unwrap();
        assert!(!path.exists());
        fs::create_dir_all(&path).unwrap();
        assert_eq!(
            p.candidate(candidate()).status,
            "target_collision_or_unverified"
        );
        let mut other = report("no_literal_path_override", None);
        other.other_launch_assignments = true;
        let p = Preview {
            report: &other,
            ..p
        };
        assert_eq!(
            p.candidate(candidate()).status,
            "other_launch_assignments_review"
        );
        let r = report("literal_disable_setting", None);
        let p = Preview { report: &r, ..p };
        assert_eq!(p.candidate(candidate()).status, "preserve_disabled");
        let r = report("literal_launch_path", Some(mounts[0].clone()));
        let p = Preview { report: &r, ..p };
        assert_eq!(p.candidate(candidate()).status, "preserve_existing_fast");
    }

    #[test]
    fn preserves_other_dxvk_version_and_possible_fast_default() {
        let mut r = report("no_literal_path_override", None);
        r.observations.push(ShaderObservation {
            component: "DXVK legacy state cache".into(),
            provenance: "literal_disable_setting".into(),
            path: None,
            resolved_path: None,
            mount: None,
            state: "unlocated".into(),
            sample: None,
        });
        r.observations.push(ShaderObservation {
            component: "VKD3D install-directory cache file".into(),
            provenance: "possible_default_or_historical_file".into(),
            path: Some("/game/file".into()),
            resolved_path: Some("/game/file".into()),
            mount: Some(mount(Path::new("/game"))),
            state: "regular_file".into(),
            sample: None,
        });
        let g = game();
        let opts = options(Profile::Advanced);
        let dest = inspect_target(
            "/steam/new".into(),
            0,
            1000,
            &[],
            std::slice::from_ref(&g.steam_root),
        );
        let p = Preview {
            report: &r,
            game: &g,
            opts: &opts,
            dest: &dest,
            mounts: &[],
            protected: &[],
            uid: 1000,
        };
        assert_eq!(
            p.candidate(Candidate {
                other_version: Some("DXVK legacy state cache"),
                ..candidate()
            })
            .status,
            "version_configuration_conflict"
        );
        assert_eq!(
            p.candidate(Candidate {
                alternative: Some("VKD3D install-directory cache file"),
                ..candidate()
            })
            .status,
            "possible_fast_default_review"
        );
    }

    #[test]
    fn refuses_unsafe_or_offline_destinations_and_conservative_or_unconfirmed_changes() {
        let g = game();
        let r = report("no_literal_path_override", None);
        let dest = inspect_target(
            "/steam/new".into(),
            0,
            1000,
            &[],
            std::slice::from_ref(&g.steam_root),
        );
        assert_eq!(dest.status, "unsafe_or_overlapping_destination");
        let offline = inspect_target("/run/media/other/missing/cache".into(), 0, 1000, &[], &[]);
        assert_eq!(offline.status, "destination_offline_or_unverified");
        let opts = options(Profile::Conservative);
        let p = Preview {
            report: &r,
            game: &g,
            opts: &opts,
            dest: &dest,
            mounts: &[],
            protected: &[],
            uid: 1000,
        };
        assert_eq!(p.candidate(candidate()).status, "conservative_no_change");
        assert_eq!(
            p.candidate(Candidate {
                selected: false,
                ..candidate()
            })
            .status,
            "applicability_unconfirmed"
        );
    }
}
