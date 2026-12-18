//! Private production-data staging. No source, Steam, or cache mutation.
//! Never trust imported transaction paths as paths to open.
mod commit_fixture;
pub use commit_fixture::{
    inspect_commit_fixture, run_commit_fixture, CommitFixtureReport, CommitFixtureStatus,
    CommitFixtureStop,
};

use crate::{
    launch_preview::{self, LaunchMaterial},
    planner, preflight,
    private_workspace::{
        self, error, lock, open_retained, sync_parent, workspace_mount, Workspace,
    },
    scan, storage, Game, Inventory, LaunchPreviewReport, LaunchPreviewStatus, LibraryAvailability,
    Mount, ShaderPlanOptions,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, Metadata},
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PREFIX: &str = "cacheshift-launch-stage.";
const ORIGINAL: &str = "original.private.vdf";
const PROPOSED: &str = "proposed.private.vdf";
const INTENT: &str = "00-intent.json";
const PREPARED: &str = "01-prepared.json";
const SCHEMA: u32 = 1;
const MAX_RECORD: usize = 64 * 1024;
const RESERVE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchStageStatus {
    NotApplicable,
    ReviewRequired,
    Prepared,
    PreparedMatchesCurrent,
    Stale,
    Conflict,
}

#[derive(Debug, Serialize)]
pub struct LaunchStageReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub status: LaunchStageStatus,
    pub workspace: Option<PathBuf>,
    pub preview: Option<LaunchPreviewReport>,
    pub retained_copy_verified: bool,
    pub current_source_verified: bool,
    pub unavailable_libraries: Vec<PathBuf>,
    pub detail: String,
    pub write_authorized: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    device: u64,
    inode: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    size: u64,
    links: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}

impl From<&Metadata> for Stamp {
    fn from(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            uid: m.uid(),
            gid: m.gid(),
            mode: m.mode(),
            size: m.len(),
            links: m.nlink(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_ns: m.ctime_nsec(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MountIdentity {
    id: u64,
    device: String,
    target: PathBuf,
    source: String,
    filesystem: String,
    writable: bool,
    rotational: Option<bool>,
}

impl From<&Mount> for MountIdentity {
    fn from(m: &Mount) -> Self {
        Self {
            id: m.id,
            device: m.device.clone(),
            target: m.target.clone(),
            source: m.source.clone(),
            filesystem: m.filesystem.clone(),
            writable: m.writable,
            rotational: m.rotational,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    variable: String,
    path: PathBuf,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    app_id: u32,
    account: u64,
    steam_root: PathBuf,
    library: PathBuf,
    install: PathBuf,
    install_device: u64,
    install_inode: u64,
    config_parent_device: u64,
    config_parent_inode: u64,
    config: Stamp,
    config_mount: MountIdentity,
    assignments: Vec<Assignment>,
    unavailable_libraries: Vec<PathBuf>,
    inventory_warnings: usize,
    inventory_sha256: String,
    target_root: PathBuf,
    target_mount: MountIdentity,
    target_ancestor: PathBuf,
    target_device: u64,
    target_inode: u64,
    target_reserve_bytes: u64,
    profile: String,
    backend: String,
    nvidia: bool,
    original_sha256: String,
    proposed_sha256: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    schema_version: u32,
    kind: String,
    workspace_device: u64,
    workspace_inode: u64,
    source: Source,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    schema_version: u32,
    intent_sha256: String,
    original: Stamp,
    proposed: Stamp,
}

struct Candidate {
    source: Source,
    material: LaunchMaterial,
}

fn sha256(bytes: &[u8]) -> Result<String, String> {
    let mut child = Command::new("/usr/bin/sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "SHA-256 helper unavailable")?;
    let written = child
        .stdin
        .take()
        .ok_or("SHA-256 input unavailable")?
        .write_all(bytes);
    let result = child
        .wait_with_output()
        .map_err(|_| "SHA-256 helper failed")?;
    written.map_err(|_| "SHA-256 input failed")?;
    if !result.status.success() {
        return Err("SHA-256 helper failed".into());
    }
    let text = std::str::from_utf8(&result.stdout).map_err(|_| "invalid SHA-256 output")?;
    let hash = text
        .split_ascii_whitespace()
        .next()
        .ok_or("missing SHA-256 output")?;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid SHA-256 result".into());
    }
    Ok(hash.into())
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn validate_parent(path: &Path, inventory: &Inventory, candidate: &Source) -> Result<(), String> {
    let uid = preflight::current_uid()?;
    let meta = fs::symlink_metadata(path).map_err(|_| "private staging parent missing")?;
    if planner::existing_ancestor(path)? != path
        || fs::canonicalize(path).map_err(error)? != path
        || !private_workspace::private_directory(&meta, uid)
    {
        return Err(
            "staging parent must be an existing canonical user-owned directory of mode 0700".into(),
        );
    }
    if overlaps(path, &inventory.steam_root)
        || inventory.libraries.iter().any(|l| {
            overlaps(path, &l.path) || l.resolved_path.as_ref().is_some_and(|p| overlaps(path, p))
        })
        || inventory.games.iter().any(|g| {
            [
                Some(&g.install_dir),
                Some(&g.prefix.path),
                g.prefix.resolved_path.as_ref(),
                Some(&g.steam_shader_cache.path),
                g.steam_shader_cache.resolved_path.as_ref(),
            ]
            .into_iter()
            .flatten()
            .any(|p| overlaps(path, p))
        })
        || candidate
            .assignments
            .iter()
            .any(|a| overlaps(path, &a.path))
    {
        return Err(
            "staging parent overlaps Steam, a registered library, or a proposed cache location"
                .into(),
        );
    }
    let mounts = storage::read()?;
    let mount = storage::for_path(&mounts, path).ok_or("staging mount unverified")?;
    if !mount.writable
        || !matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs" | "f2fs")
        || storage::stale_external_mount(path, Some(mount))
    {
        return Err("staging requires a supported writable ext4/Btrfs/XFS/F2FS mount".into());
    }
    let needed = candidate
        .config
        .size
        .checked_add(private_workspace::MAX)
        .and_then(|n| n.checked_add(RESERVE))
        .ok_or("staging capacity estimate overflow")?;
    if planner::available(path).is_none_or(|free| free < needed) {
        return Err("private staging capacity or reserve insufficient/unverified".into());
    }
    Ok(())
}

fn install_identity(game: &Game) -> Result<Metadata, String> {
    if !game.install_present
        || planner::existing_ancestor(&game.install_dir)? != game.install_dir
        || fs::canonicalize(&game.install_dir).map_err(error)? != game.install_dir
    {
        return Err("installation is missing or not an ordinary canonical directory".into());
    }
    fs::symlink_metadata(&game.install_dir).map_err(error)
}

fn fresh_candidate(
    game: &Game,
    options: ShaderPlanOptions,
) -> Result<(Inventory, LaunchPreviewReport, Option<Candidate>), String> {
    let inventory = scan(Some(&game.steam_root))?;
    let mut found = inventory.games.iter().filter(|g| g.app_id == game.app_id);
    let selected = found
        .next()
        .ok_or("selected installation no longer discovered")?;
    if found.next().is_some()
        || selected.library != game.library
        || selected.install_dir != game.install_dir
        || selected.steam_root != game.steam_root
    {
        return Err(
            "installation moved, changed or became ambiguous; rescan before staging".into(),
        );
    }
    let install = install_identity(selected)?;
    let (preview, material) =
        launch_preview::preview_with_material(&inventory, selected, options.clone())?;
    let Some(material) = material else {
        return Ok((inventory, preview, None));
    };
    if material.proposed.len() as u64 > private_workspace::MAX {
        return Err("proposed configuration exceeds private staging size limit".into());
    }
    let account = preview.account.ok_or("verified preview missing account")?;
    let parent = selected
        .steam_root
        .join("userdata")
        .join(account.to_string())
        .join("config");
    let mounts = storage::read()?;
    let dir_mount = storage::for_path(&mounts, &parent).ok_or("config mount unverified")?;
    let file_mount = storage::for_path(&mounts, &parent.join("localconfig.vdf"))
        .ok_or("config file mount unverified")?;
    if dir_mount != file_mount || storage::stale_external_mount(&parent, Some(dir_mount)) {
        return Err("config mount boundary unverified".into());
    }
    let mut unavailable_libraries: Vec<_> = inventory
        .libraries
        .iter()
        .filter(|lib| lib.availability != LibraryAvailability::Online)
        .map(|l| l.path.clone())
        .collect();
    unavailable_libraries.sort();
    let ancestor = material
        .destination
        .existing_ancestor
        .as_ref()
        .ok_or("cache destination ancestor missing")?;
    let target_meta =
        fs::symlink_metadata(ancestor).map_err(|_| "cache destination ancestor unverified")?;
    let target_mount = material
        .destination
        .mount
        .as_ref()
        .ok_or("cache destination mount missing")?;
    let inventory_bytes = serde_json::to_vec(&(&inventory.libraries, &inventory.warnings))
        .map_err(|_| "inventory could not be fingerprinted")?;
    let source = Source {
        app_id: selected.app_id,
        account,
        steam_root: selected.steam_root.clone(),
        library: selected.library.clone(),
        install: selected.install_dir.clone(),
        install_device: install.dev(),
        install_inode: install.ino(),
        config_parent_device: material.source.parent.dev(),
        config_parent_inode: material.source.parent.ino(),
        config: Stamp::from(&material.source.file),
        config_mount: MountIdentity::from(dir_mount),
        assignments: preview
            .assignments
            .iter()
            .map(|a| Assignment {
                variable: a.variable.clone(),
                path: a.path.clone(),
            })
            .collect(),
        unavailable_libraries,
        inventory_warnings: inventory.warnings.len(),
        inventory_sha256: sha256(&inventory_bytes)?,
        target_root: material.destination.root.clone(),
        target_mount: MountIdentity::from(target_mount),
        target_ancestor: ancestor.clone(),
        target_device: target_meta.dev(),
        target_inode: target_meta.ino(),
        target_reserve_bytes: material.destination.reserve_bytes,
        profile: format!("{:?}", options.profile),
        backend: format!("{:?}", options.backend),
        nvidia: options.nvidia,
        original_sha256: sha256(material.source.text.as_bytes())?,
        proposed_sha256: sha256(material.proposed.as_bytes())?,
    };
    let reobserved = install_identity(selected)?;
    if !private_workspace::same_identity(&install, &reobserved) {
        return Err("installation identity changed during staging observation".into());
    }
    Ok((inventory, preview, Some(Candidate { source, material })))
}

fn same_candidate(before: &Candidate, after: &Candidate) -> bool {
    before.source == after.source
        && launch_preview::same_observation(&before.material.source, &after.material.source)
        && before.material.proposed == after.material.proposed
}

fn base_report(game: &Game) -> LaunchStageReport {
    LaunchStageReport {
        schema_version: SCHEMA, app_id: game.app_id, status: LaunchStageStatus::ReviewRequired,
        workspace: None, preview: None, retained_copy_verified: false, current_source_verified: false,
        unavailable_libraries: vec![], detail: String::new(), write_authorized: false,
        notes: vec![
            "Private staging only: complete account configuration copies can contain sensitive unrelated settings. Keep this directory private; never upload it to GitHub or share it.".into(),
            "Only the new private workspace is written. No Steam config edit, cache directory creation, prefix relocation, process shutdown or apply/rollback authorization.".into(),
            "Steam can be active and unrelated libraries offline during private staging; neither is clearance for a later apply. The source and current recommendation must be revalidated then.".into(),
            "Retained SHA-256, identity and metadata evidence is not authentication against a same-user attacker or a power-loss guarantee. No automated cleanup.".into(),
        ],
    }
}

fn encode<T: Serialize>(record: &T) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(record).map_err(|_| "failed to encode private record")?;
    if bytes.len() > MAX_RECORD {
        return Err("private record exceeds bound".into());
    }
    Ok(bytes)
}

fn decode<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, String> {
    if bytes.len() > MAX_RECORD {
        return Err("private record exceeds bound".into());
    }
    serde_json::from_slice(bytes).map_err(|_| "malformed private staging record".into())
}

fn entries(ws: &Workspace) -> Result<BTreeSet<String>, String> {
    ws.guard()?;
    let mut result = BTreeSet::new();
    for ent in fs::read_dir(&ws.path).map_err(error)? {
        let name = ent
            .map_err(error)?
            .file_name()
            .into_string()
            .map_err(|_| "unexpected workspace name")?;
        if ![INTENT, ORIGINAL, PROPOSED, PREPARED].contains(&name.as_str()) {
            return Err("unexpected workspace entry".into());
        }
        result.insert(name);
    }
    ws.guard()?;
    Ok(result)
}

fn verified_bundle(ws: &Workspace) -> Result<(Intent, Completion), String> {
    let mount = workspace_mount(ws)?;
    let names = entries(ws)?;
    if names.len() != 4 {
        return Err("incomplete or unexpected staged transaction; retain all files".into());
    }
    let r = ws.read(INTENT)?;
    let record: Intent = decode(&r.bytes)?;
    let c = ws.read(PREPARED)?;
    let complete: Completion = decode(&c.bytes)?;
    let dir = ws.directory.metadata().map_err(error)?;
    if record.schema_version != SCHEMA
        || record.kind != "cacheshift-private-launch-stage"
        || record.workspace_device != dir.dev()
        || record.workspace_inode != dir.ino()
        || complete.schema_version != SCHEMA
        || complete.intent_sha256 != sha256(&r.bytes)?
    {
        return Err("staging record schema, identity or digest mismatch".into());
    }
    let original = ws.read(ORIGINAL)?;
    let proposed = ws.read(PROPOSED)?;
    if complete.original != Stamp::from(&original.metadata)
        || complete.proposed != Stamp::from(&proposed.metadata)
        || record.source.original_sha256 != sha256(&original.bytes)?
        || record.source.proposed_sha256 != sha256(&proposed.bytes)?
    {
        return Err("staged file identity, metadata or SHA-256 mismatch".into());
    }
    // Check the retained pair itself is exactly the scoped patch. No recorded
    // paths are opened or executed here.
    let text = std::str::from_utf8(&original.bytes).map_err(|_| "invalid retained original")?;
    let assignments: Vec<_> = record
        .source
        .assignments
        .iter()
        .map(|a| (a.variable.as_str(), a.path.as_path()))
        .collect();
    if assignments.is_empty() {
        return Err("retained proposal contains no assignments".into());
    }
    let patch = crate::launch::preview_config(text, record.source.app_id, &assignments)
        .map_err(|_| "retained scoped patch invalid")?;
    if patch.text.as_bytes() != proposed.bytes
        || entries(ws)? != names
        || workspace_mount(ws)? != mount
    {
        return Err("retained scoped patch or workspace evidence changed".into());
    }
    Ok((record, complete))
}

fn stage_into(
    ws: &Workspace,
    game: &Game,
    options: ShaderPlanOptions,
    candidate: Candidate,
) -> Result<(), String> {
    lock(ws, true)?;
    let mount = workspace_mount(ws)?;
    sync_parent(ws)?;
    let dir = ws.directory.metadata().map_err(error)?;
    let intent = Intent {
        schema_version: SCHEMA,
        kind: "cacheshift-private-launch-stage".into(),
        workspace_device: dir.dev(),
        workspace_inode: dir.ino(),
        source: candidate.source,
    };
    let record = encode(&intent)?;
    ws.create(INTENT, &record)?;
    let original = ws.create(ORIGINAL, candidate.material.source.text.as_bytes())?;
    let proposed = ws.create(PROPOSED, candidate.material.proposed.as_bytes())?;
    let (inventory, _, after) = fresh_candidate(game, options)?;
    let after =
        after.ok_or("candidate no longer verified after private backup; retain workspace")?;
    validate_parent(&ws.parent, &inventory, &after.source)?;
    if intent.source != after.source
        || !launch_preview::same_observation(&candidate.material.source, &after.material.source)
        || candidate.material.proposed != after.material.proposed
        || workspace_mount(ws)? != mount
    {
        return Err("source, recommendation or workspace changed; private files retained without completion".into());
    }
    let complete = Completion {
        schema_version: SCHEMA,
        intent_sha256: sha256(&record)?,
        original: Stamp::from(&original.metadata),
        proposed: Stamp::from(&proposed.metadata),
    };
    ws.create(PREPARED, &encode(&complete)?)?;
    if verified_bundle(ws)? != (intent, complete) {
        return Err("completed evidence changed; retain workspace".into());
    }
    Ok(())
}

/// Requires explicit consent to copy the entire selected account config.
pub fn launch_stage(
    game: &Game,
    options: ShaderPlanOptions,
    state_parent: &Path,
    approve_private_backup: bool,
) -> Result<LaunchStageReport, String> {
    if !approve_private_backup {
        return Err("explicit --approve-private-backup required: entire account VDF copies will be retained privately".into());
    }
    if options.account.is_none() {
        return Err("explicit --account required for private staging".into());
    }
    let mut report = base_report(game);
    let (inventory, preview, candidate) = fresh_candidate(game, options.clone())?;
    report.preview = Some(preview);
    let Some(candidate) = candidate else {
        if report
            .preview
            .as_ref()
            .is_some_and(|p| p.status == LaunchPreviewStatus::NoChangesProposed)
        {
            report.status = LaunchStageStatus::NotApplicable;
            report.detail = "No eligible change; no workspace created.".into();
        } else {
            report.detail = "No verified scoped patch; no workspace created.".into();
        }
        return Ok(report);
    };
    validate_parent(state_parent, &inventory, &candidate.source)?;
    // Confirm fresh live material before creating anything.
    let (_, _, repeated) = fresh_candidate(game, options.clone())?;
    if !repeated
        .as_ref()
        .is_some_and(|c| same_candidate(&candidate, c))
    {
        report.detail = "Source or recommendation changed; no workspace created.".into();
        return Ok(report);
    }
    report.unavailable_libraries = candidate.source.unavailable_libraries.clone();
    let ws = Workspace::new_with_prefix(state_parent, PREFIX)?;
    report.workspace = Some(ws.path.clone());
    stage_into(&ws, game, options, candidate)
        .map_err(|e| format!("{e}; private workspace retained: {}", ws.path.display()))?;
    report.status = LaunchStageStatus::Prepared;
    report.retained_copy_verified = true;
    report.current_source_verified = true;
    report.detail = "Private original, scoped proposal and completion record verified. Active configuration not edited.".into();
    Ok(report)
}

/// Review a retained private stage against a fresh user-selected installation
/// and options. Never traverse recorded paths from JSON.
pub fn launch_stage_review(
    game: &Game,
    options: ShaderPlanOptions,
    workspace: &Path,
) -> Result<LaunchStageReport, String> {
    if options.account.is_none() {
        return Err("explicit --account required for private staging review".into());
    }
    let mut report = base_report(game);
    let ws = open_retained(workspace, PREFIX)?;
    lock(&ws, false)?;
    report.workspace = Some(ws.path.clone());
    let (intent, complete) = match verified_bundle(&ws) {
        Ok(value) => value,
        Err(reason) => {
            report.status = LaunchStageStatus::Conflict;
            report.detail = reason;
            return Ok(report);
        }
    };
    report.retained_copy_verified = true;
    let (inventory, preview, candidate) = fresh_candidate(game, options.clone())?;
    report.preview = Some(preview);
    report.status = LaunchStageStatus::Stale;
    report.detail = "Retained files verify but current installation, configuration or recommendation differs. No apply authorization.".into();
    let Some(candidate) = candidate else {
        return Ok(report);
    };
    report.unavailable_libraries = candidate.source.unavailable_libraries.clone();
    validate_parent(&ws.parent, &inventory, &candidate.source)?;
    if candidate.source != intent.source
        || ws.read(ORIGINAL)?.bytes != candidate.material.source.text.as_bytes()
        || ws.read(PROPOSED)?.bytes != candidate.material.proposed.as_bytes()
    {
        return Ok(report);
    }
    let (_, _, again) = fresh_candidate(game, options)?;
    if !again
        .as_ref()
        .is_some_and(|c| same_candidate(&candidate, c))
        || verified_bundle(&ws)? != (intent, complete)
    {
        return Ok(report);
    }
    report.status = LaunchStageStatus::PreparedMatchesCurrent;
    report.current_source_verified = true;
    report.detail = "Retained private transaction and fresh scoped recommendation match observed source. Still no apply authorization.".into();
    Ok(report)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchGateStatus {
    Conflict,
    Stale,
    Blocked,
    RuntimeUnverified,
    OfflineAcknowledgementRequired,
    ObservedReady,
}

#[derive(Debug, Serialize)]
pub struct LaunchGateReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub workspace: PathBuf,
    pub status: LaunchGateStatus,
    pub retained_verified: bool,
    pub current_source_verified: bool,
    pub offline_libraries: Vec<PathBuf>,
    pub offline_ack_valid: bool,
    pub inventory_verified: bool,
    pub runtime_before: crate::RuntimeCheckReport,
    pub runtime_after: Option<crate::RuntimeCheckReport>,
    pub preflight: Option<crate::LaunchPreflightReport>,
    pub detail: String,
    pub write_authorized: bool,
}

fn offline_review(inventory: &Inventory, acknowledged: &[PathBuf]) -> (Vec<PathBuf>, bool, bool) {
    let mut offline: Vec<_> = inventory
        .libraries
        .iter()
        .filter(|l| l.availability == LibraryAvailability::Offline)
        .map(|l| l.path.clone())
        .collect();
    offline.sort();
    let expected: BTreeSet<_> = offline.iter().cloned().collect();
    let supplied: BTreeSet<_> = acknowledged.iter().cloned().collect();
    let exact = supplied.len() == acknowledged.len() && supplied == expected;
    let inventory_verified = inventory.warnings.is_empty()
        && inventory
            .libraries
            .iter()
            .all(|l| l.availability != LibraryAvailability::Unknown);
    (offline, exact, inventory_verified)
}

fn gate_status(
    hard: bool,
    runtime: &[crate::RuntimeStatus],
    inventory_verified: bool,
    ack_valid: bool,
) -> LaunchGateStatus {
    use crate::RuntimeStatus::*;
    if hard || runtime.contains(&Active) || !inventory_verified {
        LaunchGateStatus::Blocked
    } else if runtime.contains(&Unverified) {
        LaunchGateStatus::RuntimeUnverified
    } else if !ack_valid {
        LaunchGateStatus::OfflineAcknowledgementRequired
    } else {
        LaunchGateStatus::ObservedReady
    }
}

// A final read-only gate, not a durable authorization token. Shared workspace
// lock covers the complete observation. The eventual commit must reacquire
// exclusive coordination and rerun every relevant check at the write boundary.
pub fn launch_apply_check(
    game: &Game,
    options: ShaderPlanOptions,
    workspace: &Path,
    acknowledged: &[PathBuf],
) -> Result<LaunchGateReport, String> {
    if options.account.is_none() {
        return Err("explicit --account required for application gate".into());
    }
    let ws = open_retained(workspace, PREFIX)?;
    lock(&ws, false)?;
    let runtime_before = crate::runtime_check()?;
    let mut report = LaunchGateReport {
        schema_version: 1,
        app_id: game.app_id,
        workspace: ws.path.clone(),
        status: LaunchGateStatus::Conflict,
        retained_verified: false,
        current_source_verified: false,
        offline_libraries: vec![],
        offline_ack_valid: false,
        inventory_verified: false,
        runtime_before,
        runtime_after: None,
        preflight: None,
        detail: String::new(),
        write_authorized: false,
    };
    let (intent, complete) = match verified_bundle(&ws) {
        Ok(result) => result,
        Err(reason) => {
            report.detail = reason;
            return Ok(report);
        }
    };
    report.retained_verified = true;
    report.status = LaunchGateStatus::Stale;
    report.detail =
        "Retained stage is stale or current evidence changed; prepare a fresh stage.".into();
    let (inventory, _, candidate) = fresh_candidate(game, options.clone())?;
    let (offline, ack_valid, inventory_verified) = offline_review(&inventory, acknowledged);
    report.offline_libraries = offline;
    report.offline_ack_valid = ack_valid;
    report.inventory_verified = inventory_verified;
    let Some(candidate) = candidate else {
        return Ok(report);
    };
    if candidate.source != intent.source
        || ws.read(ORIGINAL)?.bytes != candidate.material.source.text.as_bytes()
        || ws.read(PROPOSED)?.bytes != candidate.material.proposed.as_bytes()
    {
        return Ok(report);
    }
    validate_parent(&ws.parent, &inventory, &candidate.source)?;
    let preflight = crate::launch_preflight(game, options.clone())?;
    let (refreshed, _, after) = fresh_candidate(game, options)?;
    let (offline_after, ack_after, inventory_after) = offline_review(&refreshed, acknowledged);
    if !after
        .as_ref()
        .is_some_and(|c| same_candidate(&candidate, c))
        || offline_after != report.offline_libraries
        || ack_after != ack_valid
        || inventory_after != inventory_verified
        || verified_bundle(&ws)? != (intent, complete)
    {
        report.preflight = Some(preflight);
        return Ok(report);
    }
    validate_parent(&ws.parent, &refreshed, &candidate.source)?;
    report.current_source_verified = true;
    let runtime_after = crate::runtime_check()?;
    let mut observed = vec![
        report.runtime_before.status,
        preflight.runtime_before.status,
        runtime_after.status,
    ];
    if let Some(r) = &preflight.runtime_after {
        observed.push(r.status);
    }
    // A deferred inventory check can be resolved ONLY by the exact
    // unchanged offline acknowledgement above. An unknown library or warning
    // remains a blocker. Missing preflight recheck is never treated as ready.
    let hard = matches!(
        preflight.status,
        crate::LaunchPreflightStatus::NotApplicable | crate::LaunchPreflightStatus::Blocked
    ) || preflight.runtime_after.is_none();
    report.status = gate_status(hard, &observed, inventory_verified, ack_valid);
    report.runtime_after = Some(runtime_after);
    report.preflight = Some(preflight);
    report.detail = match report.status {
        LaunchGateStatus::ObservedReady => "All current observational checks passed, including exact offline acknowledgement if needed. Not exclusive runtime access or permission to apply.",
        LaunchGateStatus::Blocked => "Active runtime, unresolved inventory warning/unknown library or hard preflight blocker; no apply.",
        LaunchGateStatus::RuntimeUnverified => "Runtime observation remains uncertain; no apply.",
        LaunchGateStatus::OfflineAcknowledgementRequired => "Repeat with precisely the listed known-offline library paths (no duplicates or extras) if you intentionally disconnected them; no apply.",
        _ => "No apply authorization.",
    }.into();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_never_overrides_runtime_or_inventory_unknown_with_acknowledgement() {
        use crate::RuntimeStatus::*;
        use LaunchGateStatus::*;
        assert_eq!(
            gate_status(false, &[Active, NoMatchingProcessObserved], true, true),
            Blocked
        );
        assert_eq!(
            gate_status(false, &[Unverified, NoMatchingProcessObserved], true, true),
            RuntimeUnverified
        );
        assert_eq!(
            gate_status(false, &[NoMatchingProcessObserved], false, true),
            Blocked
        );
        assert_eq!(
            gate_status(true, &[NoMatchingProcessObserved], true, true),
            Blocked
        );
        assert_eq!(
            gate_status(false, &[NoMatchingProcessObserved], true, false),
            OfflineAcknowledgementRequired
        );
        assert_eq!(
            gate_status(false, &[NoMatchingProcessObserved], true, true),
            ObservedReady
        );
    }

    #[test]
    fn offline_ack_requires_exact_unique_known_offline_paths_and_no_warnings() {
        let mut inventory = Inventory {
            schema_version: 1,
            steam_root: "/steam".into(),
            libraries: vec![crate::Library {
                path: "/offline".into(),
                resolved_path: None,
                availability: LibraryAvailability::Offline,
                mount: None,
                reason: None,
            }],
            games: vec![],
            gpus: vec![],
            warnings: vec![],
        };
        let path = PathBuf::from("/offline");
        assert_eq!(
            offline_review(&inventory, &[]),
            (vec![path.clone()], false, true)
        );
        assert_eq!(
            offline_review(&inventory, &[path.clone(), path.clone()]),
            (vec![path.clone()], false, true)
        );
        assert_eq!(
            offline_review(&inventory, &[path.clone(), "/extra".into()]),
            (vec![path.clone()], false, true)
        );
        assert_eq!(
            offline_review(&inventory, std::slice::from_ref(&path)),
            (vec![path.clone()], true, true)
        );
        inventory.libraries[0].availability = LibraryAvailability::Unknown;
        assert!(!offline_review(&inventory, &[]).2);
        inventory.libraries[0].availability = LibraryAvailability::Online;
        inventory.warnings.push("manifest warning".into());
        assert!(!offline_review(&inventory, &[]).2);
    }

    #[test]
    fn sha256_known_bytes_and_bound_record_parser() {
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(decode::<Completion>(&vec![b' '; MAX_RECORD + 1]).is_err());
        assert!(decode::<Completion>(b"{}").is_err());
    }

    #[test]
    fn workspace_overlap_checks_component_boundaries_both_directions() {
        assert!(overlaps(
            Path::new("/home/u/Steam/state"),
            Path::new("/home/u/Steam")
        ));
        assert!(overlaps(Path::new("/home/u"), Path::new("/home/u/Steam")));
        assert!(!overlaps(
            Path::new("/home/u/Steam-backup"),
            Path::new("/home/u/Steam")
        ));
    }

    #[test]
    fn private_bundle_checks_scoped_bytes_records_and_corruption_without_using_saved_paths() {
        use std::{fs::File, os::unix::fs::PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = tmp.path().join("fixture");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let parent_meta = fs::symlink_metadata(tmp.path()).unwrap();
        let uid = parent_meta.uid();
        let ws = Workspace {
            path: path.clone(),
            parent: tmp.path().to_owned(),
            parent_meta,
            directory: File::open(&path).unwrap(),
            uid,
        };
        let original = r#""UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
          "999900001" { "LaunchOptions" "%command%" }
          "999900002" { "LaunchOptions" "SECRET=synthetic %command%" }
        } } } } }"#;
        let target = PathBuf::from("/no-real-path/cache/vkd3d");
        let patch = crate::launch::preview_config(
            original,
            999900001,
            &[(crate::launch::VKD3D_PATH, target.as_path())],
        )
        .unwrap();
        let o = ws.create(ORIGINAL, original.as_bytes()).unwrap();
        let p = ws.create(PROPOSED, patch.text.as_bytes()).unwrap();
        let dir = ws.directory.metadata().unwrap();
        let mount = workspace_mount(&ws).unwrap();
        let source = Source {
            app_id: 999900001,
            account: 123,
            steam_root: "/no-real-steam".into(),
            library: "/no-real-steam".into(),
            install: "/no-real-steam/game".into(),
            install_device: 0,
            install_inode: 0,
            config_parent_device: 0,
            config_parent_inode: 0,
            config: Stamp::from(&o.metadata),
            config_mount: MountIdentity::from(&mount),
            assignments: vec![Assignment {
                variable: crate::launch::VKD3D_PATH.into(),
                path: target,
            }],
            unavailable_libraries: vec![],
            inventory_warnings: 0,
            inventory_sha256: sha256(b"fixture").unwrap(),
            target_root: "/no-real-path".into(),
            target_mount: MountIdentity::from(&mount),
            target_ancestor: "/no-real-path".into(),
            target_device: 0,
            target_inode: 0,
            target_reserve_bytes: 0,
            profile: "Balanced".into(),
            backend: "Vkd3d".into(),
            nvidia: false,
            original_sha256: sha256(original.as_bytes()).unwrap(),
            proposed_sha256: sha256(patch.text.as_bytes()).unwrap(),
        };
        let intent = Intent {
            schema_version: SCHEMA,
            kind: "cacheshift-private-launch-stage".into(),
            workspace_device: dir.dev(),
            workspace_inode: dir.ino(),
            source,
        };
        let record = encode(&intent).unwrap();
        ws.create(INTENT, &record).unwrap();
        assert!(verified_bundle(&ws).is_err());
        let completion = Completion {
            schema_version: SCHEMA,
            intent_sha256: sha256(&record).unwrap(),
            original: Stamp::from(&o.metadata),
            proposed: Stamp::from(&p.metadata),
        };
        ws.create(PREPARED, &encode(&completion).unwrap()).unwrap();
        assert_eq!(verified_bundle(&ws).unwrap(), (intent, completion));
        fs::write(path.join(PROPOSED), b"corrupt fixture").unwrap();
        assert!(verified_bundle(&ws).is_err());
        assert_eq!(fs::read(path.join(PROPOSED)).unwrap(), b"corrupt fixture");
        assert_eq!(fs::read(path.join(ORIGINAL)).unwrap(), original.as_bytes());
    }

    #[test]
    fn record_encoding_is_bounded() {
        assert!(encode(&"x".repeat(MAX_RECORD)).is_err());
        assert_eq!(encode(&"test").unwrap(), b"\"test\"");
    }
}
