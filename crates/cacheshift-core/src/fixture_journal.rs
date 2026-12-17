//! Append-only journal for generated fixtures. Reading records never authorizes
//! recovery, and there is no public API for writing to an existing journal.
use crate::{fixture_copy::CopySummary, preflight, Mount};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, File, Metadata, Permissions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const MAX_RECORD: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalStage {
    IntentRecorded,
    CopyStarted,
    CopyVerified,
}

impl JournalStage {
    const ALL: [Self; 3] = [Self::IntentRecorded, Self::CopyStarted, Self::CopyVerified];

    fn filename(self) -> &'static str {
        match self {
            Self::IntentRecorded => "01-intent.json",
            Self::CopyStarted => "02-copy-started.json",
            Self::CopyVerified => "03-copy-verified.json",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureStop {
    None,
    AfterIntent,
    AfterCopy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceEvidence {
    pub path: PathBuf,
    pub filesystem_device: u64,
    pub inode: u64,
    pub mount_id: u64,
    pub mount_device: String,
    pub filesystem: String,
}

impl WorkspaceEvidence {
    pub(crate) fn observe(path: &Path, mount: &Mount) -> Result<Self, String> {
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        Ok(Self {
            path: path.to_owned(),
            filesystem_device: meta.dev(),
            inode: meta.ino(),
            mount_id: mount.id,
            mount_device: mount.device.clone(),
            filesystem: mount.filesystem.clone(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureIntent {
    pub transaction_id: String,
    pub uid: u32,
    pub source_workspace: WorkspaceEvidence,
    pub destination_workspace: WorkspaceEvidence,
    pub source_prefix_inode: u64,
    pub source_prefix_device: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema_version: u32,
    fixture_only: bool,
    stage: JournalStage,
    intent: FixtureIntent,
    summary: Option<CopySummary>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct JournalReport {
    pub schema_version: u32,
    pub fixture_only: bool,
    pub live_migration_enabled: bool,
    pub recovery_authorized: bool,
    pub journal_directory: PathBuf,
    pub intent: FixtureIntent,
    pub last_recorded_stage: JournalStage,
    pub recorded_summary: Option<CopySummary>,
}

fn private_dir(path: &Path, uid: u32) -> Result<Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_dir()
        || meta.uid() != uid
        || meta.mode() & 0o7777 != 0o700
        || fs::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err(format!(
            "Not a private owned canonical journal directory: {}",
            path.display()
        ));
    }
    Ok(meta)
}

pub(crate) fn sync_path(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| format!("Sync failed at {}: {e}", path.display()))
}

pub(crate) fn read_record<T: serde::de::DeserializeOwned>(
    path: &Path,
    uid: u32,
) -> Result<Option<T>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
        || meta.len() > MAX_RECORD
    {
        return Err(format!("Unsafe journal record: {}", path.display()));
    }
    let file = File::from(
        rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|e| e.to_string())?,
    );
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if opened.dev() != meta.dev()
        || opened.ino() != meta.ino()
        || !opened.is_file()
        || opened.uid() != uid
        || opened.mode() & 0o7777 != 0o600
        || opened.nlink() != 1
        || opened.len() > MAX_RECORD
    {
        return Err("Journal record identity changed during open".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err("Journal record exceeds size limit".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("Malformed journal record {}: {e}", path.display()))
}

fn validate_intent(intent: &FixtureIntent, directory: &Path, uid: u32) -> Result<(), String> {
    let parent = directory.parent().ok_or("Journal workspace missing")?;
    let name = parent
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid workspace name")?;
    let source_name = intent
        .source_workspace
        .path
        .file_name()
        .and_then(|n| n.to_str());
    if directory.file_name().and_then(|n| n.to_str()) != Some("journal")
        || !name.starts_with("cacheshift-copy-dst.")
        || intent.transaction_id != name
        || intent.uid != uid
        || intent.destination_workspace.path != parent
        || !source_name.is_some_and(|n| n.starts_with("cacheshift-copy-src."))
        || !intent.source_workspace.path.is_absolute()
        || intent.source_workspace.path.starts_with(parent)
        || parent.starts_with(&intent.source_workspace.path)
    {
        return Err("Journal intent does not match generated fixture workspace layout".into());
    }
    Ok(())
}

// Inspect only the three fixed record names. Recorded paths are evidence,
// never interpreted as instructions for a filesystem operation.
pub(crate) fn inspect(directory: &Path, uid: u32) -> Result<JournalReport, String> {
    let parent = directory.parent().ok_or("Journal workspace missing")?;
    private_dir(parent, uid)?;
    private_dir(directory, uid)?;
    let mut last: Option<Record> = None;
    let mut gap = false;
    for stage in JournalStage::ALL {
        let Some(record) = read_record::<Record>(&directory.join(stage.filename()), uid)? else {
            gap = true;
            continue;
        };
        if gap
            || record.schema_version != 1
            || !record.fixture_only
            || record.stage != stage
            || record.summary.is_some() != (stage == JournalStage::CopyVerified)
            || last
                .as_ref()
                .is_some_and(|prior| prior.intent != record.intent)
        {
            return Err("Invalid, inconsistent or out-of-order journal records".into());
        }
        validate_intent(&record.intent, directory, uid)?;
        last = Some(record);
    }
    let record = last.ok_or("No durable intent record observed; retain workspaces")?;
    Ok(JournalReport {
        schema_version: 1,
        fixture_only: true,
        live_migration_enabled: false,
        recovery_authorized: false,
        journal_directory: directory.to_owned(),
        intent: record.intent,
        last_recorded_stage: record.stage,
        recorded_summary: record.summary,
    })
}

/// Read recorded state only. Does not check or act on the recorded paths.
pub fn inspect_fixture_journal(directory: &Path) -> Result<JournalReport, String> {
    inspect(directory, preflight::current_uid()?)
}

// Shared append-only publication primitive for internal fixed record names.
pub(crate) fn publish_record(
    directory: &Path,
    filename: &str,
    record: &impl Serialize,
) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
    if data.len() as u64 + 1 > MAX_RECORD {
        return Err("Journal record exceeds size limit".into());
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".pending.")
        .permissions(Permissions::from_mode(0o600))
        .tempfile_in(directory)
        .map_err(|e| e.to_string())?;
    temp.write_all(&data)
        .and_then(|_| temp.write_all(b"\n"))
        .map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    // A stage is an immutable new name, never an overwrite or replacement.
    let published = temp
        .persist_noclobber(directory.join(filename))
        .map_err(|e| format!("Journal stage publication failed: {}", e.error))?;
    published.sync_all().map_err(|e| e.to_string())?;
    sync_path(directory)?;
    Ok(())
}

pub(crate) struct Journal {
    directory: PathBuf,
    identity: Metadata,
    intent: FixtureIntent,
    next: usize,
}

impl Journal {
    pub(crate) fn create(directory: &Path, intent: FixtureIntent) -> Result<Self, String> {
        validate_intent(&intent, directory, intent.uid)?;
        let parent = directory.parent().ok_or("Journal workspace missing")?;
        private_dir(parent, intent.uid)?;
        DirBuilder::new()
            .mode(0o700)
            .create(directory)
            .map_err(|e| format!("Journal directory creation failed: {e}"))?;
        let identity = private_dir(directory, intent.uid)?;
        sync_path(parent)?;
        Ok(Self {
            directory: directory.to_owned(),
            identity,
            intent,
            next: 0,
        })
    }

    pub(crate) fn append(
        &mut self,
        stage: JournalStage,
        summary: Option<CopySummary>,
    ) -> Result<(), String> {
        if JournalStage::ALL.get(self.next) != Some(&stage)
            || summary.is_some() != (stage == JournalStage::CopyVerified)
        {
            return Err("Journal transition refused".into());
        }
        let meta = private_dir(&self.directory, self.intent.uid)?;
        if meta.dev() != self.identity.dev() || meta.ino() != self.identity.ino() {
            return Err("Journal directory identity changed".into());
        }
        let record = Record {
            schema_version: 1,
            fixture_only: true,
            stage,
            intent: self.intent.clone(),
            summary,
        };
        publish_record(&self.directory, stage.filename(), &record)?;
        self.next += 1;
        Ok(())
    }

    pub(crate) fn report(&self) -> Result<JournalReport, String> {
        inspect(&self.directory, self.intent.uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn setup(root: &Path) -> (PathBuf, FixtureIntent) {
        let source = root.join("cacheshift-copy-src.test");
        let destination = root.join("cacheshift-copy-dst.test");
        for path in [&source, &destination] {
            DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let uid = fs::metadata(&source).unwrap().uid();
        let mount = crate::storage::read().unwrap();
        let mount = crate::storage::for_path(&mount, root).unwrap();
        let intent = FixtureIntent {
            transaction_id: "cacheshift-copy-dst.test".into(),
            uid,
            source_workspace: WorkspaceEvidence::observe(&source, mount).unwrap(),
            destination_workspace: WorkspaceEvidence::observe(&destination, mount).unwrap(),
            source_prefix_inode: 0,
            source_prefix_device: 0,
        };
        (destination.join("journal"), intent)
    }

    #[test]
    fn journal_refuses_invalid_transitions_and_existing_records() {
        let temp = tempfile::tempdir().unwrap();
        let (path, intent) = setup(temp.path());
        let mut journal = Journal::create(&path, intent.clone()).unwrap();
        assert!(journal
            .append(JournalStage::CopyVerified, Some(CopySummary::default()))
            .is_err());
        assert!(inspect(&path, intent.uid).is_err());
        journal.append(JournalStage::IntentRecorded, None).unwrap();
        let record = fs::read(path.join("01-intent.json")).unwrap();
        assert!(Journal::create(&path, intent.clone()).is_err());
        let collision = path.join("02-copy-started.json");
        fs::write(&collision, b"existing record").unwrap();
        assert!(journal.append(JournalStage::CopyStarted, None).is_err());
        assert_eq!(fs::read(&collision).unwrap(), b"existing record");
        assert_eq!(fs::read(path.join("01-intent.json")).unwrap(), record);
        assert!(inspect(&path, intent.uid).is_err());
    }

    #[test]
    fn journal_inspection_refuses_gaps_malformed_records_and_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let (path, intent) = setup(temp.path());
        let mut journal = Journal::create(&path, intent.clone()).unwrap();
        journal.append(JournalStage::IntentRecorded, None).unwrap();
        journal.append(JournalStage::CopyStarted, None).unwrap();
        journal
            .append(JournalStage::CopyVerified, Some(CopySummary::default()))
            .unwrap();
        assert_eq!(
            inspect(&path, intent.uid).unwrap().last_recorded_stage,
            JournalStage::CopyVerified
        );
        fs::remove_file(path.join("02-copy-started.json")).unwrap();
        assert!(inspect(&path, intent.uid).is_err());
        symlink("01-intent.json", path.join("02-copy-started.json")).unwrap();
        assert!(inspect(&path, intent.uid).is_err());
        fs::remove_file(path.join("02-copy-started.json")).unwrap();
        fs::write(path.join("02-copy-started.json"), b"{").unwrap();
        fs::set_permissions(
            path.join("02-copy-started.json"),
            Permissions::from_mode(0o600),
        )
        .unwrap();
        assert!(inspect(&path, intent.uid).is_err());
    }
}
