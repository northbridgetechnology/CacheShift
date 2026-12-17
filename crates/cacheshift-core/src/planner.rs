//! Preview-only optimization plans. These are not executable migration instructions.
use crate::{launch, storage, Game, Inventory, Mount};
use serde::Serialize;
use std::{
    env, fs,
    path::{Component, Path, PathBuf},
    process::Command,
};

const GIB: u64 = 1024 * 1024 * 1024;
const DEFAULT_RESERVE_GIB: u64 = 50;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Conservative,
    Balanced,
    Advanced,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppClass {
    SteamCompatibilityTool,
    SteamDependency,
    UnclassifiedApplication,
}

/// Known infrastructure AppIDs only; absence from the list is not proof of a game.
pub fn app_class(app_id: u32) -> AppClass {
    match app_id {
        2805730 | 1493710 | 2180100 | 1070560 | 1391110 | 1628350 | 4183110 => {
            AppClass::SteamCompatibilityTool
        }
        228980 => AppClass::SteamDependency,
        _ => AppClass::UnclassifiedApplication,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanStep {
    pub component: String,
    pub status: String,
    pub reason: String,
    pub source: Option<PathBuf>,
    pub proposed_target: Option<PathBuf>,
    pub observed_mount: Option<Mount>,
}

#[derive(Debug, Serialize)]
pub struct Capacity {
    pub destination_root: PathBuf,
    pub existing_ancestor: Option<PathBuf>,
    pub mount: Option<Mount>,
    pub available_bytes: Option<u64>,
    pub estimated_copy_bytes: Option<u64>,
    pub reserve_bytes: u64,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub schema_version: u32,
    pub preview_only: bool,
    pub app_id: u32,
    pub name: String,
    pub app_class: AppClass,
    pub library: PathBuf,
    pub profile: Profile,
    pub decision: String,
    pub account: Option<u64>,
    pub launch_inspection: String,
    pub capacity: Capacity,
    pub steps: Vec<PlanStep>,
    pub warnings: Vec<String>,
}

fn step(component: &str, status: &str, reason: &str) -> PlanStep {
    PlanStep {
        component: component.into(),
        status: status.into(),
        reason: reason.into(),
        source: None,
        proposed_target: None,
        observed_mount: None,
    }
}

fn safe_destination(path: &Path) -> bool {
    path.is_absolute()
        && path != Path::new("/")
        && !path.components().any(|c| matches!(c, Component::ParentDir))
}

// Only find an existing directory. No directories are created. Reject symlink
// ancestors in the intended destination to prevent silent path redirection.
pub(crate) fn existing_ancestor(path: &Path) -> Result<PathBuf, String> {
    if !safe_destination(path) {
        return Err("destination must be an absolute, non-root path without ..".into());
    }
    let mut nearest = None;
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if meta.is_dir() => {
                if nearest.is_none() {
                    nearest = Some(ancestor.to_owned());
                }
            }
            Ok(_) => return Err("destination ancestor is a symlink or not a directory".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("destination ancestor could not be inspected".into()),
        }
    }
    nearest.ok_or_else(|| "no existing destination ancestor".into())
}

fn default_destination() -> Result<PathBuf, String> {
    if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return Ok(path.join("cacheshift"));
        }
    }
    let home = env::var_os("HOME").ok_or("HOME unavailable; specify --destination")?;
    Ok(PathBuf::from(home).join(".local/share/cacheshift"))
}

fn scoped_target(game: &Game, root: &Path) -> PathBuf {
    // Stable non-cryptographic naming only. Collision/ownership checks remain
    // mandatory before a future write-capable transaction.
    let mut hash = 0xcbf29ce484222325u64;
    for bytes in [
        game.steam_root.as_os_str().as_encoded_bytes(),
        game.library.as_os_str().as_encoded_bytes(),
    ] {
        for byte in bytes.iter().copied().chain([0]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    root.join("games")
        .join(format!("steam-{}-{hash:016x}", game.app_id))
        .join("compatdata")
}

pub(crate) fn available(path: &Path) -> Option<u64> {
    let result = Command::new("df")
        .args(["--output=avail", "-B1", "--"])
        .arg(path)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !result.status.success() {
        return None;
    }
    String::from_utf8(result.stdout)
        .ok()?
        .lines()
        .nth(1)?
        .trim()
        .parse()
        .ok()
}

fn copy_estimate(path: &Path) -> Option<u64> {
    // GNU du: apparent bytes, not followed symlinks, only source filesystem.
    // This is an estimate; authoritative capacity/integrity preflight is M3.
    let result = Command::new("du")
        .args([
            "--apparent-size",
            "--one-file-system",
            "--summarize",
            "--block-size=1",
            "--no-dereference",
            "--",
        ])
        .arg(path)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !result.status.success() {
        return None;
    }
    let size: u64 = String::from_utf8(result.stdout)
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    size.checked_add(size / 10)?.checked_add(256 * 1024 * 1024)
}

fn inspect_capacity(root: PathBuf, mounts: &[Mount], reserve: u64) -> Capacity {
    let ancestor = existing_ancestor(&root).ok();
    let mount = ancestor
        .as_deref()
        .and_then(|p| storage::for_path(mounts, p))
        .cloned();
    let mut capacity = Capacity {
        destination_root: root,
        existing_ancestor: ancestor,
        mount,
        available_bytes: None,
        estimated_copy_bytes: None,
        reserve_bytes: reserve,
        status: "unverified destination".into(),
    };
    if storage::stale_external_mount(&capacity.destination_root, capacity.mount.as_ref()) {
        capacity.status = "destination appears offline".into();
        return capacity;
    }
    if let (Some(ancestor), Some(mount)) = (&capacity.existing_ancestor, &capacity.mount) {
        if !matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs") {
            capacity.status = "destination filesystem not supported by preview policy".into();
        } else if mount.rotational != Some(false) {
            capacity.status = "destination not confirmed non-rotational".into();
        } else {
            capacity.available_bytes = available(ancestor);
            capacity.status = if capacity.available_bytes.is_some() {
                "capacity observed; write preflight still required"
            } else {
                "available capacity unknown"
            }
            .into();
        }
    }
    capacity
}

fn prefix_step(game: &Game, capacity: &mut Capacity) -> PlanStep {
    let prefix = &game.prefix;
    let mut result = if prefix.state == "symlink" {
        if prefix.mount.as_ref().and_then(|m| m.rotational) == Some(false) {
            step("Proton prefix", "existing_fast_link", "Existing link resolves to non-rotational storage; preserve it and review adoption. Ownership and runtime access are unverified.")
        } else {
            step(
                "Proton prefix",
                "review",
                "Existing symlink target is not confirmed fast; do not replace it.",
            )
        }
    } else if prefix.state == "missing" {
        step(
            "Proton prefix",
            "no_action",
            "No prefix observed. Native usage or first launch may explain its absence.",
        )
    } else if prefix.state != "directory" {
        step(
            "Proton prefix",
            "blocked",
            "Prefix path is broken, inaccessible, or has unexpected type.",
        )
    } else if prefix.mount.as_ref().and_then(|m| m.rotational) == Some(false) {
        step(
            "Proton prefix",
            "already_fast",
            "Prefix already resides on non-rotational storage.",
        )
    } else if prefix.mount.as_ref().and_then(|m| m.rotational) != Some(true) {
        step(
            "Proton prefix",
            "review",
            "Source storage tier is unknown; no relocation recommendation.",
        )
    } else {
        let target = scoped_target(game, &capacity.destination_root);
        let source = prefix.resolved_path.as_deref().unwrap_or(&prefix.path);
        let pfx = prefix.path.join("pfx");
        let real_prefix = fs::symlink_metadata(&pfx).is_ok_and(|m| m.is_dir());
        let mut s = step(
            "Proton prefix",
            "blocked",
            "Destination capacity or identity not verified.",
        );
        s.proposed_target = Some(target.clone());
        if !game.install_present || !real_prefix {
            s.reason = "Game installation or ordinary pfx directory not confirmed.".into();
        } else if source.starts_with(&target)
            || target.starts_with(source)
            || game.install_dir.starts_with(&target)
            || target.starts_with(&game.install_dir)
        {
            s.reason = "Destination overlaps the game's current data.".into();
        } else if existing_ancestor(&target).is_err() {
            s.reason = "Proposed target has an unsafe or unverified ancestor.".into();
        } else if !matches!(fs::symlink_metadata(&target), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            s.reason = "Proposed destination already exists or cannot be inspected.".into();
        } else if let Some(free) = capacity.available_bytes {
            capacity.estimated_copy_bytes = copy_estimate(source);
            if let Some(needed) = capacity.estimated_copy_bytes {
                if free.saturating_sub(capacity.reserve_bytes) >= needed
                    && free >= capacity.reserve_bytes
                {
                    s.status = "relocation_candidate".into();
                    s.reason = "HDD prefix; estimated copy and reserve fit destination. A future write preflight must validate live mounts, process state, space, ownership, metadata and backup.".into();
                } else {
                    s.reason =
                        "Conservative copy estimate would violate destination free-space reserve."
                            .into();
                }
            } else {
                s.reason = "Unable to estimate source copy size safely.".into();
            }
        }
        s
    };
    result.source = Some(prefix.path.clone());
    result.observed_mount = prefix.mount.clone();
    if result.status == "existing_fast_link" || prefix.state == "symlink" {
        // Resolved target is observational (not a proposed write).
        result.reason = format!(
            "{} Resolved: {}",
            result.reason,
            prefix
                .resolved_path
                .as_ref()
                .map_or("unknown".into(), |p| p.display().to_string())
        );
    }
    result
}

fn graphics_step(
    label: &str,
    path: Option<&PathBuf>,
    profile: Profile,
    eligible: bool,
    mounts: &[Mount],
) -> PlanStep {
    if let Some(path) = path {
        let canonical = fs::canonicalize(path).ok();
        let mount = canonical
            .as_deref()
            .and_then(|p| storage::for_path(mounts, p))
            .cloned();
        let present = path.is_dir() && !storage::stale_external_mount(path, mount.as_ref());
        let mut s = step(
            label,
            "configured_review",
            if present {
                "Literal launch setting points to an existing directory. Preserve it; runtime use and ownership are unverified."
            } else {
                "Literal launch setting exists but destination directory is unavailable or unverified; review without replacing."
            },
        );
        s.source = Some(path.clone());
        s.observed_mount = mount;
        s
    } else if profile == Profile::Conservative {
        step(
            label,
            "no_action",
            "Conservative profile does not propose private cache configuration.",
        )
    } else if !eligible {
        step(
            label,
            "review",
            "Applicable graphics stack or renderer not confirmed. Do not configure automatically.",
        )
    } else {
        step(label, "review", "Potentially applicable GPU; inspect launch settings and actual runtime before configuring.")
    }
}

/// Build a non-mutating plan. Output is advisory, never an executable transaction.
pub fn plan(
    inventory: &Inventory,
    game: &Game,
    profile: Profile,
    destination: Option<PathBuf>,
    reserve_gib: Option<u64>,
    account: Option<u64>,
) -> Result<Plan, String> {
    let class = app_class(game.app_id);
    let root = match destination {
        Some(path) => path,
        None => default_destination()?,
    };
    let reserve = reserve_gib
        .unwrap_or(DEFAULT_RESERVE_GIB)
        .checked_mul(GIB)
        .ok_or("reserve too large")?;
    let mounts = storage::read().unwrap_or_default();
    let mut capacity = inspect_capacity(root, &mounts, reserve);
    let mut warnings = inventory.warnings.clone();
    warnings.push("Preview only. No runtime, source consistency, ownership or write preflight has been performed.".into());
    let mut steps = vec![step(
        "Game assets",
        "no_action",
        "Leave game installation unchanged.",
    )];
    let launch = if class == AppClass::UnclassifiedApplication {
        launch::inspect(&game.steam_root, game.app_id, account)
    } else {
        launch::LaunchEvidence::unavailable("known Steam infrastructure; skipped")
    };
    let decision = if class != AppClass::UnclassifiedApplication {
        steps.push(step(
            "Optimization",
            "blocked",
            "Known Steam compatibility tool or dependency. Excluded from optimization.",
        ));
        "excluded_infrastructure"
    } else {
        let prefix = prefix_step(game, &mut capacity);
        let prefix_status = prefix.status.clone();
        steps.push(prefix);
        let nvidia = inventory
            .gpus
            .iter()
            .any(|gpu| gpu.vendor == "NVIDIA" && gpu.driver.as_deref() == Some("nvidia"));
        if launch.values.get(launch::NVIDIA_ENABLE) == Some(&0) {
            steps.push(step(
                "NVIDIA driver cache",
                "review",
                "Literal cache disable setting observed; preserve it pending runtime review.",
            ));
        } else {
            steps.push(graphics_step(
                "NVIDIA driver cache",
                launch.paths.get(launch::NVIDIA_PATH),
                profile,
                nvidia,
                &mounts,
            ));
        }
        if launch.values.get(launch::VKD3D_PATH) == Some(&0) {
            steps.push(step(
                "VKD3D pipeline cache",
                "review",
                "Literal cache disable setting observed; preserve it pending runtime review.",
            ));
        } else {
            steps.push(graphics_step(
                "VKD3D pipeline cache",
                launch.paths.get(launch::VKD3D_PATH),
                profile,
                false,
                &mounts,
            ));
        }
        let mut steam_cache = step(
            "Steam-managed shader cache",
            "no_action",
            "Preserve global Steam configuration and existing cache. Absence alone is not a fault.",
        );
        steam_cache.source = Some(game.steam_shader_cache.path.clone());
        steam_cache.observed_mount = game.steam_shader_cache.mount.clone();
        steps.push(steam_cache);
        let backup = game
            .prefix
            .path
            .with_file_name(format!("{}.hdd-backup", game.app_id));
        if fs::symlink_metadata(&backup).is_ok_and(|m| m.is_dir()) {
            let mut backup_step = step("Historical prefix backup", "review", "Candidate backup discovered by known manual naming convention; provenance not verified. Never delete or restore automatically.");
            backup_step.source = Some(backup);
            steps.push(backup_step);
        }
        match prefix_status.as_str() {
            "existing_fast_link" => "adoption_review",
            "relocation_candidate" => "relocation_preview",
            "blocked" => "blocked",
            _ => "review_or_no_change",
        }
    };
    Ok(Plan {
        schema_version: 1,
        preview_only: true,
        app_id: game.app_id,
        name: game.name.clone(),
        app_class: class,
        library: game.library.clone(),
        profile,
        decision: decision.into(),
        account: launch.account,
        launch_inspection: launch.status,
        capacity,
        steps,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CachePresence;

    fn game(root: &Path, state: &str, rotational: bool) -> Game {
        let mount = Mount {
            id: 1,
            device: "1:1".into(),
            target: root.to_owned(),
            source: "/dev/mock".into(),
            filesystem: "ext4".into(),
            rotational: Some(rotational),
            writable: true,
        };
        let prefix = CachePresence {
            path: root.join("steamapps/compatdata/2694490"),
            state: state.into(),
            resolved_path: Some(root.join("target")),
            mount: Some(mount),
        };
        Game {
            app_id: 2694490,
            name: "Test".into(),
            install_dir: root.join("game"),
            install_present: true,
            manifest_size_bytes: None,
            library: root.to_owned(),
            steam_root: root.to_owned(),
            steam_shader_cache: prefix.clone(),
            prefix,
        }
    }

    fn capacity(root: &Path) -> Capacity {
        Capacity {
            destination_root: root.join("dest"),
            existing_ancestor: Some(root.to_owned()),
            mount: None,
            available_bytes: None,
            estimated_copy_bytes: None,
            reserve_bytes: DEFAULT_RESERVE_GIB * GIB,
            status: "unknown".into(),
        }
    }

    #[test]
    fn preserves_existing_fast_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let game = game(tmp.path(), "symlink", false);
        let s = prefix_step(&game, &mut capacity(tmp.path()));
        assert_eq!(s.status, "existing_fast_link");
        assert!(s.proposed_target.is_none());
    }

    #[test]
    fn absent_and_broken_prefix_are_not_created() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cap = capacity(tmp.path());
        assert_eq!(
            prefix_step(&game(tmp.path(), "missing", true), &mut cap).status,
            "no_action"
        );
        assert_eq!(
            prefix_step(&game(tmp.path(), "broken_symlink", true), &mut cap).status,
            "blocked"
        );
        assert!(!cap.destination_root.exists());
    }

    #[test]
    fn refuses_symlink_destination_and_known_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path(), &link).unwrap();
        assert!(existing_ancestor(&link.join("child")).is_err());
        assert_eq!(app_class(1493710), AppClass::SteamCompatibilityTool);
        assert_eq!(app_class(228980), AppClass::SteamDependency);
        assert_eq!(app_class(2694490), AppClass::UnclassifiedApplication);
    }
}
