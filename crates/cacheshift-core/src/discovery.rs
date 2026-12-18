//! All discovered data is observational. No writes, no recursive prefix traversal.
use crate::{
    keyvalues::{self, Value},
    storage, Mount,
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LibraryAvailability {
    Online,
    Offline,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Library {
    pub path: PathBuf,
    pub resolved_path: Option<PathBuf>,
    pub availability: LibraryAvailability,
    pub mount: Option<Mount>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CachePresence {
    pub path: PathBuf,
    pub state: String,
    pub resolved_path: Option<PathBuf>,
    pub mount: Option<Mount>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Game {
    pub app_id: u32,
    pub name: String,
    pub install_dir: PathBuf,
    pub install_present: bool,
    pub manifest_size_bytes: Option<u64>,
    pub library: PathBuf,
    pub steam_root: PathBuf,
    pub prefix: CachePresence,
    pub steam_shader_cache: CachePresence,
}

#[derive(Debug, Clone, Serialize)]
pub struct Gpu {
    pub pci_address: String,
    pub vendor: String,
    pub device_id: String,
    pub driver: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub schema_version: u32,
    pub steam_root: PathBuf,
    pub libraries: Vec<Library>,
    pub games: Vec<Game>,
    pub gpus: Vec<Gpu>,
    pub warnings: Vec<String>,
}

fn steam_root(explicit: Option<&Path>) -> Result<PathBuf, String> {
    let candidates = if let Some(root) = explicit {
        vec![root.to_owned()]
    } else {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("HOME is not set")?;
        let xdg = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        vec![
            xdg.join("Steam"),
            home.join(".local/share/Steam"),
            home.join(".steam/root"),
            home.join(".steam/steam"),
        ]
    };
    let mut found = BTreeSet::new();
    for path in candidates {
        if let Ok(root) = fs::canonicalize(path) {
            if root.join("steamapps").is_dir() {
                found.insert(root);
            }
        }
    }
    match found.len() {
        0 => Err("no native Steam installation found; try --steam-root PATH".into()),
        1 => Ok(found.into_iter().next().unwrap()),
        _ => Err("multiple native Steam installations found; use --steam-root PATH".into()),
    }
}

fn library_paths(root: &Path, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut paths = BTreeSet::from([root.to_owned()]);
    let file = root.join("steamapps/libraryfolders.vdf");
    let result = keyvalues::read(&file).and_then(|v| {
        let mut output = Vec::new();
        for (key, value) in v
            .required("libraryfolders")?
            .object()
            .ok_or("invalid libraryfolders object")?
        {
            if key.parse::<u32>().is_err() {
                continue;
            }
            let raw = match value {
                Value::Text(s, _) => s.as_str(),
                Value::Object(_, _) => value.required("path")?.text()?,
            };
            let path = PathBuf::from(raw);
            if path.is_absolute() {
                output.push(path);
            } else {
                warnings.push(format!("ignored non-absolute library path: {raw}"));
            }
        }
        Ok(output)
    });
    match result {
        Ok(discovered) => {
            for path in discovered {
                paths.insert(path);
            }
        }
        Err(e) => warnings.push(format!("{}: {e}", file.display())),
    }
    // Resolve aliases only for online paths; retain unreachable registrations.
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .filter(|p| {
            let key = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            seen.insert(key)
        })
        .collect()
}

fn inspect_library(path: PathBuf, mounts: &[Mount]) -> Library {
    let resolved_path = fs::canonicalize(&path).ok();
    let lookup = resolved_path.as_deref().unwrap_or(&path);
    let mount = storage::for_path(mounts, lookup).cloned();
    let (availability, reason) = if storage::stale_external_mount(&path, mount.as_ref()) {
        (
            LibraryAvailability::Offline,
            Some("no dedicated mount observed for external library path".into()),
        )
    } else {
        match fs::metadata(lookup.join("steamapps")) {
            Ok(meta) if meta.is_dir() && resolved_path.is_some() && mount.is_some() => {
                (LibraryAvailability::Online, None)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
                LibraryAvailability::Offline,
                Some("library or steamapps directory missing".into()),
            ),
            _ => (
                LibraryAvailability::Unknown,
                Some("library or mount identity could not be verified".into()),
            ),
        }
    };
    Library {
        path,
        resolved_path,
        availability,
        mount,
        reason,
    }
}

fn inspect_cache(path: PathBuf, mounts: &[Mount]) -> CachePresence {
    let resolved_path = fs::canonicalize(&path).ok();
    let state = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::metadata(&path) {
            Ok(target) if target.is_dir() => "symlink",
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "broken_symlink",
            _ => "unknown_symlink_target",
        },
        Ok(meta) if meta.is_dir() => "directory",
        Ok(_) => "unexpected_type",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unknown",
    }
    .to_string();
    let mount = resolved_path
        .as_deref()
        .and_then(|p| storage::for_path(mounts, p))
        .cloned();
    CachePresence {
        path,
        state,
        resolved_path,
        mount,
    }
}

fn simple_component(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !name.contains('/')
}

fn manifest_game(
    file: &Path,
    app_id: u32,
    root: &Path,
    library: &Path,
    mounts: &[Mount],
) -> Result<Game, String> {
    let data = keyvalues::read(file)?;
    let data = data.required("AppState")?;
    let id: u32 = data
        .required("appid")?
        .text()?
        .parse()
        .map_err(|_| "invalid appid")?;
    if id != app_id {
        return Err("filename and manifest AppID disagree".into());
    }
    let name = data.required("name")?.text()?.to_owned();
    let folder = data.required("installdir")?.text()?;
    if !simple_component(folder) {
        return Err("unsafe install directory component".into());
    }
    let manifest_size_bytes = data
        .field("SizeOnDisk")?
        .and_then(|v| v.text().ok())
        .and_then(|s| s.parse().ok());
    let apps = library.join("steamapps");
    let install_dir = apps.join("common").join(folder);
    Ok(Game {
        app_id,
        name,
        install_present: install_dir.is_dir(),
        install_dir,
        manifest_size_bytes,
        library: library.to_owned(),
        steam_root: root.to_owned(),
        prefix: inspect_cache(apps.join("compatdata").join(app_id.to_string()), mounts),
        steam_shader_cache: inspect_cache(
            apps.join("shadercache").join(app_id.to_string()),
            mounts,
        ),
    })
}

fn scan_games(
    root: &Path,
    library: &Library,
    mounts: &[Mount],
    warnings: &mut Vec<String>,
) -> Vec<Game> {
    if library.availability != LibraryAvailability::Online {
        return Vec::new();
    }
    let dir = library.path.join("steamapps");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => {
            warnings.push(format!("{}: {e}", dir.display()));
            return Vec::new();
        }
    };
    let mut games = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                warnings.push(format!("{}: {e}", dir.display()));
                continue;
            }
        };
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix("appmanifest_"))
            .and_then(|n| n.strip_suffix(".acf"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        match manifest_game(&entry.path(), id, root, &library.path, mounts) {
            Ok(game) => games.push(game),
            Err(e) => warnings.push(format!("{}: {e}", entry.path().display())),
        }
    }
    games
}

fn gpu_inventory() -> Vec<Gpu> {
    let mut result = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else {
        return result;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(class) = fs::read_to_string(path.join("class")) else {
            continue;
        };
        if !class.trim().starts_with("0x03") {
            continue;
        }
        let vendor_id = fs::read_to_string(path.join("vendor")).unwrap_or_default();
        let vendor = match vendor_id.trim() {
            "0x10de" => "NVIDIA",
            "0x1002" => "AMD",
            "0x8086" => "Intel",
            _ => "Unknown",
        }
        .to_owned();
        let device_id = fs::read_to_string(path.join("device"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let driver = fs::read_link(path.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        result.push(Gpu {
            pci_address: entry.file_name().to_string_lossy().into_owned(),
            vendor,
            device_id,
            driver,
        });
    }
    result.sort_by(|a, b| a.pci_address.cmp(&b.pci_address));
    result
}

/// Discover one native Steam installation and its registered libraries without writing.
pub fn scan(explicit_root: Option<&Path>) -> Result<Inventory, String> {
    let root = steam_root(explicit_root)?;
    let mut warnings = Vec::new();
    let mounts = match storage::read() {
        Ok(m) => m,
        Err(e) => {
            warnings.push(format!("mount inventory unavailable: {e}"));
            Vec::new()
        }
    };
    let libraries: Vec<_> = library_paths(&root, &mut warnings)
        .into_iter()
        .map(|p| inspect_library(p, &mounts))
        .collect();
    let mut games = Vec::new();
    for library in &libraries {
        games.extend(scan_games(&root, library, &mounts, &mut warnings));
    }
    games.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.app_id.cmp(&b.app_id))
            .then_with(|| a.library.cmp(&b.library))
    });
    Ok(Inventory {
        schema_version: 1,
        steam_root: root,
        libraries,
        games,
        gpus: gpu_inventory(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_manifest_detects_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let apps = root.join("steamapps");
        fs::create_dir_all(apps.join("compatdata")).unwrap();
        fs::create_dir_all(apps.join("common/Path of Exile 2")).unwrap();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, apps.join("compatdata/2694490")).unwrap();
        let file = apps.join("appmanifest_2694490.acf");
        fs::write(
            &file,
            include_str!("../../../tests/fixtures/appmanifest_2694490.acf"),
        )
        .unwrap();
        let game = manifest_game(&file, 2694490, root, root, &[]).unwrap();
        assert_eq!(game.prefix.state, "symlink");
        assert_eq!(
            game.prefix.resolved_path,
            Some(target.canonicalize().unwrap())
        );
        assert_eq!(game.steam_shader_cache.state, "missing");
        assert!(game.install_present);
        assert!(manifest_game(&file, 1, root, root, &[]).is_err());
    }

    #[test]
    fn rejects_install_path_traversal() {
        for name in ["../escape", "/tmp", ".", "foo/bar", ""] {
            assert!(!simple_component(name));
        }
        assert!(simple_component("Game with spaces"));
    }
}
