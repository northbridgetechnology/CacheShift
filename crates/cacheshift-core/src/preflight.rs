//! Read-only, point-in-time prefix preflight. Not a transaction or authorization.
use crate::{plan, planner, storage, Game, Inventory, Mount, Profile};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs,
    io::{self, ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightStatus {
    NotApplicable,
    Blocked,
    RuntimeUnverified,
    ChecksPassed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Passed,
    Blocked,
    Deferred,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub code: &'static str,
    pub state: CheckState,
    pub detail: String,
}

#[derive(Debug, Default, Serialize)]
pub struct TreeSummary {
    pub directories: u64,
    pub regular_files: u64,
    pub symlinks: u64,
    pub apparent_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct PreflightReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub library: PathBuf,
    pub status: PreflightStatus,
    pub preview_only: bool,
    pub write_authorized: bool,
    pub plan_decision: String,
    pub source: Option<PathBuf>,
    pub target: Option<PathBuf>,
    pub source_mount: Option<Mount>,
    pub target_mount: Option<Mount>,
    pub available_bytes: Option<u64>,
    pub estimated_copy_bytes: Option<u64>,
    pub reserve_bytes: u64,
    pub tree: Option<TreeSummary>,
    pub checks: Vec<Check>,
}

impl PreflightReport {
    fn record(&mut self, code: &'static str, result: Result<String, String>) {
        let (state, detail) = match result {
            Ok(detail) => (CheckState::Passed, detail),
            Err(detail) => {
                self.status = PreflightStatus::Blocked;
                (CheckState::Blocked, detail)
            }
        };
        self.checks.push(Check {
            code,
            state,
            detail,
        });
    }

    // Uncertainty is not clearance: preserve a non-success overall status, but
    // allow non-destructive metadata observation if no hard blocker is present.
    fn record_runtime(
        &mut self,
        code: &'static str,
        observation: Result<RuntimeObservation, String>,
    ) -> bool {
        match observation {
            Err(detail) => self.record(code, Err(detail)),
            Ok(observation) if !observation.active.is_empty() => {
                self.record(code, Err(observation.detail()));
            }
            Ok(observation) if !observation.unknown.is_empty() => {
                if self.status == PreflightStatus::ChecksPassed {
                    self.status = PreflightStatus::RuntimeUnverified;
                }
                self.defer(code, &observation.detail());
            }
            Ok(observation) => self.record(code, Ok(observation.detail())),
        }
        matches!(
            self.status,
            PreflightStatus::ChecksPassed | PreflightStatus::RuntimeUnverified
        )
    }

    fn defer(&mut self, code: &'static str, detail: &str) {
        self.checks.push(Check {
            code,
            state: CheckState::Deferred,
            detail: detail.into(),
        });
    }
}

fn result(condition: bool, pass: &str, fail: &str) -> Result<String, String> {
    if condition {
        Ok(pass.into())
    } else {
        Err(fail.into())
    }
}

fn uids(status: &str) -> Option<[u32; 4]> {
    let mut values = status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace();
    Some([
        values.next()?.parse().ok()?,
        values.next()?.parse().ok()?,
        values.next()?.parse().ok()?,
        values.next()?.parse().ok()?,
    ])
}

pub(crate) fn current_uid() -> Result<u32, String> {
    let status = fs::read_to_string("/proc/self/status").map_err(|e| e.to_string())?;
    let ids = uids(&status).ok_or("UID evidence unavailable")?;
    if ids[0] == 0 || ids.iter().any(|uid| *uid != ids[0]) {
        return Err(
            "Run as an unprivileged user with matching real/effective/saved/filesystem UIDs."
                .into(),
        );
    }
    Ok(ids[0])
}

fn runtime_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "steam",
        "wine",
        "proton",
        "pressure-vessel",
        "pv-bwrap",
        "pv-adverb",
    ]
    .into_iter()
    .any(|prefix| name.starts_with(prefix))
}

fn runtime_environment(bytes: &[u8]) -> bool {
    bytes.split(|b| *b == 0).any(|entry| {
        entry.starts_with(b"STEAM_COMPAT_APP_ID=")
            || entry.starts_with(b"STEAM_COMPAT_DATA_PATH=")
            || entry.starts_with(b"SteamAppId=")
            || entry.starts_with(b"SteamGameId=")
    })
}

fn status_field<'a>(status: &'a str, field: &str) -> Option<&'a str> {
    status
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .map(str::trim)
}

fn in_user_init_scope(path: &Path, uid: u32) -> bool {
    let expected = format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/init.scope");
    fs::read_to_string(path.join("cgroup"))
        .is_ok_and(|cgroup| cgroup.lines().any(|line| line == expected))
}

fn systemd_user_manager(path: &Path, status: &str, uid: u32) -> bool {
    if uids(status) != Some([uid; 4])
        || status_field(status, "Name:") != Some("systemd")
        || status_field(status, "PPid:") != Some("1")
        || !in_user_init_scope(path, uid)
    {
        return false;
    }
    let Ok(cmdline) = fs::read(path.join("cmdline")) else {
        return false;
    };
    let args: Vec<_> = cmdline
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .collect();
    args.len() == 2
        && (args[0] == b"/usr/lib/systemd/systemd"
            || args[0] == b"/lib/systemd/systemd"
            || args[0] == b"/usr/bin/systemd")
        && args[1] == b"--user"
}

// Only exempt an unreadable environment for a corroborated systemd user
// manager or its PAM helper; neither name alone nor a general allowlist suffices.
// These process observations are not an exclusive-access guarantee.
fn protected_user_session_process(proc: &Path, path: &Path, status: &str, uid: u32) -> bool {
    if systemd_user_manager(path, status, uid) {
        return true;
    }
    if uids(status) != Some([uid; 4])
        || !matches!(status_field(status, "Name:"), Some("(sd-pam)" | "sd-pam"))
        || !in_user_init_scope(path, uid)
    {
        return false;
    }
    let Some(parent) = status_field(status, "PPid:").and_then(|s| s.parse::<u32>().ok()) else {
        return false;
    };
    let parent_path = proc.join(parent.to_string());
    let Ok(parent_status) = fs::read_to_string(parent_path.join("status")) else {
        return false;
    };
    if !systemd_user_manager(&parent_path, &parent_status, uid) {
        return false;
    }
    let Ok(cmdline) = fs::read(path.join("cmdline")) else {
        return false;
    };
    let args: Vec<_> = cmdline
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .collect();
    args.len() == 1 && (args[0] == b"(sd-pam)" || args[0] == b"sd-pam")
}

fn process_disappeared(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

#[derive(Debug, Default)]
struct RuntimeObservation {
    active: Vec<u32>,
    unknown: Vec<u32>,
    protected: Vec<u32>,
}

impl RuntimeObservation {
    fn detail(&self) -> String {
        let mut reasons = Vec::new();
        if !self.active.is_empty() {
            reasons.push(format!(
                "Steam or a compatibility runtime may be active (PIDs: {:?}). Close it normally and rerun preflight.",
                self.active
            ));
        }
        if !self.unknown.is_empty() {
            reasons.push(format!(
                "Uninspectable processes remain (PIDs: {:?}); runtime state unverified. Independent read-only checks may continue, but this is not runtime clearance.",
                self.unknown
            ));
        }
        if self.active.is_empty() && self.unknown.is_empty() {
            reasons.push(
                "No matching same-user Steam/Wine/Proton process observed in this snapshot.".into(),
            );
        }
        if !self.protected.is_empty() {
            reasons.push(format!(
                "Protected systemd user-session processes corroborated (PIDs: {:?}); their inaccessible environments were not inspected.",
                self.protected
            ));
        }
        reasons.join(" ")
    }
}

// A conservative same-user process snapshot. Look at all visible processes so
// an unreadable unrelated environment cannot hide an observed Steam process.
// No signals, command lines or environment values in output.
fn runtime_snapshot(uid: u32) -> Result<RuntimeObservation, String> {
    runtime_snapshot_at(Path::new("/proc"), uid)
}

fn runtime_snapshot_at(proc: &Path, uid: u32) -> Result<RuntimeObservation, String> {
    runtime_snapshot_with(proc, uid, read_bounded_environment)
}

// Environment values never leave the process observer. Refuse oversized
// initial environments rather than silently truncating possible markers.
const MAX_RUNTIME_ENVIRONMENT: u64 = 1024 * 1024;

fn read_bounded_environment(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_RUNTIME_ENVIRONMENT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RUNTIME_ENVIRONMENT {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "process environment exceeds observation bound",
        ));
    }
    Ok(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStatus {
    Active,
    Unverified,
    NoMatchingProcessObserved,
}

#[derive(Debug, Serialize)]
pub struct RuntimeCheckReport {
    pub schema_version: u32,
    pub status: RuntimeStatus,
    pub active_pids: Vec<u32>,
    pub uninspectable_pids: Vec<u32>,
    pub corroborated_session_pids: Vec<u32>,
    pub detail: String,
    pub write_authorized: bool,
}

fn runtime_report(observation: Result<RuntimeObservation, String>) -> RuntimeCheckReport {
    match observation {
        Ok(observed) => {
            let status = if !observed.active.is_empty() {
                RuntimeStatus::Active
            } else if !observed.unknown.is_empty() {
                RuntimeStatus::Unverified
            } else {
                RuntimeStatus::NoMatchingProcessObserved
            };
            let detail = observed.detail();
            RuntimeCheckReport {
                schema_version: 1,
                status,
                active_pids: observed.active,
                uninspectable_pids: observed.unknown,
                corroborated_session_pids: observed.protected,
                detail,
                write_authorized: false,
            }
        }
        Err(_) => RuntimeCheckReport {
            schema_version: 1,
            status: RuntimeStatus::Unverified,
            active_pids: vec![],
            uninspectable_pids: vec![],
            corroborated_session_pids: vec![],
            detail: "Visible process enumeration failed; runtime state unverified.".into(),
            write_authorized: false,
        },
    }
}

/// Observe current same-user process evidence only. No signal, lock or shutdown.
pub fn runtime_check() -> Result<RuntimeCheckReport, String> {
    Ok(runtime_report(runtime_snapshot(current_uid()?)))
}

fn runtime_snapshot_with(
    proc: &Path,
    uid: u32,
    read_environment: impl Fn(&Path) -> std::io::Result<Vec<u8>>,
) -> Result<RuntimeObservation, String> {
    let mut active = Vec::new();
    let mut unknown = Vec::new();
    let mut protected = Vec::new();
    for entry in fs::read_dir(proc).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let path = entry.path();
        let status = match fs::read_to_string(path.join("status")) {
            Ok(status) => status,
            Err(e) if e.kind() == ErrorKind::NotFound && process_disappeared(&path) => continue,
            Err(_) => {
                unknown.push(pid);
                continue;
            }
        };
        let Some(ids) = uids(&status) else {
            unknown.push(pid);
            continue;
        };
        if !ids.contains(&uid) {
            continue;
        }
        if status_field(&status, "State:")
            .is_some_and(|state| state.starts_with('Z') || state.starts_with('X'))
        {
            continue;
        }
        let Some(name) = status_field(&status, "Name:") else {
            unknown.push(pid);
            continue;
        };
        if runtime_name(name) {
            active.push(pid);
            continue;
        }
        match read_environment(&path.join("environ")) {
            Ok(env) if runtime_environment(&env) => active.push(pid),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound && process_disappeared(&path) => {}
            Err(e)
                if e.kind() == ErrorKind::PermissionDenied
                    && protected_user_session_process(proc, &path, &status, uid) =>
            {
                protected.push(pid);
            }
            Err(_) => unknown.push(pid),
        }
    }
    active.sort_unstable();
    unknown.sort_unstable();
    protected.sort_unstable();
    Ok(RuntimeObservation {
        active,
        unknown,
        protected,
    })
}

fn ordinary_directory(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_dir() || fs::canonicalize(path).ok().as_deref() != Some(path) {
        return Err(format!(
            "{} is not an ordinary canonical directory.",
            path.display()
        ));
    }
    Ok(meta)
}

fn directory_identity(path: &Path) -> Option<(u64, u64)> {
    ordinary_directory(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

fn owner_access(path: &Path, uid: u32, write: bool) -> Result<String, String> {
    let meta = ordinary_directory(path)?;
    let mode = if write { 0o300 } else { 0o500 };
    if meta.uid() != uid || meta.mode() & mode != mode {
        return Err(format!(
            "{} is not owned by the current user with the required owner permissions.",
            path.display()
        ));
    }
    // GNU test consults access permissions without creating a probe file.
    // This is advisory; it cannot establish quota, immutable flags or future writes.
    for flag in if write { ["-w", "-x"] } else { ["-r", "-x"] } {
        if !Command::new("/usr/bin/test")
            .arg(flag)
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
        {
            return Err(format!(
                "Access check {flag} failed for {}.",
                path.display()
            ));
        }
    }
    Ok(format!(
        "Observed owner and access permissions: {}",
        path.display()
    ))
}

fn absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn nested_mount(mounts: &[Mount], source: &Path) -> bool {
    mounts.iter().any(|m| m.target.starts_with(source))
}

fn eligible_mount(mount: &Mount, rotational: bool) -> bool {
    matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs")
        && mount.rotational == Some(rotational)
        && mount.writable
}

fn inspect_tree(source: &Path, uid: u32) -> Result<TreeSummary, String> {
    let root = ordinary_directory(source)?;
    let mut summary = TreeSummary::default();
    let mut queue = vec![source.to_owned()];
    let mut links = HashMap::<(u64, u64), (u64, u64)>::new();
    while let Some(path) = queue.pop() {
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.uid() != uid || meta.dev() != root.dev() {
            return Err(format!(
                "Foreign ownership or filesystem at {}.",
                path.display()
            ));
        }
        let kind = meta.file_type();
        summary.apparent_bytes = summary
            .apparent_bytes
            .checked_add(meta.len())
            .ok_or("Source size overflow")?;
        if kind.is_symlink() {
            // Preserve literal links in a future copy, never walk their targets.
            fs::read_link(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            summary.symlinks += 1;
        } else if kind.is_dir() {
            if meta.mode() & 0o500 != 0o500 {
                return Err(format!(
                    "Directory owner read/traverse permission missing: {}",
                    path.display()
                ));
            }
            summary.directories += 1;
            for entry in fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
                queue.push(entry.map_err(|e| e.to_string())?.path());
            }
        } else if kind.is_file() {
            if meta.mode() & 0o400 == 0 {
                return Err(format!(
                    "File owner read permission missing: {}",
                    path.display()
                ));
            }
            summary.regular_files += 1;
            if meta.nlink() > 1 {
                let link = links
                    .entry((meta.dev(), meta.ino()))
                    .or_insert((0, meta.nlink()));
                link.0 += 1;
                if link.1 != meta.nlink() {
                    return Err("Hard-link count changed during inspection.".into());
                }
            }
        } else {
            return Err(format!("Unsupported special file: {}", path.display()));
        }
    }
    if links.values().any(|(seen, total)| seen != total) {
        return Err("A regular file has hard links outside the inspected prefix or changed during inspection.".into());
    }
    Ok(summary)
}

fn copy_requirement(apparent: u64, reserve: u64) -> Option<u64> {
    apparent
        .checked_add(apparent / 10)?
        .checked_add(256 * 1024 * 1024)?
        .checked_add(reserve)
}

fn capacity_fits(apparent: u64, reserve: u64, available: u64) -> bool {
    copy_requirement(apparent, reserve).is_some_and(|needed| needed <= available)
}

/// Rebuild a preview from the current inventory, then inspect candidate paths.
/// This stops at observations: no writes, process shutdown, or apply token.
pub fn preflight(
    inventory: &Inventory,
    game: &Game,
    profile: Profile,
    destination: Option<PathBuf>,
    reserve_gib: Option<u64>,
    account: Option<u64>,
) -> Result<PreflightReport, String> {
    let uid = current_uid()?;
    let preview = plan(inventory, game, profile, destination, reserve_gib, account)?;
    let prefix = preview
        .steps
        .iter()
        .find(|step| step.component == "Proton prefix");
    let mut report = PreflightReport {
        schema_version: 2,
        app_id: game.app_id,
        name: game.name.clone(),
        library: game.library.clone(),
        status: PreflightStatus::NotApplicable,
        preview_only: true,
        write_authorized: false,
        plan_decision: preview.decision.clone(),
        source: prefix.and_then(|p| p.source.clone()),
        target: prefix.and_then(|p| p.proposed_target.clone()),
        source_mount: prefix.and_then(|p| p.observed_mount.clone()),
        target_mount: preview.capacity.mount.clone(),
        available_bytes: preview.capacity.available_bytes,
        estimated_copy_bytes: preview.capacity.estimated_copy_bytes,
        reserve_bytes: preview.capacity.reserve_bytes,
        tree: None,
        checks: Vec::new(),
    };

    if preview.decision == "blocked"
        || preview.decision == "excluded_infrastructure"
        || prefix.is_some_and(|p| p.status == "review")
    {
        report.record(
            "candidate",
            Err(prefix.map_or_else(
                || "Known Steam infrastructure is excluded.".into(),
                |p| p.reason.clone(),
            )),
        );
        return Ok(report);
    }
    if preview.decision != "relocation_preview" {
        report.defer(
            "candidate",
            "No new prefix relocation recommended; leave existing data and links untouched.",
        );
        return Ok(report);
    }
    report.status = PreflightStatus::ChecksPassed;
    report.record(
        "candidate",
        Ok("Fresh plan identified an HDD-prefix relocation candidate.".into()),
    );
    let source = report.source.clone().ok_or("Candidate source missing")?;
    let target = report
        .target
        .clone()
        .ok_or("Candidate destination missing")?;
    let expected = game
        .library
        .join("steamapps/compatdata")
        .join(game.app_id.to_string());
    let root = &preview.capacity.destination_root;

    report.record(
        "source_identity",
        result(
            source == expected
                && ordinary_directory(&source).is_ok()
                && ordinary_directory(&source.join("pfx")).is_ok()
                && ordinary_directory(&game.install_dir).is_ok()
                && game.prefix.resolved_path.as_deref() == Some(source.as_path()),
            "Source, ordinary pfx directory and installation match current discovery.",
            "Source or installation is not an ordinary canonical directory matching discovery.",
        ),
    );
    let protected = inventory.libraries.iter().any(|library| {
        overlaps(root, &library.path)
            || library
                .resolved_path
                .as_ref()
                .is_some_and(|path| overlaps(root, path))
    }) || overlaps(root, &inventory.steam_root)
        || overlaps(&source, &target);
    report.record(
        "destination_path",
        result(
            !protected && target.starts_with(root) && absent(&target),
            "Destination is absent and the managed root is outside registered Steam libraries.",
            "Destination overlaps Steam data, is already present or cannot be inspected.",
        ),
    );
    let parent = source.parent().ok_or("Source parent missing")?;
    report.record("source_parent_access", owner_access(parent, uid, true));
    report.record("source_access", owner_access(&source, uid, false));

    let ancestor = planner::existing_ancestor(&target);
    match &ancestor {
        Ok(path) => report.record("destination_access", owner_access(path, uid, true)),
        Err(e) => report.record("destination_access", Err(e.clone())),
    }
    let historical = source.with_file_name(format!("{}.hdd-backup", game.app_id));
    report.record("historical_backup", result(
        absent(&historical),
        "No historical backup collision observed; future unique transaction backup name still required.",
        "Historical backup or uninspectable path exists; review provenance before migration.",
    ));

    let source_identity = directory_identity(&source);
    let parent_identity = directory_identity(parent);
    let destination_identity = ancestor.as_ref().ok().and_then(|p| directory_identity(p));
    let mounts = storage::read()?;
    let source_mount = storage::for_path(&mounts, &source);
    let target_mount = ancestor
        .as_ref()
        .ok()
        .and_then(|p| storage::for_path(&mounts, p));
    report.record("source_mount", result(
        source_mount.is_some_and(|m| eligible_mount(m, true))
            && source_mount == report.source_mount.as_ref()
            && source_mount == game.prefix.mount.as_ref()
            && storage::for_path(&mounts, parent) == source_mount
            && !storage::stale_external_mount(&source, source_mount)
            && !nested_mount(&mounts, &source),
        "Observed writable supported HDD mount matches discovery, with no nested mount.",
        "Source mount changed, is unsupported/read-only, offline, or contains a mount boundary.",
    ));
    report.record(
        "target_mount",
        result(
            target_mount.is_some_and(|m| eligible_mount(m, false))
                && target_mount == report.target_mount.as_ref()
                && !storage::stale_external_mount(&target, target_mount),
            "Observed writable supported non-rotational destination matches preview.",
            "Destination mount changed, is unsupported/read-only, unconfirmed or offline.",
        ),
    );
    if report.record_runtime("runtime", runtime_snapshot(uid)) {
        match inspect_tree(&source, uid) {
            Ok(tree) => {
                report.record("source_tree", Ok("Owner-readable ordinary files/directories and literal symlinks observed; no external regular-file hard links detected.".into()));
                report.estimated_copy_bytes = copy_requirement(tree.apparent_bytes, 0);
                let available = ancestor.as_ref().ok().and_then(|p| planner::available(p));
                report.available_bytes = available;
                report.record("capacity", result(
                    available.is_some_and(|free| capacity_fits(tree.apparent_bytes, report.reserve_bytes, free)),
                    "Fresh apparent-byte estimate plus padding and reserve fits observed available bytes.",
                    "Unavailable capacity, estimate overflow or insufficient available bytes for reserve.",
                ));
                report.tree = Some(tree);
            }
            Err(e) => report.record("source_tree", Err(e)),
        }
        let refreshed = storage::read()?;
        report.record(
            "mount_recheck",
            result(
                source_mount == storage::for_path(&refreshed, &source)
                    && target_mount
                        == ancestor
                            .as_ref()
                            .ok()
                            .and_then(|p| storage::for_path(&refreshed, p))
                    && !nested_mount(&refreshed, &source),
                "Source and destination mounts still match after inspection.",
                "Mount identity or nested mounts changed during inspection.",
            ),
        );
        report.record("path_recheck", result(
            source_identity.is_some() && directory_identity(&source) == source_identity
                && parent_identity.is_some() && directory_identity(parent) == parent_identity
                && destination_identity.is_some()
                && ancestor.as_ref().ok().and_then(|p| directory_identity(p)) == destination_identity
                && planner::existing_ancestor(&target).ok().as_ref() == ancestor.as_ref().ok()
                && absent(&target) && absent(&historical),
            "Source, parent and destination ancestor identities still match; proposed paths remain absent.",
            "A relevant directory identity, ancestor or path collision changed during inspection.",
        ));
        report.record_runtime("runtime_recheck", runtime_snapshot(uid));
    } else {
        report.defer(
            "source_tree",
            "Skipped recursive source inspection because a filesystem/identity check failed, the process snapshot failed, or a gaming runtime was observed.",
        );
        report.defer("capacity", "Fresh tree-based estimate deferred.");
    }

    report.defer("transaction", "No write probe, full source consistency check, quota/inode/ACL/xattr/immutable-flag verification, complete runtime exclusion, metadata copy, backup reservation or transaction has been performed. Revalidation is required before any future write.");
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn public_runtime_report_distinguishes_active_unknown_and_observed_absence() {
        let active = runtime_report(Ok(RuntimeObservation {
            active: vec![1],
            unknown: vec![2],
            protected: vec![3],
        }));
        assert_eq!(active.status, RuntimeStatus::Active);
        assert_eq!(active.uninspectable_pids, vec![2]);
        assert!(!active.write_authorized);
        let unknown = runtime_report(Ok(RuntimeObservation {
            active: vec![],
            unknown: vec![2],
            protected: vec![3],
        }));
        assert_eq!(unknown.status, RuntimeStatus::Unverified);
        let absent = runtime_report(Ok(RuntimeObservation::default()));
        assert_eq!(absent.status, RuntimeStatus::NoMatchingProcessObserved);
        assert!(!absent.write_authorized);
        assert_eq!(
            runtime_report(Err("fixture error".into())).status,
            RuntimeStatus::Unverified
        );
    }

    #[test]
    fn runtime_environment_read_bound_refuses_truncation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("environ");
        fs::write(&path, b"SteamAppId=42\0").unwrap();
        assert!(runtime_environment(
            &read_bounded_environment(&path).unwrap()
        ));
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_RUNTIME_ENVIRONMENT + 1)
            .unwrap();
        assert_eq!(
            read_bounded_environment(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn detects_runtime_markers_without_using_environment_values() {
        assert!(runtime_name("steamwebhelper"));
        assert!(runtime_name("wineserver"));
        assert!(runtime_name("pressure-vessel"));
        assert!(!runtime_name("bash"));
        assert!(runtime_environment(b"HOME=/tmp\0STEAM_COMPAT_APP_ID=42\0"));
        assert!(!runtime_environment(b"NOTE=STEAM_COMPAT_APP_ID=42\0"));
    }

    #[test]
    fn blocks_active_runtime_in_proc_fixture() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        let active = proc.join("123");
        fs::create_dir(&active).unwrap();
        fs::write(
            active.join("status"),
            "Name:\tsteam\nState:\tS\nUid:\t1000 1000 1000 1000\n",
        )
        .unwrap();
        assert_eq!(runtime_snapshot_at(proc, 1000).unwrap().active, vec![123]);
        fs::write(
            active.join("status"),
            "Name:\tbash\nState:\tS\nUid:\t1000 1000 1000 1000\n",
        )
        .unwrap();
        fs::write(active.join("environ"), b"SteamAppId=42\0").unwrap();
        assert_eq!(runtime_snapshot_at(proc, 1000).unwrap().active, vec![123]);
        fs::write(active.join("environ"), b"HOME=/tmp\0").unwrap();
        let clear = runtime_snapshot_at(proc, 1000).unwrap();
        assert!(clear.active.is_empty());
        assert!(clear.unknown.is_empty());
    }

    fn protected_session_fixture(proc: &Path) -> (PathBuf, PathBuf) {
        let manager = proc.join("3187");
        let helper = proc.join("3188");
        fs::create_dir(&manager).unwrap();
        fs::create_dir(&helper).unwrap();
        fs::write(
            manager.join("status"),
            "Name:\tsystemd\nState:\tS\nPPid:\t1\nUid:\t1000 1000 1000 1000\n",
        )
        .unwrap();
        fs::write(
            helper.join("status"),
            "Name:\t(sd-pam)\nState:\tS\nPPid:\t3187\nUid:\t1000 1000 1000 1000\n",
        )
        .unwrap();
        for path in [&manager, &helper] {
            fs::write(
                path.join("cgroup"),
                "0::/user.slice/user-1000.slice/user@1000.service/init.scope\n",
            )
            .unwrap();
        }
        fs::write(
            manager.join("cmdline"),
            b"/usr/lib/systemd/systemd\0--user\0",
        )
        .unwrap();
        fs::write(helper.join("cmdline"), b"(sd-pam)\0").unwrap();
        (manager, helper)
    }

    fn denied_environment(_: &Path) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::from(ErrorKind::PermissionDenied))
    }

    #[test]
    fn corroborates_protected_systemd_user_session() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        let (manager, _) = protected_session_fixture(proc);
        let passed = runtime_snapshot_with(proc, 1000, denied_environment).unwrap();
        assert_eq!(passed.protected, vec![3187, 3188]);
        assert!(passed.active.is_empty());
        assert!(passed.unknown.is_empty());

        // A readable environment with Steam markers is never exempted.
        let blocked =
            runtime_snapshot_with(proc, 1000, |_| Ok(b"SteamAppId=42\0".to_vec())).unwrap();
        assert_eq!(blocked.active, vec![3187, 3188]);

        // Process name, parent and command line alone are insufficient.
        fs::write(manager.join("cgroup"), "0::/unrelated.scope\n").unwrap();
        let blocked = runtime_snapshot_with(proc, 1000, denied_environment).unwrap();
        assert_eq!(blocked.unknown, vec![3187, 3188]);
        assert!(blocked.protected.is_empty());
    }

    #[test]
    fn reports_active_and_unknown_processes_even_with_protected_manager() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        let (manager, _) = protected_session_fixture(proc);
        let unknown = proc.join("4000");
        let active = proc.join("4001");
        fs::create_dir(&unknown).unwrap();
        fs::create_dir(&active).unwrap();
        fs::write(
            unknown.join("status"),
            "Name:\tbash\nState:\tS\nUid:\t1000 1000 1000 1000\n",
        )
        .unwrap();
        fs::write(
            active.join("status"),
            "Name:\tsteam\nState:\tS\nUid:\t1000 1000 1000 1000\n",
        )
        .unwrap();
        let blocked = runtime_snapshot_with(proc, 1000, denied_environment).unwrap();
        assert_eq!(blocked.active, vec![4001]);
        assert_eq!(blocked.unknown, vec![4000]);
        assert_eq!(blocked.protected, vec![3187, 3188]);

        // An ENOENT environment from a still-visible PID is not an exit.
        let blocked = runtime_snapshot_at(proc, 1000).unwrap();
        assert_eq!(blocked.unknown, vec![3187, 3188, 4000]);

        // An unexpected command line invalidates the manager and helper exception.
        fs::write(manager.join("cmdline"), b"/tmp/systemd\0--user\0").unwrap();
        let blocked = runtime_snapshot_with(proc, 1000, denied_environment).unwrap();
        assert_eq!(blocked.unknown, vec![3187, 3188, 4000]);
    }

    fn candidate_report() -> PreflightReport {
        PreflightReport {
            schema_version: 2,
            app_id: 999900001,
            name: "fixture".into(),
            library: PathBuf::from("/fixture"),
            status: PreflightStatus::ChecksPassed,
            preview_only: true,
            write_authorized: false,
            plan_decision: "relocation_preview".into(),
            source: None,
            target: None,
            source_mount: None,
            target_mount: None,
            available_bytes: None,
            estimated_copy_bytes: None,
            reserve_bytes: 0,
            tree: None,
            checks: Vec::new(),
        }
    }

    #[test]
    fn allows_read_only_metadata_checks_without_runtime_clearance() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("save"), "fixture").unwrap();
        let uid = fs::metadata(tmp.path()).unwrap().uid();
        let mut report = candidate_report();
        let uncertain = RuntimeObservation {
            unknown: vec![3326, 3490, 3721],
            ..Default::default()
        };
        // The real preflight uses this return value to gate tree observation.
        assert!(report.record_runtime("runtime", Ok(uncertain)));
        assert_eq!(report.status, PreflightStatus::RuntimeUnverified);
        assert_eq!(report.checks[0].state, CheckState::Deferred);
        let tree = inspect_tree(tmp.path(), uid).unwrap();
        assert_eq!(tree.regular_files, 1);
        report.tree = Some(tree);
        report.record("capacity", Ok("observed".into()));
        // Even if the second snapshot is clear, the first uncertainty remains.
        assert!(report.record_runtime("runtime_recheck", Ok(RuntimeObservation::default())));
        assert_eq!(report.status, PreflightStatus::RuntimeUnverified);
        assert!(report.preview_only);
        assert!(!report.write_authorized);
        assert_eq!(
            fs::read_to_string(tmp.path().join("save")).unwrap(),
            "fixture"
        );
    }

    #[test]
    fn hard_blockers_never_allow_tree_inspection_or_are_cleared_by_runtime_review() {
        let mut report = candidate_report();
        report.record("source_mount", Err("changed".into()));
        let uncertain = RuntimeObservation {
            unknown: vec![42],
            ..Default::default()
        };
        assert!(!report.record_runtime("runtime", Ok(uncertain)));
        assert_eq!(report.status, PreflightStatus::Blocked);

        let mut active = candidate_report();
        let observed = RuntimeObservation {
            active: vec![43],
            unknown: vec![42],
            ..Default::default()
        };
        assert!(!active.record_runtime("runtime", Ok(observed)));
        assert_eq!(active.status, PreflightStatus::Blocked);
        assert!(!active.write_authorized);

        let mut unavailable = candidate_report();
        assert!(!unavailable.record_runtime("runtime", Err("proc unavailable".into())));
        assert_eq!(unavailable.status, PreflightStatus::Blocked);
    }

    #[test]
    fn refuses_nested_mount_and_read_only_storage() {
        let mounts = storage::parse(
            "1 0 0:1 / / rw - ext4 /dev/mock rw\n2 1 0:2 / /tmp/prefix/nested ro - ext4 /dev/mock2 rw",
        );
        assert!(mounts[0].writable);
        assert!(!mounts[1].writable);
        assert!(nested_mount(&mounts, Path::new("/tmp/prefix")));
        assert!(!nested_mount(&mounts, Path::new("/tmp/elsewhere")));
        assert!(!eligible_mount(&mounts[1], true));
    }

    #[test]
    fn refuses_special_files() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = std::os::unix::net::UnixListener::bind(tmp.path().join("socket")).unwrap();
        let uid = fs::metadata(tmp.path()).unwrap().uid();
        assert!(inspect_tree(tmp.path(), uid).is_err());
        drop(socket);
    }

    #[test]
    fn ordinary_tree_counts_links_without_following_them() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("prefix");
        fs::create_dir(&source).unwrap();
        fs::create_dir(source.join("pfx")).unwrap();
        fs::write(source.join("pfx/save"), b"save").unwrap();
        fs::hard_link(source.join("pfx/save"), source.join("alias")).unwrap();
        symlink("/", source.join("z:")).unwrap();
        symlink("missing", source.join("dangling")).unwrap();
        let uid = fs::metadata(&source).unwrap().uid();
        let summary = inspect_tree(&source, uid).unwrap();
        assert_eq!(summary.directories, 2);
        assert_eq!(summary.regular_files, 2);
        assert_eq!(summary.symlinks, 2);
        assert_eq!(fs::read(source.join("pfx/save")).unwrap(), b"save");
        assert_eq!(fs::read_link(source.join("z:")).unwrap(), Path::new("/"));
    }

    #[test]
    fn refuses_external_hard_link_and_unreadable_file() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("prefix");
        fs::create_dir(&source).unwrap();
        let save = source.join("save");
        fs::write(&save, b"save").unwrap();
        let outside = tmp.path().join("outside");
        fs::hard_link(&save, &outside).unwrap();
        let uid = fs::metadata(&source).unwrap().uid();
        assert!(inspect_tree(&source, uid).is_err());
        fs::remove_file(outside).unwrap();
        fs::set_permissions(&save, fs::Permissions::from_mode(0o200)).unwrap();
        assert!(inspect_tree(&source, uid).is_err());
        fs::set_permissions(&save, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(inspect_tree(&source, uid).is_ok());
    }

    #[test]
    fn rejects_unsafe_paths_and_capacity_overflow() {
        let tmp = tempfile::tempdir().unwrap();
        let link = tmp.path().join("link");
        symlink(tmp.path(), &link).unwrap();
        assert!(ordinary_directory(&link).is_err());
        assert!(!absent(&link));
        assert!(absent(&tmp.path().join("missing")));
        assert!(overlaps(tmp.path(), &tmp.path().join("child")));
        assert!(!capacity_fits(u64::MAX, 0, u64::MAX));
        let need = copy_requirement(100, 500).unwrap();
        assert!(capacity_fits(100, 500, need));
        assert!(!capacity_fits(100, 500, need - 1));
    }
}
