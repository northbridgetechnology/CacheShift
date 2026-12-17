//! Persistent opt-in observation records. No ownership/adoption of game data.
//! Only explicit private state directories are written; Steam paths are never mutated.
use crate::{
    capture_move_baseline, fixture_journal,
    library_move::{compare_baselines, review_baseline},
    preflight, storage, Mount, MoveBaseline, MoveReview, MoveStatus, PrefixContinuity,
};
use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

const PREFIX: &str = "cs-track-";
const MAX_TRACKS: usize = 512;
const MAX_REVISIONS: usize = 128;

fn valid_id(id: &str) -> bool {
    id.strip_prefix(PREFIX)
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn private_dir(path: &Path, uid: u32) -> Result<Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_dir()
        || meta.uid() != uid
        || meta.mode() & 0o7777 != 0o700
        || fs::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err(format!(
            "Select an ordinary canonical owned mode-0700 state directory: {}",
            path.display()
        ));
    }
    Ok(meta)
}

fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

struct StateRoot {
    path: PathBuf,
    lock: File,
    original: Metadata,
    mount: Mount,
    uid: u32,
}

impl StateRoot {
    fn open(path: &Path, uid: u32, write: bool, supported: bool) -> Result<Self, String> {
        if !path.is_absolute() || path == Path::new("/")
            || path.components().any(|p| matches!(p, Component::Normal(n) if n == "steamapps" || n == "compatdata" || n == "shadercache"))
            || path.ancestors().any(|p| p.join("steamapps").is_dir())
        {
            return Err("Choose a dedicated state directory outside Steam libraries".into());
        }
        let original = private_dir(path, uid)?;
        let mounts = storage::read()?;
        let mount = storage::for_path(&mounts, path).ok_or("State mount unverified")?;
        if storage::stale_external_mount(path, Some(mount))
            || (supported && !matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs"))
            || (write && !mount.writable)
            || mounts
                .iter()
                .any(|m| m.target != mount.target && m.target.starts_with(path))
        {
            return Err("Unsupported, unverified or nested state mount".into());
        }
        let lock = File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| e.to_string())?,
        );
        // Cooperative lock on the state directory descriptor; creates no lock file.
        flock(
            &lock,
            if write {
                FlockOperation::NonBlockingLockExclusive
            } else {
                FlockOperation::NonBlockingLockShared
            },
        )
        .map_err(|e| format!("State directory busy or lock unavailable: {e}"))?;
        let state = Self {
            path: path.to_owned(),
            lock,
            original,
            mount: mount.clone(),
            uid,
        };
        state.check()?;
        Ok(state)
    }

    fn check(&self) -> Result<(), String> {
        let actual = private_dir(&self.path, self.uid)?;
        let fd = self.lock.metadata().map_err(|e| e.to_string())?;
        let mounts = storage::read()?;
        if !same_identity(&actual, &self.original)
            || !same_identity(&fd, &self.original)
            || storage::for_path(&mounts, &self.path) != Some(&self.mount)
            || mounts
                .iter()
                .any(|m| m.target != self.mount.target && m.target.starts_with(&self.path))
        {
            return Err("State directory identity or mount changed".into());
        }
        Ok(())
    }

    fn child(&self, id: &str) -> Result<(PathBuf, Metadata), String> {
        self.check()?;
        if !valid_id(id) {
            return Err("Invalid tracking identifier".into());
        }
        let path = self.path.join(id);
        let meta = private_dir(&path, self.uid)?;
        if meta.dev() != self.original.dev() {
            return Err("Tracking directory filesystem changed".into());
        }
        Ok((path, meta))
    }

    fn check_child(&self, path: &Path, expected: &Metadata) -> Result<(), String> {
        self.check()?;
        if !same_identity(&private_dir(path, self.uid)?, expected) {
            return Err("Tracking directory replaced".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Event {
    TrackCreated,
    BindingReviewed,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema_version: u32,
    tracking_id: String,
    revision: u32,
    event: Event,
    #[serde(default)]
    acknowledged_offline_libraries: Vec<PathBuf>,
    baseline: MoveBaseline,
}

#[derive(Debug, Serialize)]
pub struct TrackingSummary {
    pub schema_version: u32,
    pub tracking_id: String,
    pub app_id: u32,
    pub steam_root: PathBuf,
    pub original_library: PathBuf,
    pub current_library: PathBuf,
    pub revision: u32,
    pub acknowledged_offline_libraries: Vec<PathBuf>,
    pub observation_only: bool,
    pub managed_data_adopted: bool,
    pub live_migration_enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct TrackingReview {
    pub tracking: TrackingSummary,
    pub review: MoveReview,
}

fn name(revision: u32) -> String {
    format!("binding-{revision:08}.json")
}

fn admissible(review: &MoveReview, acknowledged: &[PathBuf]) -> bool {
    review.status == MoveStatus::MoveCandidate
        && review.prefix_continuity == PrefixContinuity::SameObservedDirectory
        && review.before.observed_except(acknowledged)
        && review.current.observed_except(acknowledged)
        && review.current.library().is_ok()
}

fn validate_chain(records: &[Record], id: &str) -> Result<(), String> {
    if records.is_empty() || records.len() > MAX_REVISIONS {
        return Err("Missing or excessive tracking history; retain state directory".into());
    }
    for (index, record) in records.iter().enumerate() {
        if record.schema_version != 1 || record.tracking_id != id || record.revision != index as u32
        {
            return Err("Invalid or inconsistent tracking record".into());
        }
        record.baseline.library()?;
        if index == 0 {
            if record.event != Event::TrackCreated
                || !record.acknowledged_offline_libraries.is_empty()
            {
                return Err("Tracking history must begin with creation".into());
            }
        } else {
            let previous = &records[index - 1];
            if record.event != Event::BindingReviewed
                || !admissible(
                    &compare_baselines(previous.baseline.clone(), record.baseline.clone())?,
                    &record.acknowledged_offline_libraries,
                )
            {
                return Err("Invalid observed library-binding transition".into());
            }
        }
    }
    Ok(())
}

fn read_chain(state: &StateRoot, id: &str) -> Result<Vec<Record>, String> {
    let (directory, meta) = state.child(id)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
        names.push(entry.map_err(|e| e.to_string())?.file_name());
        if names.len() > MAX_REVISIONS {
            return Err("Excessive tracking directory entries".into());
        }
    }
    names.sort();
    let mut records = Vec::new();
    for (index, actual) in names.iter().enumerate() {
        let expected = name(index as u32);
        if *actual != expected.as_str() {
            return Err("Unexpected or non-contiguous tracking record; retain all evidence".into());
        }
        let record = fixture_journal::read_record::<Record>(&directory.join(&expected), state.uid)?
            .ok_or("Tracking record disappeared")?;
        records.push(record);
    }
    state.check_child(&directory, &meta)?;
    validate_chain(&records, id)?;
    Ok(records)
}

fn summary(records: &[Record]) -> Result<TrackingSummary, String> {
    let first = records.first().ok_or("Tracking history empty")?;
    let last = records.last().ok_or("Tracking history empty")?;
    Ok(TrackingSummary {
        schema_version: 1,
        tracking_id: first.tracking_id.clone(),
        app_id: first.baseline.app_id,
        steam_root: first.baseline.steam_root().to_owned(),
        original_library: first.baseline.library()?.to_owned(),
        current_library: last.baseline.library()?.to_owned(),
        revision: last.revision,
        acknowledged_offline_libraries: last.acknowledged_offline_libraries.clone(),
        observation_only: true,
        managed_data_adopted: false,
        live_migration_enabled: false,
    })
}

fn list(state: &StateRoot) -> Result<Vec<TrackingSummary>, String> {
    state.check()?;
    let mut result = Vec::new();
    for entry in fs::read_dir(&state.path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let id = entry
            .file_name()
            .into_string()
            .map_err(|_| "Invalid state entry name")?;
        if result.len() >= MAX_TRACKS || !valid_id(&id) {
            return Err(
                "Unexpected or excessive state entries; use a dedicated tracking state directory"
                    .into(),
            );
        }
        result.push(summary(&read_chain(state, &id)?)?);
    }
    state.check()?;
    result.sort_by(|a, b| a.tracking_id.cmp(&b.tracking_id));
    Ok(result)
}

fn create(state: &StateRoot, baseline: MoveBaseline) -> Result<TrackingSummary, String> {
    baseline.library()?;
    let existing = list(state)?;
    if existing.len() >= MAX_TRACKS {
        return Err("Tracking store capacity reached".into());
    }
    // Never generate a second identity merely because the library changed.
    if let Some(previous) = existing
        .iter()
        .find(|r| r.app_id == baseline.app_id && r.steam_root == baseline.steam_root())
    {
        return Err(format!(
            "App already tracked in this Steam installation: {}; review that identity",
            previous.tracking_id
        ));
    }
    let mut record = Record {
        schema_version: 1,
        tracking_id: format!("{PREFIX}AAAAAAAAAAAAAAAA"),
        revision: 0,
        event: Event::TrackCreated,
        acknowledged_offline_libraries: Vec::new(),
        baseline,
    };
    if serde_json::to_vec_pretty(&record)
        .map_err(|e| e.to_string())?
        .len()
        + 1
        > 64 * 1024
    {
        return Err("Tracking record exceeds size limit".into());
    }
    state.check()?;
    let directory = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(16)
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(&state.path)
        .map_err(|e| e.to_string())?
        .keep();
    let id = directory
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid generated tracking ID")?;
    let (checked, meta) = state.child(id)?;
    if checked != directory {
        return Err("Generated state directory differs".into());
    }
    fixture_journal::sync_path(&state.path)?;
    record.tracking_id = id.into();
    state.check_child(&directory, &meta)?;
    fixture_journal::publish_record(&directory, &name(0), &record).map_err(|e| {
        format!(
            "Tracking creation incomplete; directory retained: {}: {e}",
            directory.display()
        )
    })?;
    state.check_child(&directory, &meta)?;
    summary(&read_chain(state, id)?)
}

fn review(state: &StateRoot, id: &str, root: Option<&Path>) -> Result<TrackingReview, String> {
    let records = read_chain(state, id)?;
    let last = records.last().ok_or("Tracking history empty")?;
    let report = review_baseline(root, last.baseline.clone())?;
    if read_chain(state, id)? != records {
        return Err("Tracking history changed during observation".into());
    }
    Ok(TrackingReview {
        tracking: summary(&records)?,
        review: report,
    })
}

fn record_rebind_with_ack(
    state: &StateRoot,
    id: &str,
    expected_revision: u32,
    expected_library: &Path,
    root: Option<&Path>,
    acknowledged: &[PathBuf],
) -> Result<TrackingSummary, String> {
    let records = read_chain(state, id)?;
    let last = records.last().ok_or("Tracking history empty")?;
    if last.revision != expected_revision || records.len() >= MAX_REVISIONS {
        return Err("Tracking revision changed or history limit reached; review again".into());
    }
    if !expected_library.is_absolute() {
        return Err("Expected current library must be an absolute path".into());
    }
    let report = review_baseline(root, last.baseline.clone())?;
    if !admissible(&report, acknowledged)
        || report.current_library.as_deref() != Some(expected_library)
    {
        return Err("Binding review refused: require a unique observed move, same resolved prefix, exact expected library, and exact explicit acknowledgement of any library observed offline in both snapshots".into());
    }
    let (directory, meta) = state.child(id)?;
    if read_chain(state, id)? != records {
        return Err("Tracking history changed before publication".into());
    }
    // Repeat discovery immediately before appending. This is observation only,
    // not runtime exclusion, proof of data integrity or permission to alter Steam.
    let fresh = review_baseline(root, last.baseline.clone())?;
    if fresh.current != report.current || !admissible(&fresh, acknowledged) {
        return Err("Library move evidence changed; review again".into());
    }
    let revision = expected_revision + 1;
    let record = Record {
        schema_version: 1,
        tracking_id: id.into(),
        revision,
        event: Event::BindingReviewed,
        acknowledged_offline_libraries: {
            let mut paths = acknowledged.to_vec();
            paths.sort();
            paths
        },
        baseline: fresh.current,
    };
    state.check_child(&directory, &meta)?;
    fixture_journal::publish_record(&directory, &name(revision), &record)?;
    state.check_child(&directory, &meta)?;
    summary(&read_chain(state, id)?)
}

/// Create an opt-in observation identity in the explicitly chosen state directory.
pub fn track_add(
    state_dir: &Path,
    root: Option<&Path>,
    app_id: u32,
) -> Result<TrackingSummary, String> {
    let state = StateRoot::open(state_dir, preflight::current_uid()?, true, true)?;
    create(&state, capture_move_baseline(root, app_id)?)
}

/// Read persisted tracking summaries, including original and latest binding.
pub fn track_list(state_dir: &Path) -> Result<Vec<TrackingSummary>, String> {
    let state = StateRoot::open(state_dir, preflight::current_uid()?, false, true)?;
    list(&state)
}

/// Compare a tracked identity against current Steam evidence without writing.
pub fn track_review(
    state_dir: &Path,
    id: &str,
    root: Option<&Path>,
) -> Result<TrackingReview, String> {
    let state = StateRoot::open(state_dir, preflight::current_uid()?, false, true)?;
    review(&state, id, root)
}

/// Explicitly advance only the tracking observation, never game data or ownership.
pub fn track_rebind(
    state_dir: &Path,
    id: &str,
    expected_revision: u32,
    expected_library: &Path,
    root: Option<&Path>,
) -> Result<TrackingSummary, String> {
    track_rebind_with_offline_ack(
        state_dir,
        id,
        expected_revision,
        expected_library,
        root,
        &[],
    )
}

/// Append only an observation after explicit acknowledgement of unrelated,
/// registered libraries observed offline both before and after the move.
pub fn track_rebind_with_offline_ack(
    state_dir: &Path,
    id: &str,
    expected_revision: u32,
    expected_library: &Path,
    root: Option<&Path>,
    acknowledged: &[PathBuf],
) -> Result<TrackingSummary, String> {
    let state = StateRoot::open(state_dir, preflight::current_uid()?, true, true)?;
    record_rebind_with_ack(
        &state,
        id,
        expected_revision,
        expected_library,
        root,
        acknowledged,
    )
}

#[cfg(test)]
fn record_rebind(
    state: &StateRoot,
    id: &str,
    expected_revision: u32,
    expected_library: &Path,
    root: Option<&Path>,
) -> Result<TrackingSummary, String> {
    record_rebind_with_ack(state, id, expected_revision, expected_library, root, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const APP: u32 = 999900003;

    struct Fixture {
        _temp: tempfile::TempDir,
        state_path: PathBuf,
        root: PathBuf,
        old: PathBuf,
        new: PathBuf,
        target: PathBuf,
        uid: u32,
    }

    fn manifest(library: &Path) -> PathBuf {
        library.join(format!("steamapps/appmanifest_{APP}.acf"))
    }
    fn install(library: &Path) -> PathBuf {
        library.join("steamapps/common/Fixture")
    }
    fn prefix(library: &Path) -> PathBuf {
        library.join(format!("steamapps/compatdata/{APP}"))
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let state_path = temp.path().join("state");
            let root = temp.path().join("steam");
            let old = temp.path().join("old");
            let new = temp.path().join("new");
            let target = temp.path().join("managed");
            fs::create_dir(&state_path).unwrap();
            fs::set_permissions(&state_path, Permissions::from_mode(0o700)).unwrap();
            for lib in [&root, &old, &new] {
                fs::create_dir_all(lib.join("steamapps/common")).unwrap();
                fs::create_dir_all(lib.join("steamapps/compatdata")).unwrap();
            }
            fs::create_dir(&target).unwrap();
            fs::write(target.join("save"), b"retain").unwrap();
            fs::create_dir(install(&old)).unwrap();
            fs::write(
                manifest(&old),
                format!(
                    r#""AppState" {{ "appid" "{APP}" "name" "Fixture" "installdir" "Fixture" }}"#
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
            let uid = fs::metadata(&state_path).unwrap().uid();
            Self {
                _temp: temp,
                state_path,
                root,
                old,
                new,
                target,
                uid,
            }
        }
        fn state(&self, write: bool) -> StateRoot {
            StateRoot::open(&self.state_path, self.uid, write, false).unwrap()
        }
        fn add(&self, state: &StateRoot) -> TrackingSummary {
            create(state, capture_move_baseline(Some(&self.root), APP).unwrap()).unwrap()
        }
        fn moved(&self, link: bool) {
            fs::rename(manifest(&self.old), manifest(&self.new)).unwrap();
            fs::rename(install(&self.old), install(&self.new)).unwrap();
            if link {
                fs::rename(prefix(&self.old), prefix(&self.new)).unwrap();
            }
        }
    }

    #[test]
    fn stable_id_survives_explicit_reviewed_rebind_and_preserves_origin() {
        let f = Fixture::new();
        let state = f.state(true);
        let created = f.add(&state);
        let id = &created.tracking_id;
        let first = f.state_path.join(id).join(name(0));
        let original_bytes = fs::read(&first).unwrap();
        assert_eq!(created.revision, 0);
        assert_eq!(list(&state).unwrap()[0].tracking_id, *id);
        assert!(create(&state, capture_move_baseline(Some(&f.root), APP).unwrap()).is_err());
        f.moved(true);
        let observed = review(&state, id, Some(&f.root)).unwrap();
        assert_eq!(observed.review.status, MoveStatus::MoveCandidate);
        assert_eq!(observed.tracking.revision, 0);
        assert!(record_rebind(&state, id, 1, &f.new, Some(&f.root)).is_err());
        assert!(record_rebind(&state, id, 0, &f.old, Some(&f.root)).is_err());
        let rebound = record_rebind(&state, id, 0, &f.new, Some(&f.root)).unwrap();
        assert_eq!(rebound.tracking_id, *id);
        assert_eq!(rebound.original_library, f.old);
        assert_eq!(rebound.current_library, f.new);
        assert_eq!(rebound.revision, 1);
        assert!(!rebound.managed_data_adopted && !rebound.live_migration_enabled);
        assert_eq!(fs::read(first).unwrap(), original_bytes);
        assert_eq!(fs::read(f.target.join("save")).unwrap(), b"retain");
        assert_eq!(fs::read_link(prefix(&f.new)).unwrap(), f.target);
        assert_eq!(
            review(&state, id, Some(&f.root)).unwrap().review.status,
            MoveStatus::Unchanged
        );
        assert!(record_rebind(&state, id, 0, &f.new, Some(&f.root)).is_err());
        assert!(create(&state, capture_move_baseline(Some(&f.root), APP).unwrap()).is_err());
    }

    #[test]
    fn missing_and_different_prefix_refuse_observational_rebind() {
        let f = Fixture::new();
        let state = f.state(true);
        let created = f.add(&state);
        f.moved(false);
        assert!(record_rebind(&state, &created.tracking_id, 0, &f.new, Some(&f.root)).is_err());
        fs::create_dir(prefix(&f.new)).unwrap();
        fs::write(prefix(&f.new).join("save"), b"different").unwrap();
        assert!(record_rebind(&state, &created.tracking_id, 0, &f.new, Some(&f.root)).is_err());
        assert_eq!(read_chain(&state, &created.tracking_id).unwrap().len(), 1);
        assert_eq!(fs::read(prefix(&f.new).join("save")).unwrap(), b"different");
    }

    #[test]
    fn rejects_offline_library_when_advancing_binding() {
        let f = Fixture::new();
        let state = f.state(true);
        let created = f.add(&state);
        f.moved(true);
        let offline = f._temp.path().join("offline");
        fs::write(f.root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{ "0" {{ "path" "{}" }} "1" {{ "path" "{}" }} "2" {{ "path" "{}" }} }}"#, f.old.display(), f.new.display(), offline.display())).unwrap();
        let observed = review(&state, &created.tracking_id, Some(&f.root)).unwrap();
        assert_eq!(observed.review.status, MoveStatus::MoveCandidate);
        assert!(!observed.review.unresolved_libraries.is_empty());
        assert!(record_rebind(&state, &created.tracking_id, 0, &f.new, Some(&f.root)).is_err());
        assert!(record_rebind_with_ack(
            &state,
            &created.tracking_id,
            0,
            &f.new,
            Some(&f.root),
            &[offline]
        )
        .is_err());
    }

    #[test]
    fn explicit_exact_acknowledgement_of_stably_offline_libraries_allows_only_observation() {
        let f = Fixture::new();
        let state = f.state(true);
        let a = f._temp.path().join("offline-a");
        let b = f._temp.path().join("offline-b");
        fs::write(f.root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{ "0" {{ "path" "{}" }} "1" {{ "path" "{}" }} "2" {{ "path" "{}" }} "3" {{ "path" "{}" }} }}"#, f.old.display(), f.new.display(), a.display(), b.display())).unwrap();
        let created = f.add(&state);
        let id = &created.tracking_id;
        let original = f.state_path.join(id).join(name(0));
        let before = fs::read(&original).unwrap();
        f.moved(true);
        let observed = review(&state, id, Some(&f.root)).unwrap();
        assert_eq!(
            observed.review.acknowledgeable_offline_libraries,
            vec![a.clone(), b.clone()]
        );
        for wrong in [
            vec![],
            vec![a.clone()],
            vec![a.clone(), a.clone()],
            vec![a.clone(), f.old.clone()],
            vec![a.clone(), b.clone(), f.new.clone()],
        ] {
            assert!(record_rebind_with_ack(&state, id, 0, &f.new, Some(&f.root), &wrong).is_err());
        }
        let rebound = record_rebind_with_ack(
            &state,
            id,
            0,
            &f.new,
            Some(&f.root),
            &[b.clone(), a.clone()],
        )
        .unwrap();
        assert_eq!(rebound.tracking_id, *id);
        assert_eq!(rebound.revision, 1);
        assert_eq!(rebound.acknowledged_offline_libraries, vec![a, b]);
        assert_eq!(fs::read(original).unwrap(), before);
        assert_eq!(fs::read_link(prefix(&f.new)).unwrap(), f.target);
        assert_eq!(list(&state).unwrap()[0].revision, 1);
        assert!(!rebound.managed_data_adopted && !rebound.live_migration_enabled);
    }

    #[test]
    fn formerly_offline_library_that_returns_or_legacy_unknown_evidence_cannot_be_acknowledged() {
        let f = Fixture::new();
        let state = f.state(true);
        let offline = f._temp.path().join("offline");
        fs::write(f.root.join("steamapps/libraryfolders.vdf"), format!(r#""libraryfolders" {{ "0" {{ "path" "{}" }} "1" {{ "path" "{}" }} "2" {{ "path" "{}" }} }}"#, f.old.display(), f.new.display(), offline.display())).unwrap();
        let before = capture_move_baseline(Some(&f.root), APP).unwrap();
        // M4.2 snapshots contained no positive offline marker; do not infer one.
        let mut legacy = serde_json::to_value(&before).unwrap();
        for lib in legacy["libraries"].as_array_mut().unwrap() {
            lib.as_object_mut().unwrap().remove("observed_offline");
        }
        let legacy: MoveBaseline = serde_json::from_value(legacy).unwrap();
        let created = create(&state, before).unwrap();
        f.moved(true);
        let legacy_review = review_baseline(Some(&f.root), legacy).unwrap();
        assert!(legacy_review.acknowledgeable_offline_libraries.is_empty());
        assert!(!admissible(&legacy_review, std::slice::from_ref(&offline)));
        fs::create_dir_all(offline.join("steamapps")).unwrap();
        assert!(record_rebind_with_ack(
            &state,
            &created.tracking_id,
            0,
            &f.new,
            Some(&f.root),
            std::slice::from_ref(&offline)
        )
        .is_err());
        assert!(record_rebind(&state, &created.tracking_id, 0, &f.new, Some(&f.root)).is_err());
    }

    #[test]
    fn refuses_unexpected_records_unsafe_state_and_concurrent_lock() {
        let f = Fixture::new();
        let state = f.state(true);
        assert!(StateRoot::open(&f.state_path, f.uid, true, false).is_err());
        let created = f.add(&state);
        let path = f.state_path.join(&created.tracking_id);
        let file = path.join(name(0));
        let contents = fs::read(&file).unwrap();
        fs::write(path.join(name(2)), contents).unwrap();
        assert!(list(&state).is_err());
        fs::rename(path.join(name(2)), path.join("unexpected")).unwrap();
        assert!(list(&state).is_err());
        assert!(StateRoot::open(&f.root, f.uid, true, false).is_err());
        drop(state);
        fs::set_permissions(&f.state_path, Permissions::from_mode(0o755)).unwrap();
        assert!(StateRoot::open(&f.state_path, f.uid, true, false).is_err());
    }

    #[test]
    fn rejects_other_steam_root_and_malformed_tracking_id() {
        let f = Fixture::new();
        let other = Fixture::new();
        let state = f.state(true);
        let created = f.add(&state);
        assert!(read_chain(&state, "../outside").is_err());
        assert_eq!(
            review(&state, &created.tracking_id, Some(&other.root))
                .unwrap()
                .review
                .status,
            MoveStatus::Unverified
        );
        assert!(record_rebind(
            &state,
            &created.tracking_id,
            0,
            &other.new,
            Some(&other.root)
        )
        .is_err());
    }
}
