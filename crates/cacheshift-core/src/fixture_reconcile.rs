//! Read-only reconciliation of generated fixture records and observed paths.
//! There is no recovery executor and no original content digest in v1 intent.
#[path = "fixture_recovery.rs"]
mod recovery;
use super::{compare_entries, ordinary_dir, same_dir, snapshot, CopySummary, Snapshot};
use crate::{
    fixture_journal::{self, JournalReport, JournalStage, WorkspaceEvidence},
    preflight, storage, Mount,
};
pub use recovery::{reconcile_recovery_fixture, RecoveryReport, RecoveryStatus};
use serde::Serialize;
use std::{
    fs::{self, Metadata},
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationStatus {
    IntentOnlyNoCopy,
    CopyStartedNoCopy,
    MatchingCopyUnrecorded,
    MatchingCopyRecorded,
    Conflict,
}

#[derive(Debug, Serialize)]
pub struct ReconciliationReport {
    pub schema_version: u32,
    pub fixture_only: bool,
    pub read_only: bool,
    pub live_migration_enabled: bool,
    pub recovery_authorized: bool,
    pub historical_content_proven: bool,
    pub journal: JournalReport,
    pub status: ReconciliationStatus,
    pub detail: String,
    pub observed_summary: Option<CopySummary>,
}

struct ParentAnchor {
    path: PathBuf,
    meta: Metadata,
    mount: Mount,
}

impl ParentAnchor {
    fn observe(path: &Path, uid: u32, rotational: Option<bool>) -> Result<Self, String> {
        let meta = ordinary_dir(path)?;
        if !path.is_absolute()
            || path == Path::new("/")
            || meta.uid() != uid
            || meta.mode() & 0o500 != 0o500
            || path.components().any(|part| matches!(part, Component::Normal(name) if name == "steamapps" || name == "compatdata"))
            || path.ancestors().any(|p| p.join("steamapps").is_dir())
        {
            return Err(format!("Choose an owned readable fixture parent outside Steam libraries: {}", path.display()));
        }
        let mounts = storage::read()?;
        let mount = storage::for_path(&mounts, path).ok_or("Unknown fixture parent mount")?;
        if storage::stale_external_mount(path, Some(mount))
            || rotational.is_some_and(|tier| {
                mount.rotational != Some(tier)
                    || !matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs")
            })
        {
            return Err(format!(
                "Fixture parent mount or storage tier unverified: {}",
                path.display()
            ));
        }
        Ok(Self {
            path: path.to_owned(),
            meta,
            mount: mount.clone(),
        })
    }

    fn check(&self, mounts: &[Mount]) -> Result<(), String> {
        if !same_dir(&self.path, &self.meta)
            || storage::for_path(mounts, &self.path) != Some(&self.mount)
        {
            return Err(format!(
                "Fixture parent identity or mount changed: {}",
                self.path.display()
            ));
        }
        Ok(())
    }
}

fn direct_generated_child(path: &Path, parent: &Path, prefix: &str) -> bool {
    path.parent() == Some(parent)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(prefix))
            .is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
            })
        && path
            .components()
            .all(|part| !matches!(part, Component::CurDir | Component::ParentDir))
}

fn private_dir(path: &Path, uid: u32) -> Result<Metadata, String> {
    let meta = ordinary_dir(path)?;
    if meta.uid() != uid || meta.mode() & 0o7777 != 0o700 {
        return Err(format!(
            "Fixture directory is not private and user-owned: {}",
            path.display()
        ));
    }
    Ok(meta)
}

fn check_workspace(
    workspace: &WorkspaceEvidence,
    parent: &ParentAnchor,
    prefix: &str,
    mounts: &[Mount],
    uid: u32,
) -> Result<(), String> {
    if !direct_generated_child(&workspace.path, &parent.path, prefix) {
        return Err(
            "Recorded workspace is not a generated direct child of the explicitly selected parent"
                .into(),
        );
    }
    let meta = private_dir(&workspace.path, uid)?;
    let mount = storage::for_path(mounts, &workspace.path).ok_or("Workspace mount unknown")?;
    if mount != &parent.mount
        || meta.dev() != workspace.filesystem_device
        || meta.ino() != workspace.inode
        || mount.id != workspace.mount_id
        || mount.device != workspace.mount_device
        || mount.filesystem != workspace.filesystem
        || mounts.iter().any(|m| m.target.starts_with(&workspace.path))
    {
        return Err(format!(
            "Recorded workspace identity or mount differs, or nested mount observed: {}",
            workspace.path.display()
        ));
    }
    Ok(())
}

fn target_snapshot(path: &Path, uid: u32, workspace_dev: u64) -> Result<Option<Snapshot>, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot observe fixture copy: {e}")),
        Ok(meta) => {
            if !meta.is_dir() || meta.uid() != uid || meta.dev() != workspace_dev {
                return Err("Fixture copy is not an ordinary owned directory on the recorded workspace device".into());
            }
            snapshot(path, uid).map(Some)
        }
    }
}

fn observe(
    journal: &JournalReport,
    source: &ParentAnchor,
    destination: &ParentAnchor,
    uid: u32,
    journal_identity: &Metadata,
) -> Result<(ReconciliationStatus, String, Option<CopySummary>), String> {
    let intent = &journal.intent;
    let original = intent.source_workspace.path.join("prefix");
    let copied = intent.destination_workspace.path.join("prefix");
    let guard = || -> Result<(), String> {
        let mounts = storage::read()?;
        source.check(&mounts)?;
        destination.check(&mounts)?;
        check_workspace(
            &intent.source_workspace,
            source,
            "cacheshift-copy-src.",
            &mounts,
            uid,
        )?;
        check_workspace(
            &intent.destination_workspace,
            destination,
            "cacheshift-copy-dst.",
            &mounts,
            uid,
        )?;
        if !same_dir(&journal.journal_directory, journal_identity) {
            return Err("Journal directory identity changed".into());
        }
        private_dir(&journal.journal_directory, uid)?;
        let source_meta = ordinary_dir(&original)?;
        if source_meta.uid() != uid
            || source_meta.ino() != intent.source_prefix_inode
            || source_meta.dev() != intent.source_prefix_device
            || source_meta.dev() != intent.source_workspace.filesystem_device
        {
            return Err("Recorded source prefix identity differs".into());
        }
        Ok(())
    };
    guard()?;
    // An unexpected target after intent is a conflict, even if it looks valid.
    if journal.last_recorded_stage == JournalStage::IntentRecorded {
        match fs::symlink_metadata(&copied) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Err("Unexpected or uninspectable copy after intent-only record".into()),
        }
    }
    let before = snapshot(&original, uid)?;
    guard()?;
    let copy = target_snapshot(&copied, uid, intent.destination_workspace.filesystem_device)?;
    guard()?;
    if before != snapshot(&original, uid)?
        || copy != target_snapshot(&copied, uid, intent.destination_workspace.filesystem_device)?
    {
        return Err("Source or copy changed during read-only observation".into());
    }
    guard()?;
    if fixture_journal::inspect(&journal.journal_directory, uid)? != *journal {
        return Err("Journal records changed during observation".into());
    }
    guard()?;
    let (status, detail, summary) = match (journal.last_recorded_stage, copy) {
        (JournalStage::IntentRecorded, None) => (
            ReconciliationStatus::IntentOnlyNoCopy,
            "Intent recorded; original fixture observed, no destination prefix observed.",
            None,
        ),
        (JournalStage::CopyStarted, None) => (
            ReconciliationStatus::CopyStartedNoCopy,
            "Copy start recorded; original fixture observed, no destination prefix observed.",
            None,
        ),
        (JournalStage::CopyVerified, None) => {
            return Err("Verification recorded but destination prefix is missing".into())
        }
        (JournalStage::IntentRecorded, Some(_)) => {
            return Err("Destination appeared after intent-only record".into())
        }
        (stage, Some(copy)) => {
            let summary = compare_entries(&before, &copy)?;
            if stage == JournalStage::CopyVerified {
                if journal.recorded_summary.as_ref() != Some(&summary) {
                    return Err(
                        "Observed matching copy summary differs from recorded verification".into(),
                    );
                }
                (ReconciliationStatus::MatchingCopyRecorded, "Copy matches the currently observed source on verified fields and recorded summary; historical content is not proven.", Some(summary))
            } else {
                (ReconciliationStatus::MatchingCopyUnrecorded, "Copy matches the currently observed source on verified fields, but no verification outcome was recorded. Retain both.", Some(summary))
            }
        }
    };
    Ok((status, detail.to_owned(), summary))
}

fn reconcile(
    journal_path: &Path,
    source_parent: &Path,
    destination_parent: &Path,
    uid: u32,
    require_distinct_tiers: bool,
) -> Result<ReconciliationReport, String> {
    let source = ParentAnchor::observe(source_parent, uid, require_distinct_tiers.then_some(true))?;
    let destination = ParentAnchor::observe(
        destination_parent,
        uid,
        require_distinct_tiers.then_some(false),
    )?;
    if source.path.starts_with(&destination.path)
        || destination.path.starts_with(&source.path)
        || (require_distinct_tiers
            && (source.meta.dev() == destination.meta.dev()
                || source.mount.device == destination.mount.device))
    {
        return Err("Select separate non-overlapping original fixture parents".into());
    }
    let workspace = journal_path.parent().ok_or("Journal workspace missing")?;
    if journal_path.file_name().and_then(|n| n.to_str()) != Some("journal")
        || !direct_generated_child(workspace, destination_parent, "cacheshift-copy-dst.")
        || journal_path != workspace.join("journal")
    {
        return Err("Journal path is not inside a generated direct child of the selected destination parent".into());
    }
    private_dir(workspace, uid)?;
    let journal_identity = private_dir(journal_path, uid)?;
    let mounts = storage::read()?;
    source.check(&mounts)?;
    destination.check(&mounts)?;
    if storage::for_path(&mounts, workspace) != Some(&destination.mount)
        || mounts.iter().any(|m| m.target.starts_with(workspace))
    {
        return Err("Journal workspace has an unexpected mount boundary".into());
    }
    let journal = fixture_journal::inspect(journal_path, uid)?;
    let (status, detail, observed_summary) =
        match observe(&journal, &source, &destination, uid, &journal_identity) {
            Ok(result) => result,
            Err(reason) => (ReconciliationStatus::Conflict, reason, None),
        };
    Ok(ReconciliationReport {
        schema_version: 1,
        fixture_only: true,
        read_only: true,
        live_migration_enabled: false,
        recovery_authorized: false,
        historical_content_proven: false,
        journal,
        status,
        detail,
        observed_summary,
    })
}

/// Read the prior fixture journal and compare current source/copy snapshots.
/// Both original fixture parents must be provided explicitly; never act on paths
/// from journal records alone. No journal changes, recovery, or Steam writes.
pub fn reconcile_fixture_journal(
    journal_path: &Path,
    source_parent: &Path,
    destination_parent: &Path,
) -> Result<ReconciliationReport, String> {
    reconcile(
        journal_path,
        source_parent,
        destination_parent,
        preflight::current_uid()?,
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_copy::{
        create_source_fixture, journaled_copy, reserve_workspace, FixtureContext,
    };
    use crate::fixture_journal::FixtureStop;
    use std::os::unix::fs::symlink;

    struct TestFixture {
        _root: tempfile::TempDir,
        source_parent: PathBuf,
        destination_parent: PathBuf,
        context: FixtureContext,
        uid: u32,
        journal: PathBuf,
    }

    impl TestFixture {
        fn new(stop: FixtureStop) -> Self {
            let root = tempfile::tempdir().unwrap();
            let source_parent = root.path().join("source-parent");
            let destination_parent = root.path().join("destination-parent");
            fs::create_dir(&source_parent).unwrap();
            fs::create_dir(&destination_parent).unwrap();
            let source_workspace =
                reserve_workspace(&source_parent, "cacheshift-copy-src.").unwrap();
            let destination_workspace =
                reserve_workspace(&destination_parent, "cacheshift-copy-dst.").unwrap();
            let mounts = storage::read().unwrap();
            let mount = storage::for_path(&mounts, root.path()).unwrap().clone();
            let context = FixtureContext {
                source_workspace,
                destination_workspace,
                source_mount: mount.clone(),
                destination_mount: mount,
            };
            create_source_fixture(&context.source()).unwrap();
            let uid = fs::metadata(&context.source_workspace).unwrap().uid();
            let report = journaled_copy(&context, &|| Ok(()), uid, stop).unwrap();
            Self {
                _root: root,
                source_parent,
                destination_parent,
                context,
                uid,
                journal: report.journal_directory,
            }
        }

        fn inspect(&self) -> ReconciliationReport {
            reconcile(
                &self.journal,
                &self.source_parent,
                &self.destination_parent,
                self.uid,
                false,
            )
            .unwrap()
        }
    }

    #[test]
    fn reconciles_three_original_journal_scenarios_without_mutation() {
        for (stop, expected) in [
            (
                FixtureStop::None,
                ReconciliationStatus::MatchingCopyRecorded,
            ),
            (
                FixtureStop::AfterIntent,
                ReconciliationStatus::IntentOnlyNoCopy,
            ),
            (
                FixtureStop::AfterCopy,
                ReconciliationStatus::MatchingCopyUnrecorded,
            ),
        ] {
            let fixture = TestFixture::new(stop);
            let source = snapshot(&fixture.context.source(), fixture.uid).unwrap();
            let destination = target_snapshot(
                &fixture.context.target(),
                fixture.uid,
                fs::metadata(&fixture.context.destination_workspace)
                    .unwrap()
                    .dev(),
            )
            .unwrap();
            let journal = fixture_journal::inspect(&fixture.journal, fixture.uid).unwrap();
            let report = fixture.inspect();
            assert_eq!(report.status, expected);
            assert!(!report.recovery_authorized);
            assert!(!report.historical_content_proven);
            assert_eq!(
                snapshot(&fixture.context.source(), fixture.uid).unwrap(),
                source
            );
            assert_eq!(
                target_snapshot(
                    &fixture.context.target(),
                    fixture.uid,
                    fs::metadata(&fixture.context.destination_workspace)
                        .unwrap()
                        .dev()
                )
                .unwrap(),
                destination
            );
            assert_eq!(
                fixture_journal::inspect(&fixture.journal, fixture.uid).unwrap(),
                journal
            );
        }
    }

    #[test]
    fn missing_copy_is_distinguished_from_recorded_verification_conflict() {
        let started = TestFixture::new(FixtureStop::AfterCopy);
        fs::remove_dir_all(started.context.target()).unwrap();
        assert_eq!(
            started.inspect().status,
            ReconciliationStatus::CopyStartedNoCopy
        );
        let complete = TestFixture::new(FixtureStop::None);
        fs::remove_dir_all(complete.context.target()).unwrap();
        assert_eq!(complete.inspect().status, ReconciliationStatus::Conflict);
    }

    #[test]
    fn refuses_unexpected_copy_mismatched_content_or_symlink() {
        let intent_only = TestFixture::new(FixtureStop::AfterIntent);
        fs::create_dir(intent_only.context.target()).unwrap();
        assert_eq!(intent_only.inspect().status, ReconciliationStatus::Conflict);
        let started = TestFixture::new(FixtureStop::AfterCopy);
        fs::write(
            started.context.target().join("pfx/drive_c/empty.txt"),
            b"changed",
        )
        .unwrap();
        assert_eq!(started.inspect().status, ReconciliationStatus::Conflict);
        fs::rename(
            started.context.target(),
            started.context.destination_workspace.join("retained-copy"),
        )
        .unwrap();
        symlink(started.context.source(), started.context.target()).unwrap();
        assert_eq!(started.inspect().status, ReconciliationStatus::Conflict);
        assert!(fs::symlink_metadata(started.context.target())
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn refuses_replaced_source_and_wrong_parent_and_mount_evidence() {
        let fixture = TestFixture::new(FixtureStop::AfterCopy);
        let unrelated = fixture._root.path().join("unrelated");
        fs::create_dir(&unrelated).unwrap();
        let report = reconcile(
            &fixture.journal,
            &unrelated,
            &fixture.destination_parent,
            fixture.uid,
            false,
        )
        .unwrap();
        assert_eq!(report.status, ReconciliationStatus::Conflict);
        assert!(reconcile(
            &fixture.journal,
            &fixture.source_parent,
            &unrelated,
            fixture.uid,
            false
        )
        .is_err());
        let journal = fixture_journal::inspect(&fixture.journal, fixture.uid).unwrap();
        let anchor = ParentAnchor::observe(&fixture.source_parent, fixture.uid, None).unwrap();
        let mounts = storage::read().unwrap();
        let mut evidence = journal.intent.source_workspace;
        evidence.mount_id = evidence.mount_id.wrapping_add(1);
        assert!(check_workspace(
            &evidence,
            &anchor,
            "cacheshift-copy-src.",
            &mounts,
            fixture.uid
        )
        .is_err());
        fs::rename(
            fixture.context.source(),
            fixture.context.source_workspace.join("retained-source"),
        )
        .unwrap();
        create_source_fixture(&fixture.context.source()).unwrap();
        assert_eq!(fixture.inspect().status, ReconciliationStatus::Conflict);
    }

    #[test]
    fn refuses_expanded_fixture_before_hashing_large_data() {
        let fixture = TestFixture::new(FixtureStop::AfterCopy);
        let file = fs::File::create(fixture.context.target().join("large")).unwrap();
        file.set_len(5 * 1024 * 1024).unwrap();
        let report = fixture.inspect();
        assert_eq!(report.status, ReconciliationStatus::Conflict);
        assert!(report.detail.contains("4 MiB"));
    }
}
