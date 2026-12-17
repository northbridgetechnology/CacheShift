//! Explicit metadata snapshots and read-only comparison. Imported paths are never opened.
use crate::{
    shader::{EntryStamp, ENTRY_LIMIT},
    shader_report, Game, Inventory, ShaderObservation,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const SNAPSHOT_LIMIT: u64 = 16 * 1024 * 1024;
const LABELS: &[&str] = &[
    "Steam-managed shader cache",
    "NVIDIA driver cache",
    "VKD3D-Proton cache",
    "DXVK shader cache",
    "DXVK legacy state cache",
    "VKD3D install-directory cache file",
    "DXVK prefix cache directory",
    "PoE2 DirectX 12 cache",
    "PoE2 Vulkan cache",
];

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct StorageEvidence {
    source: String,
    device: String,
    filesystem: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotSample {
    complete: bool,
    logical_bytes: u64,
    entries_examined: usize,
    omitted_entries: usize,
    root: EntryStamp,
    files: Vec<EntryStamp>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocationSnapshot {
    component: String,
    provenance: String,
    path: Option<PathBuf>,
    resolved_path: Option<PathBuf>,
    storage: Option<StorageEvidence>,
    observed_state: String,
    sample: Option<SnapshotSample>,
}

impl LocationSnapshot {
    fn from_observation(row: ShaderObservation) -> Self {
        let sample = row.sample.and_then(|sample| {
            let root = sample.root_stamp?;
            Some(SnapshotSample {
                complete: sample.complete,
                logical_bytes: sample.logical_bytes,
                entries_examined: sample.entries_examined,
                omitted_entries: sample.omitted_entries,
                root,
                files: sample.files,
            })
        });
        Self {
            component: row.component,
            provenance: row.provenance,
            path: row.path,
            resolved_path: row.resolved_path,
            storage: row.mount.map(|mount| StorageEvidence {
                source: mount.source,
                device: mount.device,
                filesystem: mount.filesystem,
            }),
            observed_state: row.state,
            sample,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShaderSnapshot {
    schema_version: u32,
    app_id: u32,
    steam_root: PathBuf,
    library: PathBuf,
    install_dir: PathBuf,
    account: Option<u64>,
    launch_settings_parsed: bool,
    literal_controls: BTreeMap<String, u64>,
    observed_unix_seconds: u64,
    locations: Vec<LocationSnapshot>,
}

#[derive(Debug, Serialize)]
pub struct CacheDelta {
    pub component: String,
    pub path: Option<PathBuf>,
    pub before_state: String,
    pub after_state: String,
    pub status: String,
    pub before_logical_bytes: Option<u64>,
    pub after_logical_bytes: Option<u64>,
    pub logical_byte_delta: Option<i128>,
    pub retained_unchanged_metadata: Option<usize>,
    pub retained_changed_metadata: Option<usize>,
    pub newly_observed_inodes: Option<usize>,
    pub no_longer_observed_inodes: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct ShaderComparison {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub library: PathBuf,
    pub before_unix_seconds: u64,
    pub after_unix_seconds: u64,
    pub literal_controls_changed: bool,
    pub observations: Vec<CacheDelta>,
    pub notes: Vec<String>,
    pub read_only: bool,
}

fn safe_path(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|p| p.len() <= 4096 && !p.chars().any(char::is_control))
        && path.is_absolute()
        && !path.components().any(|c| matches!(c, Component::ParentDir))
}

fn stamp_valid(stamp: &EntryStamp) -> bool {
    stamp.inode != 0
        && stamp.links != 0
        && (0..1_000_000_000).contains(&stamp.mtime_nsec)
        && (0..1_000_000_000).contains(&stamp.ctime_nsec)
}

fn inode_map(sample: &SnapshotSample) -> Option<BTreeMap<(u64, u64), &EntryStamp>> {
    let mut map = BTreeMap::new();
    for file in &sample.files {
        let key = (file.device, file.inode);
        if let Some(previous) = map.insert(key, file) {
            if previous != file {
                return None;
            }
        }
    }
    Some(map)
}

fn validate(snapshot: &ShaderSnapshot) -> Result<(), String> {
    let expected = if snapshot.app_id == 2694490 {
        LABELS
    } else {
        &LABELS[..7]
    };
    if snapshot.schema_version != 1
        || snapshot.app_id == 0
        || ![
            &snapshot.steam_root,
            &snapshot.library,
            &snapshot.install_dir,
        ]
        .iter()
        .all(|p| safe_path(p))
        || snapshot.locations.len() != expected.len()
        || snapshot.literal_controls.len() > 5
    {
        return Err("Invalid shader snapshot schema or identity".into());
    }
    if !snapshot.literal_controls.keys().all(|k| {
        matches!(
            k.as_str(),
            "__GL_SHADER_DISK_CACHE"
                | "__GL_SHADER_DISK_CACHE_SIZE"
                | "VKD3D_SHADER_CACHE_PATH"
                | "DXVK_SHADER_CACHE"
                | "DXVK_STATE_CACHE"
        )
    }) {
        return Err("Invalid shader snapshot control".into());
    }
    let mut components = BTreeSet::new();
    for row in &snapshot.locations {
        if !expected.contains(&row.component.as_str())
            || !components.insert(row.component.as_str())
            || !matches!(
                row.provenance.as_str(),
                "current_library_path"
                    | "literal_disable_setting"
                    | "literal_launch_path"
                    | "no_literal_path_override"
                    | "launch_settings_unverified"
                    | "possible_default_or_historical_file"
                    | "possible_version_dependent_default"
                    | "built_in_game_profile"
            )
            || !matches!(
                row.observed_state.as_str(),
                "unlocated"
                    | "offline_or_unverified_mount"
                    | "not_observed"
                    | "unverified"
                    | "unresolved"
                    | "alias_metadata_only"
                    | "unexpected_type"
                    | "directory"
                    | "regular_file"
                    | "mount_unverified"
                    | "metadata_only_scope_or_storage"
                    | "partial_sample"
            )
            || [&row.path, &row.resolved_path]
                .iter()
                .any(|p| p.as_deref().is_some_and(|v| !safe_path(v)))
        {
            return Err("Invalid shader snapshot location".into());
        }
        if let Some(s) = &row.sample {
            if row.resolved_path.is_none()
                || row.path.is_none()
                || row.storage.is_none()
                || s.entries_examined > ENTRY_LIMIT
                || s.files.len() > s.entries_examined
                || s.omitted_entries > s.entries_examined
                || !stamp_valid(&s.root)
                || s.files
                    .iter()
                    .any(|f| !stamp_valid(f) || f.device != s.root.device)
                || (s.complete
                    && (s.omitted_entries != 0
                        || !matches!(row.observed_state.as_str(), "directory" | "regular_file")
                        || s.files
                            .iter()
                            .try_fold(0_u64, |n, f| n.checked_add(f.length))
                            != Some(s.logical_bytes)
                        || inode_map(s).is_none()))
            {
                return Err("Invalid shader snapshot sample metadata".into());
            }
        }
    }
    Ok(())
}

pub fn shader_snapshot(
    inventory: &Inventory,
    game: &Game,
    account: Option<u64>,
) -> Result<ShaderSnapshot, String> {
    let report = shader_report(inventory, game, account)?;
    let mut locations: Vec<_> = report
        .observations
        .into_iter()
        .map(LocationSnapshot::from_observation)
        .collect();
    // If one inode appeared with conflicting metadata during the walk, retain only
    // an explicitly partial observation; never compare the sample as a complete set.
    for row in &mut locations {
        if let Some(sample) = &mut row.sample {
            if inode_map(sample).is_none() {
                sample.complete = false;
                row.observed_state = "partial_sample".into();
            }
        }
    }
    let snapshot = ShaderSnapshot {
        schema_version: 1,
        app_id: game.app_id,
        steam_root: game.steam_root.clone(),
        library: game.library.clone(),
        install_dir: game.install_dir.clone(),
        account: report.account,
        launch_settings_parsed: report.launch_settings_parsed,
        literal_controls: report.literal_controls,
        observed_unix_seconds: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "System time unavailable")?
            .as_secs(),
        locations,
    };
    validate(&snapshot)?;
    Ok(snapshot)
}

fn read_snapshot(path: &Path) -> Result<ShaderSnapshot, String> {
    let file = File::from(
        rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|_| "Shader snapshot cannot be opened as an ordinary file")?,
    );
    let meta = file
        .metadata()
        .map_err(|_| "Shader snapshot metadata unavailable")?;
    if !meta.is_file() || meta.len() > SNAPSHOT_LIMIT {
        return Err("Shader snapshot must be an ordinary file within the size limit".into());
    }
    let mut bytes = Vec::new();
    file.take(SNAPSHOT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Shader snapshot read failed")?;
    if bytes.len() as u64 > SNAPSHOT_LIMIT {
        return Err("Shader snapshot exceeds the size limit".into());
    }
    let snapshot = serde_json::from_slice(&bytes).map_err(|_| "Invalid shader snapshot JSON")?;
    validate(&snapshot)?;
    Ok(snapshot)
}

fn compare_location(before: &LocationSnapshot, after: &LocationSnapshot) -> CacheDelta {
    let mut delta = CacheDelta {
        component: after.component.clone(),
        path: after.path.clone(),
        before_state: before.observed_state.clone(),
        after_state: after.observed_state.clone(),
        status: "unverified".into(),
        before_logical_bytes: before
            .sample
            .as_ref()
            .filter(|s| s.complete)
            .map(|s| s.logical_bytes),
        after_logical_bytes: after
            .sample
            .as_ref()
            .filter(|s| s.complete)
            .map(|s| s.logical_bytes),
        logical_byte_delta: None,
        retained_unchanged_metadata: None,
        retained_changed_metadata: None,
        newly_observed_inodes: None,
        no_longer_observed_inodes: None,
    };
    if before.path != after.path || before.provenance != after.provenance {
        delta.status = "location_or_provenance_changed".into();
        return delta;
    }
    if before.observed_state == "not_observed" && after.observed_state == "not_observed" {
        delta.status = "not_observed_both".into();
        return delta;
    }
    if before.observed_state == "not_observed" && after.sample.as_ref().is_some_and(|s| s.complete)
    {
        delta.status = "observed_after_only".into();
        return delta;
    }
    if after.observed_state == "not_observed" && before.sample.as_ref().is_some_and(|s| s.complete)
    {
        delta.status = "not_observed_after".into();
        return delta;
    }
    let (Some(a), Some(b)) = (&before.sample, &after.sample) else {
        return delta;
    };
    if !a.complete || !b.complete {
        delta.status = "partial_sample".into();
        return delta;
    }
    if before.resolved_path != after.resolved_path
        || before.storage != after.storage
        || a.root.device != b.root.device
        || a.root.inode != b.root.inode
        || before.observed_state != after.observed_state
    {
        delta.status = "root_identity_changed".into();
        return delta;
    }
    let (Some(a_files), Some(b_files)) = (inode_map(a), inode_map(b)) else {
        return delta;
    };
    let (mut unchanged, mut changed, mut added) = (0, 0, 0);
    for (key, file) in &b_files {
        match a_files.get(key) {
            Some(old) if old == file => unchanged += 1,
            Some(_) => changed += 1,
            None => added += 1,
        }
    }
    let missing = a_files
        .keys()
        .filter(|key| !b_files.contains_key(key))
        .count();
    delta.status = "comparable_metadata".into();
    delta.logical_byte_delta = Some(i128::from(b.logical_bytes) - i128::from(a.logical_bytes));
    delta.retained_unchanged_metadata = Some(unchanged);
    delta.retained_changed_metadata = Some(changed);
    delta.newly_observed_inodes = Some(added);
    delta.no_longer_observed_inodes = Some(missing);
    delta
}

/// Compare imported evidence with a fresh report of the explicitly selected current app.
/// Never visit paths from the imported snapshot and never change game data.
pub fn shader_compare(
    inventory: &Inventory,
    game: &Game,
    account: Option<u64>,
    snapshot_path: &Path,
) -> Result<ShaderComparison, String> {
    let before = read_snapshot(snapshot_path)?;
    if before.app_id != game.app_id
        || before.steam_root != game.steam_root
        || before.library != game.library
        || before.install_dir != game.install_dir
    {
        return Err("Snapshot belongs to a different app, Steam root or library binding; take a fresh baseline".into());
    }
    let after = shader_snapshot(inventory, game, account)?;
    if before.account != after.account
        || before.launch_settings_parsed != after.launch_settings_parsed
    {
        return Err(
            "Steam account or literal launch inspection changed; take a fresh baseline".into(),
        );
    }
    if after.observed_unix_seconds < before.observed_unix_seconds {
        return Err(
            "Snapshot time is newer than current observation; check system clock or baseline"
                .into(),
        );
    }
    let mut observations = Vec::new();
    for row in &after.locations {
        let previous = before
            .locations
            .iter()
            .find(|old| old.component == row.component)
            .ok_or("Snapshot component mismatch")?;
        observations.push(compare_location(previous, row));
    }
    Ok(ShaderComparison {
        schema_version: 1,
        app_id: game.app_id,
        name: game.name.clone(),
        library: game.library.clone(),
        before_unix_seconds: before.observed_unix_seconds,
        after_unix_seconds: after.observed_unix_seconds,
        literal_controls_changed: before.literal_controls != after.literal_controls,
        observations,
        notes: vec![
            "Counts compare observed unique device/inode pairs, not filenames; logical bytes include hard-link names. Do not sum overlapping cache locations.".into(),
            "Matching identifiers and unchanged metadata are observational, not proof of historical file identity, byte content, cache reuse or cache hits. Inodes can be reused.".into(),
            "Newly/no-longer observed inode counts do not prove creation/deletion; missing, moved, replaced, partial or unverified locations are not assigned growth deltas.".into(),
            "Use local snapshots on the same host and preferably after normal game exit. No game state, process identity, frozen filesystem view, or cross-reboot device identity is proven.".into(),
            "No file contents read, no source paths from imported records inspected, no game or Steam changes.".into(),
        ],
        read_only: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(inode: u64, length: u64, mtime: i64) -> EntryStamp {
        EntryStamp {
            device: 1,
            inode,
            length,
            mtime,
            mtime_nsec: 0,
            ctime: mtime,
            ctime_nsec: 0,
            links: 1,
        }
    }
    fn row(files: Vec<EntryStamp>) -> LocationSnapshot {
        LocationSnapshot {
            component: LABELS[1].into(),
            provenance: "literal_launch_path".into(),
            path: Some("/cache/game".into()),
            resolved_path: Some("/cache/game".into()),
            storage: Some(StorageEvidence {
                source: "/dev/test".into(),
                device: "1:1".into(),
                filesystem: "ext4".into(),
            }),
            observed_state: "directory".into(),
            sample: Some(SnapshotSample {
                complete: true,
                logical_bytes: files.iter().map(|f| f.length).sum(),
                entries_examined: files.len() + 1,
                omitted_entries: 0,
                root: stamp(99, 0, 1),
                files,
            }),
        }
    }
    #[test]
    fn compares_retained_changed_new_and_missing_inode_evidence() {
        let before = row(vec![stamp(1, 10, 1), stamp(2, 20, 1), stamp(3, 30, 1)]);
        let after = row(vec![stamp(1, 10, 1), stamp(2, 40, 2), stamp(4, 50, 2)]);
        let delta = compare_location(&before, &after);
        assert_eq!(delta.status, "comparable_metadata");
        assert_eq!(delta.logical_byte_delta, Some(40));
        assert_eq!(delta.retained_unchanged_metadata, Some(1));
        assert_eq!(delta.retained_changed_metadata, Some(1));
        assert_eq!(delta.newly_observed_inodes, Some(1));
        assert_eq!(delta.no_longer_observed_inodes, Some(1));
    }
    #[test]
    fn suppresses_delta_for_partial_replaced_moved_and_missing_cache_roots() {
        let before = row(vec![stamp(1, 10, 1)]);
        let mut after = row(vec![stamp(1, 20, 2)]);
        after.sample.as_mut().unwrap().complete = false;
        assert_eq!(compare_location(&before, &after).status, "partial_sample");
        after.sample.as_mut().unwrap().complete = true;
        after.sample.as_mut().unwrap().root.inode = 100;
        assert_eq!(
            compare_location(&before, &after).status,
            "root_identity_changed"
        );
        after.path = Some("/different/path".into());
        assert!(compare_location(&before, &after)
            .logical_byte_delta
            .is_none());
        after.path = before.path.clone();
        after.sample = None;
        after.observed_state = "not_observed".into();
        assert_eq!(
            compare_location(&before, &after).status,
            "not_observed_after"
        );
        assert!(compare_location(&before, &after)
            .no_longer_observed_inodes
            .is_none());
    }
    #[test]
    fn refuses_symlink_oversize_and_invalid_snapshot_schema() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("snapshot");
        std::fs::write(&path, b"{\"schema_version\":2}").unwrap();
        assert!(read_snapshot(&path).is_err());
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_snapshot(&link).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(SNAPSHOT_LIMIT + 1)
            .unwrap();
        assert!(read_snapshot(&path).is_err());
    }
    #[test]
    fn exports_and_imports_bounded_snapshot_without_opening_recorded_paths() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("baseline.json");
        let locations = LABELS
            .iter()
            .map(|label| {
                let mut r = row(vec![stamp(1, 10, 1)]);
                r.component = (*label).into();
                r.path = Some("/not-a-real-cache/location".into());
                r.resolved_path = r.path.clone();
                r
            })
            .collect();
        let mut snapshot = ShaderSnapshot {
            schema_version: 1,
            app_id: 2694490,
            steam_root: "/fake/steam".into(),
            library: "/fake/library".into(),
            install_dir: "/fake/library/common/game".into(),
            account: Some(123),
            launch_settings_parsed: true,
            literal_controls: BTreeMap::new(),
            observed_unix_seconds: 10,
            locations,
        };
        std::fs::write(&path, serde_json::to_vec_pretty(&snapshot).unwrap()).unwrap();
        let decoded = read_snapshot(&path).unwrap();
        assert_eq!(decoded.locations.len(), LABELS.len());
        assert_eq!(
            compare_location(&decoded.locations[0], &snapshot.locations[0]).logical_byte_delta,
            Some(0)
        );
        snapshot.locations[0].sample.as_mut().unwrap().logical_bytes = 99;
        std::fs::write(&path, serde_json::to_vec_pretty(&snapshot).unwrap()).unwrap();
        assert!(read_snapshot(&path).is_err());
    }

    #[test]
    fn hard_link_counts_are_unique_and_conflicting_stamps_are_not_comparable() {
        let before = row(vec![stamp(1, 10, 1), stamp(1, 10, 1)]);
        let after = row(vec![stamp(1, 10, 1)]);
        let delta = compare_location(&before, &after);
        assert_eq!(delta.retained_unchanged_metadata, Some(1));
        assert_eq!(delta.logical_byte_delta, Some(-10));
        let conflict = row(vec![stamp(1, 12, 1), stamp(1, 10, 1)]);
        assert!(inode_map(conflict.sample.as_ref().unwrap()).is_none());
        assert!(compare_location(&before, &conflict)
            .logical_byte_delta
            .is_none());
    }
}
