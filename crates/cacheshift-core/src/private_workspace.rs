//! Private, bounded, non-replacing transaction storage. No source or live edits.
use crate::{planner, preflight, storage, Mount};
use rustix::fs::{flock, open, openat, FlockOperation, Mode, OFlags};
use std::{
    fs::{self, File, Metadata, Permissions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
pub(crate) const MAX: u64 = 8 * 1024 * 1024;

pub(crate) fn same_identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

pub(crate) fn same_stamp(a: &Metadata, b: &Metadata) -> bool {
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

pub(crate) struct Observed {
    pub(crate) metadata: Metadata,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) struct Workspace {
    pub(crate) path: PathBuf,
    pub(crate) parent: PathBuf,
    pub(crate) parent_meta: Metadata,
    pub(crate) directory: File,
    pub(crate) uid: u32,
}

pub(crate) fn private_directory(meta: &Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o7777 == 0o700
}

pub(crate) fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn safe_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err("invalid private workspace file name".into());
    }
    Ok(())
}

impl Workspace {
    pub(crate) fn new_with_prefix(parent: &Path, prefix: &str) -> Result<Self, String> {
        let uid = preflight::current_uid()?;
        if planner::existing_ancestor(parent)? != parent
            || fs::canonicalize(parent).map_err(error)? != parent
        {
            return Err("Select an existing canonical, private transaction parent".into());
        }
        let parent_meta = fs::symlink_metadata(parent).map_err(error)?;
        if !private_directory(&parent_meta, uid) {
            return Err(
                "Transaction parent must be owned by the invoking user with mode 0700".into(),
            );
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

    pub(crate) fn guard(&self) -> Result<(), String> {
        let parent = fs::symlink_metadata(&self.parent).map_err(error)?;
        let current = fs::symlink_metadata(&self.path).map_err(error)?;
        let opened = self.directory.metadata().map_err(error)?;
        if planner::existing_ancestor(&self.path).ok().as_deref() != Some(self.path.as_path())
            || !private_directory(&parent, self.uid)
            || !same_identity(&parent, &self.parent_meta)
            || !private_directory(&current, self.uid)
            || !same_identity(&current, &opened)
            || parent.dev() != opened.dev()
        {
            return Err("fixture parent/workspace identity, ownership or privacy changed".into());
        }
        Ok(())
    }

    pub(crate) fn check_file(&self, meta: &Metadata) -> Result<(), String> {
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

    pub(crate) fn read(&self, name: &str) -> Result<Observed, String> {
        self.guard()?;
        safe_name(name)?;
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

    pub(crate) fn create(&self, name: &str, bytes: &[u8]) -> Result<Observed, String> {
        self.guard()?;
        safe_name(name)?;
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
}

pub(crate) fn workspace_mount(ws: &Workspace) -> Result<Mount, String> {
    ws.guard()?;
    let mounts = storage::read()?;
    let parent = storage::for_path(&mounts, &ws.parent).ok_or("fixture parent mount unverified")?;
    let workspace =
        storage::for_path(&mounts, &ws.path).ok_or("fixture workspace mount unverified")?;
    if parent != workspace
        || !matches!(
            workspace.filesystem.as_str(),
            "ext4" | "btrfs" | "xfs" | "f2fs" | "tmpfs" | "overlay"
        )
        || !workspace.writable
        || storage::stale_external_mount(&ws.path, Some(workspace))
        || mounts
            .iter()
            .any(|m| m.target.starts_with(&ws.path) && m.target != workspace.target)
    {
        return Err("fixture mount boundary, filesystem or writability unverified".into());
    }
    Ok(workspace.clone())
}

pub(crate) fn lock(ws: &Workspace, exclusive: bool) -> Result<(), String> {
    flock(
        &ws.directory,
        if exclusive {
            FlockOperation::NonBlockingLockExclusive
        } else {
            FlockOperation::NonBlockingLockShared
        },
    )
    .map_err(|e| format!("fixture workspace busy or cooperative lock unavailable: {e}"))?;
    ws.guard()
}

pub(crate) fn sync_parent(ws: &Workspace) -> Result<(), String> {
    let parent = File::from(
        open(
            &ws.parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?,
    );
    if !same_identity(&parent.metadata().map_err(error)?, &ws.parent_meta) {
        return Err("fixture parent identity changed before sync".into());
    }
    parent.sync_all().map_err(error)?;
    ws.guard()
}

pub(crate) fn open_retained(path: &Path, prefix: &str) -> Result<Workspace, String> {
    let uid = preflight::current_uid()?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid fixture workspace name")?;
    let suffix = name
        .strip_prefix(prefix)
        .ok_or("not an expected transaction workspace name")?;
    if suffix.len() != 6 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("invalid transaction workspace name".into());
    }
    if planner::existing_ancestor(path)? != path || fs::canonicalize(path).map_err(error)? != path {
        return Err("select an existing canonical transaction workspace".into());
    }
    let parent = path.parent().ok_or("fixture parent missing")?;
    let parent_meta = fs::symlink_metadata(parent).map_err(error)?;
    let directory = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?,
    );
    if !private_directory(&parent_meta, uid)
        || !private_directory(&directory.metadata().map_err(error)?, uid)
    {
        return Err("retained fixture and parent must be private and user-owned".into());
    }
    let ws = Workspace {
        path: path.to_owned(),
        parent: parent.to_owned(),
        parent_meta,
        directory,
        uid,
    };
    ws.guard()?;
    workspace_mount(&ws)?;
    Ok(ws)
}
