//! Read-only, bounded cache metadata observations. Configuration is not runtime evidence.
use crate::{app_class, launch, preflight, storage, AppClass, Game, Inventory, Mount};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(crate) const ENTRY_LIMIT: usize = 4096;
const DEPTH_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EntryStamp {
    pub device: u64,
    pub inode: u64,
    pub length: u64,
    pub mtime: i64,
    pub mtime_nsec: i64,
    pub ctime: i64,
    pub ctime_nsec: i64,
    pub links: u64,
}

impl EntryStamp {
    fn from_meta(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            links: meta.nlink(),
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct CacheSample {
    pub regular_files: usize,
    pub logical_bytes: u64,
    pub entries_examined: usize,
    pub omitted_entries: usize,
    pub newest_file_mtime_unix: Option<i64>,
    pub complete: bool,
    #[serde(skip)]
    pub(crate) root_stamp: Option<EntryStamp>,
    #[serde(skip)]
    pub(crate) files: Vec<EntryStamp>,
}

#[derive(Debug, Serialize)]
pub struct ShaderObservation {
    pub component: String,
    pub provenance: String,
    pub path: Option<PathBuf>,
    pub resolved_path: Option<PathBuf>,
    pub mount: Option<Mount>,
    pub state: String,
    pub sample: Option<CacheSample>,
}

#[derive(Debug, Serialize)]
pub struct ShaderReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub library: PathBuf,
    pub launch_inspection: String,
    pub launch_settings_parsed: bool,
    #[serde(skip)]
    pub(crate) other_launch_assignments: bool,
    pub account: Option<u64>,
    pub literal_controls: BTreeMap<String, u64>,
    pub observations: Vec<ShaderObservation>,
    pub notes: Vec<String>,
    pub runtime_verified: bool,
    pub read_only: bool,
}

struct Probe<'a> {
    mounts: &'a [Mount],
    uid: u32,
    protected: Vec<PathBuf>,
}

impl Probe<'_> {
    fn observe(
        &self,
        component: &str,
        provenance: &str,
        path: Option<PathBuf>,
        directory: bool,
    ) -> ShaderObservation {
        let mut out = ShaderObservation {
            component: component.into(),
            provenance: provenance.into(),
            path,
            resolved_path: None,
            mount: None,
            state: "unlocated".into(),
            sample: None,
        };
        let Some(path) = out.path.as_deref() else {
            return out;
        };
        if storage::stale_external_mount(path, storage::for_path(self.mounts, path)) {
            out.state = "offline_or_unverified_mount".into();
            return out;
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) => {
                out.state = if e.kind() == ErrorKind::NotFound {
                    "not_observed"
                } else {
                    "unverified"
                }
                .into();
                return out;
            }
        };
        let Ok(resolved) = fs::canonicalize(path) else {
            out.state = "unresolved".into();
            return out;
        };
        let mount = storage::for_path(self.mounts, &resolved);
        out.resolved_path = Some(resolved.clone());
        out.mount = mount.cloned();
        if meta.file_type().is_symlink() || resolved != path {
            out.state = "alias_metadata_only".into();
            return out;
        }
        if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
            out.state = "unexpected_type".into();
            return out;
        }
        out.state = if directory {
            "directory"
        } else {
            "regular_file"
        }
        .into();
        let Some(mount) = mount else {
            out.state = "mount_unverified".into();
            return out;
        };
        if storage::stale_external_mount(&resolved, Some(mount))
            || !matches!(
                mount.filesystem.as_str(),
                "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs"
            )
            || meta.uid() != self.uid
            || resolved == mount.target
            || self.protected.iter().any(|p| p.starts_with(&resolved))
        {
            out.state = "metadata_only_scope_or_storage".into();
            return out;
        }
        let mut sample = CacheSample {
            complete: true,
            ..CacheSample::default()
        };
        sample.root_stamp = Some(EntryStamp::from_meta(&meta));
        self.sample(&resolved, mount.id, meta.dev(), 0, &mut sample);
        // A changing or replaced root makes the sample partial. This is not a
        // consistency snapshot: nested changes can still escape this check.
        if fs::symlink_metadata(&resolved)
            .ok()
            .map(|m| EntryStamp::from_meta(&m))
            != sample.root_stamp
            || fs::canonicalize(&resolved).ok().as_ref() != Some(&resolved)
        {
            sample.complete = false;
        }
        if !sample.complete {
            out.state = "partial_sample".into();
        }
        out.sample = Some(sample);
        out
    }

    // Only metadata of ordinary entries, bounded by entry count and depth.
    // Symlinks and mount crossings are skipped, not traversed.
    fn sample(&self, path: &Path, mount_id: u64, device: u64, depth: usize, out: &mut CacheSample) {
        if out.entries_examined >= ENTRY_LIMIT {
            out.complete = false;
            return;
        }
        out.entries_examined += 1;
        let Ok(meta) = fs::symlink_metadata(path) else {
            out.complete = false;
            out.omitted_entries += 1;
            return;
        };
        if meta.file_type().is_symlink()
            || meta.uid() != self.uid
            || meta.dev() != device
            || storage::for_path(self.mounts, path).map(|m| m.id) != Some(mount_id)
            || fs::canonicalize(path).ok().as_deref() != Some(path)
        {
            out.complete = false;
            out.omitted_entries += 1;
            return;
        }
        if meta.is_file() {
            out.regular_files += 1;
            out.files.push(EntryStamp::from_meta(&meta));
            if let Some(bytes) = out.logical_bytes.checked_add(meta.len()) {
                out.logical_bytes = bytes;
            } else {
                out.complete = false;
            }
            out.newest_file_mtime_unix = Some(
                out.newest_file_mtime_unix
                    .map_or(meta.mtime(), |t| t.max(meta.mtime())),
            );
        } else if meta.is_dir() && depth < DEPTH_LIMIT {
            match fs::read_dir(path) {
                Ok(entries) => {
                    for entry in entries {
                        if out.entries_examined >= ENTRY_LIMIT {
                            out.complete = false;
                            break;
                        }
                        match entry {
                            Ok(entry) => {
                                self.sample(&entry.path(), mount_id, device, depth + 1, out)
                            }
                            Err(_) => {
                                out.entries_examined += 1;
                                out.omitted_entries += 1;
                                out.complete = false;
                            }
                        }
                    }
                }
                Err(_) => {
                    out.complete = false;
                    out.omitted_entries += 1;
                }
            }
        } else {
            out.complete = false;
            out.omitted_entries += 1;
        }
    }
}

fn configured_path(
    probe: &Probe<'_>,
    settings: &launch::LaunchEvidence,
    component: &str,
    path_key: &str,
    toggle_key: &str,
) -> ShaderObservation {
    let disabled = settings.values.get(toggle_key) == Some(&0);
    let path = settings.paths.get(path_key).cloned();
    let provenance = if disabled {
        "literal_disable_setting"
    } else if path.is_some() {
        "literal_launch_path"
    } else if settings.parsed {
        "no_literal_path_override"
    } else {
        "launch_settings_unverified"
    };
    probe.observe(component, provenance, path, true)
}

fn prefix_local(game: &Game, relative: &str) -> Option<PathBuf> {
    // Use the discovered resolved prefix so a legitimate relocated prefix can be observed.
    game.prefix
        .resolved_path
        .as_ref()
        .filter(|_| matches!(game.prefix.state.as_str(), "directory" | "symlink"))
        .map(|p| {
            p.join("pfx/drive_c/users/steamuser/AppData/Local")
                .join(relative)
        })
}

/// Inspect one discovered app. No runtime process reads, file creation, or cache invalidation.
pub fn shader_report(
    inventory: &Inventory,
    game: &Game,
    account: Option<u64>,
) -> Result<ShaderReport, String> {
    if app_class(game.app_id) != AppClass::UnclassifiedApplication {
        return Err("Known Steam infrastructure is excluded from shader diagnostics".into());
    }
    let uid = preflight::current_uid()?;
    let mounts = storage::read()?;
    let settings = launch::inspect(&game.steam_root, game.app_id, account);
    let mut protected = vec![
        game.steam_root.clone(),
        game.install_dir.clone(),
        game.prefix.path.clone(),
    ];
    protected.extend(inventory.libraries.iter().map(|l| l.path.clone()));
    if let Some(path) = &game.prefix.resolved_path {
        protected.push(path.clone());
    }
    if let Some(home) = env::var_os("HOME") {
        protected.push(PathBuf::from(home));
    }
    // Protect discovered aliases and the current user's canonical home too.
    protected.extend(
        inventory
            .libraries
            .iter()
            .filter_map(|l| l.resolved_path.clone()),
    );
    if let Some(home) = env::var_os("HOME").and_then(|p| fs::canonicalize(p).ok()) {
        protected.push(home);
    }
    let probe = Probe {
        mounts: &mounts,
        uid,
        protected,
    };
    let mut observations = vec![
        probe.observe(
            "Steam-managed shader cache",
            "current_library_path",
            Some(game.steam_shader_cache.path.clone()),
            true,
        ),
        configured_path(
            &probe,
            &settings,
            "NVIDIA driver cache",
            launch::NVIDIA_PATH,
            launch::NVIDIA_ENABLE,
        ),
        configured_path(
            &probe,
            &settings,
            "VKD3D-Proton cache",
            launch::VKD3D_PATH,
            launch::VKD3D_PATH,
        ),
        configured_path(
            &probe,
            &settings,
            "DXVK shader cache",
            launch::DXVK_PATH,
            launch::DXVK_ENABLE,
        ),
        configured_path(
            &probe,
            &settings,
            "DXVK legacy state cache",
            launch::DXVK_LEGACY_PATH,
            launch::DXVK_LEGACY_ENABLE,
        ),
        probe.observe(
            "VKD3D install-directory cache file",
            "possible_default_or_historical_file",
            Some(game.install_dir.join("vkd3d-proton.cache")),
            false,
        ),
        probe.observe(
            "DXVK prefix cache directory",
            "possible_version_dependent_default",
            prefix_local(game, "dxvk"),
            true,
        ),
    ];
    if game.app_id == 2694490 {
        for (label, relative) in [
            ("PoE2 DirectX 12 cache", "Path of Exile 2/ShaderCacheD3D12"),
            ("PoE2 Vulkan cache", "Path of Exile 2/ShaderCacheVulkan"),
        ] {
            observations.push(probe.observe(
                label,
                "built_in_game_profile",
                prefix_local(game, relative),
                true,
            ));
        }
    }
    let mut notes = vec![
        "Launch assignments are account-scoped configuration, not effective environment; renderer and graphics layer are unverified.".into(),
        "No literal path override does not establish a default, disabled cache, or missing cache; Proton, driver and parent environment can override settings.".into(),
        "DXVK legacy state cache and newer shader cache are version-dependent; NVIDIA shared defaults are not attributed to an individual app.".into(),
        "Missing Steam shader cache alone is not evidence of a defect; global Steam shader settings are not inspected here.".into(),
        "Samples count logical file lengths, not allocated bytes or unique inodes; overlapping locations can overlap counts. Partial samples are not totals.".into(),
        "Metadata only; caches may change concurrently. No cache-hit, persistence, storage contention or load-time improvement is proven.".into(),
    ];
    if inventory
        .libraries
        .iter()
        .any(|l| l.availability != crate::LibraryAvailability::Online)
    {
        notes.push("Offline/unverified registered libraries were not inspected; this report concerns the selected observed installation.".into());
    }
    Ok(ShaderReport {
        schema_version: 1,
        app_id: game.app_id,
        name: game.name.clone(),
        library: game.library.clone(),
        launch_inspection: settings.status,
        launch_settings_parsed: settings.parsed,
        other_launch_assignments: settings.other_assignments,
        account: settings.account,
        literal_controls: settings.values,
        observations,
        notes,
        runtime_verified: false,
        read_only: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn mount(root: &Path) -> Mount {
        Mount {
            id: 1,
            device: "test".into(),
            target: root.into(),
            source: "fixture".into(),
            filesystem: "ext4".into(),
            rotational: Some(false),
            writable: true,
        }
    }

    #[test]
    fn samples_regular_files_skips_literal_links_and_protects_broad_roots() {
        let t = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(t.path()).unwrap();
        let cache = root.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::write(cache.join("one"), b"12345").unwrap();
        symlink(&root, cache.join("outside")).unwrap();
        let mounts = [mount(&root)];
        let probe = Probe {
            mounts: &mounts,
            uid: fs::metadata(&root).unwrap().uid(),
            protected: vec![root.clone()],
        };
        let observed = probe.observe("test", "fixture", Some(cache.clone()), true);
        let sample = observed.sample.unwrap();
        assert_eq!((sample.regular_files, sample.logical_bytes), (1, 5));
        assert_eq!(sample.files.len(), 1);
        assert!(sample.root_stamp.is_some());
        assert!(!sample.complete);
        assert_eq!(observed.state, "partial_sample");
        assert_eq!(
            probe
                .observe("test", "fixture", Some(root.clone()), true)
                .state,
            "metadata_only_scope_or_storage"
        );
        assert_eq!(
            probe
                .observe("test", "fixture", Some(root.join("absent")), true)
                .state,
            "not_observed"
        );
        symlink(&cache, root.join("alias")).unwrap();
        assert_eq!(
            probe
                .observe("test", "fixture", Some(root.join("alias")), true)
                .state,
            "alias_metadata_only"
        );
    }

    #[test]
    fn configured_disable_and_unverified_settings_are_distinct() {
        let mounts = [];
        let probe = Probe {
            mounts: &mounts,
            uid: 1000,
            protected: vec![],
        };
        let mut settings = launch::LaunchEvidence::unavailable("manual review");
        let observation = configured_path(
            &probe,
            &settings,
            "VKD3D",
            launch::VKD3D_PATH,
            launch::VKD3D_PATH,
        );
        assert_eq!(observation.provenance, "launch_settings_unverified");
        settings.parsed = true;
        settings.values.insert(launch::VKD3D_PATH.into(), 0);
        let observation = configured_path(
            &probe,
            &settings,
            "VKD3D",
            launch::VKD3D_PATH,
            launch::VKD3D_PATH,
        );
        assert_eq!(observation.provenance, "literal_disable_setting");
        assert!(observation.path.is_none());
        let mut sample = CacheSample {
            complete: true,
            entries_examined: ENTRY_LIMIT,
            ..Default::default()
        };
        probe.sample(Path::new("/not-inspected"), 1, 0, 0, &mut sample);
        assert!(!sample.complete);
        assert_eq!(sample.entries_examined, ENTRY_LIMIT);
    }

    #[test]
    fn stops_at_mount_boundary_and_depth_limit() {
        let t = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(t.path()).unwrap();
        let cache = root.join("cache");
        let other = cache.join("nested");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("file"), b"not counted").unwrap();
        let mut nested = mount(&other);
        nested.id = 2;
        let mounts = [mount(&root), nested];
        let probe = Probe {
            mounts: &mounts,
            uid: fs::metadata(&root).unwrap().uid(),
            protected: vec![root.clone()],
        };
        let observed = probe.observe("test", "fixture", Some(cache.clone()), true);
        let sample = observed.sample.unwrap();
        assert_eq!(sample.logical_bytes, 0);
        assert!(!sample.complete);
        let mut deep = cache;
        for _ in 0..DEPTH_LIMIT + 1 {
            deep = deep.join("d");
        }
        fs::create_dir_all(&deep).unwrap();
        let mut sample = CacheSample {
            complete: true,
            ..Default::default()
        };
        probe.sample(
            &deep,
            1,
            fs::metadata(&deep).unwrap().dev(),
            DEPTH_LIMIT,
            &mut sample,
        );
        assert!(!sample.complete);
    }
}
