//! Linux mount inventory. Unknown device mappings stay unknown.
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Mount {
    pub id: u64,
    pub device: String,
    pub target: PathBuf,
    pub source: String,
    pub filesystem: String,
    pub rotational: Option<bool>,
    pub writable: bool,
}

fn decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let digits = &bytes[i + 1..i + 4];
            if digits.iter().all(|b| (b'0'..=b'7').contains(b)) {
                let value = u16::from(digits[0] - b'0') * 64
                    + u16::from(digits[1] - b'0') * 8
                    + u16::from(digits[2] - b'0');
                if let Ok(value) = u8::try_from(value) {
                    out.push(value);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn rotational(source: &str) -> Option<bool> {
    let name = Path::new(source).strip_prefix("/dev").ok()?.file_name()?;
    let path = fs::canonicalize(Path::new("/sys/class/block").join(name)).ok()?;
    // Multi-device / virtual mappings are not safely classifiable by a single queue.
    if path.starts_with("/sys/devices/virtual") {
        return None;
    }
    for parent in path.ancestors() {
        if let Ok(raw) = fs::read_to_string(parent.join("queue/rotational")) {
            return match raw.trim() {
                "0" => Some(false),
                "1" => Some(true),
                _ => None,
            };
        }
    }
    None
}

pub(crate) fn parse(input: &str) -> Vec<Mount> {
    input
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let fields: Vec<_> = before.split_whitespace().collect();
            let extra: Vec<_> = after.split_whitespace().collect();
            if fields.len() < 6 || extra.len() < 3 {
                return None;
            }
            let source = decode(extra[1]);
            Some(Mount {
                id: fields[0].parse().ok()?,
                device: fields[2].to_owned(),
                target: PathBuf::from(decode(fields[4])),
                filesystem: extra[0].to_owned(),
                rotational: rotational(&source),
                writable: fields[5].split(',').any(|o| o == "rw")
                    && extra[2].split(',').any(|o| o == "rw"),
                source,
            })
        })
        .collect()
}

pub(crate) fn read() -> Result<Vec<Mount>, String> {
    fs::read_to_string("/proc/self/mountinfo")
        .map(|raw| parse(&raw))
        .map_err(|e| e.to_string())
}

pub(crate) fn for_path<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    mounts
        .iter()
        .filter(|m| path.starts_with(&m.target))
        .max_by_key(|m| (m.target.components().count(), m.id))
}

// A path under a removable-media convention with only the surrounding root
// mount is not safe to treat as a currently mounted external library.
pub(crate) fn stale_external_mount(path: &Path, mount: Option<&Mount>) -> bool {
    ["/run/media", "/media", "/mnt"].iter().any(|prefix| {
        let prefix = Path::new(prefix);
        path.starts_with(prefix)
            && match mount {
                None => true,
                Some(m) => !m.target.starts_with(prefix) || m.target == prefix,
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepest_mount_matches_and_decodes() {
        let mounts = parse(
            "10 1 0:1 / / rw - ext4 /dev/mock rw\n\
                            11 10 0:2 / /mnt/My\\040Drive rw - ext4 /dev/mock2 rw",
        );
        let m = for_path(&mounts, Path::new("/mnt/My Drive/SteamLibrary")).unwrap();
        assert_eq!(m.id, 11);
        assert!(!stale_external_mount(
            Path::new("/mnt/My Drive/SteamLibrary"),
            Some(m)
        ));
        assert!(stale_external_mount(
            Path::new("/mnt/Offline/SteamLibrary"),
            mounts.first()
        ));
    }
}
