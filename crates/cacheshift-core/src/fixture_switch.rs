//! M3.4b: only freshly generated disposable workspaces may be switched.
#[path = "fixture_rollback.rs"]
pub(super) mod rollback;
use super::{
    absent, compare_entries, journaled_copy, ordinary_dir, snapshot, with_fixture_workspaces,
    CopySummary, Entry, FixtureContext, Snapshot,
};
use crate::fixture_journal::{self, FixtureIntent, FixtureStop, JournalStage};
pub use rollback::{
    run_rollback_fixture, RollbackFixtureReport, RollbackObservation, RollbackStage, RollbackStop,
};
use rustix::fs::{open, renameat_with, symlinkat, Mode, OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, Metadata},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const PREFIX: &str = "prefix";
const BACKUP: &str = "prefix.backup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchStop {
    None,
    AfterIntent,
    AfterRename,
    AfterLink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchStage {
    SwitchIntentRecorded,
    BackupRenamed,
    LinkIntentRecorded,
    LinkInstalled,
    SwitchVerified,
}

impl SwitchStage {
    pub(in crate::fixture_copy) const ALL: [Self; 5] = [
        Self::SwitchIntentRecorded,
        Self::BackupRenamed,
        Self::LinkIntentRecorded,
        Self::LinkInstalled,
        Self::SwitchVerified,
    ];
    pub(in crate::fixture_copy) fn filename(self) -> &'static str {
        match self {
            Self::SwitchIntentRecorded => "01-switch-intent.json",
            Self::BackupRenamed => "02-backup-renamed.json",
            Self::LinkIntentRecorded => "03-link-intent.json",
            Self::LinkInstalled => "04-link-installed.json",
            Self::SwitchVerified => "05-switch-verified.json",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchObservation {
    OriginalIntact,
    BackupOnly,
    LinkInstalled,
}

#[derive(Debug, Serialize)]
pub struct SwitchFixtureReport {
    pub schema_version: u32,
    pub fixture_only: bool,
    pub live_migration_enabled: bool,
    pub recovery_authorized: bool,
    pub transaction_id: String,
    pub copy_journal_directory: PathBuf,
    pub switch_journal_directory: PathBuf,
    pub source_prefix: PathBuf,
    pub backup_prefix: PathBuf,
    pub target_prefix: PathBuf,
    pub last_recorded_stage: SwitchStage,
    pub observed_state: SwitchObservation,
    pub backup_verified: bool,
    pub link_verified: bool,
    pub summary: CopySummary,
}

#[derive(Serialize)]
struct SwitchIntent<'a> {
    copy_intent: &'a FixtureIntent,
    source_prefix: &'a Path,
    backup_prefix: &'a Path,
    target_prefix: &'a Path,
    target_device: u64,
    target_inode: u64,
    // Historical observed copy fields, including regular-file SHA-256, plus
    // source and target root identities. Not authenticated against same-user edits.
    source_manifest: &'a BTreeMap<PathBuf, Entry>,
}

#[derive(Serialize)]
struct SwitchRecord<'a> {
    schema_version: u32,
    fixture_only: bool,
    stage: SwitchStage,
    intent: &'a SwitchIntent<'a>,
}

struct SwitchJournal {
    dir: PathBuf,
    identity: Metadata,
    uid: u32,
    next: usize,
}

fn private_metadata(path: &Path, uid: u32) -> Result<Metadata, String> {
    let meta = ordinary_dir(path)?;
    if meta.uid() != uid || meta.mode() & 0o7777 != 0o700 {
        return Err(format!(
            "Switch path is not a private owned directory: {}",
            path.display()
        ));
    }
    Ok(meta)
}

impl SwitchJournal {
    fn create(path: &Path, uid: u32) -> Result<Self, String> {
        let parent = path.parent().ok_or("Switch journal parent missing")?;
        private_metadata(parent, uid)?;
        DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|e| format!("Switch journal creation failed: {e}"))?;
        let identity = private_metadata(path, uid)?;
        fixture_journal::sync_path(parent)?;
        Ok(Self {
            dir: path.to_owned(),
            identity,
            uid,
            next: 0,
        })
    }
    fn append(&mut self, stage: SwitchStage, intent: &SwitchIntent<'_>) -> Result<(), String> {
        if SwitchStage::ALL.get(self.next) != Some(&stage) {
            return Err("Switch journal transition refused".into());
        }
        let meta = private_metadata(&self.dir, self.uid)?;
        if meta.dev() != self.identity.dev() || meta.ino() != self.identity.ino() {
            return Err("Switch journal directory identity changed".into());
        }
        fixture_journal::publish_record(
            &self.dir,
            stage.filename(),
            &SwitchRecord {
                schema_version: 1,
                fixture_only: true,
                stage,
                intent,
            },
        )?;
        self.next += 1;
        Ok(())
    }
    fn last(&self) -> SwitchStage {
        SwitchStage::ALL[self.next - 1]
    }
}

// Mutations are confined to fixed sibling names relative to the opened source
// workspace descriptor: no fallback to a replacing rename or unlink operation.
fn open_workspace(path: &Path, uid: u32) -> Result<File, String> {
    let expected = private_metadata(path, uid)?;
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| format!("Open source workspace: {e}"))?;
    let file = File::from(fd);
    let actual = file.metadata().map_err(|e| e.to_string())?;
    if actual.dev() != expected.dev() || actual.ino() != expected.ino() || actual.uid() != uid {
        return Err("Opened source workspace identity differs".into());
    }
    Ok(file)
}

fn check_open_workspace(file: &File, path: &Path, uid: u32) -> Result<(), String> {
    let actual = file.metadata().map_err(|e| e.to_string())?;
    let expected = private_metadata(path, uid)?;
    if actual.dev() != expected.dev() || actual.ino() != expected.ino() {
        return Err("Source workspace descriptor no longer matches the selected path".into());
    }
    Ok(())
}

fn rename_backup(workspace: &File) -> Result<(), String> {
    renameat_with(workspace, PREFIX, workspace, BACKUP, RenameFlags::NOREPLACE)
        .map_err(|e| format!("Non-replacing backup rename failed: {e}"))
}

fn install_link(workspace: &File, target: &Path) -> Result<(), String> {
    symlinkat(target, workspace, PREFIX)
        .map_err(|e| format!("Non-replacing link creation failed: {e}"))
}

fn verify_backup(backup: &Path, original: &Snapshot, uid: u32) -> Result<(), String> {
    let current = snapshot(backup, uid)?;
    compare_entries(original, &current)?;
    // A rename changes the root ctime. Require all inodes to retain identity,
    // and require unchanged ctime for every non-root entry.
    for (relative, expected) in &original.identities {
        let actual = current
            .identities
            .get(relative)
            .ok_or("Backup identity missing")?;
        if actual.dev != expected.dev
            || actual.ino != expected.ino
            || (!relative.as_os_str().is_empty() && actual != expected)
        {
            return Err(format!(
                "Backup inode identity differs at {}",
                relative.display()
            ));
        }
    }
    Ok(())
}

pub(super) fn verify_link(
    source: &Path,
    target: &Path,
    target_meta: &Metadata,
    uid: u32,
) -> Result<(), String> {
    let link = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if !link.file_type().is_symlink()
        || link.uid() != uid
        || link.nlink() != 1
        || fs::read_link(source).map_err(|e| e.to_string())? != target
        || fs::canonicalize(source).map_err(|e| e.to_string())? != target
    {
        return Err("Installed link does not match the exact expected target".into());
    }
    let resolved = fs::metadata(source).map_err(|e| e.to_string())?;
    if !resolved.is_dir()
        || resolved.dev() != target_meta.dev()
        || resolved.ino() != target_meta.ino()
    {
        return Err("Link resolves to a different target identity".into());
    }
    Ok(())
}

pub(in crate::fixture_copy) fn switch_copy(
    context: &FixtureContext,
    guard: &dyn Fn() -> Result<(), String>,
    uid: u32,
    stop: SwitchStop,
) -> Result<SwitchFixtureReport, String> {
    let copy_report = journaled_copy(context, guard, uid, FixtureStop::None)?;
    if copy_report.last_recorded_stage != JournalStage::CopyVerified {
        return Err("Copy verification outcome not recorded".into());
    }
    let source = context.source();
    let target = context.target();
    let backup = context.source_workspace.join(BACKUP);
    let journal_dir = context.destination_workspace.join("switch-journal");
    guard()?;
    let original = snapshot(&source, uid)?;
    let copied = snapshot(&target, uid)?;
    let summary = compare_entries(&original, &copied)?;
    if copy_report.recorded_summary.as_ref() != Some(&summary) {
        return Err("Switch precheck differs from verified copy summary".into());
    }
    let original_meta = ordinary_dir(&source)?;
    if original_meta.dev() != copy_report.intent.source_prefix_device
        || original_meta.ino() != copy_report.intent.source_prefix_inode
    {
        return Err("Source identity differs from recorded copy intent".into());
    }
    let target_meta = ordinary_dir(&target)?;
    let fd = open_workspace(&context.source_workspace, uid)?;
    let check = || -> Result<(), String> {
        guard()?;
        check_open_workspace(&fd, &context.source_workspace, uid)?;
        if snapshot(&target, uid)? != copied {
            return Err("Verified fixture target changed before or during switching".into());
        }
        guard()
    };
    check()?;
    if !absent(&backup) || snapshot(&source, uid)? != original {
        return Err("Backup path exists or original fixture changed".into());
    }
    let intent = SwitchIntent {
        copy_intent: &copy_report.intent,
        source_prefix: &source,
        backup_prefix: &backup,
        target_prefix: &target,
        target_device: target_meta.dev(),
        target_inode: target_meta.ino(),
        source_manifest: &original.entries,
    };
    let mut journal = SwitchJournal::create(&journal_dir, uid)?;
    check()?;
    journal.append(SwitchStage::SwitchIntentRecorded, &intent)?;
    let report = |journal: &SwitchJournal, state: SwitchObservation| SwitchFixtureReport {
        schema_version: 1,
        fixture_only: true,
        live_migration_enabled: false,
        recovery_authorized: false,
        transaction_id: copy_report.intent.transaction_id.clone(),
        copy_journal_directory: copy_report.journal_directory.clone(),
        switch_journal_directory: journal_dir.clone(),
        source_prefix: source.clone(),
        backup_prefix: backup.clone(),
        target_prefix: target.clone(),
        last_recorded_stage: journal.last(),
        observed_state: state,
        backup_verified: state != SwitchObservation::OriginalIntact,
        link_verified: state == SwitchObservation::LinkInstalled,
        summary: summary.clone(),
    };
    check()?;
    if !absent(&backup) || snapshot(&source, uid)? != original {
        return Err("Original or backup path changed after switch intent".into());
    }
    if stop == SwitchStop::AfterIntent {
        return Ok(report(&journal, SwitchObservation::OriginalIntact));
    }
    rename_backup(&fd)?;
    fd.sync_all()
        .map_err(|e| format!("Backup rename sync failed: {e}"))?;
    check()?;
    if !absent(&source) {
        return Err("Source path is occupied after backup rename".into());
    }
    verify_backup(&backup, &original, uid)?;
    check()?;
    if stop == SwitchStop::AfterRename {
        return Ok(report(&journal, SwitchObservation::BackupOnly));
    }
    journal.append(SwitchStage::BackupRenamed, &intent)?;
    check()?;
    journal.append(SwitchStage::LinkIntentRecorded, &intent)?;
    check()?;
    verify_backup(&backup, &original, uid)?;
    if !absent(&source) {
        return Err("Source path became occupied before link creation".into());
    }
    install_link(&fd, &target)?;
    fd.sync_all()
        .map_err(|e| format!("Link parent sync failed: {e}"))?;
    check()?;
    verify_link(&source, &target, &target_meta, uid)?;
    verify_backup(&backup, &original, uid)?;
    check()?;
    if stop == SwitchStop::AfterLink {
        return Ok(report(&journal, SwitchObservation::LinkInstalled));
    }
    journal.append(SwitchStage::LinkInstalled, &intent)?;
    check()?;
    verify_link(&source, &target, &target_meta, uid)?;
    verify_backup(&backup, &original, uid)?;
    check()?;
    journal.append(SwitchStage::SwitchVerified, &intent)?;
    Ok(report(&journal, SwitchObservation::LinkInstalled))
}

/// Generate a new synthetic copy and switch only within the new private
/// workspaces. No API exists to switch a caller-supplied prefix or old journal.
pub fn run_switch_fixture(
    source_parent: &Path,
    destination_parent: &Path,
    stop: SwitchStop,
) -> Result<SwitchFixtureReport, String> {
    with_fixture_workspaces(source_parent, destination_parent, |context, guard, uid| {
        switch_copy(context, guard, uid, stop)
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
    fn switch_records_all_fixture_boundaries_and_preserves_original_inode_and_data() {
        for (stop, stage, observed, record_count) in [
            (
                SwitchStop::AfterIntent,
                SwitchStage::SwitchIntentRecorded,
                SwitchObservation::OriginalIntact,
                1,
            ),
            (
                SwitchStop::AfterRename,
                SwitchStage::SwitchIntentRecorded,
                SwitchObservation::BackupOnly,
                1,
            ),
            (
                SwitchStop::AfterLink,
                SwitchStage::LinkIntentRecorded,
                SwitchObservation::LinkInstalled,
                3,
            ),
            (
                SwitchStop::None,
                SwitchStage::SwitchVerified,
                SwitchObservation::LinkInstalled,
                5,
            ),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let (context, uid) = setup(temp.path());
            let original = snapshot(&context.source(), uid).unwrap();
            let report = switch_copy(&context, &|| Ok(()), uid, stop).unwrap();
            assert_eq!(report.last_recorded_stage, stage);
            assert_eq!(report.observed_state, observed);
            assert!(!report.recovery_authorized);
            assert!(!report.live_migration_enabled);
            assert_eq!(
                fs::read_dir(&report.switch_journal_directory)
                    .unwrap()
                    .count(),
                record_count
            );
            let intent: serde_json::Value = serde_json::from_slice(
                &fs::read(
                    report
                        .switch_journal_directory
                        .join("01-switch-intent.json"),
                )
                .unwrap(),
            )
            .unwrap();
            assert!(
                intent["intent"]["source_manifest"]["pfx/drive_c/empty.txt"]["payload"]["Regular"]
                    ["sha256"]
                    .is_string()
            );
            compare_entries(&original, &snapshot(&context.target(), uid).unwrap()).unwrap();
            if observed == SwitchObservation::OriginalIntact {
                assert_eq!(snapshot(&context.source(), uid).unwrap(), original);
                assert!(absent(&report.backup_prefix));
            } else {
                verify_backup(&report.backup_prefix, &original, uid).unwrap();
                if observed == SwitchObservation::BackupOnly {
                    assert!(absent(&context.source()));
                } else {
                    assert_eq!(fs::read_link(context.source()).unwrap(), context.target());
                }
            }
        }
    }

    #[test]
    fn descriptor_mutations_never_replace_existing_names() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let fd = open_workspace(&context.source_workspace, uid).unwrap();
        let original = snapshot(&context.source(), uid).unwrap();
        let backup = context.source_workspace.join(BACKUP);
        fs::create_dir(&backup).unwrap();
        fs::write(backup.join("sentinel"), b"do not replace").unwrap();
        assert!(rename_backup(&fd).is_err());
        assert!(install_link(&fd, &context.target()).is_err());
        assert_eq!(snapshot(&context.source(), uid).unwrap(), original);
        assert_eq!(
            fs::read(backup.join("sentinel")).unwrap(),
            b"do not replace"
        );
    }

    #[test]
    fn guard_failure_after_rename_retains_backup_and_copy_without_link() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let original = snapshot(&context.source(), uid).unwrap();
        let backup = context.source_workspace.join(BACKUP);
        let guard = || {
            if backup.exists() {
                Err("simulated guard failure".into())
            } else {
                Ok(())
            }
        };
        assert!(switch_copy(&context, &guard, uid, SwitchStop::None).is_err());
        assert!(absent(&context.source()));
        verify_backup(&backup, &original, uid).unwrap();
        compare_entries(&original, &snapshot(&context.target(), uid).unwrap()).unwrap();
        let journal = context.destination_workspace.join("switch-journal");
        assert!(journal.join("01-switch-intent.json").exists());
        assert!(absent(&journal.join("02-backup-renamed.json")));
    }

    #[test]
    fn detects_target_mutation_after_intent_refuses_rename() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let original = snapshot(&context.source(), uid).unwrap();
        let edited = std::cell::Cell::new(false);
        let guard = || {
            if context
                .destination_workspace
                .join("switch-journal/01-switch-intent.json")
                .exists()
                && !edited.get()
            {
                fs::write(context.target().join("pfx/drive_c/empty.txt"), b"changed").unwrap();
                edited.set(true);
            }
            Ok(())
        };
        assert!(switch_copy(&context, &guard, uid, SwitchStop::None).is_err());
        assert_eq!(snapshot(&context.source(), uid).unwrap(), original);
        assert!(absent(&context.source_workspace.join(BACKUP)));
    }

    #[test]
    fn replaced_workspace_descriptor_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let (context, uid) = setup(temp.path());
        let fd = open_workspace(&context.source_workspace, uid).unwrap();
        let retained = context.source_workspace.with_extension("retained");
        fs::rename(&context.source_workspace, &retained).unwrap();
        DirBuilder::new()
            .mode(0o700)
            .create(&context.source_workspace)
            .unwrap();
        assert!(check_open_workspace(&fd, &context.source_workspace, uid).is_err());
        assert!(retained.join(PREFIX).is_dir());
    }
}
