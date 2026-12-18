//! Journaled application of a freshly staged synthetic configuration.
//! This write-capable entrypoint never accepts an existing Steam root or stage.
//! Inspection is read-only and requires explicitly selected fixture locations.
use super::*;
use crate::private_workspace::{private_directory, same_stamp, Observed};
use rustix::fs::{open, renameat_with, Mode, OFlags, RenameFlags};
use std::{
    fs::{File, Permissions},
    os::unix::fs::PermissionsExt,
};

const ROOT: &str = "cacheshift-commit-source.";
const STATE: &str = "cacheshift-commit-state.";
const CACHE: &str = "cacheshift-commit-cache.";
const JOURNAL: &str = "cacheshift-commit-journal.";
const APP: u32 = 999900001;
const ACCOUNT: u64 = 123;
const ACTIVE: &str = "localconfig.vdf";
const PENDING: &str = "cacheshift-apply.exchange.vdf";
const BEGIN: &str = "00-apply-intent.json";
const READY: &str = "01-replacement-verified.json";
const DONE: &str = "02-exchange-verified.json";
const SYNTHETIC: &str = r#""UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
    // Preserve other applications and every byte outside the selected field.
    "999900001" { "LaunchOptions" "%command%" "Unrelated" "Café" }
    "999900002" { "LaunchOptions" "SYNTHETIC_SECRET=fixture %command%" }
} } } } }"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitFixtureStop {
    Intent,
    ReplacementUnrecorded,
    ReplacementVerified,
    ExchangeUnrecorded,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitFixtureStatus {
    IntentOnly,
    ReplacementUnrecorded,
    ReplacementVerified,
    ExchangeUnrecorded,
    Completed,
    Conflict,
}

#[derive(Debug, Serialize)]
pub struct CommitFixtureReport {
    pub schema_version: u32,
    pub status: CommitFixtureStatus,
    pub source_root: PathBuf,
    pub stage: PathBuf,
    pub journal: PathBuf,
    pub retained_original_verified: bool,
    pub current_original_verified: bool,
    pub current_proposal_verified: bool,
    pub detail: String,
    pub live_apply_authorized: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyIntent {
    schema_version: u32,
    kind: String,
    source_identity: (u64, u64),
    stage_identity: (u64, u64),
    journal_identity: (u64, u64),
    config_identity: (u64, u64),
    source_mount: MountIdentity,
    journal_mount: MountIdentity,
    stage_intent_sha256: String,
    original: Stamp,
    original_sha256: String,
    proposed_sha256: String,
}
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    schema_version: u32,
    intent_sha256: String,
    pending: Stamp,
}
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    schema_version: u32,
    replacement_sha256: String,
    active: Stamp,
    retired: Stamp,
}

fn identity(ws: &Workspace) -> Result<(u64, u64), String> {
    ws.guard()?;
    let m = ws.directory.metadata().map_err(error)?;
    Ok((m.dev(), m.ino()))
}

fn existing_directory(path: &Path, uid: u32) -> Result<Workspace, String> {
    if planner::existing_ancestor(path)? != path {
        return Err("fixture directory is not canonical".into());
    }
    let parent = path.parent().ok_or("fixture parent missing")?;
    let result = Workspace {
        path: path.to_owned(),
        parent: parent.to_owned(),
        parent_meta: fs::symlink_metadata(parent).map_err(error)?,
        directory: File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(error)?,
        ),
        uid,
    };
    result.guard()?;
    Ok(result)
}

fn config_directory(root: &Workspace) -> Result<Workspace, String> {
    root.guard()?;
    let mut p = root.path.clone();
    for part in ["userdata", "123", "config"] {
        p.push(part);
        let m = fs::symlink_metadata(&p).map_err(error)?;
        if !private_directory(&m, root.uid)
            || m.dev() != root.directory.metadata().map_err(error)?.dev()
        {
            return Err("fixture account directory privacy or device changed".into());
        }
    }
    let config = existing_directory(&p, root.uid)?;
    if workspace_mount(&config)? != workspace_mount(root)? {
        return Err("fixture config mount differs from source root".into());
    }
    Ok(config)
}

fn make_dir(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let path = parent.join(name);
    fs::create_dir(&path).map_err(error)?;
    fs::set_permissions(&path, Permissions::from_mode(0o700)).map_err(error)?;
    File::open(parent)
        .map_err(error)?
        .sync_all()
        .map_err(error)?;
    Ok(path)
}

fn setup(root: &Workspace) -> Result<(), String> {
    let apps = make_dir(&root.path, "steamapps")?;
    let common = make_dir(&apps, "common")?;
    make_dir(&common, "CommitCandidate")?;
    let appdir = existing_directory(&apps, root.uid)?;
    appdir.create("libraryfolders.vdf", b"\"libraryfolders\" {}\n")?;
    appdir.create("appmanifest_999900001.acf", b"\"AppState\" { \"appid\" \"999900001\" \"name\" \"CommitCandidate\" \"installdir\" \"CommitCandidate\" }\n")?;
    let userdata = make_dir(&root.path, "userdata")?;
    let account = make_dir(&userdata, "123")?;
    make_dir(&account, "config")?;
    config_directory(root)?.create(ACTIVE, SYNTHETIC.as_bytes())?;
    Ok(())
}

fn names(ws: &Workspace, allowed: &[&str]) -> Result<BTreeSet<String>, String> {
    ws.guard()?;
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(&ws.path).map_err(error)? {
        let name = entry
            .map_err(error)?
            .file_name()
            .into_string()
            .map_err(|_| "invalid fixture entry")?;
        if !allowed.contains(&name.as_str()) {
            return Err("unexpected fixture namespace entry".into());
        }
        names.insert(name);
    }
    ws.guard()?;
    Ok(names)
}

fn same_except_ctime(expected: &Stamp, actual: &Metadata) -> bool {
    let mut actual = Stamp::from(actual);
    // rename exchange changes ctime; all other observed identity, metadata and
    // content fields remain independently compared.
    actual.ctime = expected.ctime;
    actual.ctime_ns = expected.ctime_ns;
    &actual == expected
}

fn matched(file: &Observed, stamp: &Stamp, bytes: &[u8], exchanged: bool) -> bool {
    file.bytes == bytes
        && if exchanged {
            same_except_ctime(stamp, &file.metadata)
        } else {
            Stamp::from(&file.metadata) == *stamp
        }
}

fn gate_recheck(
    game: &Game,
    options: &ShaderPlanOptions,
    stage: &Workspace,
    intent: &Intent,
    completion: &Completion,
) -> Result<(), String> {
    let (inventory, _, candidate) = fresh_candidate(game, options.clone())?;
    let candidate = candidate.ok_or("fixture no longer has a verified candidate")?;
    if candidate.source != intent.source
        || !inventory.warnings.is_empty()
        || inventory
            .libraries
            .iter()
            .any(|l| l.availability != LibraryAvailability::Online)
        || stage.read(ORIGINAL)?.bytes != candidate.material.source.text.as_bytes()
        || stage.read(PROPOSED)?.bytes != candidate.material.proposed.as_bytes()
    {
        return Err("staged fixture source, installation, inventory or patch changed".into());
    }
    validate_parent(&stage.parent, &inventory, &candidate.source)?;
    let (current_intent, current_complete) = verified_bundle(stage)?;
    if &current_intent != intent
        || &current_complete != completion
        || crate::runtime_check()?.status != crate::RuntimeStatus::NoMatchingProcessObserved
    {
        return Err("retained stage or runtime observation changed; no exchange".into());
    }
    Ok(())
}

fn exercise(
    root: &Workspace,
    stage: &Workspace,
    journal: &Workspace,
    game: &Game,
    options: &ShaderPlanOptions,
    stop: CommitFixtureStop,
) -> Result<(), String> {
    lock(stage, true)?;
    lock(journal, true)?;
    let config = config_directory(root)?;
    lock(&config, true)?;
    sync_parent(journal)?;
    let (intent, completion) = verified_bundle(stage)?;
    gate_recheck(game, options, stage, &intent, &completion)?;
    let original = config.read(ACTIVE)?;
    let backup = stage.read(ORIGINAL)?;
    let proposed = stage.read(PROPOSED)?;
    if original.bytes != SYNTHETIC.as_bytes()
        || original.bytes != backup.bytes
        || Stamp::from(&original.metadata) != intent.source.config
        || names(&config, &[ACTIVE])?.len() != 1
    {
        return Err("generated source no longer matches prepared evidence".into());
    }
    let source_mount = workspace_mount(root)?;
    let journal_mount = workspace_mount(journal)?;
    let record = ApplyIntent {
        schema_version: 1,
        kind: "cacheshift-generated-apply-fixture".into(),
        source_identity: identity(root)?,
        stage_identity: identity(stage)?,
        journal_identity: identity(journal)?,
        config_identity: identity(&config)?,
        source_mount: MountIdentity::from(&source_mount),
        journal_mount: MountIdentity::from(&journal_mount),
        stage_intent_sha256: sha256(&stage.read(INTENT)?.bytes)?,
        original: Stamp::from(&original.metadata),
        original_sha256: sha256(&original.bytes)?,
        proposed_sha256: sha256(&proposed.bytes)?,
    };
    let begin = journal.create(BEGIN, &encode(&record)?)?;
    if stop == CommitFixtureStop::Intent {
        return Ok(());
    }
    let pending = config.create(PENDING, &proposed.bytes)?;
    if pending.metadata.uid() != original.metadata.uid()
        || pending.metadata.gid() != original.metadata.gid()
        || pending.metadata.mode() != original.metadata.mode()
    {
        return Err("fixture replacement basic ownership or mode mismatch; retain files".into());
    }
    if stop == CommitFixtureStop::ReplacementUnrecorded {
        return Ok(());
    }
    let ready_record = Replacement {
        schema_version: 1,
        intent_sha256: sha256(&begin.bytes)?,
        pending: Stamp::from(&pending.metadata),
    };
    let ready = journal.create(READY, &encode(&ready_record)?)?;
    if stop == CommitFixtureStop::ReplacementVerified {
        return Ok(());
    }

    // Re-observe the same selected source and retained patch while holding
    // cooperative locks. These do not prevent a non-cooperating writer.
    gate_recheck(game, options, stage, &intent, &completion)?;
    if workspace_mount(root)? != source_mount
        || workspace_mount(&config)? != source_mount
        || workspace_mount(journal)? != journal_mount
        || names(&config, &[ACTIVE, PENDING])?.len() != 2
        || names(journal, &[BEGIN, READY])?.len() != 2
        || !same_stamp(&journal.read(BEGIN)?.metadata, &begin.metadata)
        || !same_stamp(&journal.read(READY)?.metadata, &ready.metadata)
        || !matched(
            &config.read(ACTIVE)?,
            &record.original,
            &backup.bytes,
            false,
        )
        || !matched(
            &config.read(PENDING)?,
            &ready_record.pending,
            &proposed.bytes,
            false,
        )
        || crate::runtime_check()?.status != crate::RuntimeStatus::NoMatchingProcessObserved
    {
        return Err(
            "fixture pre-exchange identity, runtime or mount changed; retain both entries".into(),
        );
    }
    // Descriptor-relative and non-destructive: both names survive either
    // orientation. Never fall back to overwriting rename.
    renameat_with(
        &config.directory,
        ACTIVE,
        &config.directory,
        PENDING,
        RenameFlags::EXCHANGE,
    )
    .map_err(error)?;
    config.directory.sync_all().map_err(error)?;
    let active = config.read(ACTIVE)?;
    let retired = config.read(PENDING)?;
    if !matched(&active, &ready_record.pending, &proposed.bytes, true)
        || !matched(&retired, &record.original, &backup.bytes, true)
        || workspace_mount(&config)? != source_mount
        || workspace_mount(journal)? != journal_mount
        || crate::runtime_check()?.status != crate::RuntimeStatus::NoMatchingProcessObserved
    {
        return Err("post-exchange evidence conflict; original and replacement retained, no automatic recovery".into());
    }
    if stop == CommitFixtureStop::ExchangeUnrecorded {
        return Ok(());
    }
    journal.create(
        DONE,
        &encode(&Outcome {
            schema_version: 1,
            replacement_sha256: sha256(&ready.bytes)?,
            active: Stamp::from(&active.metadata),
            retired: Stamp::from(&retired.metadata),
        })?,
    )?;
    Ok(())
}

fn inspect_inner(
    root: &Workspace,
    stage: &Workspace,
    journal: &Workspace,
    report: &mut CommitFixtureReport,
) -> Result<CommitFixtureStatus, String> {
    lock(root, false)?;
    lock(stage, false)?;
    lock(journal, false)?;
    let config = config_directory(root)?;
    lock(&config, false)?;
    let (intent, _) = verified_bundle(stage)?;
    let backup = stage.read(ORIGINAL)?;
    let proposal = stage.read(PROPOSED)?;
    let journal_names = names(journal, &[BEGIN, READY, DONE])?;
    let config_names = names(&config, &[ACTIVE, PENDING])?;
    let begin = journal.read(BEGIN)?;
    let record: ApplyIntent = decode(&begin.bytes)?;
    if record.schema_version != 1
        || record.kind != "cacheshift-generated-apply-fixture"
        || record.source_identity != identity(root)?
        || record.stage_identity != identity(stage)?
        || record.journal_identity != identity(journal)?
        || record.config_identity != identity(&config)?
        || record.source_mount != MountIdentity::from(&workspace_mount(root)?)
        || record.journal_mount != MountIdentity::from(&workspace_mount(journal)?)
        || record.stage_intent_sha256 != sha256(&stage.read(INTENT)?.bytes)?
        || intent.source.steam_root != root.path
        || intent.source.app_id != APP
        || intent.source.account != ACCOUNT
        || intent.source.config != record.original
        || backup.bytes != SYNTHETIC.as_bytes()
        || record.original_sha256 != sha256(&backup.bytes)?
        || record.proposed_sha256 != sha256(&proposal.bytes)?
    {
        return Err("fixture intent, retained stage, selected root or mount disagrees".into());
    }
    report.retained_original_verified = true;
    let active = config.read(ACTIVE)?;
    let pending = if config_names.contains(PENDING) {
        Some(config.read(PENDING)?)
    } else {
        None
    };
    let original_active = matched(&active, &record.original, &backup.bytes, false);
    report.current_original_verified = original_active;
    if !journal_names.contains(READY) {
        if journal_names.len() != 1 || !original_active {
            return Err("intent-only state disagrees".into());
        }
        return match pending {
            None => Ok(CommitFixtureStatus::IntentOnly),
            Some(p)
                if p.bytes == proposal.bytes
                    && !private_workspace::same_identity(&p.metadata, &active.metadata)
                    && p.metadata.uid() == active.metadata.uid()
                    && p.metadata.gid() == active.metadata.gid()
                    && p.metadata.mode() == active.metadata.mode() =>
            {
                Ok(CommitFixtureStatus::ReplacementUnrecorded)
            }
            _ => Err("unrecorded replacement conflicts".into()),
        };
    }
    let ready = journal.read(READY)?;
    let prepared: Replacement = decode(&ready.bytes)?;
    if prepared.schema_version != 1
        || prepared.intent_sha256 != sha256(&begin.bytes)?
        || prepared.pending.device != record.original.device
        || prepared.pending.inode == record.original.inode
        || prepared.pending.uid != record.original.uid
        || prepared.pending.gid != record.original.gid
        || prepared.pending.mode != record.original.mode
    {
        return Err("replacement record conflicts".into());
    }
    let pending = pending.ok_or("recorded replacement entry missing")?;
    let swapped = matched(&active, &prepared.pending, &proposal.bytes, true)
        && matched(&pending, &record.original, &backup.bytes, true);
    let unswapped = original_active && matched(&pending, &prepared.pending, &proposal.bytes, false);
    if swapped {
        report.current_original_verified = true;
        report.current_proposal_verified = true;
    }
    if journal_names.contains(DONE) {
        let outcome: Outcome = decode(&journal.read(DONE)?.bytes)?;
        if !swapped
            || outcome.schema_version != 1
            || outcome.replacement_sha256 != sha256(&ready.bytes)?
            || outcome.active != Stamp::from(&active.metadata)
            || outcome.retired != Stamp::from(&pending.metadata)
        {
            return Err("recorded outcome conflicts with current entries".into());
        }
        Ok(CommitFixtureStatus::Completed)
    } else if swapped {
        Ok(CommitFixtureStatus::ExchangeUnrecorded)
    } else if unswapped {
        Ok(CommitFixtureStatus::ReplacementVerified)
    } else {
        Err("configuration or retained exchange entry changed".into())
    }
}

pub fn inspect_commit_fixture(
    source_root: &Path,
    stage_path: &Path,
    journal_path: &Path,
) -> Result<CommitFixtureReport, String> {
    let root = open_retained(source_root, ROOT)?;
    let stage = open_retained(stage_path, PREFIX)?;
    let journal = open_retained(journal_path, JOURNAL)?;
    if stage.parent != journal.parent
        || open_retained(&stage.parent, STATE)?.path != stage.parent
        || overlaps(&root.path, &stage.parent)
    {
        return Err("select the original isolated fixture source, stage and journal".into());
    }
    let mut report = CommitFixtureReport {
        schema_version: 1,
        status: CommitFixtureStatus::Conflict,
        source_root: root.path.clone(),
        stage: stage.path.clone(),
        journal: journal.path.clone(),
        retained_original_verified: false,
        current_original_verified: false,
        current_proposal_verified: false,
        detail: String::new(),
        live_apply_authorized: false,
    };
    match inspect_inner(&root, &stage, &journal, &mut report) {
        Ok(status) => match inspect_inner(&root, &stage, &journal, &mut report) {
            Ok(repeated) if repeated == status => {
                report.status = status;
                report.detail = "Repeated current fixture evidence matches the reported boundary; no historical or recovery authorization.".into();
            }
            Ok(_) => {
                report.detail =
                    "Fixture boundary changed during inspection; retain all entries.".into()
            }
            Err(reason) => report.detail = reason,
        },
        Err(reason) => {
            report.status = CommitFixtureStatus::Conflict;
            report.detail = reason;
        }
    }
    Ok(report)
}

pub fn run_commit_fixture(
    source_parent: &Path,
    fast_parent: &Path,
    stop: CommitFixtureStop,
    approved: bool,
) -> Result<CommitFixtureReport, String> {
    if !approved {
        return Err(
            "explicit --approve-fixture-apply required; only generated files may be changed".into(),
        );
    }
    if crate::runtime_check()?.status != crate::RuntimeStatus::NoMatchingProcessObserved {
        return Err("close Steam and resolve runtime uncertainty before fixture transaction; no fixtures created".into());
    }
    let root = Workspace::new_with_prefix(source_parent, ROOT)?;
    let state = Workspace::new_with_prefix(fast_parent, STATE)?;
    let cache = Workspace::new_with_prefix(fast_parent, CACHE)?;
    let result = (|| {
        setup(&root)?;
        let inventory = scan(Some(&root.path))?;
        let game = inventory
            .games
            .iter()
            .find(|g| g.app_id == APP)
            .ok_or("synthetic installation missing")?;
        let options = ShaderPlanOptions {
            profile: crate::Profile::Balanced,
            backend: crate::GraphicsBackend::Vkd3d,
            nvidia: false,
            destination: Some(cache.path.clone()),
            reserve_gib: Some(1),
            account: Some(ACCOUNT),
        };
        let staged = launch_stage(game, options.clone(), &state.path, true)?;
        let stage_path = staged.workspace.ok_or("synthetic staging failed")?;
        let gate = launch_apply_check(game, options.clone(), &stage_path, &[])?;
        if gate.status != LaunchGateStatus::ObservedReady {
            return Err(format!("fixture gate not ready: {:?}", gate.status));
        }
        let stage = open_retained(&stage_path, PREFIX)?;
        let journal = Workspace::new_with_prefix(&state.path, JOURNAL)?;
        exercise(&root, &stage, &journal, game, &options, stop).map_err(|e| {
            format!(
                "{e}; stage: {}; journal: {}",
                stage.path.display(),
                journal.path.display()
            )
        })?;
        let journal_path = journal.path.clone();
        drop(stage);
        drop(journal);
        let report = inspect_commit_fixture(&root.path, &stage_path, &journal_path)?;
        if !names(&cache, &[])?.is_empty() {
            return Err("fixture cache destination unexpectedly changed".into());
        }
        Ok(report)
    })();
    result.map_err(|e: String| {
        format!(
            "{e}; fixture source: {}; private state: {}; empty cache destination: {}",
            root.path.display(),
            state.path.display(),
            cache.path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exchange_identity_allows_only_ctime_difference() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, b"original").unwrap();
        fs::write(&b, b"proposed").unwrap();
        let original = Stamp::from(&fs::metadata(&a).unwrap());
        let staged = Stamp::from(&fs::metadata(&b).unwrap());
        let d = File::open(dir.path()).unwrap();
        renameat_with(&d, "a", &d, "b", RenameFlags::EXCHANGE).unwrap();
        assert!(same_except_ctime(&original, &fs::metadata(&b).unwrap()));
        assert!(same_except_ctime(&staged, &fs::metadata(&a).unwrap()));
        assert!(!same_except_ctime(&original, &fs::metadata(&a).unwrap()));
        fs::write(&b, b"corruption").unwrap();
        assert!(!same_except_ctime(&original, &fs::metadata(&b).unwrap()));
    }
    #[test]
    fn no_fixture_apply_without_explicit_consent() {
        assert!(run_commit_fixture(
            Path::new("/invalid"),
            Path::new("/invalid"),
            CommitFixtureStop::Completed,
            false
        )
        .unwrap_err()
        .contains("approve-fixture-apply"));
    }
}
