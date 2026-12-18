//! Production-oriented but strictly read-only launch configuration preflight.
//! No observed outcome grants permission to write or establishes exclusion.
use crate::{
    launch_preview::{self, Observation},
    planner, preflight, runtime_check, scan, storage, Check, CheckState, Game, Inventory,
    LaunchPreviewReport, LaunchPreviewStatus, LibraryAvailability, Mount, RuntimeCheckReport,
    RuntimeStatus, ShaderPlanOptions,
};
use serde::Serialize;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

const CONFIG_RESERVE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPreflightStatus {
    NotApplicable,
    Blocked,
    RuntimeUnverified,
    InventoryUnverified,
    ObservedChecksPassed,
}

#[derive(Debug, Serialize)]
pub struct LaunchPreflightReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub status: LaunchPreflightStatus,
    pub preview: Option<LaunchPreviewReport>,
    pub runtime_before: RuntimeCheckReport,
    pub runtime_after: Option<RuntimeCheckReport>,
    pub unavailable_libraries: Vec<PathBuf>,
    pub config_mount: Option<Mount>,
    pub config_available_bytes: Option<u64>,
    pub config_minimum_bytes: Option<u64>,
    pub checks: Vec<Check>,
    pub notes: Vec<String>,
    pub read_only: bool,
    pub write_authorized: bool,
}

impl LaunchPreflightReport {
    fn record(&mut self, code: &'static str, result: Result<String, String>) {
        let (state, detail) = match result {
            Ok(detail) => (CheckState::Passed, detail),
            Err(detail) => (CheckState::Blocked, detail),
        };
        self.checks.push(Check {
            code,
            state,
            detail,
        });
    }

    fn defer(&mut self, code: &'static str, detail: &str) {
        self.checks.push(Check {
            code,
            state: CheckState::Deferred,
            detail: detail.into(),
        });
    }

    fn hard_blocked(&self) -> bool {
        self.checks.iter().any(|c| c.state == CheckState::Blocked)
    }
}

fn result(ok: bool, yes: &str, no: &str) -> Result<String, String> {
    if ok {
        Ok(yes.into())
    } else {
        Err(no.into())
    }
}

fn same_game(a: &Game, b: &Game) -> bool {
    a.app_id == b.app_id
        && a.steam_root == b.steam_root
        && a.library == b.library
        && a.install_dir == b.install_dir
        && a.install_present == b.install_present
}

fn unique_game<'a>(inventory: &'a Inventory, game: &Game) -> Option<&'a Game> {
    let mut matches = inventory.games.iter().filter(|g| g.app_id == game.app_id);
    let observed = matches.next()?;
    (matches.next().is_none() && same_game(game, observed)).then_some(observed)
}

fn same_libraries(a: &Inventory, b: &Inventory) -> bool {
    a.steam_root == b.steam_root
        && a.warnings == b.warnings
        && a.libraries.len() == b.libraries.len()
        && a.libraries.iter().all(|l| {
            b.libraries.iter().any(|r| {
                l.path == r.path
                    && l.resolved_path == r.resolved_path
                    && l.availability == r.availability
                    && l.mount == r.mount
            })
        })
}

fn install_identity(path: &Path) -> Option<(u64, u64)> {
    if planner::existing_ancestor(path).ok().as_deref() != Some(path)
        || fs::canonicalize(path).ok().as_deref() != Some(path)
    {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    meta.is_dir().then_some((meta.dev(), meta.ino()))
}

fn same_preview(a: &LaunchPreviewReport, b: &LaunchPreviewReport) -> bool {
    a.status == LaunchPreviewStatus::PatchVerified
        && b.status == a.status
        && a.app_id == b.app_id
        && a.account == b.account
        && a.assignments == b.assignments
        && a.decisions == b.decisions
        && a.config_bytes_before == b.config_bytes_before
        && a.config_bytes_after == b.config_bytes_after
        && a.existing_launch_field == b.existing_launch_field
        && a.source_reobserved_unchanged
        && b.source_reobserved_unchanged
        && a.outside_scope_unchanged
        && b.outside_scope_unchanged
}

fn config_minimum(before: usize, after: usize) -> Option<u64> {
    let before = u64::try_from(before).ok()?;
    let after = u64::try_from(after).ok()?;
    before
        .checked_add(after)?
        .checked_mul(2)?
        .checked_add(CONFIG_RESERVE)
}

fn config_mount(path: &Path, mounts: &[Mount]) -> Option<Mount> {
    let parent = path.parent()?;
    let file = storage::for_path(mounts, path)?;
    let directory = storage::for_path(mounts, parent)?;
    (file == directory
        && file.writable
        && matches!(file.filesystem.as_str(), "ext4" | "btrfs" | "xfs" | "f2fs")
        && !storage::stale_external_mount(path, Some(file)))
    .then(|| file.clone())
}

fn config_access(path: &Path, observed: &Observation) -> bool {
    if observed.parent.mode() & 0o700 != 0o700 || observed.file.mode() & 0o600 != 0o600 {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    [("-w", path), ("-r", path), ("-w", parent), ("-x", parent)]
        .into_iter()
        .all(|(flag, path)| {
            Command::new("/usr/bin/test")
                .arg(flag)
                .arg(path)
                .status()
                .is_ok_and(|s| s.success())
        })
}

fn record_runtime(report: &mut LaunchPreflightReport, code: &'static str, status: RuntimeStatus) {
    match status {
        RuntimeStatus::Active => report.record(code, Err("Matching Steam/Wine/Proton runtime observed. Exit Steam normally before any future apply.".into())),
        RuntimeStatus::Unverified => report.defer(code, "One or more visible process environments or enumeration results remain unverified."),
        RuntimeStatus::NoMatchingProcessObserved => report.record(code, Ok("No matching same-user runtime observed in this snapshot; this is not exclusive access.".into())),
    }
}

fn classify(
    hard_blocked: bool,
    before: RuntimeStatus,
    after: RuntimeStatus,
    inventory_unverified: bool,
) -> LaunchPreflightStatus {
    if hard_blocked || before == RuntimeStatus::Active || after == RuntimeStatus::Active {
        LaunchPreflightStatus::Blocked
    } else if before == RuntimeStatus::Unverified || after == RuntimeStatus::Unverified {
        LaunchPreflightStatus::RuntimeUnverified
    } else if inventory_unverified {
        LaunchPreflightStatus::InventoryUnverified
    } else {
        LaunchPreflightStatus::ObservedChecksPassed
    }
}

pub fn launch_preflight(
    game: &Game,
    options: ShaderPlanOptions,
) -> Result<LaunchPreflightReport, String> {
    let uid = preflight::current_uid()?;
    let runtime_before = runtime_check()?;
    let fresh = scan(Some(&game.steam_root))?;
    let mut report = LaunchPreflightReport {
        schema_version: 1, app_id: game.app_id, name: game.name.clone(),
        status: LaunchPreflightStatus::Blocked, preview: None, runtime_before, runtime_after: None,
        unavailable_libraries: fresh.libraries.iter().filter(|l| l.availability != LibraryAvailability::Online).map(|l| l.path.clone()).collect(),
        config_mount: None, config_available_bytes: None, config_minimum_bytes: None, checks: vec![],
        notes: vec![
            "Read-only preflight; ordinary reads can update access times. No configuration/cache edits, backup creation, lock files, Steam signals or process termination.".into(),
            "Same-user visible process observations are not an exclusive runtime lock. Uninspectable processes are not clearance; other users, new launches, namespaces and unrecognized runtimes remain possible.".into(),
            "Capacity is advisory: 64 MiB reserve plus twice the combined original and proposed config bytes for future staging/retention. No write probes, allocations, quota/ACL/xattr/flags or crash-durability guarantee.".into(),
            "Unavailable registered libraries or inventory warnings remain unresolved for a future write; this milestone does not implement offline acknowledgements for config transactions.".into(),
            "No outcome authorizes a write. A future transaction must separately implement exclusive coordination, refreshed evidence, durable backups, recovery and approval.".into(),
        ], read_only: true, write_authorized: false,
    };
    let Some(selected) = unique_game(&fresh, game) else {
        report.record(
            "fresh_install",
            Err("Observed app installation changed, disappeared or is not unique.".into()),
        );
        return Ok(report);
    };
    let first = launch_preview::launch_preview(&fresh, selected, options.clone())?;
    report.record(
        "fresh_install",
        Ok("Fresh discovery matched the selected unique app/library/install path.".into()),
    );
    if first.status == LaunchPreviewStatus::NoChangesProposed {
        report.status = LaunchPreflightStatus::NotApplicable;
        report.preview = Some(first);
        report.defer("transaction", "No eligible change; no configuration transaction is needed. Initial runtime observation is informational.");
        return Ok(report);
    }
    if first.status != LaunchPreviewStatus::PatchVerified {
        report.record("patch", Err("No verified in-memory patch; review the preview before further transaction checks.".into()));
        report.preview = Some(first);
        return Ok(report);
    }
    report.record(
        "patch",
        Ok("Fresh scoped in-memory patch verified; not write authorization.".into()),
    );
    let (Some(account), Some(before_bytes), Some(after_bytes)) = (
        first.account,
        first.config_bytes_before,
        first.config_bytes_after,
    ) else {
        report.record(
            "patch_evidence",
            Err("Verified patch did not contain complete account/size evidence.".into()),
        );
        report.preview = Some(first);
        return Ok(report);
    };
    let before = match launch_preview::observe(&selected.steam_root, account, uid) {
        Ok(snapshot) => snapshot,
        Err(reason) => {
            report.record("config_identity", Err(reason.into()));
            report.preview = Some(first);
            return Ok(report);
        }
    };
    let path = selected
        .steam_root
        .join("userdata")
        .join(account.to_string())
        .join("config/localconfig.vdf");
    let install = install_identity(&selected.install_dir);
    report.record(
        "install_identity",
        result(
            install.is_some(),
            "Observed ordinary canonical install directory.",
            "Install directory missing, aliased or unverified.",
        ),
    );
    report.record(
        "config_access",
        result(
            config_access(&path, &before),
            "Owner mode and effective access checks observed; no write probe.",
            "Configuration or directory owner/effective access insufficient.",
        ),
    );
    let mounts = storage::read().unwrap_or_default();
    let mount = config_mount(&path, &mounts);
    report.config_mount = mount.clone();
    report.record(
        "config_mount",
        result(
            mount.is_some(),
            "Config file and parent share a supported observed writable mount.",
            "Configuration mount unsupported, read-only, crossed or unverified.",
        ),
    );
    let minimum = config_minimum(before_bytes, after_bytes);
    let available = planner::available(&path);
    report.config_minimum_bytes = minimum;
    report.config_available_bytes = available;
    report.record(
        "config_capacity",
        result(
            minimum
                .zip(available)
                .is_some_and(|(required, free)| free >= required),
            "Observed configuration-volume headroom meets advisory staging reserve.",
            "Configuration-volume capacity or reserve is insufficient/unverified.",
        ),
    );
    let inventory_unverified =
        !report.unavailable_libraries.is_empty() || !fresh.warnings.is_empty();
    if inventory_unverified {
        report.defer("inventory", "Registered unavailable libraries or inventory warnings mean complete installation observation remains unverified.");
    } else {
        report.record(
            "inventory",
            Ok("All observed registered libraries online with no discovery warnings.".into()),
        );
    }
    let runtime_status = report.runtime_before.status;
    record_runtime(&mut report, "runtime_before", runtime_status);

    // Rerun fresh discovery and the complete pure preview independently,
    // even when runtime is active or storage diagnostics otherwise block.
    let refreshed = scan(Some(&game.steam_root))?;
    report.record(
        "inventory_recheck",
        result(
            same_libraries(&fresh, &refreshed),
            "Registered library availability and mount observations unchanged.",
            "Registered libraries, mounts or discovery warnings changed.",
        ),
    );
    if let Some(current) = unique_game(&refreshed, selected) {
        let final_preview = launch_preview::launch_preview(&refreshed, current, options)?;
        report.record(
            "patch_recheck",
            result(
                same_preview(&first, &final_preview),
                "Fresh in-memory patch decisions, account, sizes and assignments match.",
                "Fresh patch evidence changed or became unverified.",
            ),
        );
        report.record(
            "install_recheck",
            result(
                install.is_some() && install == install_identity(&current.install_dir),
                "Install directory identity reobserved.",
                "Install directory identity changed or is unverified.",
            ),
        );
    } else {
        report.record(
            "patch_recheck",
            Err("App installation changed or became ambiguous.".into()),
        );
    }
    let after = launch_preview::observe(&selected.steam_root, account, uid);
    report.record(
        "config_recheck",
        result(
            after.as_ref().is_ok_and(|a| {
                launch_preview::same_observation(&before, a) && config_access(&path, a)
            }),
            "Complete observed configuration bytes and metadata match; access reobserved.",
            "Configuration bytes, metadata, identity or access changed or became unverified.",
        ),
    );
    let new_mounts = storage::read().unwrap_or_default();
    report.record(
        "storage_recheck",
        result(
            mount.is_some()
                && mount == config_mount(&path, &new_mounts)
                && minimum
                    .zip(planner::available(&path))
                    .is_some_and(|(required, free)| free >= required),
            "Config mount and advisory capacity reobserved.",
            "Config mount or available capacity changed or became unverified.",
        ),
    );
    let runtime_after = runtime_check()?;
    record_runtime(&mut report, "runtime_after", runtime_after.status);
    report.status = classify(
        report.hard_blocked(),
        runtime_status,
        runtime_after.status,
        inventory_unverified,
    );
    report.runtime_after = Some(runtime_after);
    report.preview = Some(first);
    report.defer("transaction", "Actual runtime exclusion, transaction locks, source/config metadata fidelity, durable journal, backup reservations, crash reconciliation and explicit apply approval are not implemented here.");
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_never_treats_runtime_uncertainty_as_passed() {
        use LaunchPreflightStatus::*;
        use RuntimeStatus::*;
        assert_eq!(
            classify(false, Active, NoMatchingProcessObserved, false),
            Blocked
        );
        assert_eq!(
            classify(false, NoMatchingProcessObserved, Active, false),
            Blocked
        );
        assert_eq!(
            classify(
                true,
                NoMatchingProcessObserved,
                NoMatchingProcessObserved,
                false
            ),
            Blocked
        );
        assert_eq!(
            classify(false, Unverified, NoMatchingProcessObserved, false),
            RuntimeUnverified
        );
        assert_eq!(
            classify(false, NoMatchingProcessObserved, Unverified, true),
            RuntimeUnverified
        );
        assert_eq!(
            classify(
                false,
                NoMatchingProcessObserved,
                NoMatchingProcessObserved,
                true
            ),
            InventoryUnverified
        );
        assert_eq!(
            classify(
                false,
                NoMatchingProcessObserved,
                NoMatchingProcessObserved,
                false
            ),
            ObservedChecksPassed
        );
    }

    #[test]
    fn config_headroom_checked_arithmetic_and_reserve() {
        assert_eq!(config_minimum(100, 200), Some(CONFIG_RESERVE + 600));
        if usize::BITS == 64 {
            assert_eq!(config_minimum(usize::MAX, usize::MAX), None);
        }
    }

    fn mount(id: u64, target: &str, writable: bool) -> Mount {
        Mount {
            id,
            device: "1:1".into(),
            target: target.into(),
            source: "/dev/fixture".into(),
            filesystem: "ext4".into(),
            rotational: Some(true),
            writable,
        }
    }

    #[test]
    fn config_mount_refuses_readonly_crossed_and_stale_external() {
        let path = Path::new("/config/localconfig.vdf");
        assert_eq!(config_mount(path, &[mount(1, "/", true)]).unwrap().id, 1);
        assert!(config_mount(path, &[mount(1, "/", false)]).is_none());
        assert!(config_mount(
            path,
            &[
                mount(1, "/", true),
                mount(2, "/config/localconfig.vdf", true)
            ]
        )
        .is_none());
        assert!(config_mount(
            Path::new("/run/media/fixture/localconfig.vdf"),
            &[mount(1, "/", true)]
        )
        .is_none());
    }
}
