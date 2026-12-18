//! Live read-only launch patch preview. Never expose configuration bytes,
//! unrelated settings, launch strings or write-capable plan artifacts.
use crate::{
    launch, planner, preflight, shader_plan, Game, GraphicsBackend, Inventory, Profile, ShaderPlan,
    ShaderPlanOptions,
};
use rustix::fs::{open, openat, Mode, OFlags};
use serde::Serialize;
use std::{
    fs::{self, File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const CONFIG: &str = "localconfig.vdf";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPreviewStatus {
    NoChangesProposed,
    PatchVerified,
    ReviewRequired,
    ObservationChanged,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LaunchAssignment {
    pub variable: String,
    pub path: PathBuf,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LaunchDecision {
    pub component: String,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct LaunchPreviewReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub account: Option<u64>,
    pub status: LaunchPreviewStatus,
    pub reason: String,
    pub assignments: Vec<LaunchAssignment>,
    pub decisions: Vec<LaunchDecision>,
    pub config_bytes_before: Option<usize>,
    pub config_bytes_after: Option<usize>,
    pub existing_launch_field: Option<bool>,
    pub outside_scope_unchanged: bool,
    pub source_reobserved_unchanged: bool,
    pub read_only: bool,
    pub write_authorized: bool,
    pub notes: Vec<String>,
}

pub(crate) struct Observation {
    pub(crate) parent: Metadata,
    pub(crate) file: Metadata,
    pub(crate) text: String,
}

fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn same_stamp(a: &Metadata, b: &Metadata) -> bool {
    same_identity(a, b)
        && a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.mode() == b.mode()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

pub(crate) fn same_observation(a: &Observation, b: &Observation) -> bool {
    same_identity(&a.parent, &b.parent) && same_stamp(&a.file, &b.file) && a.text == b.text
}

fn check_parent(meta: &Metadata, uid: u32) -> Result<(), &'static str> {
    if !meta.is_dir() {
        return Err("Account config directory is not an ordinary directory.");
    }
    if meta.uid() != uid {
        return Err("Account config directory is not owned by the invoking user.");
    }
    if meta.mode() & 0o022 != 0 {
        return Err("Account config directory is writable by group or others.");
    }
    Ok(())
}

fn check_file(meta: &Metadata, uid: u32, parent: &Metadata) -> Result<(), &'static str> {
    if !meta.is_file() {
        return Err("Account configuration is not an ordinary regular file.");
    }
    if meta.uid() != uid {
        return Err("Account configuration is not owned by the invoking user.");
    }
    if meta.nlink() != 1 {
        return Err("Account configuration has an unexpected hard-link count.");
    }
    if meta.mode() & 0o7022 != 0 || meta.mode() & 0o400 == 0 {
        return Err("Account configuration has unsafe permissions or lacks owner read access.");
    }
    if meta.dev() != parent.dev() {
        return Err("Account configuration crosses a filesystem boundary.");
    }
    if meta.len() > MAX_BYTES {
        return Err("Account configuration exceeds the bounded read limit.");
    }
    Ok(())
}

pub(crate) fn observe(root: &Path, account: u64, uid: u32) -> Result<Observation, &'static str> {
    let parent_path = root
        .join("userdata")
        .join(account.to_string())
        .join("config");
    let file_path = parent_path.join(CONFIG);
    let unverified = "Account configuration could not be opened, read or reobserved.";
    if planner::existing_ancestor(&parent_path).ok().as_ref() != Some(&parent_path) {
        return Err("Account config directory is missing or has an unsafe ancestor.");
    }
    let parent = fs::symlink_metadata(&parent_path).map_err(|_| unverified)?;
    check_parent(&parent, uid)?;
    let directory = File::from(
        open(
            &parent_path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| unverified)?,
    );
    let opened = directory.metadata().map_err(|_| unverified)?;
    check_parent(&opened, uid)?;
    if !same_identity(&parent, &opened) {
        return Err("Account config directory identity changed during open.");
    }
    let named = fs::symlink_metadata(&file_path).map_err(|_| unverified)?;
    check_file(&named, uid, &parent)?;
    let mut file = File::from(
        openat(
            &directory,
            CONFIG,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| unverified)?,
    );
    let before = file.metadata().map_err(|_| unverified)?;
    check_file(&before, uid, &parent)?;
    if !same_stamp(&named, &before) {
        return Err("Account configuration identity or metadata changed during open.");
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unverified)?;
    let after = file.metadata().map_err(|_| unverified)?;
    let named_after = fs::symlink_metadata(&file_path).map_err(|_| unverified)?;
    let parent_after = fs::symlink_metadata(&parent_path).map_err(|_| unverified)?;
    if bytes.len() as u64 != before.len()
        || !same_stamp(&before, &after)
        || !same_stamp(&before, &named_after)
        || !same_identity(&parent, &parent_after)
        || check_parent(&parent_after, uid).is_err()
        || planner::existing_ancestor(&parent_path).ok().as_ref() != Some(&parent_path)
    {
        return Err("Account configuration or its directory changed during observation.");
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "Account configuration is not supported UTF-8 text.")?;
    Ok(Observation {
        parent,
        file: before,
        text,
    })
}

// Capacity byte counts can fluctuate; compare the actual eligibility decisions,
// selected account, paths and mount/reserve evidence rather than volatile sizes.
fn same_plan(a: &ShaderPlan, b: &ShaderPlan) -> bool {
    a.account == b.account
        && a.nvidia_driver_observed == b.nvidia_driver_observed
        && a.destination.root == b.destination.root
        && a.destination.status == b.destination.status
        && a.destination.mount == b.destination.mount
        && a.destination.reserve_bytes == b.destination.reserve_bytes
        && a.steps.len() == b.steps.len()
        && a.steps.iter().zip(&b.steps).all(|(x, y)| {
            x.component == y.component
                && x.status == y.status
                && x.configured_path == y.configured_path
                && x.observed_mount == y.observed_mount
                && x.variable == y.variable
                && x.proposed_path == y.proposed_path
        })
}

fn selected_review(plan: &ShaderPlan) -> bool {
    if plan.profile == Profile::Conservative {
        return false;
    }
    plan.steps.iter().any(|step| {
        let selected = match step.component.as_str() {
            "NVIDIA driver cache" => plan.nvidia_requested,
            "VKD3D-Proton cache" => plan.user_declared_backend == GraphicsBackend::Vkd3d,
            "DXVK shader cache" => plan.user_declared_backend == GraphicsBackend::DxvkShader,
            "DXVK legacy state cache" => plan.user_declared_backend == GraphicsBackend::DxvkLegacy,
            _ => false,
        };
        selected
            && !matches!(
                step.status.as_str(),
                "preserve_existing_fast" | "preserve_disabled" | "private_path_candidate"
            )
    })
}

fn finish(report: &mut LaunchPreviewReport, status: LaunchPreviewStatus, reason: &str) {
    report.status = status;
    report.reason = reason.into();
}

// Private bytes never enter a serializable or public preview report.
pub(crate) struct LaunchMaterial {
    pub(crate) source: Observation,
    pub(crate) proposed: String,
    pub(crate) destination: crate::ShaderTarget,
}

pub fn launch_preview(
    inventory: &Inventory,
    game: &Game,
    options: ShaderPlanOptions,
) -> Result<LaunchPreviewReport, String> {
    preview_with_material(inventory, game, options).map(|(report, _)| report)
}

pub(crate) fn preview_with_material(
    inventory: &Inventory,
    game: &Game,
    options: ShaderPlanOptions,
) -> Result<(LaunchPreviewReport, Option<LaunchMaterial>), String> {
    let uid = preflight::current_uid()?;
    let mut report = LaunchPreviewReport {
        schema_version: 1, app_id: game.app_id, name: game.name.clone(), account: None,
        status: LaunchPreviewStatus::ReviewRequired, reason: String::new(),
        assignments: vec![], decisions: vec![], config_bytes_before: None, config_bytes_after: None,
        existing_launch_field: None, outside_scope_unchanged: false, source_reobserved_unchanged: false,
        read_only: true, write_authorized: false,
        notes: vec![
            "Only eligible path assignments are shown, never raw launch options, complete config contents, other apps' values or a shell command.".into(),
            "The patch exists in memory only; the complete source is reobserved and the selected account and plan decisions are compared. Reads may update access times.".into(),
            "Offline libraries are not inspected; observations are not a lock, write clearance, runtime compatibility proof or durable transaction plan.".into(),
            "No Steam shutdown, directory/cache creation, backups, config edits, prefix moves or recovery actions.".into(),
        ],
    };
    if game.steam_root != inventory.steam_root
        || inventory
            .games
            .iter()
            .filter(|g| g.app_id == game.app_id)
            .count()
            != 1
    {
        report.reason = "AppID is not unique in the observed Steam installation; account launch settings apply per app, not per library.".into();
        return Ok((report, None));
    }
    let initial = shader_plan(inventory, game, options.clone())?;
    report.account = initial.account;
    report.decisions = initial
        .steps
        .iter()
        .map(|s| LaunchDecision {
            component: s.component.clone(),
            status: s.status.clone(),
        })
        .collect();
    let Some(account) = initial.account else {
        report.reason = "No uniquely selected account-scoped configuration; select an account or review manually.".into();
        return Ok((report, None));
    };
    let before = match observe(&game.steam_root, account, uid) {
        Ok(value) => value,
        Err(reason) => {
            report.reason = reason.into();
            return Ok((report, None));
        }
    };
    let fresh = shader_plan(inventory, game, options)?;
    if !same_plan(&initial, &fresh) {
        finish(
            &mut report,
            LaunchPreviewStatus::ObservationChanged,
            "Recommendation or selected account changed during observation; no patch returned.",
        );
        return Ok((report, None));
    }
    let review = selected_review(&fresh);
    let mut proposals = Vec::new();
    if !review {
        for step in &fresh.steps {
            if step.status == "private_path_candidate" {
                let (Some(variable), Some(path)) = (&step.variable, &step.proposed_path) else {
                    report.reason = "Incomplete recommendation; manual review required.".into();
                    return Ok((report, None));
                };
                proposals.push((variable.as_str(), path.as_path()));
            }
        }
    }
    let patch = match launch::preview_config(&before.text, game.app_id, &proposals) {
        Ok(patch) => patch,
        Err(_) => {
            report.reason = "Scoped field or literal syntax unsupported, ambiguous or conflicts with the requested change; no patch returned.".into();
            return Ok((report, None));
        }
    };
    match observe(&game.steam_root, account, uid) {
        Ok(after) if same_observation(&before, &after) => {}
        _ => {
            finish(&mut report, LaunchPreviewStatus::ObservationChanged, "Account configuration changed or became unverified during preview; no patch returned.");
            return Ok((report, None));
        }
    }
    report.config_bytes_before = Some(before.text.len());
    report.existing_launch_field = Some(patch.field_existed);
    report.source_reobserved_unchanged = true;
    if review {
        report.reason =
            "One or more explicitly requested layers need review; no partial patch returned."
                .into();
        return Ok((report, None));
    }
    report.config_bytes_after = Some(patch.text.len());
    report.outside_scope_unchanged = true;
    if proposals.is_empty() {
        finish(
            &mut report,
            LaunchPreviewStatus::NoChangesProposed,
            "No eligible new assignments; preserve existing configuration.",
        );
    } else {
        report.assignments = proposals
            .iter()
            .map(|(variable, path)| LaunchAssignment {
                variable: (*variable).into(),
                path: (*path).to_owned(),
            })
            .collect();
        finish(&mut report, LaunchPreviewStatus::PatchVerified, "In-memory scoped patch reparsed successfully; outside-scope bytes were unchanged and source was reobserved.");
    }
    let material = if report.status == LaunchPreviewStatus::PatchVerified {
        Some(LaunchMaterial {
            source: before,
            proposed: patch.text,
            destination: fresh.destination,
        })
    } else {
        None
    };
    Ok((report, material))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const APP: u32 = 12345;
    const ROOT: &str = r#""UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
        "999" { "LaunchOptions" "SECRET=synthetic %command%" "Name" "Café" }
        "12345" { // a comment with } braces
            "Other" "untouched"
            "LaunchOptions" "env __GL_SHADER_DISK_CACHE=1 %command% --name \"argument\""
        }
    } } } } }"#;
    const FIELDS: [&str; 7] = [
        "UserLocalConfigStore",
        "Software",
        "Valve",
        "Steam",
        "apps",
        "12345",
        "LaunchOptions",
    ];

    #[test]
    fn shared_patch_can_insert_two_paths_without_touching_other_bytes() {
        let root = format!("\u{feff}{}", ROOT.replace('\n', "\r\n"));
        let assignments = [
            (launch::NVIDIA_PATH, Path::new("/new/cache/nvidia")),
            (
                launch::VKD3D_PATH,
                Path::new("/new/cache with spaces/vkd3d"),
            ),
        ];
        let patch = launch::preview_config(&root, APP, &assignments).unwrap();
        let (old, a) = crate::keyvalues::quoted_field(&root, &FIELDS).unwrap();
        let (new, b) = crate::keyvalues::quoted_field(&patch.text, &FIELDS).unwrap();
        assert!(patch.field_existed);
        assert_eq!(&root[..a.start], &patch.text[..b.start]);
        assert_eq!(&root[a.end..], &patch.text[b.end..]);
        assert!(new.starts_with("env VKD3D_SHADER_CACHE_PATH=\"/new/cache with spaces/vkd3d\" __GL_SHADER_DISK_CACHE_PATH=\"/new/cache/nvidia\" "));
        assert!(new.ends_with(old.strip_prefix("env ").unwrap()));
        assert!(launch::preview_config(&patch.text, APP, &assignments).is_err());
    }

    #[test]
    fn missing_field_in_existing_app_inserts_only_new_field_and_preserves_noop() {
        let root = ROOT.replace(
            r#""LaunchOptions" "env __GL_SHADER_DISK_CACHE=1 %command% --name \"argument\"""#,
            "",
        );
        let noop = launch::preview_config(&root, APP, &[]).unwrap();
        assert!(!noop.field_existed);
        assert_eq!(noop.text, root);
        let patch =
            launch::preview_config(&root, APP, &[(launch::VKD3D_PATH, Path::new("/new/cache"))])
                .unwrap();
        let (_, span) = crate::keyvalues::field_edit_span(&root, &FIELDS).unwrap();
        let extra = patch.text.len() - root.len();
        assert!(!patch.field_existed && span.is_empty());
        assert_eq!(&patch.text[..span.start], &root[..span.start]);
        assert_eq!(&patch.text[span.start + extra..], &root[span.start..]);
        assert_eq!(
            crate::keyvalues::quoted_field(&patch.text, &FIELDS)
                .unwrap()
                .0,
            "VKD3D_SHADER_CACHE_PATH=\"/new/cache\" %command%"
        );
    }

    #[test]
    fn no_creation_of_missing_or_ambiguous_app_or_malformed_field() {
        let edits = [(launch::VKD3D_PATH, Path::new("/cache"))];
        for root in [
            ROOT.replace("\"12345\"", "\"54321\""),
            ROOT.replace("\"12345\" {", "\"12345\" {} \"12345\" {"),
            ROOT.replace(
                "\"LaunchOptions\" \"env",
                "\"LaunchOptions\" \"extra\" \"LaunchOptions\" \"env",
            ),
            ROOT.replace("\"LaunchOptions\" \"env", "\"LaunchOptions\" env"),
            ROOT.replace("env __GL_SHADER_DISK_CACHE=1", "SECRET=example"),
            ROOT.replace("env __GL_SHADER_DISK_CACHE=1", "VKD3D_SHADER_CACHE_PATH=0"),
        ] {
            assert!(launch::preview_config(&root, APP, &edits).is_err());
        }
    }

    #[test]
    fn observes_owned_config_and_detects_content_and_inode_change() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let parent = root.join("userdata/123/config");
        fs::create_dir_all(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        let file = parent.join(CONFIG);
        fs::write(&file, ROOT).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let uid = fs::metadata(&file).unwrap().uid();
        let before = observe(&root, 123, uid).unwrap();
        assert!(same_observation(
            &before,
            &observe(&root, 123, uid).unwrap()
        ));
        fs::write(&file, ROOT.replace("untouched", "changed")).unwrap();
        assert!(!same_observation(
            &before,
            &observe(&root, 123, uid).unwrap()
        ));
        fs::rename(&file, parent.join("retained")).unwrap();
        fs::write(&file, ROOT).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!same_observation(
            &before,
            &observe(&root, 123, uid).unwrap()
        ));
    }

    #[test]
    fn reports_unsafe_directory_permissions_without_reading_config_values() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let parent = root.join("userdata/123/config");
        fs::create_dir_all(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o777)).unwrap();
        let file = parent.join(CONFIG);
        fs::write(&file, ROOT).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let uid = fs::metadata(&file).unwrap().uid();
        assert_eq!(
            observe(&root, 123, uid).err(),
            Some("Account config directory is writable by group or others.")
        );
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(observe(&root, 123, uid).is_ok());
    }

    #[test]
    fn refuses_symlink_hardlink_open_permissions_and_oversized_config() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let parent = root.join("userdata/123/config");
        fs::create_dir_all(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        let file = parent.join(CONFIG);
        let external = root.join("external");
        fs::write(&external, ROOT).unwrap();
        fs::set_permissions(&external, fs::Permissions::from_mode(0o600)).unwrap();
        let uid = fs::metadata(&external).unwrap().uid();
        std::os::unix::fs::symlink(&external, &file).unwrap();
        assert!(observe(&root, 123, uid).is_err());
        fs::remove_file(&file).unwrap();
        fs::hard_link(&external, &file).unwrap();
        assert!(observe(&root, 123, uid).is_err());
        fs::remove_file(&file).unwrap();
        fs::write(&file, ROOT).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(observe(&root, 123, uid).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(observe(&root, 123, uid).is_err());
    }
}
