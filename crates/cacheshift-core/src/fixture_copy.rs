//! M3.2: copy and verify only generated disposable fixtures.
//! This is not a live-prefix executor. Path-based observation has race limits.
use crate::{planner, preflight, storage, Mount};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, FileTimes, Metadata},
    io::ErrorKind,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

#[derive(Debug, Default, Serialize)]
pub struct CopySummary {
    pub directories: u64,
    pub regular_files: u64,
    pub symlinks: u64,
    pub hard_link_groups: u64,
    pub logical_regular_bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct CopyFixtureReport {
    pub schema_version: u32,
    pub fixture_only: bool,
    pub live_migration_enabled: bool,
    pub source_workspace: PathBuf,
    pub destination_workspace: PathBuf,
    pub source_prefix: PathBuf,
    pub copied_prefix: PathBuf,
    pub source_mount: Mount,
    pub destination_mount: Mount,
    pub verified: bool,
    pub source_unchanged: bool,
    pub summary: CopySummary,
    pub verified_attributes: Vec<&'static str>,
    pub deferred: Vec<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
enum Payload {
    Directory,
    Regular {
        bytes: u64,
        sha256: String,
        links: u64,
        group: PathBuf,
    },
    Symlink {
        target: PathBuf,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    payload: Payload,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: i64,
    mtime_nsec: i64,
}

// Inode identity and change time are checked only between snapshots of the
// source, not across filesystems. Atime is deliberately not compared.
#[derive(Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
}

impl Identity {
    fn from(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    entries: BTreeMap<PathBuf, Entry>,
    identities: BTreeMap<PathBuf, Identity>,
}

fn absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

fn ordinary_dir(path: &Path) -> Result<Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_dir() || fs::canonicalize(path).ok().as_deref() != Some(path) {
        return Err(format!(
            "Not an ordinary canonical directory: {}",
            path.display()
        ));
    }
    Ok(meta)
}

fn hash_file(path: &Path) -> Result<String, String> {
    let output = Command::new("/usr/bin/sha256sum")
        .args(["--zero", "--"])
        .arg(path)
        .output()
        .map_err(|e| format!("GNU sha256sum unavailable: {e}"))?;
    if !output.status.success() {
        return Err(format!("SHA-256 failed for {}", path.display()));
    }
    let hash = output
        .stdout
        .get(..64)
        .filter(|bytes| bytes.iter().all(u8::is_ascii_hexdigit))
        .ok_or("Unexpected SHA-256 output")?;
    if output.stdout.get(64) != Some(&b' ') {
        return Err("Unexpected SHA-256 output separator".into());
    }
    String::from_utf8(hash.to_vec()).map_err(|e| e.to_string())
}

fn snapshot(root: &Path, uid: u32) -> Result<Snapshot, String> {
    let root_meta = ordinary_dir(root)?;
    let mut entries = BTreeMap::new();
    let mut identities = BTreeMap::new();
    let mut groups = HashMap::<(u64, u64), Vec<PathBuf>>::new();
    let mut queue = vec![PathBuf::new()];
    while let Some(relative) = queue.pop() {
        let path = root.join(&relative);
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.uid() != uid || meta.dev() != root_meta.dev() {
            return Err(format!("Foreign owner or filesystem at {}", path.display()));
        }
        let kind = meta.file_type();
        let id = Identity::from(&meta);
        let payload = if kind.is_dir() {
            if meta.mode() & 0o500 != 0o500 {
                return Err(format!(
                    "Directory is not owner-readable/traversable: {}",
                    path.display()
                ));
            }
            for child in fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
                queue.push(relative.join(child.map_err(|e| e.to_string())?.file_name()));
            }
            Payload::Directory
        } else if kind.is_file() {
            if meta.mode() & 0o400 == 0 {
                return Err(format!("File is not owner-readable: {}", path.display()));
            }
            let sha256 = hash_file(&path)?;
            let check = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if !check.is_file()
                || Identity::from(&check) != id
                || check.len() != meta.len()
                || check.mtime() != meta.mtime()
                || check.mtime_nsec() != meta.mtime_nsec()
                || check.nlink() != meta.nlink()
            {
                return Err(format!("File changed during hashing: {}", path.display()));
            }
            groups
                .entry((meta.dev(), meta.ino()))
                .or_default()
                .push(relative.clone());
            Payload::Regular {
                bytes: meta.len(),
                sha256,
                links: meta.nlink(),
                group: PathBuf::new(),
            }
        } else if kind.is_symlink() {
            if meta.nlink() != 1 {
                return Err(format!(
                    "Hard-linked symlink unsupported: {}",
                    path.display()
                ));
            }
            Payload::Symlink {
                target: fs::read_link(&path).map_err(|e| format!("{}: {e}", path.display()))?,
            }
        } else {
            return Err(format!("Unsupported special file: {}", path.display()));
        };
        entries.insert(
            relative.clone(),
            Entry {
                payload,
                mode: meta.mode() & 0o7777,
                uid: meta.uid(),
                gid: meta.gid(),
                mtime: meta.mtime(),
                mtime_nsec: meta.mtime_nsec(),
            },
        );
        identities.insert(relative, id);
    }
    // Normalize hard-link topology by the lexically first relative path rather
    // than inode numbers, which necessarily differ after a cross-device copy.
    for paths in groups.values_mut() {
        paths.sort();
        let representative = paths.first().ok_or("Empty hard-link group")?.clone();
        for path in paths.iter() {
            let entry = entries.get_mut(path).ok_or("Missing hard-link entry")?;
            let Payload::Regular { links, group, .. } = &mut entry.payload else {
                return Err("Unexpected hard-link entry type".into());
            };
            if *links != paths.len() as u64 {
                return Err(format!(
                    "External or changed regular-file hard link: {}",
                    path.display()
                ));
            }
            *group = representative.clone();
        }
    }
    Ok(Snapshot {
        entries,
        identities,
    })
}

fn compare_entries(source: &Snapshot, copy: &Snapshot) -> Result<CopySummary, String> {
    if source.entries.len() != copy.entries.len() {
        return Err("Tree entry count mismatch".into());
    }
    let mut summary = CopySummary::default();
    for (path, expected) in &source.entries {
        if copy.entries.get(path) != Some(expected) {
            return Err(format!(
                "Copy content, type, link or metadata mismatch at {}",
                path.display()
            ));
        }
        match &expected.payload {
            Payload::Directory => summary.directories += 1,
            Payload::Symlink { .. } => summary.symlinks += 1,
            Payload::Regular {
                bytes,
                links,
                group,
                ..
            } => {
                summary.regular_files += 1;
                summary.logical_regular_bytes = summary
                    .logical_regular_bytes
                    .checked_add(*bytes)
                    .ok_or("Logical byte count overflow")?;
                if *links > 1 && group == path {
                    summary.hard_link_groups += 1;
                }
            }
        }
    }
    Ok(summary)
}

// Private copy primitive. Public CLI can call it only through the new-fixture
// harness below. Never deletes, overwrites, renames, or links a live prefix.
fn copy_verified(
    source: &Path,
    target: &Path,
    uid: u32,
    guard: impl Fn() -> Result<(), String>,
) -> Result<CopySummary, String> {
    guard()?;
    if !absent(target) || source.starts_with(target) || target.starts_with(source) {
        return Err("Copy destination exists, cannot be inspected, or overlaps source".into());
    }
    let before = snapshot(source, uid)?;
    guard()?;
    if !absent(target) {
        return Err("Copy destination appeared before copy".into());
    }
    let copy = Command::new("/usr/bin/cp")
        .args([
            "--archive",
            "--one-file-system",
            "--no-clobber",
            "--no-target-directory",
            "--preserve=mode,ownership,timestamps,links,xattr",
            "--",
        ])
        .arg(source)
        .arg(target)
        .status()
        .map_err(|e| format!("GNU cp unavailable: {e}"))?;
    if !copy.success() {
        return Err("Archive copy failed; partial disposable target retained".into());
    }
    guard()?;
    let copied = snapshot(target, uid)?;
    let after = snapshot(source, uid)?;
    guard()?;
    if before != after {
        return Err("Source changed during copy or verification".into());
    }
    compare_entries(&before, &copied)
}

fn create_source_fixture(source: &Path) -> Result<(), String> {
    let create = || -> std::io::Result<()> {
        fs::create_dir(source)?;
        let drive = source.join("pfx/drive_c");
        let saves = drive.join("users/steamuser/Saved Games");
        let devices = source.join("pfx/dosdevices");
        fs::create_dir_all(&saves)?;
        fs::create_dir_all(&devices)?;
        fs::create_dir(drive.join("empty directory"))?;
        let save = saves.join("demo save.txt");
        let data = drive.join("données.bin");
        let empty = drive.join("empty.txt");
        let executable = drive.join("fixture-tool");
        fs::write(&save, b"Disposable CacheShift fixture save\n")?;
        fs::write(&data, vec![0x5a; 65_536])?;
        fs::write(&empty, b"")?;
        fs::write(&executable, b"fixture bytes only, never executed\n")?;
        fs::hard_link(&save, saves.join("hard-link.txt"))?;
        symlink("../drive_c", devices.join("c:"))?;
        symlink("/", devices.join("z:"))?;
        symlink("../missing", devices.join("dangling"))?;
        for file in [&save, &data, &empty] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o640))?;
        }
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o750))?;
        fs::set_permissions(source, fs::Permissions::from_mode(0o750))?;
        let times = FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        File::open(&save)?.set_times(times)?;
        File::open(&data)?.set_times(times)?;
        File::open(&empty)?.set_times(times)?;
        File::open(&executable)?.set_times(times)?;
        File::open(&saves)?.set_times(times)?;
        Ok(())
    };
    create().map_err(|e| format!("Fixture setup failed: {e}"))
}

fn parent_mount(parent: &Path, uid: u32, rotational: bool) -> Result<(Mount, Metadata), String> {
    let meta = ordinary_dir(parent)?;
    if !parent.is_absolute()
        || parent == Path::new("/")
        || meta.uid() != uid
        || meta.mode() & 0o300 != 0o300
        || parent
            .components()
            .any(|c| matches!(c, Component::Normal(n) if n == "steamapps" || n == "compatdata"))
        || parent.ancestors().any(|p| p.join("steamapps").is_dir())
    {
        return Err(format!(
            "Choose an owned, writable parent outside Steam libraries: {}",
            parent.display()
        ));
    }
    let mounts = storage::read()?;
    let mount = storage::for_path(&mounts, parent).ok_or("Parent mount unknown")?;
    if !matches!(mount.filesystem.as_str(), "ext4" | "btrfs" | "xfs")
        || mount.rotational != Some(rotational)
        || !mount.writable
        || storage::stale_external_mount(parent, Some(mount))
    {
        return Err(format!(
            "Parent is not on the required supported writable storage tier: {}",
            parent.display()
        ));
    }
    if planner::available(parent).is_none_or(|bytes| bytes < 16 * 1024 * 1024) {
        return Err(format!(
            "Fixture requires at least 16 MiB observed free capacity at {}",
            parent.display()
        ));
    }
    Ok((mount.clone(), meta))
}

fn same_dir(path: &Path, earlier: &Metadata) -> bool {
    ordinary_dir(path).is_ok_and(|meta| meta.dev() == earlier.dev() && meta.ino() == earlier.ino())
}

fn reserve_workspace(parent: &Path, prefix: &str) -> Result<PathBuf, String> {
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map(|directory| directory.keep())
        .map_err(|e| {
            format!(
                "Unable to reserve fixture workspace in {}: {e}",
                parent.display()
            )
        })
}

// Validate the workspace itself, not just its parent (which may have a
// different permission mode). Keep individual failure reasons actionable.
fn check_workspace(
    path: &Path,
    earlier: &Metadata,
    expected_mount: &Mount,
    mounts: &[Mount],
    uid: u32,
) -> Result<(), String> {
    let current = ordinary_dir(path)?;
    if current.uid() != uid {
        return Err(format!(
            "Fixture workspace owner mismatch at {}: expected UID {uid}, observed {}",
            path.display(),
            current.uid()
        ));
    }
    let mode = current.mode() & 0o777;
    if mode != 0o700 {
        return Err(format!(
            "Fixture workspace permission mismatch at {}: expected 0700, observed {mode:04o}",
            path.display()
        ));
    }
    if current.dev() != earlier.dev() || current.ino() != earlier.ino() {
        return Err(format!(
            "Fixture workspace identity changed at {}",
            path.display()
        ));
    }
    if storage::for_path(mounts, path) != Some(expected_mount) {
        return Err(format!(
            "Fixture workspace mount changed at {}: expected mount ID {} ({})",
            path.display(),
            expected_mount.id,
            expected_mount.device
        ));
    }
    if let Some(nested) = mounts.iter().find(|m| m.target.starts_with(path)) {
        return Err(format!(
            "Unexpected mount at or beneath fixture workspace {}: {}",
            path.display(),
            nested.target.display()
        ));
    }
    Ok(())
}

/// Generate and copy a fresh, disposable fixture from a supported HDD parent
/// to a supported SSD/NVMe parent. Neither argument is a game/prefix path.
/// All fixture directories are retained for explicit inspection or cleanup.
pub fn run_copy_fixture(
    source_parent: &Path,
    destination_parent: &Path,
) -> Result<CopyFixtureReport, String> {
    let uid = preflight::current_uid()?;
    let (source_mount, source_parent_meta) = parent_mount(source_parent, uid, true)?;
    let (destination_mount, destination_parent_meta) =
        parent_mount(destination_parent, uid, false)?;
    if source_mount.device == destination_mount.device
        || source_parent_meta.dev() == destination_parent_meta.dev()
        || source_parent.starts_with(destination_parent)
        || destination_parent.starts_with(source_parent)
    {
        return Err("Choose separate, non-overlapping HDD and SSD/NVMe parent directories".into());
    }
    // Check the selected parents again before creating new, private test trees.
    let parent_guard = || -> Result<(), String> {
        let mounts = storage::read()?;
        for (path, meta, mount) in [
            (source_parent, &source_parent_meta, &source_mount),
            (
                destination_parent,
                &destination_parent_meta,
                &destination_mount,
            ),
        ] {
            if !same_dir(path, meta) {
                return Err(format!(
                    "Fixture parent identity changed at {}",
                    path.display()
                ));
            }
            if storage::for_path(&mounts, path) != Some(mount) {
                return Err(format!(
                    "Fixture parent mount changed at {}",
                    path.display()
                ));
            }
        }
        Ok(())
    };
    parent_guard()?;
    let source_workspace = reserve_workspace(source_parent, "cacheshift-copy-src.")?;
    let destination_workspace = (|| {
        parent_guard()?;
        reserve_workspace(destination_parent, "cacheshift-copy-dst.")
    })()
    .map_err(|e| {
        format!(
            "{e}; source workspace retained: {}",
            source_workspace.display()
        )
    })?;
    let source = source_workspace.join("prefix");
    let target = destination_workspace.join("prefix");
    let outcome = (|| {
        let source_meta = ordinary_dir(&source_workspace)?;
        let destination_meta = ordinary_dir(&destination_workspace)?;
        let guard = || -> Result<(), String> {
            parent_guard()?;
            let mounts = storage::read()?;
            for (path, meta, mount) in [
                (&source_workspace, &source_meta, &source_mount),
                (
                    &destination_workspace,
                    &destination_meta,
                    &destination_mount,
                ),
            ] {
                check_workspace(path, meta, mount, &mounts, uid)?;
            }
            Ok(())
        };
        guard()?;
        create_source_fixture(&source)?;
        copy_verified(&source, &target, uid, guard)
    })();
    let summary = outcome.map_err(|e| {
        format!(
            "{e}; both fixture workspaces retained: {} and {}",
            source_workspace.display(),
            destination_workspace.display()
        )
    })?;
    Ok(CopyFixtureReport {
        schema_version: 1,
        fixture_only: true,
        live_migration_enabled: false,
        source_workspace,
        destination_workspace,
        source_prefix: source,
        copied_prefix: target,
        source_mount,
        destination_mount,
        verified: true,
        source_unchanged: true,
        summary,
        verified_attributes: vec![
            "tree layout and entry types",
            "SHA-256 and regular-file lengths",
            "literal symlink targets and hard-link topology",
            "mode, UID, GID and modification time",
            "observed source inode identities and change times",
        ],
        deferred: vec![
            "complete ACL/xattr/security-context fidelity and sparse allocation",
            "atime preservation, filesystem flags, race-resistant path and mount handling",
            "durability/fsync, transaction journal, runtime clearance, link switch and rollback",
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_workspace_is_private_and_guard_reports_exact_failure() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = reserve_workspace(temp.path(), "copy-test.").unwrap();
        let meta = ordinary_dir(&workspace).unwrap();
        let uid = meta.uid();
        assert_eq!(meta.mode() & 0o777, 0o700);
        let mounts = storage::read().unwrap();
        let mount = storage::for_path(&mounts, &workspace).unwrap();
        check_workspace(&workspace, &meta, mount, &mounts, uid).unwrap();

        fs::set_permissions(&workspace, fs::Permissions::from_mode(0o755)).unwrap();
        let error = check_workspace(&workspace, &meta, mount, &mounts, uid).unwrap_err();
        assert!(error.contains("expected 0700, observed 0755"));
        fs::set_permissions(&workspace, fs::Permissions::from_mode(0o700)).unwrap();

        let other = tempfile::tempdir().unwrap();
        let other_meta = fs::metadata(other.path()).unwrap();
        let error = check_workspace(&workspace, &other_meta, mount, &mounts, uid).unwrap_err();
        assert!(error.contains("identity changed"));

        let mut other_mount = mount.clone();
        other_mount.id = other_mount.id.wrapping_add(1);
        let error = check_workspace(&workspace, &meta, &other_mount, &mounts, uid).unwrap_err();
        assert!(error.contains("mount changed"));

        let mut mounts_with_nested = mounts.clone();
        let mut nested = other_mount;
        nested.target = workspace.join("nested");
        mounts_with_nested.push(nested);
        let error =
            check_workspace(&workspace, &meta, mount, &mounts_with_nested, uid).unwrap_err();
        assert!(error.contains("Unexpected mount at or beneath"));
        assert!(workspace.is_dir());
    }

    #[test]
    fn archive_copy_verifies_fixture_and_literal_links() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        create_source_fixture(&source).unwrap();
        let uid = fs::metadata(&source).unwrap().uid();
        let summary = copy_verified(&source, &target, uid, || Ok(())).unwrap();
        assert_eq!(summary.regular_files, 5);
        assert_eq!(summary.symlinks, 3);
        assert_eq!(summary.hard_link_groups, 1);
        assert_eq!(
            fs::read_link(target.join("pfx/dosdevices/z:")).unwrap(),
            Path::new("/")
        );
        assert_eq!(
            fs::read_link(target.join("pfx/dosdevices/dangling")).unwrap(),
            Path::new("../missing")
        );
        assert!(source.is_dir());
        assert!(copy_verified(&source, &target, uid, || Ok(())).is_err());
    }

    #[test]
    fn detects_byte_corruption_and_metadata_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        create_source_fixture(&source).unwrap();
        let uid = fs::metadata(&source).unwrap().uid();
        copy_verified(&source, &target, uid, || Ok(())).unwrap();
        let original = snapshot(&source, uid).unwrap();
        let data = target.join("pfx/drive_c/données.bin");
        fs::set_permissions(&data, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(compare_entries(&original, &snapshot(&target, uid).unwrap()).is_err());
        fs::set_permissions(&data, fs::Permissions::from_mode(0o640)).unwrap();
        let times = FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        fs::write(&data, vec![0x42; 65_536]).unwrap();
        File::open(&data).unwrap().set_times(times).unwrap();
        assert!(compare_entries(&original, &snapshot(&target, uid).unwrap()).is_err());
        assert_eq!(snapshot(&source, uid).unwrap(), original);
    }

    #[test]
    fn detects_broken_hard_link_topology_and_retains_failed_copy() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        create_source_fixture(&source).unwrap();
        let uid = fs::metadata(&source).unwrap().uid();
        let calls = std::cell::Cell::new(0);
        let result = copy_verified(&source, &target, uid, || {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                Err("simulated post-copy mount change".into())
            } else {
                Ok(())
            }
        });
        assert!(result.is_err());
        assert!(source.is_dir());
        assert!(target.is_dir());
        let original = snapshot(&source, uid).unwrap();
        let saves = target.join("pfx/drive_c/users/steamuser/Saved Games");
        let alias = saves.join("hard-link.txt");
        fs::remove_file(&alias).unwrap();
        fs::copy(saves.join("demo save.txt"), &alias).unwrap();
        let times = FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        File::open(&alias).unwrap().set_times(times).unwrap();
        File::open(&saves).unwrap().set_times(times).unwrap();
        assert!(compare_entries(&original, &snapshot(&target, uid).unwrap()).is_err());
        assert_eq!(snapshot(&source, uid).unwrap(), original);
    }

    #[test]
    fn rejects_external_links_special_files_and_guard_failure() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        create_source_fixture(&source).unwrap();
        let uid = fs::metadata(&source).unwrap().uid();
        assert!(copy_verified(&source, &target, uid, || Err("mount changed".into())).is_err());
        assert!(absent(&target));
        let outside = temp.path().join("outside");
        fs::hard_link(source.join("pfx/drive_c/empty.txt"), &outside).unwrap();
        assert!(copy_verified(&source, &target, uid, || Ok(())).is_err());
        assert!(absent(&target));
        fs::remove_file(&outside).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(source.join("socket")).unwrap();
        assert!(copy_verified(&source, &target, uid, || Ok(())).is_err());
        assert!(absent(&target));
        drop(socket);
    }
}
