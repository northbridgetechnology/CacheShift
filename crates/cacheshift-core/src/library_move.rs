//! Read-only, user-exported baseline and review of one Steam app's locations.
//! Baselines are observations, not managed records, authorizations or proof of data lineage.
use crate::{discovery::LibraryAvailability, scan, storage, AppClass, Mount};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const MAX_BASELINE: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
    mount_id: u64,
    mount_device: String,
    filesystem: String,
    rotational: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Missing,
    Directory,
    Symlink,
    BrokenSymlink,
    Unsupported,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    path: PathBuf,
    kind: Kind,
    literal_link: Option<PathBuf>,
    resolved: Option<PathBuf>,
    identity: Option<Identity>,
}

fn location(path: PathBuf, mounts: &[Mount]) -> Location {
    let mut result = Location {
        path,
        kind: Kind::Unverified,
        literal_link: None,
        resolved: None,
        identity: None,
    };
    let meta = match fs::symlink_metadata(&result.path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            result.kind = Kind::Missing;
            return result;
        }
        Err(_) => return result,
    };
    if meta.file_type().is_symlink() {
        result.literal_link = fs::read_link(&result.path).ok();
        if result.literal_link.is_none() {
            return result;
        }
    } else if !meta.is_dir() {
        result.kind = Kind::Unsupported;
        return result;
    }
    let resolved = match fs::canonicalize(&result.path) {
        Ok(resolved) => resolved,
        Err(e) if meta.file_type().is_symlink() && e.kind() == ErrorKind::NotFound => {
            result.kind = Kind::BrokenSymlink;
            return result;
        }
        Err(_) => return result,
    };
    let Some(mount) = storage::for_path(mounts, &resolved) else {
        return result;
    };
    if storage::stale_external_mount(&resolved, Some(mount)) {
        return result;
    }
    let Ok(target) = fs::metadata(&resolved) else {
        return result;
    };
    if !target.is_dir() {
        result.kind = Kind::Unsupported;
        return result;
    }
    if fs::canonicalize(&result.path).ok().as_ref() != Some(&resolved)
        || fs::symlink_metadata(&result.path).ok().is_none_or(|after| {
            after.dev() != meta.dev()
                || after.ino() != meta.ino()
                || after.ctime() != meta.ctime()
                || after.ctime_nsec() != meta.ctime_nsec()
        })
    {
        return result;
    }
    result.kind = if meta.file_type().is_symlink() {
        Kind::Symlink
    } else {
        Kind::Directory
    };
    result.resolved = Some(resolved);
    result.identity = Some(Identity {
        device: target.dev(),
        inode: target.ino(),
        mount_id: mount.id,
        mount_device: mount.device.clone(),
        filesystem: mount.filesystem.clone(),
        rotational: mount.rotational,
    });
    result
}

fn ordinary(location: &Location) -> bool {
    location.kind == Kind::Directory
        && location.resolved.as_ref() == Some(&location.path)
        && location.identity.is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Manifest {
    Present,
    Missing,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryView {
    path: PathBuf,
    // Legacy records lack explicit offline evidence and default to unverified.
    #[serde(default)]
    observed_offline: bool,
    directory: Option<Location>,
    manifest: Manifest,
    install: Option<Location>,
    old_folder: Option<Location>,
    prefix: Option<Location>,
    shader_cache: Option<Location>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveBaseline {
    pub schema_version: u32,
    pub read_only: bool,
    pub app_id: u32,
    steam: Location,
    folder: String,
    libraries: Vec<LibraryView>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveStatus {
    Unchanged,
    MoveCandidate,
    Ambiguous,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrefixContinuity {
    SameObservedDirectory,
    DifferentObservedDirectory,
    Missing,
    Unverified,
}

#[derive(Debug, Serialize)]
pub struct MoveReview {
    pub schema_version: u32,
    pub read_only: bool,
    pub live_migration_enabled: bool,
    pub rebind_authorized: bool,
    pub app_id: u32,
    pub status: MoveStatus,
    pub prefix_continuity: PrefixContinuity,
    pub previous_library: PathBuf,
    pub current_library: Option<PathBuf>,
    pub previous_prefix: Option<PathBuf>,
    pub current_prefix: Option<PathBuf>,
    pub previous_resolved_prefix: Option<PathBuf>,
    pub current_resolved_prefix: Option<PathBuf>,
    pub previous_shader_cache: Option<PathBuf>,
    pub current_shader_cache: Option<PathBuf>,
    pub previous_library_prefix_state: Option<String>,
    pub current_prefix_fast: Option<bool>,
    pub unresolved_libraries: Vec<PathBuf>,
    pub acknowledgeable_offline_libraries: Vec<PathBuf>,
    pub detail: Vec<String>,
    pub before: MoveBaseline,
    pub current: MoveBaseline,
}

fn safe_folder(s: &str) -> bool {
    let mut components = Path::new(s).components();
    matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !s.contains('/')
}

fn present_apps(baseline: &MoveBaseline) -> Vec<&LibraryView> {
    baseline
        .libraries
        .iter()
        .filter(|l| l.manifest == Manifest::Present)
        .collect()
}

fn valid_baseline(baseline: &MoveBaseline) -> Result<&LibraryView, String> {
    if baseline.schema_version != 1
        || !baseline.read_only
        || baseline.app_id == 0
        || !safe_folder(&baseline.folder)
        || !ordinary(&baseline.steam)
        || baseline.libraries.len() > 512
        || baseline.libraries.iter().any(|l| {
            !l.path.is_absolute()
                || (l.observed_offline
                    && (l.directory.is_some()
                        || l.manifest != Manifest::Unverified
                        || l.install.is_some()
                        || l.old_folder.is_some()
                        || l.prefix.is_some()
                        || l.shader_cache.is_some()))
                || l.directory
                    .as_ref()
                    .is_some_and(|d| d.path != l.path || !ordinary(d))
                || l.prefix.as_ref().is_some_and(|p| {
                    p.path
                        != l.path
                            .join("steamapps/compatdata")
                            .join(baseline.app_id.to_string())
                })
                || l.shader_cache.as_ref().is_some_and(|p| {
                    p.path
                        != l.path
                            .join("steamapps/shadercache")
                            .join(baseline.app_id.to_string())
                })
        })
        || baseline
            .libraries
            .iter()
            .map(|l| &l.path)
            .collect::<BTreeSet<_>>()
            .len()
            != baseline.libraries.len()
    {
        return Err("Unsupported or malformed move baseline".into());
    }
    let apps = present_apps(baseline);
    match apps.as_slice() {
        [view] if view.directory.as_ref().is_some_and(ordinary)
            && view.install.as_ref().is_some_and(ordinary)
            && view.old_folder.as_ref() == view.install.as_ref()
            && view.install.as_ref().is_some_and(|i| i.path == view.path.join("steamapps/common").join(&baseline.folder))
            && baseline.libraries.iter().all(|l| l.directory.is_none() || l.manifest != Manifest::Unverified) => Ok(view),
        _ => Err("Baseline requires a unique observed ordinary installed app and inspectable online manifests".into()),
    }
}

fn observe(
    explicit_root: Option<&Path>,
    app_id: u32,
    hint: Option<&str>,
) -> Result<MoveBaseline, String> {
    if app_id == 0 || !matches!(crate::app_class(app_id), AppClass::UnclassifiedApplication) {
        return Err("Select a non-infrastructure Steam AppID".into());
    }
    let inventory = scan(explicit_root)?;
    let mounts = storage::read()?;
    let steam = location(inventory.steam_root.clone(), &mounts);
    if !ordinary(&steam) {
        return Err("Steam root identity is unverified".into());
    }
    let folder = if let Some(hint) = hint {
        hint.to_owned()
    } else {
        let matches: Vec<_> = inventory
            .games
            .iter()
            .filter(|g| g.app_id == app_id)
            .collect();
        match matches.as_slice() {
            [game] => game
                .install_dir
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Invalid installation directory")?
                .to_owned(),
            _ => return Err("Baseline requires a unique installed AppID".into()),
        }
    };
    if !safe_folder(&folder) || inventory.libraries.len() > 512 {
        return Err("Invalid installation folder or excessive library count".into());
    }
    let mut libraries = Vec::new();
    for lib in &inventory.libraries {
        let mut view = LibraryView {
            path: lib.path.clone(),
            observed_offline: lib.availability == LibraryAvailability::Offline,
            directory: None,
            manifest: Manifest::Unverified,
            install: None,
            old_folder: None,
            prefix: None,
            shader_cache: None,
        };
        if lib.availability == LibraryAvailability::Online {
            // Discovery can register aliases, but this preview requires an ordinary
            // canonical path and fresh matching mount evidence before inspection.
            let directory = location(lib.path.clone(), &mounts);
            if ordinary(&directory) && lib.mount.as_ref() == storage::for_path(&mounts, &lib.path) {
                let apps = lib.path.join("steamapps");
                if ordinary(&location(apps.clone(), &mounts)) {
                    view.directory = Some(directory);
                    let manifest_path = apps.join(format!("appmanifest_{app_id}.acf"));
                    let games: Vec<_> = inventory
                        .games
                        .iter()
                        .filter(|g| g.app_id == app_id && g.library == lib.path)
                        .collect();
                    view.manifest = match fs::symlink_metadata(&manifest_path) {
                        Ok(meta) if meta.is_file() && games.len() == 1 => {
                            view.install = Some(location(games[0].install_dir.clone(), &mounts));
                            Manifest::Present
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound && games.is_empty() => {
                            Manifest::Missing
                        }
                        _ => Manifest::Unverified,
                    };
                    view.old_folder = Some(location(apps.join("common").join(&folder), &mounts));
                    view.prefix = Some(location(
                        apps.join("compatdata").join(app_id.to_string()),
                        &mounts,
                    ));
                    view.shader_cache = Some(location(
                        apps.join("shadercache").join(app_id.to_string()),
                        &mounts,
                    ));
                }
            }
        }
        libraries.push(view);
    }
    Ok(MoveBaseline {
        schema_version: 1,
        read_only: true,
        app_id,
        steam,
        folder,
        libraries,
        warnings: inventory.warnings,
    })
}

impl MoveBaseline {
    pub(crate) fn steam_root(&self) -> &Path {
        &self.steam.path
    }
    pub(crate) fn library(&self) -> Result<&Path, String> {
        Ok(&valid_baseline(self)?.path)
    }
    // Only positively observed offline registrations may be omitted from a
    // metadata-only binding append; unknown aliases/permissions remain blockers.
    pub(crate) fn observed_except(&self, acknowledged: &[PathBuf]) -> bool {
        let selected: BTreeSet<_> = acknowledged.iter().collect();
        let offline: BTreeSet<_> = self
            .libraries
            .iter()
            .filter(|l| l.observed_offline && l.directory.is_none())
            .map(|l| &l.path)
            .collect();
        self.warnings.is_empty()
            && selected.len() == acknowledged.len()
            && selected == offline
            && self.libraries.iter().all(|l| {
                (l.directory.is_some() && l.manifest != Manifest::Unverified)
                    || (l.observed_offline && l.directory.is_none() && selected.contains(&l.path))
            })
    }
    fn offline_paths(&self) -> BTreeSet<PathBuf> {
        self.libraries
            .iter()
            .filter(|l| l.observed_offline && l.directory.is_none())
            .map(|l| l.path.clone())
            .collect()
    }
}

pub(crate) fn review_baseline(
    root: Option<&Path>,
    before: MoveBaseline,
) -> Result<MoveReview, String> {
    valid_baseline(&before)?;
    let current = stable_observation(root, before.app_id, Some(&before.folder))?;
    compare_baselines(before, current)
}

// Repeat the entire observation. A library/manifest change while scanning is
// not a stable baseline. Offline libraries remain explicitly unresolved.
fn stable_observation(
    root: Option<&Path>,
    app_id: u32,
    hint: Option<&str>,
) -> Result<MoveBaseline, String> {
    let first = observe(root, app_id, hint)?;
    let second = observe(root, app_id, Some(&first.folder))?;
    if first != second {
        return Err(
            "Steam installation evidence changed during observation; retry after Steam is idle"
                .into(),
        );
    }
    Ok(second)
}

/// Baseline content is printed by the caller; this function never writes.
pub fn capture_move_baseline(root: Option<&Path>, app_id: u32) -> Result<MoveBaseline, String> {
    let baseline = stable_observation(root, app_id, None)?;
    valid_baseline(&baseline)?;
    if serde_json::to_vec_pretty(&baseline)
        .map_err(|e| e.to_string())?
        .len() as u64
        + 1
        > MAX_BASELINE
    {
        return Err("Baseline exceeds export size limit".into());
    }
    Ok(baseline)
}

fn matching_directory(a: &Location, b: &Location) -> bool {
    a.resolved.is_some()
        && a.resolved == b.resolved
        && a.identity.is_some()
        && a.identity == b.identity
}

pub(crate) fn compare_baselines(
    before: MoveBaseline,
    current: MoveBaseline,
) -> Result<MoveReview, String> {
    let prior = valid_baseline(&before)?;
    let candidates = present_apps(&current);
    let selected = if candidates.len() == 1 {
        candidates.first().copied()
    } else {
        None
    };
    let old_now = current.libraries.iter().find(|l| l.path == prior.path);
    let old_same = old_now.is_some_and(|l| l.directory == prior.directory && l.directory.is_some());
    let current_prefix = selected.and_then(|l| l.prefix.as_ref());
    let prior_prefix = prior.prefix.as_ref();
    let continuity = match (prior_prefix, current_prefix) {
        (_, Some(p)) if p.kind == Kind::Missing => PrefixContinuity::Missing,
        (Some(a), Some(b)) if matching_directory(a, b) => PrefixContinuity::SameObservedDirectory,
        (Some(a), Some(b)) if a.identity.is_some() && b.identity.is_some() => {
            PrefixContinuity::DifferentObservedDirectory
        }
        _ => PrefixContinuity::Unverified,
    };
    let mut detail = Vec::new();
    let unresolved_libraries: Vec<_> = current
        .libraries
        .iter()
        .filter(|l| l.directory.is_none())
        .map(|l| l.path.clone())
        .collect();
    let acknowledgeable_offline_libraries = before
        .offline_paths()
        .intersection(&current.offline_paths())
        .cloned()
        .collect();
    let online_uncertain = current
        .libraries
        .iter()
        .any(|l| l.directory.is_some() && l.manifest == Manifest::Unverified);
    // A registration-read failure or malformed inventory can hide duplicates.
    let discovery_warning = before
        .warnings
        .iter()
        .chain(&current.warnings)
        .any(|w| !w.is_empty());
    let status = if before.app_id != current.app_id || before.steam != current.steam {
        detail.push(
            "Steam root or AppID evidence changed; no cross-installation binding inferred.".into(),
        );
        MoveStatus::Unverified
    } else if candidates.len() > 1 {
        detail.push("Multiple observed manifests; do not choose between them.".into());
        MoveStatus::Ambiguous
    } else if online_uncertain || discovery_warning || selected.is_none() || !old_same {
        detail.push(
            "Missing, inaccessible, changed or ambiguous discovery evidence; no move conclusion."
                .into(),
        );
        MoveStatus::Unverified
    } else if let Some(new) = selected {
        if !new.install.as_ref().is_some_and(ordinary) {
            detail.push(
                "Current manifest does not identify a verified ordinary install directory.".into(),
            );
            MoveStatus::Unverified
        } else if new.path == prior.path {
            detail.push("Same observed library binding; no library move identified.".into());
            MoveStatus::Unchanged
        } else if old_now.is_some_and(|l| {
            l.manifest == Manifest::Missing
                && l.old_folder
                    .as_ref()
                    .is_some_and(|p| p.kind == Kind::Missing)
        }) {
            detail.push("New unique observed manifest and install, old registered library verified and old manifest/install absent. Candidate only; not proof Steam moved the data.".into());
            MoveStatus::MoveCandidate
        } else {
            detail.push(
                "Old install or manifest still exists or cannot be verified; retain all data."
                    .into(),
            );
            MoveStatus::Unverified
        }
    } else {
        MoveStatus::Unverified
    };
    if !unresolved_libraries.is_empty() {
        detail.push("Offline/unverified libraries were not inspected; duplicate installations there cannot be excluded.".into());
    }
    detail.push(match continuity {
        PrefixContinuity::SameObservedDirectory => "Prefix resolves to the same observed path and filesystem/inode evidence; content and runtime usage are not verified.",
        PrefixContinuity::DifferentObservedDirectory => "Prefix resolves to a different observed directory; preserve both, review current saves before any action.",
        PrefixContinuity::Missing => "Current prefix path is missing; do not automatically create a replacement or link.",
        PrefixContinuity::Unverified => "Prefix continuity not verified; do not infer data loss or repair.",
    }.into());
    Ok(MoveReview {
        schema_version: 1,
        read_only: true,
        live_migration_enabled: false,
        rebind_authorized: false,
        app_id: before.app_id,
        status,
        prefix_continuity: continuity,
        previous_library: prior.path.clone(),
        current_library: selected.map(|l| l.path.clone()),
        previous_prefix: prior_prefix.map(|p| p.path.clone()),
        current_prefix: current_prefix.map(|p| p.path.clone()),
        previous_resolved_prefix: prior_prefix.and_then(|p| p.resolved.clone()),
        current_resolved_prefix: current_prefix.and_then(|p| p.resolved.clone()),
        previous_shader_cache: prior.shader_cache.as_ref().map(|p| p.path.clone()),
        current_shader_cache: selected
            .and_then(|l| l.shader_cache.as_ref())
            .map(|p| p.path.clone()),
        previous_library_prefix_state: old_now
            .and_then(|l| l.prefix.as_ref())
            .map(|p| format!("{:?}", p.kind)),
        current_prefix_fast: current_prefix
            .and_then(|p| p.identity.as_ref())
            .and_then(|i| i.rotational.map(|r| !r)),
        unresolved_libraries,
        acknowledgeable_offline_libraries,
        detail,
        before,
        current,
    })
}

/// Read only the explicitly selected bounded ordinary baseline file. No paths
/// stored in that file are opened; current locations come from fresh discovery.
pub fn review_library_move(
    root: Option<&Path>,
    baseline_file: &Path,
) -> Result<MoveReview, String> {
    let file = File::from(
        rustix::fs::open(
            baseline_file,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|e| e.to_string())?,
    );
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_BASELINE {
        return Err("Baseline must be an ordinary file within the size limit".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BASELINE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BASELINE {
        return Err("Baseline exceeds size limit".into());
    }
    let before: MoveBaseline =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid baseline: {e}"))?;
    valid_baseline(&before)?;
    let current = stable_observation(root, before.app_id, Some(&before.folder))?;
    compare_baselines(before, current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const APP: u32 = 999900002;
    const GAME: &str = "CacheShift Move Fixture";

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        old: PathBuf,
        new: PathBuf,
        target: PathBuf,
    }

    fn manifest(library: &Path) -> PathBuf {
        library
            .join("steamapps")
            .join(format!("appmanifest_{APP}.acf"))
    }

    fn install(library: &Path) -> PathBuf {
        library.join("steamapps/common").join(GAME)
    }

    fn prefix(library: &Path) -> PathBuf {
        library.join("steamapps/compatdata").join(APP.to_string())
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("root");
            let old = temp.path().join("old");
            let new = temp.path().join("new");
            let target = temp.path().join("managed");
            for lib in [&root, &old, &new] {
                fs::create_dir_all(lib.join("steamapps/common")).unwrap();
                fs::create_dir_all(lib.join("steamapps/compatdata")).unwrap();
            }
            fs::create_dir(&target).unwrap();
            fs::create_dir(install(&old)).unwrap();
            fs::write(
                manifest(&old),
                format!(
                    r#""AppState" {{ "appid" "{APP}" "name" "{GAME}" "installdir" "{GAME}" }}"#
                ),
            )
            .unwrap();
            fs::write(
                root.join("steamapps/libraryfolders.vdf"),
                format!(
                    r#""libraryfolders" {{ "0" {{ "path" "{}" }} "1" {{ "path" "{}" }} }}"#,
                    old.display(),
                    new.display()
                ),
            )
            .unwrap();
            symlink(&target, prefix(&old)).unwrap();
            Self {
                _temp: temp,
                root,
                old,
                new,
                target,
            }
        }

        fn baseline(&self) -> MoveBaseline {
            capture_move_baseline(Some(&self.root), APP).unwrap()
        }

        fn moved(&self) {
            fs::rename(install(&self.old), install(&self.new)).unwrap();
            fs::rename(manifest(&self.old), manifest(&self.new)).unwrap();
        }

        fn review(&self, before: MoveBaseline) -> MoveReview {
            let current = stable_observation(Some(&self.root), APP, Some(&before.folder)).unwrap();
            compare_baselines(before, current).unwrap()
        }
    }

    #[test]
    fn unchanged_and_move_with_same_managed_prefix() {
        let f = Fixture::new();
        let before = f.baseline();
        let review = f.review(before.clone());
        assert_eq!(review.status, MoveStatus::Unchanged);
        assert_eq!(
            review.prefix_continuity,
            PrefixContinuity::SameObservedDirectory
        );
        f.moved();
        fs::rename(prefix(&f.old), prefix(&f.new)).unwrap();
        let review = f.review(before);
        assert_eq!(review.status, MoveStatus::MoveCandidate);
        assert_eq!(
            review.prefix_continuity,
            PrefixContinuity::SameObservedDirectory
        );
        assert!(!review.rebind_authorized && review.read_only);
        assert_eq!(fs::read_link(prefix(&f.new)).unwrap(), f.target);
    }

    #[test]
    fn moved_with_distinct_or_missing_prefix_never_authorizes_writes() {
        let f = Fixture::new();
        let before = f.baseline();
        f.moved();
        assert_eq!(
            f.review(before.clone()).prefix_continuity,
            PrefixContinuity::Missing
        );
        fs::create_dir(prefix(&f.new)).unwrap();
        fs::write(prefix(&f.new).join("save"), b"newer").unwrap();
        let review = f.review(before);
        assert_eq!(review.status, MoveStatus::MoveCandidate);
        assert_eq!(
            review.prefix_continuity,
            PrefixContinuity::DifferentObservedDirectory
        );
        assert_eq!(
            review.previous_library_prefix_state.as_deref(),
            Some("Symlink")
        );
        assert_eq!(fs::read(prefix(&f.new).join("save")).unwrap(), b"newer");
        assert_eq!(fs::read_link(prefix(&f.old)).unwrap(), f.target);
    }

    #[test]
    fn duplicate_and_residual_install_are_not_move_candidates() {
        let f = Fixture::new();
        let before = f.baseline();
        fs::create_dir(install(&f.new)).unwrap();
        fs::copy(manifest(&f.old), manifest(&f.new)).unwrap();
        assert_eq!(f.review(before.clone()).status, MoveStatus::Ambiguous);
        fs::remove_file(manifest(&f.old)).unwrap();
        assert_eq!(f.review(before).status, MoveStatus::Unverified);
    }

    #[test]
    fn missing_original_library_or_replaced_identity_blocks_candidate() {
        let f = Fixture::new();
        let before = f.baseline();
        f.moved();
        fs::rename(&f.old, f.old.with_extension("offline")).unwrap();
        assert_eq!(f.review(before.clone()).status, MoveStatus::Unverified);
        fs::create_dir_all(f.old.join("steamapps/common")).unwrap();
        assert_eq!(f.review(before).status, MoveStatus::Unverified);
    }

    #[test]
    fn new_library_registration_after_capture_is_a_candidate() {
        let f = Fixture::new();
        let registration = f.root.join("steamapps/libraryfolders.vdf");
        let both = fs::read_to_string(&registration).unwrap();
        fs::write(
            &registration,
            format!(
                r#""libraryfolders" {{ "0" {{ "path" "{}" }} }}"#,
                f.old.display()
            ),
        )
        .unwrap();
        let before = f.baseline();
        fs::write(&registration, both).unwrap();
        f.moved();
        fs::rename(prefix(&f.old), prefix(&f.new)).unwrap();
        assert_eq!(f.review(before).status, MoveStatus::MoveCandidate);
    }

    #[test]
    fn malformed_manifest_and_foreign_steam_root_are_unverified() {
        let f = Fixture::new();
        let before = f.baseline();
        fs::write(manifest(&f.new), b"not a manifest").unwrap();
        assert_eq!(f.review(before.clone()).status, MoveStatus::Unverified);
        let other = Fixture::new();
        let review = compare_baselines(before, other.baseline()).unwrap();
        assert_eq!(review.status, MoveStatus::Unverified);
    }

    #[test]
    fn bounded_export_import_refuses_bad_schema_and_symlink_and_probes_no_snapshot_paths() {
        let f = Fixture::new();
        let before = f.baseline();
        let baseline_file = f._temp.path().join("baseline.json");
        fs::write(&baseline_file, serde_json::to_vec(&before).unwrap()).unwrap();
        assert_eq!(
            review_library_move(Some(&f.root), &baseline_file)
                .unwrap()
                .status,
            MoveStatus::Unchanged
        );
        let link = f._temp.path().join("baseline-link");
        symlink(&baseline_file, &link).unwrap();
        assert!(review_library_move(Some(&f.root), &link).is_err());
        let mut invalid = before;
        invalid.folder = "../outside".into();
        fs::write(&baseline_file, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(review_library_move(Some(&f.root), &baseline_file).is_err());
        fs::write(&baseline_file, vec![b' '; MAX_BASELINE as usize + 1]).unwrap();
        assert!(review_library_move(Some(&f.root), &baseline_file).is_err());
    }
}
