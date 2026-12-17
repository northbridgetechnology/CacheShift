//! Fresh synthetic round trip: restore the current copy, not a stale backup.
//! No existing prefix, switch journal, or arbitrary recovery input is accepted.
use super::{
    check_open_workspace, open_workspace, private_metadata, switch_copy, verify_backup,
    verify_link, SwitchStage, SwitchStop, BACKUP, PREFIX,
};
use crate::{
    fixture_copy::{
        absent, compare_entries, copy_verified, ordinary_dir, snapshot, sync_fixture_tree,
        with_fixture_workspaces, CopySummary, Entry, FixtureContext, Identity, Payload, Snapshot,
    },
    fixture_journal::{self, WorkspaceEvidence},
};
use rustix::fs::{openat, renameat_with, Mode, OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, Metadata},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const STAGING: &str = "prefix.rollback-staging";
const RETIRED_LINK: &str = "prefix.retired-link";
const SAVE_DIR: &str = "pfx/drive_c/users/steamuser/Saved Games";
const SAVE: &str = "pfx/drive_c/users/steamuser/Saved Games/demo save.txt";
const SAVE_ALIAS: &str = "pfx/drive_c/users/steamuser/Saved Games/hard-link.txt";
const NEW_SAVE: &str = "pfx/drive_c/users/steamuser/Saved Games/new-session-save.txt";
const NEW_SAVE_NAME: &str = "new-session-save.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackStop {
    None,
    AfterIntent,
    AfterReturnCopy,
    AfterLinkRetired,
    AfterRestore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackStage {
    RollbackIntentRecorded,
    ReturnCopyVerified,
    RetireLinkIntentRecorded,
    LinkRetired,
    RestoreIntentRecorded,
    PrefixRestored,
    RollbackVerified,
}

impl RollbackStage {
    pub(in crate::fixture_copy) const ALL: [Self; 7] = [
        Self::RollbackIntentRecorded,
        Self::ReturnCopyVerified,
        Self::RetireLinkIntentRecorded,
        Self::LinkRetired,
        Self::RestoreIntentRecorded,
        Self::PrefixRestored,
        Self::RollbackVerified,
    ];
    pub(in crate::fixture_copy) fn filename(self) -> &'static str {
        match self {
            Self::RollbackIntentRecorded => "01-rollback-intent.json",
            Self::ReturnCopyVerified => "02-return-copy-verified.json",
            Self::RetireLinkIntentRecorded => "03-retire-link-intent.json",
            Self::LinkRetired => "04-link-retired.json",
            Self::RestoreIntentRecorded => "05-restore-intent.json",
            Self::PrefixRestored => "06-prefix-restored.json",
            Self::RollbackVerified => "07-rollback-verified.json",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackObservation {
    LinkActive,
    LinkRetired,
    PrefixRestored,
}

#[derive(Debug, Serialize)]
pub struct RollbackFixtureReport {
    pub schema_version: u32,
    pub fixture_only: bool,
    pub live_migration_enabled: bool,
    pub recovery_authorized: bool,
    pub transaction_id: String,
    pub rollback_journal_directory: PathBuf,
    pub source_prefix: PathBuf,
    pub backup_prefix: PathBuf,
    pub target_prefix: PathBuf,
    pub staging_prefix: PathBuf,
    pub retired_link: PathBuf,
    pub last_recorded_stage: RollbackStage,
    pub observed_state: RollbackObservation,
    pub historical_backup_preserved: bool,
    pub nvme_copy_preserved: bool,
    pub current_data_verified_in_return_copy: bool,
    pub restored_prefix_verified: bool,
    pub original_save_sha256: String,
    pub newer_save_sha256: String,
    pub new_file_sha256: String,
    pub restored_save_sha256: Option<String>,
    pub summary: CopySummary,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct NodeIdentity {
    device: u64,
    inode: u64,
}
impl NodeIdentity {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
        }
    }
    fn matches(self, meta: &Metadata) -> bool {
        self.device == meta.dev() && self.inode == meta.ino()
    }
}

#[derive(Serialize)]
struct RollbackIntent<'a> {
    transaction_id: &'a str,
    source_workspace: WorkspaceEvidence,
    destination_workspace: WorkspaceEvidence,
    original_prefix: &'a Path,
    historical_backup: &'a Path,
    current_target: &'a Path,
    staging_prefix: &'a Path,
    retired_link: &'a Path,
    historical_backup_identity: NodeIdentity,
    target_identity: NodeIdentity,
    original_link_identity: NodeIdentity,
    historical_manifest: &'a BTreeMap<PathBuf, Entry>,
    current_manifest: &'a BTreeMap<PathBuf, Entry>,
}

#[derive(Serialize)]
struct RollbackRecord<'a> {
    schema_version: u32,
    fixture_only: bool,
    stage: RollbackStage,
    intent: &'a RollbackIntent<'a>,
    staging_identity: Option<NodeIdentity>,
}

struct RollbackJournal {
    dir: PathBuf,
    identity: NodeIdentity,
    uid: u32,
    next: usize,
}

impl RollbackJournal {
    fn create(dir: &Path, uid: u32) -> Result<Self, String> {
        let parent = dir.parent().ok_or("Rollback journal parent missing")?;
        private_metadata(parent, uid)?;
        DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("Rollback journal creation failed: {e}"))?;
        let identity = NodeIdentity::from(&private_metadata(dir, uid)?);
        fixture_journal::sync_path(parent)?;
        Ok(Self {
            dir: dir.to_owned(),
            identity,
            uid,
            next: 0,
        })
    }
    fn append(
        &mut self,
        stage: RollbackStage,
        intent: &RollbackIntent<'_>,
        staging_identity: Option<NodeIdentity>,
    ) -> Result<(), String> {
        if RollbackStage::ALL.get(self.next) != Some(&stage)
            || (stage == RollbackStage::RollbackIntentRecorded) != staging_identity.is_none()
        {
            return Err("Rollback journal transition refused".into());
        }
        if !self
            .identity
            .matches(&private_metadata(&self.dir, self.uid)?)
        {
            return Err("Rollback journal directory identity changed".into());
        }
        fixture_journal::publish_record(
            &self.dir,
            stage.filename(),
            &RollbackRecord {
                schema_version: 1,
                fixture_only: true,
                stage,
                intent,
                staging_identity,
            },
        )?;
        self.next += 1;
        Ok(())
    }
    fn last(&self) -> RollbackStage {
        RollbackStage::ALL[self.next - 1]
    }
}

fn regular_hash<'a>(snapshot: &'a Snapshot, path: &str) -> Result<&'a str, String> {
    match snapshot
        .entries
        .get(Path::new(path))
        .map(|entry| &entry.payload)
    {
        Some(Payload::Regular { sha256, .. }) => Ok(sha256),
        _ => Err(format!("Expected regular fixture save missing: {path}")),
    }
}

// Open each fixed directory component relative to the already opened destination
// workspace. Refuse symlinks/identity substitutions before any simulated save write.
fn open_save_directory(workspace: &File, before: &Snapshot) -> Result<File, String> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut current =
        File::from(openat(workspace, PREFIX, flags, Mode::empty()).map_err(|e| e.to_string())?);
    let mut relative = PathBuf::new();
    let check = |file: &File, relative: &Path| -> Result<(), String> {
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_dir() || before.identities.get(relative) != Some(&Identity::from(&meta)) {
            return Err(format!(
                "Simulated save directory identity differs at {}",
                relative.display()
            ));
        }
        Ok(())
    };
    check(&current, &relative)?;
    for part in Path::new(SAVE_DIR).components() {
        relative.push(part.as_os_str());
        current = File::from(
            openat(&current, part.as_os_str(), flags, Mode::empty()).map_err(|e| e.to_string())?,
        );
        check(&current, &relative)?;
    }
    Ok(current)
}

fn simulate_newer_saves(
    workspace: &File,
    before: &Snapshot,
    guard: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    guard()?;
    let directory = open_save_directory(workspace, before)?;
    let fd = openat(
        &directory,
        "demo save.txt",
        OFlags::WRONLY | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| format!("Open generated save for simulated update: {e}"))?;
    let mut save = File::from(fd);
    let meta = save.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file()
        || meta.nlink() != 2
        || before.identities.get(Path::new(SAVE)) != Some(&Identity::from(&meta))
    {
        return Err("Simulated save identity differs from the generated copy".into());
    }
    guard()?;
    save.write_all(b"Newer synthetic save progress after switch\n")
        .and_then(|_| save.sync_all())
        .map_err(|e| e.to_string())?;
    guard()?;
    // The new save uses exclusive creation; never overwrite an existing file.
    let fd = openat(
        &directory,
        NEW_SAVE_NAME,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|e| format!("Create new generated save: {e}"))?;
    let mut new_save = File::from(fd);
    new_save
        .write_all(b"New synthetic game session save\n")
        .and_then(|_| new_save.sync_all())
        .map_err(|e| e.to_string())?;
    directory.sync_all().map_err(|e| e.to_string())?;
    guard()
}

fn non_replacing_move(workspace: &File, from: &str, to: &str) -> Result<(), String> {
    renameat_with(workspace, from, workspace, to, RenameFlags::NOREPLACE)
        .map_err(|e| format!("Non-replacing rollback rename {from} -> {to} failed: {e}"))?;
    workspace
        .sync_all()
        .map_err(|e| format!("Rollback namespace sync failed: {e}"))
}

fn verify_expected_link(
    path: &Path,
    target: &Path,
    target_meta: &Metadata,
    original_link: NodeIdentity,
    uid: u32,
) -> Result<(), String> {
    verify_link(path, target, target_meta, uid)?;
    if !original_link.matches(&fs::symlink_metadata(path).map_err(|e| e.to_string())?) {
        return Err("Link inode differs from the original fixture link".into());
    }
    Ok(())
}

pub(in crate::fixture_copy) fn rollback_copy(
    context: &FixtureContext,
    guard: &dyn Fn() -> Result<(), String>,
    uid: u32,
    stop: RollbackStop,
) -> Result<RollbackFixtureReport, String> {
    let source = context.source();
    let target = context.target();
    let backup = context.source_workspace.join(BACKUP);
    let staging = context.source_workspace.join(STAGING);
    let retired = context.source_workspace.join(RETIRED_LINK);
    let journal_dir = context.destination_workspace.join("rollback-journal");
    guard()?;
    let historical = snapshot(&source, uid)?;
    let switched = switch_copy(context, guard, uid, SwitchStop::None)?;
    if switched.last_recorded_stage != SwitchStage::SwitchVerified {
        return Err("Switch verification outcome missing".into());
    }
    guard()?;
    let source_fd = open_workspace(&context.source_workspace, uid)?;
    let destination_fd = open_workspace(&context.destination_workspace, uid)?;
    let workspace_guard = || -> Result<(), String> {
        guard()?;
        check_open_workspace(&source_fd, &context.source_workspace, uid)?;
        check_open_workspace(&destination_fd, &context.destination_workspace, uid)
    };
    workspace_guard()?;
    let target_meta = ordinary_dir(&target)?;
    let original_link =
        NodeIdentity::from(&fs::symlink_metadata(&source).map_err(|e| e.to_string())?);
    let historical_backup = snapshot(&backup, uid)?;
    verify_backup(&backup, &historical, uid)?;
    let before_update = snapshot(&target, uid)?;
    compare_entries(&historical, &before_update)?;
    let active_link_guard = || -> Result<(), String> {
        workspace_guard()?;
        verify_expected_link(&source, &target, &target_meta, original_link, uid)
    };
    active_link_guard()?;
    if !absent(&staging)
        || !absent(&retired)
        || !absent(&journal_dir)
        || before_update.entries.contains_key(Path::new(NEW_SAVE))
    {
        return Err("Rollback fixture names already occupied".into());
    }
    simulate_newer_saves(&destination_fd, &before_update, &active_link_guard)?;
    let current = sync_fixture_tree(&target, uid, &active_link_guard)?;
    let original_save = regular_hash(&historical, SAVE)?;
    let updated_save = regular_hash(&current, SAVE)?;
    let new_save = regular_hash(&current, NEW_SAVE)?;
    if updated_save == original_save
        || updated_save != regular_hash(&current, SAVE_ALIAS)?
        || current.identities.get(Path::new(SAVE)) != current.identities.get(Path::new(SAVE_ALIAS))
    {
        return Err(
            "Simulated update did not preserve the expected hard-linked save change".into(),
        );
    }
    let summary = compare_entries(&current, &current)?;
    let check = || -> Result<(), String> {
        workspace_guard()?;
        if snapshot(&target, uid)? != current || snapshot(&backup, uid)? != historical_backup {
            return Err("Current NVMe copy or historical backup changed during rollback".into());
        }
        workspace_guard()
    };
    let before_retirement = || -> Result<(), String> {
        check()?;
        verify_expected_link(&source, &target, &target_meta, original_link, uid)?;
        if !absent(&retired) {
            return Err("Retired-link path unexpectedly occupied".into());
        }
        Ok(())
    };
    before_retirement()?;
    let intent = RollbackIntent {
        transaction_id: &switched.transaction_id,
        source_workspace: WorkspaceEvidence::observe(
            &context.source_workspace,
            &context.source_mount,
        )?,
        destination_workspace: WorkspaceEvidence::observe(
            &context.destination_workspace,
            &context.destination_mount,
        )?,
        original_prefix: &source,
        historical_backup: &backup,
        current_target: &target,
        staging_prefix: &staging,
        retired_link: &retired,
        historical_backup_identity: NodeIdentity::from(&ordinary_dir(&backup)?),
        target_identity: NodeIdentity::from(&target_meta),
        original_link_identity: original_link,
        historical_manifest: &historical.entries,
        current_manifest: &current.entries,
    };
    let mut journal = RollbackJournal::create(&journal_dir, uid)?;
    before_retirement()?;
    journal.append(RollbackStage::RollbackIntentRecorded, &intent, None)?;
    let report = |journal: &RollbackJournal, observed: RollbackObservation, returned: bool| {
        RollbackFixtureReport {
            schema_version: 1,
            fixture_only: true,
            live_migration_enabled: false,
            recovery_authorized: false,
            transaction_id: switched.transaction_id.clone(),
            rollback_journal_directory: journal_dir.clone(),
            source_prefix: source.clone(),
            backup_prefix: backup.clone(),
            target_prefix: target.clone(),
            staging_prefix: staging.clone(),
            retired_link: retired.clone(),
            last_recorded_stage: journal.last(),
            observed_state: observed,
            historical_backup_preserved: true,
            nvme_copy_preserved: true,
            current_data_verified_in_return_copy: returned,
            restored_prefix_verified: observed == RollbackObservation::PrefixRestored,
            original_save_sha256: original_save.to_owned(),
            newer_save_sha256: updated_save.to_owned(),
            new_file_sha256: new_save.to_owned(),
            restored_save_sha256: (observed == RollbackObservation::PrefixRestored)
                .then(|| updated_save.to_owned()),
            summary: summary.clone(),
        }
    };
    before_retirement()?;
    if stop == RollbackStop::AfterIntent {
        return Ok(report(&journal, RollbackObservation::LinkActive, false));
    }
    // The historical backup is never used as the return-copy source.
    let returned = copy_verified(&target, &staging, uid, before_retirement)?;
    let staged = sync_fixture_tree(&staging, uid, &before_retirement)?;
    if compare_entries(&current, &staged)? != summary || returned != summary {
        return Err("Return copy differs from current NVMe data".into());
    }
    let stage_identity = Some(NodeIdentity::from(&ordinary_dir(&staging)?));
    before_retirement()?;
    journal.append(RollbackStage::ReturnCopyVerified, &intent, stage_identity)?;
    before_retirement()?;
    if snapshot(&staging, uid)? != staged {
        return Err("Verified return copy changed before link retirement".into());
    }
    if stop == RollbackStop::AfterReturnCopy {
        return Ok(report(&journal, RollbackObservation::LinkActive, true));
    }
    journal.append(
        RollbackStage::RetireLinkIntentRecorded,
        &intent,
        stage_identity,
    )?;
    before_retirement()?;
    if snapshot(&staging, uid)? != staged {
        return Err("Verified return copy changed after retire intent".into());
    }
    // Rename the exact expected source link to a unique retained sibling; do
    // not unlink it or replace any name.
    non_replacing_move(&source_fd, PREFIX, RETIRED_LINK)?;
    let after_retirement = || -> Result<(), String> {
        check()?;
        verify_expected_link(&retired, &target, &target_meta, original_link, uid)?;
        if !absent(&source) || snapshot(&staging, uid)? != staged {
            return Err(
                "Original path occupied or return copy changed after link retirement".into(),
            );
        }
        Ok(())
    };
    after_retirement()?;
    if stop == RollbackStop::AfterLinkRetired {
        return Ok(report(&journal, RollbackObservation::LinkRetired, true));
    }
    journal.append(RollbackStage::LinkRetired, &intent, stage_identity)?;
    after_retirement()?;
    journal.append(
        RollbackStage::RestoreIntentRecorded,
        &intent,
        stage_identity,
    )?;
    after_retirement()?;
    non_replacing_move(&source_fd, STAGING, PREFIX)?;
    let restored = || -> Result<(), String> {
        check()?;
        verify_expected_link(&retired, &target, &target_meta, original_link, uid)?;
        if !absent(&staging) {
            return Err("Return staging path unexpectedly occupied after restoration".into());
        }
        verify_backup(&source, &staged, uid)?;
        compare_entries(&current, &snapshot(&source, uid)?)?;
        check()
    };
    restored()?;
    if stop == RollbackStop::AfterRestore {
        return Ok(report(&journal, RollbackObservation::PrefixRestored, true));
    }
    journal.append(RollbackStage::PrefixRestored, &intent, stage_identity)?;
    restored()?;
    journal.append(RollbackStage::RollbackVerified, &intent, stage_identity)?;
    Ok(report(&journal, RollbackObservation::PrefixRestored, true))
}

/// Exercise complete switch/update/return only with new generated fixtures.
/// No recovery action on any existing journal or Steam game is permitted.
pub fn run_rollback_fixture(
    source_parent: &Path,
    destination_parent: &Path,
    stop: RollbackStop,
) -> Result<RollbackFixtureReport, String> {
    with_fixture_workspaces(source_parent, destination_parent, |context, guard, uid| {
        rollback_copy(context, guard, uid, stop)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixture_copy::{create_source_fixture, reserve_workspace},
        storage,
    };

    fn setup(root: &Path) -> (FixtureContext, u32) {
        let source_parent = root.join("source-parent");
        let destination_parent = root.join("destination-parent");
        fs::create_dir(&source_parent).unwrap();
        fs::create_dir(&destination_parent).unwrap();
        let source_workspace = reserve_workspace(&source_parent, "cacheshift-copy-src.").unwrap();
        let destination_workspace =
            reserve_workspace(&destination_parent, "cacheshift-copy-dst.").unwrap();
        let mounts = storage::read().unwrap();
        let mount = storage::for_path(&mounts, root).unwrap().clone();
        let context = FixtureContext {
            source_workspace,
            destination_workspace,
            source_mount: mount.clone(),
            destination_mount: mount,
        };
        create_source_fixture(&context.source()).unwrap();
        let uid = fs::metadata(&context.source_workspace).unwrap().uid();
        (context, uid)
    }

    #[test]
    fn rollback_all_boundaries_preserve_historical_and_newer_data() {
        for (stop, stage, state, count) in [
            (
                RollbackStop::AfterIntent,
                RollbackStage::RollbackIntentRecorded,
                RollbackObservation::LinkActive,
                1,
            ),
            (
                RollbackStop::AfterReturnCopy,
                RollbackStage::ReturnCopyVerified,
                RollbackObservation::LinkActive,
                2,
            ),
            (
                RollbackStop::AfterLinkRetired,
                RollbackStage::RetireLinkIntentRecorded,
                RollbackObservation::LinkRetired,
                3,
            ),
            (
                RollbackStop::AfterRestore,
                RollbackStage::RestoreIntentRecorded,
                RollbackObservation::PrefixRestored,
                5,
            ),
            (
                RollbackStop::None,
                RollbackStage::RollbackVerified,
                RollbackObservation::PrefixRestored,
                7,
            ),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let (context, uid) = setup(temp.path());
            let historical = snapshot(&context.source(), uid).unwrap();
            let original_save = fs::read(context.source().join(SAVE)).unwrap();
            let report = rollback_copy(&context, &|| Ok(()), uid, stop).unwrap();
            assert_eq!(report.last_recorded_stage, stage);
            assert_eq!(report.observed_state, state);
            assert!(!report.recovery_authorized);
            assert!(!report.live_migration_enabled);
            assert!(report.historical_backup_preserved);
            verify_backup(&report.backup_prefix, &historical, uid).unwrap();
            assert_eq!(
                fs::read(report.backup_prefix.join(SAVE)).unwrap(),
                original_save
            );
            assert!(absent(&report.backup_prefix.join(NEW_SAVE)));
            let current = snapshot(&report.target_prefix, uid).unwrap();
            assert_ne!(
                regular_hash(&current, SAVE).unwrap(),
                regular_hash(&historical, SAVE).unwrap()
            );
            assert_eq!(
                regular_hash(&current, SAVE).unwrap(),
                report.newer_save_sha256
            );
            assert_eq!(
                regular_hash(&current, NEW_SAVE).unwrap(),
                report.new_file_sha256
            );
            assert_eq!(
                fs::read_dir(&report.rollback_journal_directory)
                    .unwrap()
                    .count(),
                count
            );
            if state == RollbackObservation::PrefixRestored {
                assert!(ordinary_dir(&report.source_prefix).is_ok());
                assert!(absent(&report.staging_prefix));
                compare_entries(&current, &snapshot(&report.source_prefix, uid).unwrap()).unwrap();
                assert_eq!(
                    fs::read_link(&report.retired_link).unwrap(),
                    report.target_prefix
                );
                assert_eq!(
                    report.restored_save_sha256.as_ref(),
                    Some(&report.newer_save_sha256)
                );
            } else if stop == RollbackStop::AfterIntent {
                assert!(absent(&report.staging_prefix));
                assert!(report.source_prefix.is_symlink());
            } else {
                compare_entries(&current, &snapshot(&report.staging_prefix, uid).unwrap()).unwrap();
                if state == RollbackObservation::LinkRetired {
                    assert!(absent(&report.source_prefix));
                    assert_eq!(
                        fs::read_link(&report.retired_link).unwrap(),
                        report.target_prefix
                    );
                }
            }
        }
    }

    #[test]
    fn copy_change_after_return_verification_leaves_link_active_and_both_copies() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let historical = snapshot(&context.source(), uid).unwrap();
        let changed = std::cell::Cell::new(false);
        let guard = || {
            if context
                .destination_workspace
                .join("rollback-journal/02-return-copy-verified.json")
                .exists()
                && !changed.get()
            {
                fs::write(context.target().join(NEW_SAVE), b"more progress").unwrap();
                changed.set(true);
            }
            Ok(())
        };
        assert!(rollback_copy(&context, &guard, uid, RollbackStop::None).is_err());
        assert!(context.source().is_symlink());
        assert!(context.source_workspace.join(STAGING).is_dir());
        verify_backup(&context.source_workspace.join(BACKUP), &historical, uid).unwrap();
        assert!(absent(&context.source_workspace.join(RETIRED_LINK)));
    }

    #[test]
    fn failure_after_link_retirement_retains_every_copy_and_link() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let historical = snapshot(&context.source(), uid).unwrap();
        let retired = context.source_workspace.join(RETIRED_LINK);
        let guard = || {
            if retired.is_symlink() {
                Err("simulated post-retirement guard failure".into())
            } else {
                Ok(())
            }
        };
        assert!(rollback_copy(&context, &guard, uid, RollbackStop::None).is_err());
        assert!(absent(&context.source()));
        verify_backup(&context.source_workspace.join(BACKUP), &historical, uid).unwrap();
        assert_eq!(fs::read_link(retired).unwrap(), context.target());
        compare_entries(
            &snapshot(&context.target(), uid).unwrap(),
            &snapshot(&context.source_workspace.join(STAGING), uid).unwrap(),
        )
        .unwrap();
        assert!(absent(
            &context
                .destination_workspace
                .join("rollback-journal/04-link-retired.json")
        ));
    }

    #[test]
    fn rollback_namespace_moves_refuse_existing_names() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let report = switch_copy(&context, &|| Ok(()), uid, SwitchStop::None).unwrap();
        let fd = open_workspace(&context.source_workspace, uid).unwrap();
        let retired = context.source_workspace.join(RETIRED_LINK);
        fs::write(&retired, b"collision").unwrap();
        assert!(non_replacing_move(&fd, PREFIX, RETIRED_LINK).is_err());
        assert_eq!(fs::read(&retired).unwrap(), b"collision");
        assert!(context.source().is_symlink());
        let staging = context.source_workspace.join(STAGING);
        fs::create_dir(&staging).unwrap();
        assert!(non_replacing_move(&fd, STAGING, PREFIX).is_err());
        assert!(staging.is_dir());
        assert!(report.target_prefix.is_dir());
    }
}
