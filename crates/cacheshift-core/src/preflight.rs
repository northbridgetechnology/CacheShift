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

// Narrow desktop-session corroboration for protected Arch/KDE processes.
// A name alone is never an exemption. Match exact systemd service scope,
// UID, invocation, trusted package location and user-manager ancestry.
fn exact_user_service(path: &Path, uid: u32, slice: &str, service: &str) -> bool {
    let expected = format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/{slice}/{service}");
    fs::read_to_string(path.join("cgroup")).is_ok_and(|v| v.lines().any(|line| line == expected))
}

fn bounded_args(path: &Path) -> Option<Vec<Vec<u8>>> {
    let file = fs::File::open(path.join("cmdline")).ok()?;
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 65536 {
        return None;
    }
    Some(
        bytes
            .split(|b| *b == 0)
            .filter(|a| !a.is_empty())
            .map(|a| a.to_vec())
            .collect(),
    )
}

fn trusted_system_executable(path: &Path, candidates: &[&str]) -> bool {
    let Some(args) = bounded_args(path) else {
        return false;
    };
    let Some(arg) = args.first() else {
        return false;
    };
    let exe = fs::read_link(path.join("exe"));
    candidates.iter().any(|candidate| {
        let trusted = Path::new(candidate);
        let Ok(resolved) = fs::canonicalize(trusted) else {
            return false;
        };
        if !resolved.starts_with("/usr")
            || !fs::metadata(&resolved)
                .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0)
        {
            return false;
        }
        let absolute = arg.as_slice() == candidate.as_bytes();
        let basename = trusted
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes() == arg.as_slice());
        match &exe {
            Ok(actual) => actual == &resolved && (absolute || basename),
            // For protected processes the kernel executable link may itself
            // be denied. Absolute argv0 + exact trusted package and service
            // ancestry is corroboration, not authentication.
            Err(e) if e.kind() == ErrorKind::PermissionDenied => absolute,
            Err(_) => false,
        }
    })
}

// The setuid FUSE helper may be invoked using a bare argv0, while its
// executable link and environment are protected from the real user. Only
// allow that corroboration for the portal's narrowly scoped privileged child.
fn trusted_portal_fuse(path: &Path, candidates: &[&str]) -> bool {
    if candidates != ["/usr/bin/fusermount3"] {
        return false;
    }
    let Ok(package) = fs::canonicalize("/usr/bin/fusermount3") else {
        return false;
    };
    if !package.starts_with("/usr")
        || !fs::metadata(&package)
            .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o4022 == 0o4000)
    {
        return false;
    }
    let Some(args) = bounded_args(path) else {
        return false;
    };
    if !args
        .first()
        .is_some_and(|a| a == b"fusermount3" || a == b"/usr/bin/fusermount3")
    {
        return false;
    }
    match fs::read_link(path.join("exe")) {
        Ok(exe) => exe == package,
        Err(e) => e.kind() == ErrorKind::PermissionDenied,
    }
}

fn portal_mount_observed(proc: &Path, uid: u32) -> bool {
    let target = format!("/run/user/{uid}/doc");
    fs::read_to_string(proc.join("self/mountinfo")).is_ok_and(|raw| {
        // Verify the exact visible document mount, without traversing it.
        let mounts: Vec<_> = storage::parse(&raw)
            .into_iter()
            .filter(|m| m.target == Path::new(&target))
            .collect();
        mounts.len() == 1 && mounts[0].filesystem == "fuse.portal" && mounts[0].source == "portal"
    })
}

fn user_manager_ancestry(proc: &Path, status: &str, uid: u32) -> bool {
    let mut parent = status_field(status, "PPid:").and_then(|s| s.parse::<u32>().ok());
    for _ in 0..8 {
        let Some(pid) = parent else {
            return false;
        };
        if pid <= 1 {
            return false;
        }
        let path = proc.join(pid.to_string());
        let Ok(status) = fs::read_to_string(path.join("status")) else {
            return false;
        };
        if systemd_user_manager(&path, &status, uid) {
            return true;
        }
        if uids(&status) != Some([uid; 4]) {
            return false;
        }
        parent = status_field(&status, "PPid:").and_then(|s| s.parse::<u32>().ok());
    }
    false
}

fn proc_start_time(path: &Path) -> Option<u64> {
    let raw = fs::read_to_string(path.join("stat")).ok()?;
    // Field 2 is parenthesized and may itself contain parentheses.
    raw.rsplit_once(')')?
        .1
        .split_ascii_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

fn protected_desktop_process(
    proc: &Path,
    path: &Path,
    status: &str,
    uid: u32,
    trusted: impl Fn(&Path, &[&str]) -> bool,
) -> bool {
    let Some(start) = proc_start_time(path) else {
        return false;
    };
    let name = status_field(status, "Name:");
    let ids = uids(status);
    let ordinary = ids == Some([uid; 4]) && user_manager_ancestry(proc, status, uid);
    let matched = match name {
        Some("kwin_wayland") => {
            ordinary
                && exact_user_service(path, uid, "session.slice", "plasma-kwin_wayland.service")
                && trusted(path, &["/usr/bin/kwin_wayland"])
        }
        Some("polkit-kde-auth") => {
            ordinary
                && exact_user_service(path, uid, "background.slice", "plasma-polkit-agent.service")
                && trusted(
                    path,
                    &[
                        "/usr/lib/polkit-kde-authentication-agent-1",
                        "/usr/libexec/polkit-kde-authentication-agent-1",
                    ],
                )
        }
        Some("fusermount3") => {
            // A user-associated privileged FUSE helper is not globally exempt.
            // Require the document portal as the direct same-user parent,
            // precise service scope, and the portal's specific mount argument.
            let portal = "xdg-document-portal.service";
            let matching_uid = ids == Some([uid, 0, 0, 0]);
            let mount_arg = format!("/run/user/{uid}/doc");
            let parent = status_field(status, "PPid:").and_then(|v| v.parse::<u32>().ok());
            matching_uid
                && exact_user_service(path, uid, "session.slice", portal)
                && trusted(path, &["/usr/bin/fusermount3"])
                && portal_mount_observed(proc, uid)
                && bounded_args(path)
                    .is_some_and(|args| args.iter().any(|arg| arg == mount_arg.as_bytes()))
                && parent.is_some_and(|pid| {
                    let parent = proc.join(pid.to_string());
                    let Ok(pstatus) = fs::read_to_string(parent.join("status")) else {
                        return false;
                    };
                    uids(&pstatus) == Some([uid; 4])
                        && status_field(&pstatus, "Name:") == Some("xdg-document-po")
                        && exact_user_service(&parent, uid, "session.slice", portal)
                        && trusted(
                            &parent,
                            &[
                                "/usr/lib/xdg-document-portal",
                                "/usr/libexec/xdg-document-portal",
                            ],
                        )
                        && user_manager_ancestry(proc, &pstatus, uid)
                })
        }
        _ => false,
    };
    matched
        && proc_start_time(path) == Some(start)
        && fs::read_to_string(path.join("status")).is_ok_and(|v| {
            uids(&v) == ids
                && status_field(&v, "Name:") == name
                && status_field(&v, "PPid:") == status_field(status, "PPid:")
        })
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
                "Protected systemd/KDE/portal session processes corroborated (PIDs: {:?}); their inaccessible environments were not inspected.",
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
                    && (protected_user_session_process(proc, &path, &status, uid)
                        || protected_desktop_process(
                            proc,
                            &path,
                            &status,
                            uid,
                            |p, candidates| {
                                if candidates == ["/usr/bin/fusermount3"] {
                                    trusted_portal_fuse(p, candidates)
                                } else {
                                    trusted_system_executable(p, candidates)
                                }
                            },
                        )) =>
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SteamShutdownStatus {
    NotRunningObserved,
    ManualReviewRequired,
    RequestSent,
    RequestPending,
    RequestFailed,
}

#[derive(Debug, Serialize)]
pub struct SteamShutdownReport {
    pub schema_version: u32,
    pub status: SteamShutdownStatus,
    pub before: RuntimeCheckReport,
    pub after: RuntimeCheckReport,
    pub detail: String,
    pub write_authorized: bool,
}

// Require an actual same-user native Steam client executable under the
// independently discovered canonical native root. Never invoke the launcher
// merely because a Wine process or an arbitrary process name was observed.
fn client_executable(root: &Path, exe: &Path) -> bool {
    ["ubuntu12_32", "ubuntu12_64", "steamrt64"]
        .iter()
        .any(|dir| exe.starts_with(root.join(dir)))
        && !exe.starts_with(root.join("steamapps"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientProcess {
    pid: u32,
    parent: u32,
    start: u64,
    name: String,
    exe: PathBuf,
    cgroup: String,
}

// This snapshot is separate from the runtime gate: client-only classification
// only controls whether to request normal Steam exit, never apply clearance.
fn client_process(proc: &Path, pid: u32, uid: u32) -> Option<ClientProcess> {
    let path = proc.join(pid.to_string());
    let start = proc_start_time(&path)?;
    let status = fs::read_to_string(path.join("status")).ok()?;
    if uids(&status) != Some([uid; 4]) {
        return None;
    }
    let evidence = ClientProcess {
        pid,
        start,
        parent: status_field(&status, "PPid:")?.parse().ok()?,
        name: status_field(&status, "Name:")?.to_owned(),
        exe: fs::read_link(path.join("exe")).ok()?,
        cgroup: fs::read_to_string(path.join("cgroup")).ok()?,
    };
    if evidence.cgroup.is_empty() || proc_start_time(&path) != Some(start) {
        return None;
    }
    Some(evidence)
}

fn native_steam(root: &Path, process: &ClientProcess) -> bool {
    process.name == "steam"
        && client_executable(root, &process.exe)
        && process.exe.file_name().is_some_and(|n| n == "steam")
}

fn has_game_marker(bytes: &[u8]) -> bool {
    bytes.split(|b| *b == 0).any(|entry| {
        entry.starts_with(b"STEAM_COMPAT_APP_ID=")
            || entry.starts_with(b"STEAM_COMPAT_DATA_PATH=")
            || [b"SteamAppId=".as_slice(), b"SteamGameId=".as_slice()]
                .iter()
                .any(|key| entry.strip_prefix(*key).is_some_and(|v| v != b"0"))
    })
}

fn trusted_client_wrapper(proc: &Path, wrapper: &ClientProcess, uid: u32) -> bool {
    let path = proc.join(wrapper.pid.to_string());
    // This is an executable link in the process's own namespace, not a
    // pathname to launch on the host. Require the exact observed runtime
    // executable and a safe regular mode on its kernel-resolved file.
    wrapper.exe
        == Path::new("/usr/lib/pressure-vessel/from-host/libexec/steam-runtime-tools-0/pv-adverb")
        && fs::metadata(path.join("exe")).is_ok_and(|m| {
            m.is_file()
                && (m.uid() == 0 || m.uid() == uid)
                && m.mode() & 0o022 == 0
                && m.mode() & 0o111 != 0
        })
        && read_bounded_environment(&path.join("environ")).is_ok_and(|e| !has_game_marker(&e))
}

fn client_wrapper_tree(
    proc: &Path,
    root: &Path,
    uid: u32,
    wrapper: &ClientProcess,
    processes: &[ClientProcess],
) -> bool {
    // A client pv-adverb sits between an outer native Steam client and an
    // inner native Steam client. A game pressure-vessel wrapper is NOT
    // allowed merely because it is in Steam's service cgroup.
    if !processes.iter().any(|p| {
        p.parent == wrapper.pid
            && p.cgroup == wrapper.cgroup
            && p.start >= wrapper.start
            && native_steam(root, p)
    }) {
        return false;
    }
    let mut parent = wrapper.parent;
    let mut child_start = wrapper.start;
    for _ in 0..16 {
        if parent <= 1 {
            return false;
        }
        let Some(p) = client_process(proc, parent, uid) else {
            return false;
        };
        if p.cgroup != wrapper.cgroup || p.start > child_start {
            return false;
        }
        if native_steam(root, &p) && processes.contains(&p) {
            return true;
        }
        child_start = p.start;
        parent = p.parent;
    }
    false
}

fn shutdown_client_snapshot(
    proc: &Path,
    root: &Path,
    uid: u32,
    pids: &[u32],
    trust_wrapper: impl Fn(&Path, &ClientProcess, u32) -> bool,
) -> Result<Vec<ClientProcess>, Vec<u32>> {
    let processes: Vec<_> = pids
        .iter()
        .filter_map(|pid| client_process(proc, *pid, uid))
        .collect();
    let unconfirmed: Vec<_> = pids
        .iter()
        .copied()
        .filter(|pid| {
            let Some(process) = processes.iter().find(|p| p.pid == *pid) else {
                return true;
            };
            let ordinary = matches!(
                process.name.as_str(),
                "steam" | "steamwebhelper" | "steam-runtime-l" | "steam-runtime-s"
            ) && client_executable(root, &process.exe);
            !(ordinary
                || (process.name == "pv-adverb"
                    && trust_wrapper(proc, process, uid)
                    && client_wrapper_tree(proc, root, uid, process, &processes)))
        })
        .collect();
    if !unconfirmed.is_empty() {
        return Err(unconfirmed);
    }
    if !processes.iter().any(|p| native_steam(root, p)) {
        return Err(pids.to_vec());
    }
    Ok(processes)
}

/// Send only Steam's normal native shutdown request, with explicit consent.
/// Never signal/kill a process or use an arbitrary executable. No apply.
pub fn request_steam_shutdown(approved: bool) -> Result<SteamShutdownReport, String> {
    use std::{
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };
    if !approved {
        return Err("Explicit --approve-steam-shutdown required. Save and exit games and finish downloads/cloud synchronization first.".into());
    }
    let uid = current_uid()?;
    let before = runtime_check()?;
    let mut state = SteamShutdownStatus::ManualReviewRequired;
    let mut detail = "No confirmed native Steam client or compatibility runtime may still be active. Exit Steam normally in its UI; no command sent.".to_owned();
    if before.status == RuntimeStatus::NoMatchingProcessObserved {
        state = SteamShutdownStatus::NotRunningObserved;
        detail = "No matching runtime observed; no shutdown command sent.".into();
    } else if before.status == RuntimeStatus::Active {
        let inventory = crate::scan(None)?;
        let proc = Path::new("/proc");
        let initial = shutdown_client_snapshot(
            proc,
            &inventory.steam_root,
            uid,
            &before.active_pids,
            trusted_client_wrapper,
        );
        let launcher = Path::new("/usr/bin/steam");
        let trusted_launcher = fs::canonicalize(launcher).is_ok_and(|p| {
            p.starts_with("/usr")
                && fs::metadata(p)
                    .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0)
        });
        // Re-enumerate matching PIDs and their exact process identities just
        // before invoking the launcher. A newly observed game or process
        // churn requires a fresh explicit request.
        let latest = runtime_check()?;
        let repeated = shutdown_client_snapshot(
            proc,
            &inventory.steam_root,
            uid,
            &latest.active_pids,
            trusted_client_wrapper,
        );
        let ready = initial
            .as_ref()
            .is_ok_and(|first| repeated.as_ref() == Ok(first))
            && latest.status == RuntimeStatus::Active
            && trusted_launcher;
        if let Err(pids) = &initial {
            detail = format!("Native client-only shutdown not corroborated (PIDs: {pids:?}); no command sent. Exit Steam normally in its UI.");
        } else if let Err(pids) = &repeated {
            detail = format!("Native client-only recheck not corroborated (PIDs: {pids:?}); no command sent. Exit Steam normally in its UI.");
        } else if !trusted_launcher {
            detail = "Trusted native launcher unavailable; no command sent. Exit Steam normally in its UI.".into();
        } else if !ready {
            detail = "Native client process identities changed during shutdown review; no command sent. Retry after Steam settles or exit normally in its UI.".into();
        }
        if ready {
            match Command::new(launcher)
                .arg("-shutdown")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    let deadline = Instant::now() + Duration::from_secs(8);
                    loop {
                        match child.try_wait() {
                            Ok(Some(status)) => {
                                state = if status.success() {
                                    SteamShutdownStatus::RequestSent
                                } else {
                                    SteamShutdownStatus::RequestFailed
                                };
                                break;
                            }
                            Ok(None) if Instant::now() < deadline => {
                                thread::sleep(Duration::from_millis(200))
                            }
                            Ok(None) => {
                                state = SteamShutdownStatus::RequestPending;
                                break;
                            }
                            Err(_) => {
                                state = SteamShutdownStatus::RequestFailed;
                                break;
                            }
                        }
                    }
                    detail = "Normal native steam -shutdown request attempted. No force termination or automatic restart. A successful launcher exit is not proof that Steam is closed; recheck independently.".into();
                }
                Err(_) => {
                    state = SteamShutdownStatus::RequestFailed;
                    detail =
                        "Native shutdown launcher failed to start; no force termination.".into();
                }
            }
        }
    }
    let after = runtime_check()?;
    Ok(SteamShutdownReport {
        schema_version: 1,
        status: state,
        before,
        after,
        detail,
        write_authorized: false,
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
    fn corroborates_only_exact_desktop_service_uid_and_manager_ancestry() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        protected_session_fixture(proc);
        let path = proc.join("4000");
        fs::create_dir(&path).unwrap();
        let status = "Name:\tkwin_wayland\nState:\tS\nPPid:\t3187\nUid:\t1000 1000 1000 1000\n";
        fs::write(path.join("status"), status).unwrap();
        fs::write(
            path.join("stat"),
            format!("4000 (kwin_wayland) S {} 100", ["0"; 18].join(" ")),
        )
        .unwrap();
        fs::write(path.join("cgroup"), "0::/user.slice/user-1000.slice/user@1000.service/session.slice/plasma-kwin_wayland.service\n").unwrap();
        let trusted = |_: &Path, paths: &[&str]| paths == ["/usr/bin/kwin_wayland"];
        assert!(protected_desktop_process(
            proc, &path, status, 1000, trusted
        ));
        assert!(!protected_desktop_process(
            proc,
            &path,
            status,
            1000,
            |_, _| false
        ));
        fs::write(path.join("cgroup"), "0::/unrelated.scope\n").unwrap();
        assert!(!protected_desktop_process(
            proc, &path, status, 1000, trusted
        ));
        fs::write(path.join("cgroup"), "0::/user.slice/user-1000.slice/user@1000.service/session.slice/plasma-kwin_wayland.service\n").unwrap();
        let changed = status.replace("3187", "9999");
        fs::write(path.join("status"), &changed).unwrap();
        assert!(!protected_desktop_process(
            proc, &path, &changed, 1000, trusted
        ));
    }

    #[test]
    fn portal_helper_requires_exact_mount_and_parent_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        protected_session_fixture(proc);
        let parent = proc.join("3813");
        let helper = proc.join("3825");
        let scope = "0::/user.slice/user-1000.slice/user@1000.service/session.slice/xdg-document-portal.service
";
        for path in [&parent, &helper] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("cgroup"), scope).unwrap();
        }
        fs::create_dir(proc.join("self")).unwrap();
        let mounts = proc.join("self/mountinfo");
        let mount = "52 40 0:44 / /run/user/1000/doc rw,nosuid,nodev - fuse.portal portal rw,user_id=1000,group_id=1000
";
        fs::write(&mounts, mount).unwrap();
        fs::write(
            parent.join("status"),
            "Name:	xdg-document-po
State:	S
PPid:	3187
Uid:	1000 1000 1000 1000
",
        )
        .unwrap();
        let status = "Name:	fusermount3
State:	S
PPid:	3813
Uid:	1000 0 0 0
";
        fs::write(helper.join("status"), status).unwrap();
        fs::write(
            helper.join("stat"),
            format!("3825 (fusermount3) S {} 100", ["0"; 18].join(" ")),
        )
        .unwrap();
        fs::write(
            helper.join("cmdline"),
            b"fusermount3\0--\0/run/user/1000/doc\0",
        )
        .unwrap();
        let trusted = |path: &Path, candidates: &[&str]| {
            (path == helper && candidates == ["/usr/bin/fusermount3"])
                || (path == parent && candidates.contains(&"/usr/lib/xdg-document-portal"))
        };
        assert!(protected_desktop_process(
            proc, &helper, status, 1000, trusted
        ));
        fs::write(&mounts, mount.replace("fuse.portal", "fuse.sshfs")).unwrap();
        assert!(!protected_desktop_process(
            proc, &helper, status, 1000, trusted
        ));
        fs::write(&mounts, mount).unwrap();
        fs::write(
            helper.join("cmdline"),
            b"fusermount3\0--\0/run/user/1000/other\0",
        )
        .unwrap();
        assert!(!protected_desktop_process(
            proc, &helper, status, 1000, trusted
        ));
        fs::write(
            helper.join("cmdline"),
            b"fusermount3\0--\0/run/user/1000/doc\0",
        )
        .unwrap();
        fs::write(
            parent.join("cgroup"),
            "0::/other.scope
",
        )
        .unwrap();
        assert!(!protected_desktop_process(
            proc, &helper, status, 1000, trusted
        ));
        fs::write(parent.join("cgroup"), scope).unwrap();
        let wrong_uid = status.replace("1000 0 0 0", "1000 0 1000 1000");
        fs::write(helper.join("status"), &wrong_uid).unwrap();
        assert!(!protected_desktop_process(
            proc, &helper, &wrong_uid, 1000, trusted
        ));
    }

    #[test]
    fn shutdown_client_wrapper_requires_outer_and_inner_native_steam() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let proc = tmp.path();
        let root = Path::new("/home/test/Steam");
        let scope =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-steam@fixture.service
";
        let make = |pid: u32, parent: u32, name: &str, exe: &Path| {
            let path = proc.join(pid.to_string());
            fs::create_dir(&path).unwrap();
            fs::write(
                path.join("status"),
                format!(
                    "Name:	{name}
State:	S
PPid:	{parent}
Uid:	1000 1000 1000 1000
"
                ),
            )
            .unwrap();
            fs::write(
                path.join("stat"),
                format!("{pid} ({name}) S {} {pid}", ["0"; 18].join(" ")),
            )
            .unwrap();
            fs::write(path.join("cgroup"), scope).unwrap();
            symlink(exe, path.join("exe")).unwrap();
        };
        make(10, 2, "steam", &root.join("steamrt64/steam"));
        make(11, 10, "bwrap", Path::new("/usr/bin/bwrap"));
        make(
            12,
            11,
            "pv-adverb",
            Path::new("/usr/lib/pressure-vessel/from-host/libexec/steam-runtime-tools-0/pv-adverb"),
        );
        make(13, 12, "steam", &root.join("steamrt64/steam"));
        make(
            14,
            13,
            "steamwebhelper",
            &root.join("steamrt64/steamwebhelper"),
        );
        make(
            15,
            13,
            "pv-adverb",
            Path::new("/usr/lib/pressure-vessel/from-host/libexec/steam-runtime-tools-0/pv-adverb"),
        );
        let trust = |_: &Path, _: &ClientProcess, _: u32| true;
        assert!(shutdown_client_snapshot(proc, root, 1000, &[10, 12, 13, 14], trust).is_ok());
        // A game wrapper in the identical cgroup, even with the same binary,
        // lacks the inner native Steam process and must prevent a request.
        assert_eq!(
            shutdown_client_snapshot(proc, root, 1000, &[10, 12, 13, 14, 15], trust).unwrap_err(),
            vec![15]
        );
        assert_eq!(
            shutdown_client_snapshot(proc, root, 1000, &[10, 12, 13, 14], |_, _, _| false)
                .unwrap_err(),
            vec![12]
        );
        fs::write(
            proc.join("11/cgroup"),
            "0::/other.scope
",
        )
        .unwrap();
        assert_eq!(
            shutdown_client_snapshot(proc, root, 1000, &[10, 12, 13, 14], trust).unwrap_err(),
            vec![12]
        );
        fs::write(proc.join("11/cgroup"), scope).unwrap();
        assert!(shutdown_client_snapshot(proc, root, 1000, &[10, 12, 14], trust).is_err());
        assert!(shutdown_client_snapshot(proc, root, 1000, &[10, 12, 13, 14, 999], trust).is_err());
    }

    #[test]
    fn wrapper_marker_check_refuses_game_or_compatibility_ids() {
        assert!(!has_game_marker(
            b"SteamAppId=0\0SteamGameId=0\0HOME=/home/user\0"
        ));
        assert!(has_game_marker(b"SteamAppId=2694490\0"));
        assert!(has_game_marker(b"SteamGameId=\0"));
        assert!(has_game_marker(b"STEAM_COMPAT_DATA_PATH=/example\0"));
        assert!(has_game_marker(b"STEAM_COMPAT_APP_ID=0\0"));
    }

    #[test]
    fn shutdown_requires_consent_before_any_runtime_or_launcher_action() {
        assert!(request_steam_shutdown(false)
            .unwrap_err()
            .contains("approve-steam-shutdown"));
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
