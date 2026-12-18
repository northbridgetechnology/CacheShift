//! Durable preparation protocol for generated data only. There is intentionally
//! no executable switch/apply or recovery endpoint in this module.
use super::{
    edited_config, error, private_directory, same_identity, Workspace, ACTIVE, BACKUP, ORIGINAL,
};
use crate::{launch, planner, preflight, storage, Mount};
use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const PREFIX: &str = "cacheshift-launch-prepare.";
const STAGED: &str = "proposed.staged.vdf";
const RECORDS: [&str; 4] = [
    "00-intent.json",
    "01-backup-verified.json",
    "02-stage-verified.json",
    "03-prepared.json",
];
const RECORD_LIMIT: usize = 4096;

#[derive(Debug, Clone, Copy)]
pub enum LaunchPreparationStop {
    Prepared,
    AfterIntent,
    AfterBackupBeforeRecord,
    AfterBackup,
    AfterStageBeforeRecord,
    AfterStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPreparationStatus {
    IntentOnly,
    BackupUnrecorded,
    BackupVerified,
    StageUnrecorded,
    StageVerified,
    Prepared,
    Conflict,
}

#[derive(Debug, Serialize)]
pub struct LaunchPreparationReport {
    pub schema_version: u32,
    pub workspace: PathBuf,
    pub status: LaunchPreparationStatus,
    pub recorded_checkpoints: usize,
    pub original_verified: bool,
    pub backup_verified: bool,
    pub staged_verified: bool,
    pub detail: String,
    pub write_authorized: bool,
    pub notes: Vec<String>,
}

// Exact synthetic bytes are independently constructed at inspection time.
// Metadata stamps bind records to observed namespace objects, not just names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    device: u64,
    inode: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    links: u64,
    bytes: u64,
    modified: i64,
    modified_ns: i64,
    changed: i64,
    changed_ns: i64,
}

impl From<&Metadata> for Stamp {
    fn from(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            uid: m.uid(),
            gid: m.gid(),
            mode: m.mode(),
            links: m.nlink(),
            bytes: m.len(),
            modified: m.mtime(),
            modified_ns: m.mtime_nsec(),
            changed: m.ctime(),
            changed_ns: m.ctime_nsec(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema_version: u32,
    fixture: String,
    sequence: usize,
    workspace_device: u64,
    workspace_inode: u64,
    active: Stamp,
    backup: Option<Stamp>,
    staged: Option<Stamp>,
}

fn record(
    ws: &Workspace,
    sequence: usize,
    active: &Stamp,
    backup: Option<&Stamp>,
    staged: Option<&Stamp>,
) -> Result<Record, String> {
    let dir = ws.directory.metadata().map_err(error)?;
    Ok(Record {
        schema_version: 1,
        fixture: "cacheshift-generated-launch-preparation".into(),
        sequence,
        workspace_device: dir.dev(),
        workspace_inode: dir.ino(),
        active: active.clone(),
        backup: backup.cloned(),
        staged: staged.cloned(),
    })
}

fn publish(
    ws: &Workspace,
    index: usize,
    active: &Stamp,
    backup: Option<&Stamp>,
    staged: Option<&Stamp>,
) -> Result<(), String> {
    let data = serde_json::to_vec(&record(ws, index, active, backup, staged)?).map_err(error)?;
    if data.len() > RECORD_LIMIT {
        return Err("fixture record exceeds limit".into());
    }
    ws.create(RECORDS[index], &data)?;
    Ok(())
}

fn payloads() -> Result<(Vec<u8>, Vec<u8>), String> {
    let original = format!("\u{feff}{}", ORIGINAL.replace('\n', "\r\n"));
    let staged = edited_config(
        &original,
        launch::VKD3D_PATH,
        Path::new("/fixture/cache with spaces/vkd3d"),
    )?;
    Ok((original.into_bytes(), staged.into_bytes()))
}

fn workspace_mount(ws: &Workspace) -> Result<Mount, String> {
    ws.guard()?;
    let mounts = storage::read()?;
    let parent = storage::for_path(&mounts, &ws.parent).ok_or("fixture parent mount unverified")?;
    let workspace =
        storage::for_path(&mounts, &ws.path).ok_or("fixture workspace mount unverified")?;
    if parent != workspace
        || !matches!(
            workspace.filesystem.as_str(),
            "ext4" | "btrfs" | "xfs" | "f2fs" | "tmpfs" | "overlay"
        )
        || !workspace.writable
        || storage::stale_external_mount(&ws.path, Some(workspace))
        || mounts
            .iter()
            .any(|m| m.target.starts_with(&ws.path) && m.target != workspace.target)
    {
        return Err("fixture mount boundary, filesystem or writability unverified".into());
    }
    Ok(workspace.clone())
}

fn lock(ws: &Workspace, exclusive: bool) -> Result<(), String> {
    flock(
        &ws.directory,
        if exclusive {
            FlockOperation::NonBlockingLockExclusive
        } else {
            FlockOperation::NonBlockingLockShared
        },
    )
    .map_err(|e| format!("fixture workspace busy or cooperative lock unavailable: {e}"))?;
    ws.guard()
}

fn sync_parent(ws: &Workspace) -> Result<(), String> {
    let parent = File::from(
        open(
            &ws.parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?,
    );
    if !same_identity(&parent.metadata().map_err(error)?, &ws.parent_meta) {
        return Err("fixture parent identity changed before sync".into());
    }
    parent.sync_all().map_err(error)?;
    ws.guard()
}

fn open_retained(path: &Path) -> Result<Workspace, String> {
    let uid = preflight::current_uid()?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid fixture workspace name")?;
    let suffix = name
        .strip_prefix(PREFIX)
        .ok_or("not a launch-preparation fixture workspace name")?;
    if suffix.len() != 6 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("invalid generated launch-preparation fixture name".into());
    }
    if planner::existing_ancestor(path)? != path || fs::canonicalize(path).map_err(error)? != path {
        return Err("select an existing canonical launch-preparation fixture workspace".into());
    }
    let parent = path.parent().ok_or("fixture parent missing")?;
    let parent_meta = fs::symlink_metadata(parent).map_err(error)?;
    let directory = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?,
    );
    if !private_directory(&parent_meta, uid)
        || !private_directory(&directory.metadata().map_err(error)?, uid)
    {
        return Err("retained fixture and parent must be private and user-owned".into());
    }
    let ws = Workspace {
        path: path.to_owned(),
        parent: parent.to_owned(),
        parent_meta,
        directory,
        uid,
    };
    ws.guard()?;
    workspace_mount(&ws)?;
    Ok(ws)
}

fn names(ws: &Workspace) -> Result<BTreeSet<String>, String> {
    ws.guard()?;
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(&ws.path).map_err(error)? {
        let name = entry
            .map_err(error)?
            .file_name()
            .into_string()
            .map_err(|_| "unexpected non-UTF-8 fixture entry")?;
        if ![ACTIVE, BACKUP, STAGED].contains(&name.as_str()) && !RECORDS.contains(&name.as_str()) {
            return Err("unexpected fixture workspace entry; refusing to inspect it".into());
        }
        names.insert(name);
    }
    ws.guard()?;
    Ok(names)
}

fn exact(ws: &Workspace, name: &str, expected: &[u8]) -> Result<Stamp, String> {
    let observed = ws.read(name)?;
    if observed.bytes != expected {
        return Err(format!("fixture payload mismatch: {name}"));
    }
    Ok(Stamp::from(&observed.metadata))
}

#[derive(Debug, PartialEq, Eq)]
struct Evidence {
    status: LaunchPreparationStatus,
    mount: Mount,
    count: usize,
    active: Stamp,
    backup: Option<Stamp>,
    staged: Option<Stamp>,
    records: Vec<Stamp>,
}

fn evidence(ws: &Workspace) -> Result<Evidence, String> {
    let mount = workspace_mount(ws)?;
    let entries = names(ws)?;
    let count = RECORDS.iter().take_while(|n| entries.contains(**n)).count();
    if count == 0
        || RECORDS[count..].iter().any(|n| entries.contains(*n))
        || !entries.contains(ACTIVE)
    {
        return Err("missing intent, record gap or missing original fixture".into());
    }
    let has_backup = entries.contains(BACKUP);
    let has_stage = entries.contains(STAGED);
    let status = match (count, has_backup, has_stage) {
        (1, false, false) => LaunchPreparationStatus::IntentOnly,
        (1, true, false) => LaunchPreparationStatus::BackupUnrecorded,
        (2, true, false) => LaunchPreparationStatus::BackupVerified,
        (2, true, true) => LaunchPreparationStatus::StageUnrecorded,
        (3, true, true) => LaunchPreparationStatus::StageVerified,
        (4, true, true) => LaunchPreparationStatus::Prepared,
        _ => return Err("recorded checkpoints and retained files disagree".into()),
    };
    let (original, proposed) = payloads()?;
    let active = exact(ws, ACTIVE, &original)?;
    let backup = if has_backup {
        Some(exact(ws, BACKUP, &original)?)
    } else {
        None
    };
    let staged = if has_stage {
        Some(exact(ws, STAGED, &proposed)?)
    } else {
        None
    };
    let mut records = Vec::new();
    for (i, name) in RECORDS.iter().take(count).enumerate() {
        let observed = ws.read(name)?;
        if observed.bytes.len() > RECORD_LIMIT {
            return Err("fixture record exceeds bound".into());
        }
        let parsed: Record =
            serde_json::from_slice(&observed.bytes).map_err(|_| "malformed fixture record")?;
        let expected = record(
            ws,
            i,
            &active,
            if i >= 1 { backup.as_ref() } else { None },
            if i >= 2 { staged.as_ref() } else { None },
        )?;
        if parsed != expected {
            return Err("fixture record and observed object identity/metadata disagree".into());
        }
        records.push(Stamp::from(&observed.metadata));
    }
    if entries != names(ws)? || mount != workspace_mount(ws)? {
        return Err("fixture directory entries or mount changed during observation".into());
    }
    Ok(Evidence {
        status,
        mount,
        count,
        active,
        backup,
        staged,
        records,
    })
}

fn report(ws: &Workspace, observed: Result<Evidence, String>) -> LaunchPreparationReport {
    let mut report = LaunchPreparationReport {
        schema_version: 1,
        workspace: ws.path.clone(),
        status: LaunchPreparationStatus::Conflict,
        recorded_checkpoints: 0,
        original_verified: false,
        backup_verified: false,
        staged_verified: false,
        detail: String::new(),
        write_authorized: false,
        notes: vec![
            "Generated fixture only; no live Steam account, configuration, cache path or process is used.".into(),
            "Exclusive/shared flock coordinates cooperating CacheShift observers only; it does not exclude Steam or hostile same-user changes.".into(),
            "Files and checkpoint records are created without replacement, synchronized and retained; parent directory reservation is synchronized. No switch, rollback, automatic resume or cleanup.".into(),
            "Exact synthetic byte and metadata observations are not proof of power-loss durability, authenticity or historical content outside this fixture.".into(),
        ],
    };
    match observed {
        Ok(e) => {
            report.status = e.status;
            report.recorded_checkpoints = e.count;
            report.original_verified = true;
            report.backup_verified = e.backup.is_some();
            report.staged_verified = e.staged.is_some();
            report.detail = if e.status == LaunchPreparationStatus::Prepared {
                "All four recorded checkpoints and retained payloads match; original remains active. No apply authorization.".into()
            } else {
                "Controlled or interrupted preparation boundary observed. Retain all data; no resume authorization.".into()
            };
        }
        Err(reason) => report.detail = reason,
    }
    report
}

fn reconcile(ws: &Workspace) -> LaunchPreparationReport {
    let observed = evidence(ws).and_then(|first| {
        let second = evidence(ws)?;
        if first != second {
            return Err("fixture evidence changed between observations".into());
        }
        Ok(second)
    });
    report(ws, observed)
}

fn prepare(ws: &Workspace, stop: LaunchPreparationStop) -> Result<LaunchPreparationReport, String> {
    lock(ws, true)?;
    let mount = workspace_mount(ws)?;
    sync_parent(ws)?;
    let (original, proposed) = payloads()?;
    let active = Stamp::from(&ws.create(ACTIVE, &original)?.metadata);
    publish(ws, 0, &active, None, None)?;
    if matches!(stop, LaunchPreparationStop::AfterIntent) {
        return Ok(reconcile(ws));
    }
    let backup = Stamp::from(&ws.create(BACKUP, &original)?.metadata);
    if matches!(stop, LaunchPreparationStop::AfterBackupBeforeRecord) {
        return Ok(reconcile(ws));
    }
    publish(ws, 1, &active, Some(&backup), None)?;
    if matches!(stop, LaunchPreparationStop::AfterBackup) {
        return Ok(reconcile(ws));
    }
    let staged = Stamp::from(&ws.create(STAGED, &proposed)?.metadata);
    if matches!(stop, LaunchPreparationStop::AfterStageBeforeRecord) {
        return Ok(reconcile(ws));
    }
    publish(ws, 2, &active, Some(&backup), Some(&staged))?;
    if matches!(stop, LaunchPreparationStop::AfterStage) {
        return Ok(reconcile(ws));
    }
    // Compare the original and both copies again before recording preparation.
    // Reconciliation never grants permission to exchange or restore files.
    let before = evidence(ws)?;
    if before.mount != mount
        || before.active != active
        || before.backup.as_ref() != Some(&backup)
        || before.staged.as_ref() != Some(&staged)
        || before.status != LaunchPreparationStatus::StageVerified
    {
        return Err("fixture preparation evidence changed before final checkpoint".into());
    }
    publish(ws, 3, &active, Some(&backup), Some(&staged))?;
    Ok(reconcile(ws))
}

/// Generate a new private synthetic transaction workspace; never accept game data.
pub fn run_launch_preparation_fixture(
    parent: &Path,
    stop: LaunchPreparationStop,
) -> Result<LaunchPreparationReport, String> {
    let ws = Workspace::new_with_prefix(parent, PREFIX)?;
    prepare(&ws, stop).map_err(|e| format!("{e}; workspace retained: {}", ws.path.display()))
}

/// Reobserve only a retained generated preparation fixture; no recovery writes.
pub fn inspect_launch_preparation(path: &Path) -> Result<LaunchPreparationReport, String> {
    let ws = open_retained(path)?;
    lock(&ws, false)?;
    Ok(reconcile(&ws))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn workspace(parent: &Path) -> Workspace {
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
        let path = parent.join("fixture");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let parent_meta = fs::symlink_metadata(parent).unwrap();
        let uid = parent_meta.uid();
        let directory = File::open(&path).unwrap();
        Workspace {
            path,
            parent: parent.to_owned(),
            parent_meta,
            directory,
            uid,
        }
    }

    #[test]
    fn observes_all_six_preparation_boundaries_and_never_switches() {
        use LaunchPreparationStatus::*;
        for (stop, expected, count) in [
            (LaunchPreparationStop::AfterIntent, IntentOnly, 1),
            (
                LaunchPreparationStop::AfterBackupBeforeRecord,
                BackupUnrecorded,
                1,
            ),
            (LaunchPreparationStop::AfterBackup, BackupVerified, 2),
            (
                LaunchPreparationStop::AfterStageBeforeRecord,
                StageUnrecorded,
                2,
            ),
            (LaunchPreparationStop::AfterStage, StageVerified, 3),
            (LaunchPreparationStop::Prepared, Prepared, 4),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let ws = workspace(tmp.path());
            let result = prepare(&ws, stop).unwrap();
            assert_eq!(result.status, expected, "{}", result.detail);
            assert_eq!(result.recorded_checkpoints, count);
            assert!(result.original_verified && !result.write_authorized);
            assert_eq!(reconcile(&ws).status, expected);
            assert_eq!(ws.read(ACTIVE).unwrap().bytes, payloads().unwrap().0);
        }
    }

    #[test]
    fn rejects_corrupt_payload_and_recreated_identical_original() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        assert_eq!(
            prepare(&ws, LaunchPreparationStop::Prepared)
                .unwrap()
                .status,
            LaunchPreparationStatus::Prepared
        );
        fs::write(ws.path.join(STAGED), b"corrupt").unwrap();
        assert_eq!(reconcile(&ws).status, LaunchPreparationStatus::Conflict);
        assert_eq!(fs::read(ws.path.join(STAGED)).unwrap(), b"corrupt");

        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        prepare(&ws, LaunchPreparationStop::Prepared).unwrap();
        fs::rename(ws.path.join(ACTIVE), ws.path.join("retired")).unwrap();
        let original = payloads().unwrap().0;
        ws.create(ACTIVE, &original).unwrap();
        fs::remove_file(ws.path.join("retired")).unwrap();
        assert_eq!(reconcile(&ws).status, LaunchPreparationStatus::Conflict);
        assert_eq!(fs::read(ws.path.join(ACTIVE)).unwrap(), original);
    }

    #[test]
    fn refuses_gaps_tampered_record_and_unexpected_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        prepare(&ws, LaunchPreparationStop::Prepared).unwrap();
        let path = ws.path.join(RECORDS[1]);
        let saved = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(reconcile(&ws).status, LaunchPreparationStatus::Conflict);
        ws.create(RECORDS[1], &saved).unwrap();
        fs::write(ws.path.join(RECORDS[3]), b"{}").unwrap();
        assert_eq!(reconcile(&ws).status, LaunchPreparationStatus::Conflict);
        fs::write(ws.path.join("unexpected"), b"untouched").unwrap();
        assert_eq!(reconcile(&ws).status, LaunchPreparationStatus::Conflict);
        assert_eq!(fs::read(ws.path.join("unexpected")).unwrap(), b"untouched");
    }

    #[test]
    fn cooperative_lock_refuses_second_exclusive_and_shared_observer() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        lock(&ws, true).unwrap();
        let another = File::open(&ws.path).unwrap();
        assert!(flock(&another, FlockOperation::NonBlockingLockExclusive).is_err());
        assert!(flock(&another, FlockOperation::NonBlockingLockShared).is_err());
    }
}
