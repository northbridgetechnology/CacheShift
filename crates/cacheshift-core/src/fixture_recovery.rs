//! Observe retained switch/rollback fixtures, never execute a recovery action.
use super::{check_workspace, direct_generated_child, private_dir, ParentAnchor};
use crate::{
    fixture_copy::{
        compare_entries, snapshot, switching::verify_link, CopySummary, Entry, Identity,
        RollbackStage, Snapshot, SwitchStage,
    },
    fixture_journal::{self, FixtureIntent, JournalStage, WorkspaceEvidence},
    preflight, storage,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

type Manifest = BTreeMap<PathBuf, Entry>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStatus {
    Completed,
    Incomplete,
    Conflict,
}

#[derive(Debug, Serialize)]
pub struct RecoveryReport {
    pub schema_version: u32,
    pub fixture_only: bool,
    pub read_only: bool,
    pub recovery_authorized: bool,
    pub live_migration_enabled: bool,
    pub historical_content_authenticated: bool,
    pub transaction_id: String,
    pub journal_directory: PathBuf,
    pub recorded_stage: String,
    pub observed_state: String,
    pub status: RecoveryStatus,
    pub detail: String,
    pub observed_summary: Option<CopySummary>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SwitchIntent {
    copy_intent: FixtureIntent,
    source_prefix: PathBuf,
    backup_prefix: PathBuf,
    target_prefix: PathBuf,
    target_device: u64,
    target_inode: u64,
    source_manifest: Manifest,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SwitchRecord {
    schema_version: u32,
    fixture_only: bool,
    stage: SwitchStage,
    intent: SwitchIntent,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct NodeId {
    device: u64,
    inode: u64,
}
impl NodeId {
    fn matches(self, identity: &Identity) -> bool {
        self.device == identity.dev && self.inode == identity.ino
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RollbackIntent {
    transaction_id: String,
    source_workspace: WorkspaceEvidence,
    destination_workspace: WorkspaceEvidence,
    original_prefix: PathBuf,
    historical_backup: PathBuf,
    current_target: PathBuf,
    staging_prefix: PathBuf,
    retired_link: PathBuf,
    historical_backup_identity: NodeId,
    target_identity: NodeId,
    original_link_identity: NodeId,
    historical_manifest: Manifest,
    current_manifest: Manifest,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RollbackRecord {
    schema_version: u32,
    fixture_only: bool,
    stage: RollbackStage,
    intent: RollbackIntent,
    staging_identity: Option<NodeId>,
}

type Stamp = BTreeMap<PathBuf, Identity>;

// Accept only fixed record names in private canonical directories. Compare
// inode/change-time evidence before and after the bounded reads.
fn stamp(dir: &Path, uid: u32, names: &[&str]) -> Result<Stamp, String> {
    let mut out = BTreeMap::from([(PathBuf::new(), Identity::from(&private_dir(dir, uid)?))]);
    for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let item = item.map_err(|e| e.to_string())?;
        let name = item.file_name();
        if !names.iter().any(|expected| name == *expected) {
            return Err("Unexpected journal entry; retain all workspaces".into());
        }
        let meta = fs::symlink_metadata(item.path()).map_err(|e| e.to_string())?;
        if !meta.is_file()
            || meta.uid() != uid
            || meta.nlink() != 1
            || meta.mode() & 0o7777 != 0o600
            || meta.len() > 64 * 1024
        {
            return Err("Unsafe journal record".into());
        }
        out.insert(PathBuf::from(name), Identity::from(&meta));
    }
    Ok(out)
}

fn sequence<T: DeserializeOwned>(
    dir: &Path,
    uid: u32,
    names: &[&str],
    validate: impl Fn(usize, &T, Option<&T>) -> bool,
) -> Result<(T, Stamp), String> {
    let before = stamp(dir, uid, names)?;
    let mut last = None;
    let mut gap = false;
    for (index, name) in names.iter().enumerate() {
        match fixture_journal::read_record::<T>(&dir.join(name), uid)? {
            Some(record) => {
                if gap || !validate(index, &record, last.as_ref()) {
                    return Err("Invalid, inconsistent or out-of-order recovery journal".into());
                }
                last = Some(record);
            }
            None => gap = true,
        }
    }
    if before != stamp(dir, uid, names)? {
        return Err("Journal changed while reading".into());
    }
    Ok((last.ok_or("No recovery intent record observed")?, before))
}

fn read_switch(dir: &Path, uid: u32) -> Result<(SwitchRecord, Stamp), String> {
    let names = SwitchStage::ALL.map(SwitchStage::filename);
    sequence(dir, uid, &names, |i, r: &SwitchRecord, prior| {
        r.schema_version == 1
            && r.fixture_only
            && r.stage == SwitchStage::ALL[i]
            && prior.is_none_or(|p| p.intent == r.intent)
    })
}

fn read_rollback(dir: &Path, uid: u32) -> Result<(RollbackRecord, Stamp), String> {
    let names = RollbackStage::ALL.map(RollbackStage::filename);
    sequence(dir, uid, &names, |i, r: &RollbackRecord, prior| {
        r.schema_version == 1
            && r.fixture_only
            && r.stage == RollbackStage::ALL[i]
            && (i == 0) == r.staging_identity.is_none()
            && prior.is_none_or(|p| {
                p.intent == r.intent
                    && (p.staging_identity.is_none() || p.staging_identity == r.staging_identity)
            })
    })
}

#[derive(PartialEq, Eq)]
enum Node {
    Missing,
    Directory(Snapshot),
    Link(Identity),
}

fn observe_node(path: &Path, target: &Path, uid: u32) -> Result<Node, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Node::Missing),
        Err(e) => return Err(e.to_string()),
    };
    if meta.is_dir() {
        return snapshot(path, uid).map(Node::Directory);
    }
    if meta.file_type().is_symlink() {
        let target_meta = fs::symlink_metadata(target).map_err(|e| e.to_string())?;
        verify_link(path, target, &target_meta, uid)?;
        return Ok(Node::Link(Identity::from(&meta)));
    }
    Err(format!("Unexpected namespace entry: {}", path.display()))
}

fn require_dir<'a>(
    node: &'a Node,
    manifest: &Manifest,
    id: Option<NodeId>,
    device: u64,
) -> Result<&'a Snapshot, String> {
    let Node::Directory(tree) = node else {
        return Err("Expected ordinary fixture directory missing".into());
    };
    let root = tree
        .identities
        .get(Path::new(""))
        .ok_or("Missing root identity")?;
    if root.dev != device || id.is_some_and(|id| !id.matches(root)) || &tree.entries != manifest {
        return Err("Directory identity or recorded manifest differs".into());
    }
    Ok(tree)
}

fn require_link(node: &Node, id: NodeId) -> Result<(), String> {
    if !matches!(node, Node::Link(actual) if id.matches(actual)) {
        return Err("Recorded link identity differs".into());
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Namespace {
    original: Node,
    backup: Node,
    target: Node,
    staging: Node,
    retired: Node,
}

struct Paths {
    original: PathBuf,
    backup: PathBuf,
    target: PathBuf,
    staging: PathBuf,
    retired: PathBuf,
}
impl Paths {
    fn new(intent: &FixtureIntent) -> Self {
        let src = &intent.source_workspace.path;
        Self {
            original: src.join("prefix"),
            backup: src.join("prefix.backup"),
            target: intent.destination_workspace.path.join("prefix"),
            staging: src.join("prefix.rollback-staging"),
            retired: src.join("prefix.retired-link"),
        }
    }
    fn observe(&self, uid: u32) -> Result<Namespace, String> {
        // Target must be an ordinary directory, never an external/redirected link.
        let target = snapshot(&self.target, uid)?;
        Ok(Namespace {
            original: observe_node(&self.original, &self.target, uid)?,
            backup: observe_node(&self.backup, &self.target, uid)?,
            target: Node::Directory(target),
            staging: observe_node(&self.staging, &self.target, uid)?,
            retired: observe_node(&self.retired, &self.target, uid)?,
        })
    }
}

fn original_id(intent: &FixtureIntent) -> NodeId {
    NodeId {
        device: intent.source_prefix_device,
        inode: intent.source_prefix_inode,
    }
}
fn target_id(intent: &SwitchIntent) -> NodeId {
    NodeId {
        device: intent.target_device,
        inode: intent.target_inode,
    }
}

type Observation = (&'static str, bool, CopySummary);

fn observe_switch(record: &SwitchRecord, ns: &Namespace) -> Result<Observation, String> {
    use SwitchStage::*;
    let i = &record.intent;
    let src = i.copy_intent.source_workspace.filesystem_device;
    let dst = i.copy_intent.destination_workspace.filesystem_device;
    let target = require_dir(&ns.target, &i.source_manifest, Some(target_id(i)), dst)?;
    if ns.staging != Node::Missing || ns.retired != Node::Missing {
        return Err("Rollback namespace evidence present; inspect rollback journal".into());
    }
    let original = match (&ns.original, &ns.backup) {
        (Node::Directory(_), Node::Missing) if record.stage == SwitchIntentRecorded => (
            "OriginalIntact",
            require_dir(
                &ns.original,
                &i.source_manifest,
                Some(original_id(&i.copy_intent)),
                src,
            )?,
        ),
        (Node::Missing, Node::Directory(_))
            if matches!(
                record.stage,
                SwitchIntentRecorded | BackupRenamed | LinkIntentRecorded
            ) =>
        {
            (
                "BackupOnly",
                require_dir(
                    &ns.backup,
                    &i.source_manifest,
                    Some(original_id(&i.copy_intent)),
                    src,
                )?,
            )
        }
        (Node::Link(_), Node::Directory(_))
            if matches!(
                record.stage,
                LinkIntentRecorded | LinkInstalled | SwitchVerified
            ) =>
        {
            (
                "LinkInstalled",
                require_dir(
                    &ns.backup,
                    &i.source_manifest,
                    Some(original_id(&i.copy_intent)),
                    src,
                )?,
            )
        }
        _ => return Err("Namespace conflicts with recorded switch stage".into()),
    };
    Ok((
        original.0,
        record.stage == SwitchVerified,
        compare_entries(original.1, target)?,
    ))
}

fn observe_rollback(
    record: &RollbackRecord,
    ns: &Namespace,
    switch: &SwitchRecord,
) -> Result<Observation, String> {
    use RollbackStage::*;
    let i = &record.intent;
    let src = i.source_workspace.filesystem_device;
    let dst = i.destination_workspace.filesystem_device;
    let backup = require_dir(
        &ns.backup,
        &i.historical_manifest,
        Some(i.historical_backup_identity),
        src,
    )?;
    if backup.entries != switch.intent.source_manifest {
        return Err("Historical backup differs from switch manifest".into());
    }
    let target = require_dir(
        &ns.target,
        &i.current_manifest,
        Some(i.target_identity),
        dst,
    )?;
    let state = match (&ns.original, &ns.staging, &ns.retired) {
        (Node::Link(_), Node::Missing, Node::Missing) if record.stage == RollbackIntentRecorded => {
            require_link(&ns.original, i.original_link_identity)?;
            "LinkActive"
        }
        (Node::Link(_), Node::Directory(_), Node::Missing)
            if matches!(
                record.stage,
                RollbackIntentRecorded | ReturnCopyVerified | RetireLinkIntentRecorded
            ) =>
        {
            require_link(&ns.original, i.original_link_identity)?;
            require_dir(
                &ns.staging,
                &i.current_manifest,
                record.staging_identity,
                src,
            )?;
            if record.staging_identity.is_none() {
                "LinkActiveMatchingReturnUnrecorded"
            } else {
                "LinkActive"
            }
        }
        (Node::Missing, Node::Directory(_), Node::Link(_))
            if matches!(
                record.stage,
                RetireLinkIntentRecorded | LinkRetired | RestoreIntentRecorded
            ) =>
        {
            require_link(&ns.retired, i.original_link_identity)?;
            require_dir(
                &ns.staging,
                &i.current_manifest,
                record.staging_identity,
                src,
            )?;
            "LinkRetired"
        }
        (Node::Directory(_), Node::Missing, Node::Link(_))
            if matches!(
                record.stage,
                RestoreIntentRecorded | PrefixRestored | RollbackVerified
            ) =>
        {
            require_link(&ns.retired, i.original_link_identity)?;
            require_dir(
                &ns.original,
                &i.current_manifest,
                record.staging_identity,
                src,
            )?;
            "PrefixRestored"
        }
        _ => return Err("Namespace conflicts with recorded rollback stage".into()),
    };
    Ok((
        state,
        record.stage == RollbackVerified,
        compare_entries(target, target)?,
    ))
}

const COPY_NAMES: &[&str] = &[
    "01-intent.json",
    "02-copy-started.json",
    "03-copy-verified.json",
];

fn reconcile(
    journal: &Path,
    source_parent: &Path,
    destination_parent: &Path,
    uid: u32,
    distinct: bool,
) -> Result<RecoveryReport, String> {
    let source = ParentAnchor::observe(source_parent, uid, distinct.then_some(true))?;
    let destination = ParentAnchor::observe(destination_parent, uid, distinct.then_some(false))?;
    if source_parent.starts_with(destination_parent)
        || destination_parent.starts_with(source_parent)
        || (distinct
            && (source.meta.dev() == destination.meta.dev()
                || source.mount.device == destination.mount.device))
    {
        return Err("Select separate original fixture parents".into());
    }
    let workspace = journal.parent().ok_or("Journal workspace missing")?;
    let name = journal
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Journal name missing")?;
    if !matches!(name, "switch-journal" | "rollback-journal")
        || !direct_generated_child(workspace, destination_parent, "cacheshift-copy-dst.")
        || journal != workspace.join(name)
    {
        return Err(
            "Expected retained switch-journal or rollback-journal in selected fixture parent"
                .into(),
        );
    }
    private_dir(workspace, uid)?;
    let mounts = storage::read()?;
    source.check(&mounts)?;
    destination.check(&mounts)?;
    if storage::for_path(&mounts, workspace) != Some(&destination.mount)
        || mounts.iter().any(|m| m.target.starts_with(workspace))
    {
        return Err("Unexpected destination workspace mount".into());
    }
    let copy_dir = workspace.join("journal");
    let switch_dir = workspace.join("switch-journal");
    let rollback_dir = workspace.join("rollback-journal");
    let copy_stamp = stamp(&copy_dir, uid, COPY_NAMES)?;
    let copy = fixture_journal::inspect(&copy_dir, uid)?;
    let (switch, switch_stamp) = read_switch(&switch_dir, uid)?;
    let rollback = if name == "rollback-journal" {
        Some(read_rollback(&rollback_dir, uid)?)
    } else {
        None
    };
    let mut report = RecoveryReport {
        schema_version: 1,
        fixture_only: true,
        read_only: true,
        recovery_authorized: false,
        live_migration_enabled: false,
        historical_content_authenticated: false,
        transaction_id: copy.intent.transaction_id.clone(),
        journal_directory: journal.to_owned(),
        recorded_stage: rollback.as_ref().map_or_else(
            || format!("{:?}", switch.stage),
            |(r, _)| format!("{:?}", r.stage),
        ),
        observed_state: "Unverified".into(),
        status: RecoveryStatus::Conflict,
        detail: String::new(),
        observed_summary: None,
    };
    let guard = || -> Result<(), String> {
        let mounts = storage::read()?;
        source.check(&mounts)?;
        destination.check(&mounts)?;
        check_workspace(
            &copy.intent.source_workspace,
            &source,
            "cacheshift-copy-src.",
            &mounts,
            uid,
        )?;
        check_workspace(
            &copy.intent.destination_workspace,
            &destination,
            "cacheshift-copy-dst.",
            &mounts,
            uid,
        )?;
        if stamp(&copy_dir, uid, COPY_NAMES)? != copy_stamp
            || stamp(
                &switch_dir,
                uid,
                &SwitchStage::ALL.map(SwitchStage::filename),
            )? != switch_stamp
        {
            return Err("Copy or switch journal changed".into());
        }
        if let Some((_, saved)) = &rollback {
            if stamp(
                &rollback_dir,
                uid,
                &RollbackStage::ALL.map(RollbackStage::filename),
            )? != *saved
            {
                return Err("Rollback journal changed".into());
            }
        } else if !crate::fixture_copy::absent(&rollback_dir) {
            return Err("Rollback journal exists; inspect it instead".into());
        }
        Ok(())
    };
    let result = (|| -> Result<Observation, String> {
        guard()?;
        let paths = Paths::new(&copy.intent);
        let s = &switch.intent;
        if copy.last_recorded_stage != JournalStage::CopyVerified
            || s.copy_intent != copy.intent
            || s.source_prefix != paths.original
            || s.backup_prefix != paths.backup
            || s.target_prefix != paths.target
        {
            return Err("Switch record does not match copy intent or derived paths".into());
        }
        if let Some((r, _)) = &rollback {
            let i = &r.intent;
            if switch.stage != SwitchStage::SwitchVerified
                || i.transaction_id != copy.intent.transaction_id
                || i.source_workspace != copy.intent.source_workspace
                || i.destination_workspace != copy.intent.destination_workspace
                || i.original_prefix != paths.original
                || i.historical_backup != paths.backup
                || i.current_target != paths.target
                || i.staging_prefix != paths.staging
                || i.retired_link != paths.retired
                || i.historical_backup_identity != original_id(&copy.intent)
                || i.target_identity != target_id(s)
                || i.historical_manifest != s.source_manifest
                || i.original_link_identity.device != copy.intent.source_workspace.filesystem_device
            {
                return Err(
                    "Rollback intent does not match completed switch or derived paths".into(),
                );
            }
        }
        let ns = paths.observe(uid)?;
        guard()?;
        let history = if matches!(ns.backup, Node::Directory(_)) {
            &ns.backup
        } else {
            &ns.original
        };
        let historical = require_dir(
            history,
            &s.source_manifest,
            Some(original_id(&copy.intent)),
            copy.intent.source_workspace.filesystem_device,
        )?;
        if copy.recorded_summary.as_ref() != Some(&compare_entries(historical, historical)?) {
            return Err("Historical manifest summary differs from copy journal".into());
        }
        let observed = match &rollback {
            Some((r, _)) => observe_rollback(r, &ns, &switch)?,
            None => observe_switch(&switch, &ns)?,
        };
        guard()?;
        if paths.observe(uid)? != ns {
            return Err("Fixture namespace or content changed during inspection".into());
        }
        guard()?;
        Ok(observed)
    })();
    match result {
        Ok((state, completed, summary)) => {
            report.observed_state = state.into();
            report.status = if completed {
                RecoveryStatus::Completed
            } else {
                RecoveryStatus::Incomplete
            };
            report.detail = if completed {
                "Recorded completion matches currently observed namespace, identities and manifests."
            } else {
                "Observed a plausible interrupted boundary; completion is not recorded. Retain every copy and link."
            }.into();
            report.observed_summary = Some(summary);
        }
        Err(reason) => report.detail = reason,
    }
    Ok(report)
}

/// Inspect generated fixture journals only. No repairs, writes or process signals.
pub fn reconcile_recovery_fixture(
    journal: &Path,
    source_parent: &Path,
    destination_parent: &Path,
) -> Result<RecoveryReport, String> {
    reconcile(
        journal,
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
        create_source_fixture, reserve_workspace,
        switching::{rollback::rollback_copy, switch_copy},
        FixtureContext, RollbackStop, SwitchStop,
    };

    struct Fixture {
        _root: tempfile::TempDir,
        source_parent: PathBuf,
        destination_parent: PathBuf,
        context: FixtureContext,
        uid: u32,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let source_parent = root.path().join("src");
            let destination_parent = root.path().join("dst");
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
            Self {
                _root: root,
                source_parent,
                destination_parent,
                context,
                uid,
            }
        }
        fn switch(&self, stop: SwitchStop) {
            switch_copy(&self.context, &|| Ok(()), self.uid, stop).unwrap();
        }
        fn rollback(&self, stop: RollbackStop) {
            rollback_copy(&self.context, &|| Ok(()), self.uid, stop).unwrap();
        }
        fn journal(&self, name: &str) -> PathBuf {
            self.context.destination_workspace.join(name)
        }
        fn inspect(&self, name: &str) -> Result<RecoveryReport, String> {
            reconcile(
                &self.journal(name),
                &self.source_parent,
                &self.destination_parent,
                self.uid,
                false,
            )
        }
        fn namespace(&self) -> Namespace {
            let copy = fixture_journal::inspect(&self.journal("journal"), self.uid).unwrap();
            Paths::new(&copy.intent).observe(self.uid).unwrap()
        }
    }

    #[test]
    fn reads_all_switch_boundaries_without_mutations() {
        for (stop, expected, state) in [
            (SwitchStop::None, RecoveryStatus::Completed, "LinkInstalled"),
            (
                SwitchStop::AfterIntent,
                RecoveryStatus::Incomplete,
                "OriginalIntact",
            ),
            (
                SwitchStop::AfterRename,
                RecoveryStatus::Incomplete,
                "BackupOnly",
            ),
            (
                SwitchStop::AfterLink,
                RecoveryStatus::Incomplete,
                "LinkInstalled",
            ),
        ] {
            let f = Fixture::new();
            f.switch(stop);
            let before = f.namespace();
            let journals = stamp(
                &f.journal("switch-journal"),
                f.uid,
                &SwitchStage::ALL.map(SwitchStage::filename),
            )
            .unwrap();
            let report = f.inspect("switch-journal").unwrap();
            assert_eq!(report.status, expected, "{}", report.detail);
            assert_eq!(report.observed_state, state);
            assert!(!report.recovery_authorized && report.read_only);
            assert!(before == f.namespace());
            assert!(
                journals
                    == stamp(
                        &f.journal("switch-journal"),
                        f.uid,
                        &SwitchStage::ALL.map(SwitchStage::filename)
                    )
                    .unwrap()
            );
        }
    }

    #[test]
    fn reads_all_rollback_boundaries_without_mutations() {
        for (stop, expected, state) in [
            (
                RollbackStop::None,
                RecoveryStatus::Completed,
                "PrefixRestored",
            ),
            (
                RollbackStop::AfterIntent,
                RecoveryStatus::Incomplete,
                "LinkActive",
            ),
            (
                RollbackStop::AfterReturnCopy,
                RecoveryStatus::Incomplete,
                "LinkActive",
            ),
            (
                RollbackStop::AfterLinkRetired,
                RecoveryStatus::Incomplete,
                "LinkRetired",
            ),
            (
                RollbackStop::AfterRestore,
                RecoveryStatus::Incomplete,
                "PrefixRestored",
            ),
        ] {
            let f = Fixture::new();
            f.rollback(stop);
            let before = f.namespace();
            let journals = stamp(
                &f.journal("rollback-journal"),
                f.uid,
                &RollbackStage::ALL.map(RollbackStage::filename),
            )
            .unwrap();
            let report = f.inspect("rollback-journal").unwrap();
            assert_eq!(report.status, expected, "{}", report.detail);
            assert_eq!(report.observed_state, state);
            assert!(!report.recovery_authorized && !report.historical_content_authenticated);
            assert!(before == f.namespace());
            assert!(
                journals
                    == stamp(
                        &f.journal("rollback-journal"),
                        f.uid,
                        &RollbackStage::ALL.map(RollbackStage::filename)
                    )
                    .unwrap()
            );
            assert_eq!(
                f.inspect("switch-journal").unwrap().status,
                RecoveryStatus::Conflict
            );
        }
    }

    #[test]
    fn changed_target_or_restored_content_is_conflict() {
        let f = Fixture::new();
        f.switch(SwitchStop::None);
        fs::write(f.context.target().join("pfx/drive_c/empty.txt"), b"changed").unwrap();
        assert_eq!(
            f.inspect("switch-journal").unwrap().status,
            RecoveryStatus::Conflict
        );
        let f = Fixture::new();
        f.rollback(RollbackStop::None);
        fs::write(f.context.source().join("pfx/drive_c/empty.txt"), b"changed").unwrap();
        assert_eq!(
            f.inspect("rollback-journal").unwrap().status,
            RecoveryStatus::Conflict
        );
    }

    #[test]
    fn rejects_gaps_inconsistent_records_and_wrong_parent() {
        let f = Fixture::new();
        f.rollback(RollbackStop::None);
        let dir = f.journal("rollback-journal");
        let record = dir.join("03-retire-link-intent.json");
        let bytes = fs::read(&record).unwrap();
        fs::remove_file(&record).unwrap();
        assert!(f.inspect("rollback-journal").is_err());
        use std::os::unix::fs::PermissionsExt;
        fs::write(&record, bytes).unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        value["intent"]["original_prefix"] = serde_json::json!("/unrelated");
        fs::write(&record, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(f.inspect("rollback-journal").is_err());
        assert!(reconcile(&dir, &f.source_parent, &f.source_parent, f.uid, false).is_err());
    }

    #[test]
    fn refuses_impossible_observed_stage_and_replaced_retired_link() {
        let f = Fixture::new();
        f.switch(SwitchStop::AfterRename);
        // A link may not appear before a link-intent record.
        std::os::unix::fs::symlink(f.context.target(), f.context.source()).unwrap();
        assert_eq!(
            f.inspect("switch-journal").unwrap().status,
            RecoveryStatus::Conflict
        );
        let f = Fixture::new();
        f.rollback(RollbackStop::None);
        let retired = f.context.source_workspace.join("prefix.retired-link");
        fs::rename(&retired, f.context.source_workspace.join("old-link")).unwrap();
        std::os::unix::fs::symlink(f.context.target(), &retired).unwrap();
        assert_eq!(
            f.inspect("rollback-journal").unwrap().status,
            RecoveryStatus::Conflict
        );
    }
}
