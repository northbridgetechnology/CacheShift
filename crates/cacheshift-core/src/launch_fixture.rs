//! Generated, disposable configuration edits only. No existing Steam file or
//! user-supplied launch string can be passed to this write-capable harness.
mod preparation;

pub use preparation::{
    inspect_launch_preparation, run_launch_preparation_fixture, LaunchPreparationReport,
    LaunchPreparationStatus, LaunchPreparationStop,
};

use crate::{keyvalues, launch, planner, preflight};
use rustix::fs::{open, openat, renameat_with, Mode, OFlags, RenameFlags};
use serde::Serialize;
use std::{
    fs::{self, File, Metadata, Permissions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const ACTIVE: &str = "localconfig.vdf";
const BACKUP: &str = "original.backup.vdf";
const APPLY: &str = "apply.exchange.vdf";
const RESTORE: &str = "restore.exchange.vdf";
const CONFLICT: &str = "external-edit.exchange.vdf";
const MAX: u64 = 8 * 1024 * 1024;
const APP_ID: u32 = 999900001;
const FIELD: [&str; 7] = [
    "UserLocalConfigStore",
    "Software",
    "Valve",
    "Steam",
    "apps",
    "999900001",
    "LaunchOptions",
];

// Synthetic data includes other applications, comments, escapes and Unicode.
// The fixed cache path is fake and is never created or used.
const ORIGINAL: &str = r#""UserLocalConfigStore"
{
    "Software" { "Valve" { "Steam" { "apps" {
        // Preserve the neighboring app, including its launch settings.
        "999900002" { "LaunchOptions" "SECRET=fixture %command%" "Name" "Café" }
        "999900001" {
            "LaunchOptions" "env __GL_SHADER_DISK_CACHE=1 __GL_SHADER_DISK_CACHE_SIZE=21474836480 %command% --name \"test argument\""
            "Unrelated" "C:\\Games\\Example"
        }
    } } } }
}
"#;

#[derive(Debug, Clone, Copy)]
pub enum LaunchFixtureScenario {
    RoundTrip,
    AfterBackup,
    AfterApply,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchFixtureStatus {
    Restored,
    BackupOnly,
    AppliedOnly,
    ConflictRetained,
}

#[derive(Debug, Serialize)]
pub struct LaunchFixtureReport {
    pub schema_version: u32,
    pub workspace: PathBuf,
    pub fixture_app_id: u32,
    pub status: LaunchFixtureStatus,
    pub backup_verified: bool,
    pub scoped_edit_verified: bool,
    pub applied_verified: bool,
    pub restored_exact_bytes: bool,
    pub conflicting_edit_preserved: bool,
    pub notes: Vec<String>,
}

fn edited_config(original: &str, key: &str, path: &Path) -> Result<String, String> {
    let patch = launch::preview_config(original, APP_ID, &[(key, path)])?;
    if !patch.field_existed {
        return Err("fixture expected an existing quoted launch field".into());
    }
    Ok(patch.text)
}

fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn same_stamp(a: &Metadata, b: &Metadata) -> bool {
    same_identity(a, b)
        && a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.mode() == b.mode()
        && a.len() == b.len()
        && a.nlink() == b.nlink()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

struct Observed {
    metadata: Metadata,
    bytes: Vec<u8>,
}

struct Workspace {
    path: PathBuf,
    parent: PathBuf,
    parent_meta: Metadata,
    directory: File,
    uid: u32,
}

fn private_directory(meta: &Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o7777 == 0o700
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Workspace {
    fn new(parent: &Path) -> Result<Self, String> {
        Self::new_with_prefix(parent, "cacheshift-launch.")
    }

    fn new_with_prefix(parent: &Path, prefix: &str) -> Result<Self, String> {
        let uid = preflight::current_uid()?;
        if planner::existing_ancestor(parent)? != parent
            || fs::canonicalize(parent).map_err(error)? != parent
        {
            return Err("Select an existing canonical, private fixture parent".into());
        }
        let parent_meta = fs::symlink_metadata(parent).map_err(error)?;
        if !private_directory(&parent_meta, uid) {
            return Err("Fixture parent must be owned by the invoking user with mode 0700".into());
        }
        let path = tempfile::Builder::new()
            .prefix(prefix)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .map_err(error)?
            .keep();
        let outcome = (|| {
            let directory = File::from(
                open(
                    &path,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(error)?,
            );
            let result = Self {
                path: path.clone(),
                parent: parent.to_owned(),
                parent_meta,
                directory,
                uid,
            };
            result.guard()?;
            Ok(result)
        })();
        outcome.map_err(|e: String| format!("{e}; workspace retained: {}", path.display()))
    }

    fn guard(&self) -> Result<(), String> {
        let parent = fs::symlink_metadata(&self.parent).map_err(error)?;
        let current = fs::symlink_metadata(&self.path).map_err(error)?;
        let opened = self.directory.metadata().map_err(error)?;
        if !private_directory(&parent, self.uid)
            || !same_identity(&parent, &self.parent_meta)
            || !private_directory(&current, self.uid)
            || !same_identity(&current, &opened)
            || parent.dev() != opened.dev()
        {
            return Err("fixture parent/workspace identity, ownership or privacy changed".into());
        }
        Ok(())
    }

    fn check_file(&self, meta: &Metadata) -> Result<(), String> {
        if !meta.is_file()
            || meta.uid() != self.uid
            || meta.mode() & 0o7777 != 0o600
            || meta.nlink() != 1
            || meta.len() > MAX
            || meta.dev() != self.directory.metadata().map_err(error)?.dev()
        {
            return Err(
                "unexpected fixture file type, ownership, mode, links, size or device".into(),
            );
        }
        Ok(())
    }

    fn read(&self, name: &str) -> Result<Observed, String> {
        self.guard()?;
        let mut file = File::from(
            openat(
                &self.directory,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(error)?,
        );
        let metadata = file.metadata().map_err(error)?;
        self.check_file(&metadata)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        let after = file.metadata().map_err(error)?;
        if bytes.len() as u64 != metadata.len() || !same_stamp(&metadata, &after) {
            return Err("fixture file changed during read".into());
        }
        self.guard()?;
        Ok(Observed { metadata, bytes })
    }

    fn create(&self, name: &str, bytes: &[u8]) -> Result<Observed, String> {
        self.guard()?;
        if bytes.len() as u64 > MAX {
            return Err("fixture file exceeds bound".into());
        }
        let mut file = File::from(
            openat(
                &self.directory,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(error)?,
        );
        self.check_file(&file.metadata().map_err(error)?)?;
        file.write_all(bytes).map_err(error)?;
        file.sync_all().map_err(error)?;
        self.directory.sync_all().map_err(error)?;
        let observed = self.read(name)?;
        if observed.bytes != bytes
            || !same_identity(&observed.metadata, &file.metadata().map_err(error)?)
        {
            return Err("fixture file did not verify after creation".into());
        }
        Ok(observed)
    }

    fn exchange(
        &self,
        stage_name: &str,
        expected: &Observed,
        staged: &Observed,
    ) -> Result<Observed, String> {
        self.guard()?;
        let current = self.read(ACTIVE)?;
        let pending = self.read(stage_name)?;
        if !same_stamp(&current.metadata, &expected.metadata)
            || current.bytes != expected.bytes
            || !same_stamp(&pending.metadata, &staged.metadata)
            || pending.bytes != staged.bytes
        {
            return Err("fixture conflict before exchange; no exchange performed".into());
        }
        // EXCHANGE never drops either directory entry. No replacing-rename
        // fallback. Verify both identities and contents after the exchange.
        renameat_with(
            &self.directory,
            ACTIVE,
            &self.directory,
            stage_name,
            RenameFlags::EXCHANGE,
        )
        .map_err(error)?;
        self.directory.sync_all().map_err(error)?;
        let active = self.read(ACTIVE)?;
        let retired = self.read(stage_name)?;
        if !same_identity(&active.metadata, &staged.metadata)
            || active.bytes != staged.bytes
            || !same_identity(&retired.metadata, &expected.metadata)
            || retired.bytes != expected.bytes
        {
            return Err(
                "post-exchange conflict; all surviving entries retained, no automatic repair"
                    .into(),
            );
        }
        Ok(active)
    }

    fn record(&self, name: &str, message: &str) -> Result<(), String> {
        self.create(name, message.as_bytes()).map(|_| ())
    }
}

fn exercise(
    ws: &Workspace,
    scenario: LaunchFixtureScenario,
) -> Result<LaunchFixtureReport, String> {
    let original = format!("\u{feff}{}", ORIGINAL.replace('\n', "\r\n"));
    let changed = edited_config(
        &original,
        launch::VKD3D_PATH,
        Path::new("/fixture/cache with spaces/vkd3d"),
    )?;
    let (_, before_span) = keyvalues::quoted_field(&original, &FIELD)?;
    let (_, after_span) = keyvalues::quoted_field(&changed, &FIELD)?;
    if original[..before_span.start] != changed[..after_span.start]
        || original[before_span.end..] != changed[after_span.end..]
    {
        return Err("non-target bytes changed".into());
    }
    let mut report = LaunchFixtureReport {
        schema_version: 1, workspace: ws.path.clone(), fixture_app_id: APP_ID,
        status: LaunchFixtureStatus::BackupOnly, backup_verified: false, scoped_edit_verified: true,
        applied_verified: false, restored_exact_bytes: false, conflicting_edit_preserved: false,
        notes: vec![
            "Generated fixture only; no actual Steam account, configuration or game directories are used.".into(),
            "Exact original-byte backup and both sides of every successful atomic exchange are retained.".into(),
            "Whole-file rollback refuses observed intervening changes, including unrelated app settings; no merge or auto-recovery.".into(),
            "Fixture checkpoints are synchronized observations, not a production crash-recovery journal; metadata fidelity and live Steam exclusion remain unimplemented.".into(),
        ],
    };
    let active = ws.create(ACTIVE, original.as_bytes())?;
    ws.record(
        "00-intent.txt",
        "synthetic scoped VKD3D insertion; no live data\n",
    )?;
    let backup = ws.create(BACKUP, original.as_bytes())?;
    report.backup_verified = backup.bytes == active.bytes;
    ws.record(
        "01-backup-verified.txt",
        "original bytes independently read and verified\n",
    )?;
    if matches!(scenario, LaunchFixtureScenario::AfterBackup) {
        return Ok(report);
    }
    let stage = ws.create(APPLY, changed.as_bytes())?;
    let applied = ws.exchange(APPLY, &active, &stage)?;
    report.applied_verified = true;
    report.status = LaunchFixtureStatus::AppliedOnly;
    ws.record(
        "02-applied.txt",
        "scoped edit and retired original verified\n",
    )?;
    if matches!(scenario, LaunchFixtureScenario::AfterApply) {
        return Ok(report);
    }
    if matches!(scenario, LaunchFixtureScenario::Conflict) {
        let external = changed.replace("SECRET=fixture", "SECRET=fixture-changed");
        let stage = ws.create(CONFLICT, external.as_bytes())?;
        ws.exchange(CONFLICT, &applied, &stage)?;
    }
    let current = ws.read(ACTIVE)?;
    let verified_backup = ws.read(BACKUP)?;
    if !same_stamp(&backup.metadata, &verified_backup.metadata)
        || backup.bytes != verified_backup.bytes
    {
        return Err("original backup changed; rollback refused".into());
    }
    if !same_stamp(&current.metadata, &applied.metadata) || current.bytes != applied.bytes {
        report.status = LaunchFixtureStatus::ConflictRetained;
        report.conflicting_edit_preserved = ws.read(ACTIVE)?.bytes == current.bytes;
        ws.record(
            "03-rollback-conflict.txt",
            "intervening configuration edit observed; no restore exchange\n",
        )?;
        return Ok(report);
    }
    let stage = ws.create(RESTORE, &verified_backup.bytes)?;
    let restored = ws.exchange(RESTORE, &applied, &stage)?;
    if restored.bytes != active.bytes {
        return Err("restored original bytes did not verify".into());
    }
    report.restored_exact_bytes = true;
    report.status = LaunchFixtureStatus::Restored;
    ws.record(
        "03-restored.txt",
        "exact original bytes restored; edited config retained\n",
    )?;
    Ok(report)
}

pub fn run_launch_fixture(
    parent: &Path,
    scenario: LaunchFixtureScenario,
) -> Result<LaunchFixtureReport, String> {
    let workspace = Workspace::new(parent)?;
    exercise(&workspace, scenario)
        .map_err(|e| format!("{e}; workspace retained: {}", workspace.path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(raw: &str) -> Result<String, String> {
        edited_config(
            raw,
            launch::VKD3D_PATH,
            Path::new("/fixture/cache with spaces/vkd3d"),
        )
    }

    #[test]
    fn scoped_edit_preserves_bom_crlf_other_apps_and_quoted_arguments() {
        let original = format!("\u{feff}{}", ORIGINAL.replace('\n', "\r\n"));
        let edited = edit(&original).unwrap();
        let (before, a) = keyvalues::quoted_field(&original, &FIELD).unwrap();
        let (after, b) = keyvalues::quoted_field(&edited, &FIELD).unwrap();
        assert_eq!(&original[..a.start], &edited[..b.start]);
        assert_eq!(&original[a.end..], &edited[b.end..]);
        assert_eq!(
            after,
            before.replacen(
                "env ",
                "env VKD3D_SHADER_CACHE_PATH=\"/fixture/cache with spaces/vkd3d\" ",
                1
            )
        );
        assert!(edit(&edited).is_err());
    }

    #[test]
    fn rejects_missing_duplicate_and_unquoted_scoped_fields() {
        assert!(edit(&ORIGINAL.replace("\"999900001\"", "\"999900003\"")).is_err());
        assert!(edit(&ORIGINAL.replace(
            "\"LaunchOptions\" \"env",
            "\"LaunchOptions\" \"\" \"launchoptions\" \"env"
        ))
        .is_err());
        assert!(
            edit(&ORIGINAL.replace("\"999900001\" {", "\"999900001\" {} \"999900001\" {")).is_err()
        );
        assert!(
            edit(&ORIGINAL.replace("\"LaunchOptions\" \"env", "\"LaunchOptions\" env")).is_err()
        );
        assert!(edit(&ORIGINAL.replace("\"UserLocalConfigStore\"", "#include")).is_err());
    }

    #[test]
    fn literal_insert_refuses_disabled_dynamic_duplicate_and_unknown_assignments() {
        let p = Path::new("/fixture/cache");
        for raw in [
            "VKD3D_SHADER_CACHE_PATH=0 %command%",
            "VKD3D_SHADER_CACHE_PATH=/old %command%",
            "gamemoderun %command%",
            "SECRET=example %command%",
            "%command% ; echo other",
            "%command% %command%",
        ] {
            assert!(
                launch::add_literal_path(raw, launch::VKD3D_PATH, p).is_err(),
                "{raw}"
            );
        }
        assert!(launch::add_literal_path(
            "__GL_SHADER_DISK_CACHE=0 %command%",
            launch::NVIDIA_PATH,
            p
        )
        .is_err());
        assert!(
            launch::add_literal_path("DXVK_STATE_CACHE=0 %command%", launch::DXVK_PATH, p).is_err()
        );
        assert!(launch::add_literal_path(
            "%command%",
            launch::VKD3D_PATH,
            Path::new("/cache/%command%")
        )
        .is_err());
        assert_eq!(
            launch::add_literal_path("", launch::VKD3D_PATH, p).unwrap(),
            "VKD3D_SHADER_CACHE_PATH=\"/fixture/cache\" %command%"
        );
        assert_eq!(
            launch::add_literal_path("  %command% -foo", launch::VKD3D_PATH, p).unwrap(),
            "VKD3D_SHADER_CACHE_PATH=\"/fixture/cache\"   %command% -foo"
        );
    }

    // CI may run as root in some test environments; test the inner guard
    // against the actual directory owner's UID, without invoking the public CLI.
    fn test_workspace(parent: &Path) -> Workspace {
        let path = parent.join("fixture");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(parent, Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
        let parent_meta = fs::symlink_metadata(parent).unwrap();
        let uid = parent_meta.uid();
        let directory = File::open(&path).unwrap();
        Workspace {
            path,
            parent: parent.to_owned(),
            parent_meta,
            directory,
            uid,
        }
    }

    #[test]
    fn verified_apply_and_restore_retains_exact_original_and_edited_config() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = test_workspace(tmp.path());
        let result = exercise(&ws, LaunchFixtureScenario::RoundTrip).unwrap();
        assert_eq!(result.status, LaunchFixtureStatus::Restored);
        assert!(
            result.backup_verified
                && result.scoped_edit_verified
                && result.applied_verified
                && result.restored_exact_bytes
        );
        assert_eq!(
            ws.read(ACTIVE).unwrap().bytes,
            ws.read(BACKUP).unwrap().bytes
        );
        assert_eq!(
            ws.read(APPLY).unwrap().bytes,
            ws.read(BACKUP).unwrap().bytes
        );
        assert_ne!(
            ws.read(RESTORE).unwrap().bytes,
            ws.read(BACKUP).unwrap().bytes
        );
    }

    #[test]
    fn controlled_stops_preserve_backup_and_recorded_boundary() {
        for (scenario, expected) in [
            (
                LaunchFixtureScenario::AfterBackup,
                LaunchFixtureStatus::BackupOnly,
            ),
            (
                LaunchFixtureScenario::AfterApply,
                LaunchFixtureStatus::AppliedOnly,
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let ws = test_workspace(tmp.path());
            let result = exercise(&ws, scenario).unwrap();
            assert_eq!(result.status, expected);
            assert!(result.backup_verified && !result.restored_exact_bytes);
            assert!(!ws.path.join(RESTORE).exists());
            assert_eq!(
                ws.read(ACTIVE).unwrap().bytes == ws.read(BACKUP).unwrap().bytes,
                expected == LaunchFixtureStatus::BackupOnly
            );
        }
    }

    #[test]
    fn intervening_other_app_edit_refuses_rollback_and_retains_all_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = test_workspace(tmp.path());
        let result = exercise(&ws, LaunchFixtureScenario::Conflict).unwrap();
        assert_eq!(result.status, LaunchFixtureStatus::ConflictRetained);
        assert!(result.conflicting_edit_preserved && !result.restored_exact_bytes);
        assert!(String::from_utf8(ws.read(ACTIVE).unwrap().bytes)
            .unwrap()
            .contains("SECRET=fixture-changed"));
        assert!(!ws.path.join(RESTORE).exists());
        assert_eq!(
            ws.read(APPLY).unwrap().bytes,
            ws.read(BACKUP).unwrap().bytes
        );
        assert!(ws.path.join(CONFLICT).exists());
    }

    #[test]
    fn file_guards_reject_existing_names_links_and_stale_exchange_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = test_workspace(tmp.path());
        let active = ws.create(ACTIVE, b"original").unwrap();
        let staged = ws.create(APPLY, b"edited").unwrap();
        assert!(ws.create(ACTIVE, b"overwrite").is_err());
        fs::write(ws.path.join(ACTIVE), b"changed").unwrap();
        assert!(ws.exchange(APPLY, &active, &staged).is_err());
        assert_eq!(ws.read(ACTIVE).unwrap().bytes, b"changed");
        assert_eq!(ws.read(APPLY).unwrap().bytes, b"edited");
        std::os::unix::fs::symlink(ws.path.join(ACTIVE), ws.path.join("link")).unwrap();
        assert!(ws.read("link").is_err());
        fs::hard_link(ws.path.join(ACTIVE), ws.path.join("hard")).unwrap();
        assert!(ws.read(ACTIVE).is_err());
        fs::set_permissions(&ws.path, Permissions::from_mode(0o755)).unwrap();
        assert!(ws.guard().is_err());
    }
}
