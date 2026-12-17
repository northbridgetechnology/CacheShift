//! Explicit-PID, read-only observation of the Linux process initial environment.
//! Never dump unrelated environment values or command lines, execute launch options, or send signals.
use crate::{app_class, launch, preflight, AppClass, Game};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

const ENV_LIMIT: u64 = 1024 * 1024;
const META_LIMIT: u64 = 64 * 1024;
const PATH_LIMIT: usize = 4096;
const APP: &str = "STEAM_COMPAT_APP_ID";
const INSTALL: &str = "STEAM_COMPAT_INSTALL_PATH";
const CLIENT: &str = "STEAM_COMPAT_CLIENT_INSTALL_PATH";
const PREFIX: &str = "STEAM_COMPAT_DATA_PATH";
const STEAM_SHADER: &str = "STEAM_COMPAT_SHADER_PATH";
const KEYS: &[&str] = &[
    APP,
    INSTALL,
    CLIENT,
    PREFIX,
    STEAM_SHADER,
    "SteamAppId",
    "SteamGameId",
    launch::NVIDIA_PATH,
    launch::NVIDIA_ENABLE,
    launch::NVIDIA_SIZE,
    launch::VKD3D_PATH,
    launch::DXVK_PATH,
    launch::DXVK_ENABLE,
    launch::DXVK_LEGACY_PATH,
    launch::DXVK_LEGACY_ENABLE,
];
const SETTINGS: &[&str] = &[
    launch::NVIDIA_PATH,
    launch::NVIDIA_ENABLE,
    launch::NVIDIA_SIZE,
    launch::VKD3D_PATH,
    launch::DXVK_PATH,
    launch::DXVK_ENABLE,
    launch::DXVK_LEGACY_PATH,
    launch::DXVK_LEGACY_ENABLE,
];

#[derive(Debug, Serialize)]
pub struct RuntimeSetting {
    pub variable: String,
    pub reference_kind: String,
    pub reference: Option<String>,
    pub process_initial_value: Option<String>,
    pub observation: String,
}

#[derive(Debug, Serialize)]
pub struct ShaderRuntimeReport {
    pub schema_version: u32,
    pub app_id: u32,
    pub name: String,
    pub pid: u32,
    pub start_ticks: u64,
    pub library: PathBuf,
    pub launch_inspection: String,
    pub account: Option<u64>,
    pub mount_namespace: String,
    pub observation: String,
    pub settings: Vec<RuntimeSetting>,
    pub notes: Vec<String>,
    pub read_only: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum EnvValue {
    Valid(String),
    Invalid,
}

type AllowedEnvironment = BTreeMap<String, EnvValue>;

fn safe_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= PATH_LIMIT
        && !value.chars().any(char::is_control)
        && Path::new(value).is_absolute()
        && !Path::new(value)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
}

fn normalize(key: &str, value: &[u8]) -> EnvValue {
    let Ok(value) = std::str::from_utf8(value) else {
        return EnvValue::Invalid;
    };
    if matches!(
        key,
        launch::NVIDIA_ENABLE | launch::DXVK_ENABLE | launch::DXVK_LEGACY_ENABLE
    ) {
        return if matches!(value, "0" | "1") {
            EnvValue::Valid(value.into())
        } else {
            EnvValue::Invalid
        };
    }
    if matches!(
        key,
        APP | "SteamAppId" | "SteamGameId" | launch::NVIDIA_SIZE
    ) {
        return value
            .parse::<u64>()
            .map_or(EnvValue::Invalid, |n| EnvValue::Valid(n.to_string()));
    }
    if key == launch::VKD3D_PATH && value == "0" {
        return EnvValue::Valid("0".into());
    }
    if safe_path(value) {
        EnvValue::Valid(value.into())
    } else {
        EnvValue::Invalid
    }
}

fn parse_environment(raw: &[u8]) -> Result<AllowedEnvironment, String> {
    if raw.len() as u64 > ENV_LIMIT {
        return Err("Process initial environment exceeded the inspection limit".into());
    }
    let mut observed = BTreeMap::new();
    for record in raw.split(|&b| b == 0) {
        let Some(pos) = record.iter().position(|&b| b == b'=') else {
            continue;
        };
        let Ok(key) = std::str::from_utf8(&record[..pos]) else {
            continue;
        };
        if KEYS.contains(&key)
            && observed
                .insert(key.to_owned(), normalize(key, &record[pos + 1..]))
                .is_some()
        {
            return Err("Duplicate allowlisted environment variable; observation refused".into());
        }
    }
    Ok(observed)
}

fn valid<'a>(env: &'a AllowedEnvironment, key: &str) -> Option<&'a str> {
    match env.get(key) {
        Some(EnvValue::Valid(value)) => Some(value),
        _ => None,
    }
}

fn match_path(value: Option<&str>, expected: &Path) -> bool {
    value.is_some_and(|v| Path::new(v) == expected)
}

// Markers are corroborating evidence, not proof of executable identity or authorization.
fn corroborate(env: &AllowedEnvironment, game: &Game) -> Result<(), String> {
    let expected_app = game.app_id.to_string();
    if valid(env, APP) != Some(expected_app.as_str()) {
        return Err("Selected PID lacks the matching Steam compatibility AppID".into());
    }
    for key in ["SteamAppId", "SteamGameId"] {
        if env.contains_key(key) && valid(env, key) != Some(expected_app.as_str()) {
            return Err("Selected PID has conflicting Steam application markers".into());
        }
    }
    if !match_path(valid(env, INSTALL), &game.install_dir) {
        return Err("Selected PID does not have the matching discovered Steam install path".into());
    }
    if env.contains_key(CLIENT) && !match_path(valid(env, CLIENT), &game.steam_root) {
        return Err("Selected PID has conflicting Steam client installation evidence".into());
    }
    Ok(())
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path)
        .map_err(|_| "Selected process evidence unavailable or permission denied")?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Selected process evidence could not be read")?;
    if bytes.len() as u64 > limit {
        return Err("Selected process evidence exceeded the inspection limit".into());
    }
    Ok(bytes)
}

fn read_meta(path: &Path) -> Result<String, String> {
    String::from_utf8(read_limited(path, META_LIMIT)?)
        .map_err(|_| "Malformed process metadata".into())
}

fn start_ticks(raw: &str, pid: u32) -> Option<u64> {
    let (header, rest) = raw.rsplit_once(") ")?;
    let (number, _) = header.split_once(" (")?;
    if number.parse::<u32>().ok()? != pid {
        return None;
    }
    // First token after comm is stat field 3; starttime is field 22.
    rest.split_whitespace().nth(19)?.parse().ok()
}

fn own_uid(status: &str, uid: u32) -> bool {
    let mut rows = status.lines().filter_map(|l| l.strip_prefix("Uid:"));
    let Some(row) = rows.next() else {
        return false;
    };
    let values: Vec<_> = row.split_whitespace().map(str::parse::<u32>).collect();
    rows.next().is_none()
        && values.len() == 4
        && values.iter().all(|v| v.as_ref().ok() == Some(&uid))
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    start: u64,
    mount_ns: Option<PathBuf>,
    executable: Option<PathBuf>,
}

fn identity(proc_dir: &Path, pid: u32, uid: u32) -> Result<Identity, String> {
    if !own_uid(&read_meta(&proc_dir.join("status"))?, uid) {
        return Err("Selected process does not have matching user credentials".into());
    }
    let start = start_ticks(&read_meta(&proc_dir.join("stat"))?, pid)
        .ok_or("Process start-time evidence unavailable")?;
    Ok(Identity {
        start,
        mount_ns: fs::read_link(proc_dir.join("ns/mnt")).ok(),
        executable: fs::read_link(proc_dir.join("exe")).ok(),
    })
}

fn observe(
    proc_dir: &Path,
    pid: u32,
    uid: u32,
    game: &Game,
) -> Result<(Identity, AllowedEnvironment), String> {
    let first = identity(proc_dir, pid, uid)?;
    let env = parse_environment(&read_limited(&proc_dir.join("environ"), ENV_LIMIT)?)?;
    corroborate(&env, game)?;
    let middle = identity(proc_dir, pid, uid)?;
    let again = parse_environment(&read_limited(&proc_dir.join("environ"), ENV_LIMIT)?)?;
    let last = identity(proc_dir, pid, uid)?;
    if first != middle || first != last || env != again {
        return Err("Selected process identity or allowlisted observations changed; retry with the current game PID".into());
    }
    Ok((last, env))
}

fn comparison(
    key: &str,
    kind: &str,
    reference: Option<String>,
    known: bool,
    env: &AllowedEnvironment,
) -> RuntimeSetting {
    let process_initial_value = valid(env, key).map(str::to_owned);
    let state = match (env.get(key), reference.as_deref(), known) {
        (Some(EnvValue::Invalid), _, _) => "invalid_initial_value",
        (_, _, false) => "reference_unverified",
        (Some(EnvValue::Valid(v)), Some(r), _)
            if v == r || (safe_path(v) && safe_path(r) && Path::new(v) == Path::new(r)) =>
        {
            "matches_reference"
        }
        (Some(EnvValue::Valid(_)), Some(_), _) => "differs_from_reference",
        (None, Some(_), _) => "reference_not_observed",
        (Some(EnvValue::Valid(_)), None, _) => "observed_without_literal_override",
        (None, None, _) => "not_observed",
    };
    RuntimeSetting {
        variable: key.into(),
        reference_kind: kind.into(),
        reference,
        process_initial_value,
        observation: state.into(),
    }
}

fn config_value(settings: &launch::LaunchEvidence, key: &str) -> Option<String> {
    settings.values.get(key).map(u64::to_string).or_else(|| {
        settings
            .paths
            .get(key)
            .and_then(|p| p.to_str())
            .map(str::to_owned)
    })
}

/// Observe a single explicitly selected process, requiring matching user and Steam app/install evidence.
pub fn shader_runtime(
    game: &Game,
    pid: u32,
    account: Option<u64>,
) -> Result<ShaderRuntimeReport, String> {
    if pid == 0
        || app_class(game.app_id) != AppClass::UnclassifiedApplication
        || !game.install_present
    {
        return Err(
            "Require a positive PID and an observed, non-infrastructure Steam installation".into(),
        );
    }
    let uid = preflight::current_uid()?;
    let proc_dir = Path::new("/proc").join(pid.to_string());
    let settings = launch::inspect(&game.steam_root, game.app_id, account);
    let (identity, env) = observe(&proc_dir, pid, uid, game)?;
    let mount_namespace = match (identity.mount_ns, fs::read_link("/proc/self/ns/mnt").ok()) {
        (Some(a), Some(b)) if a == b => "same_observed_mount_namespace",
        (Some(_), Some(_)) => "different_observed_mount_namespace",
        _ => "mount_namespace_unverified",
    };
    let mut rows: Vec<_> = SETTINGS
        .iter()
        .map(|key| {
            comparison(
                key,
                "literal_launch_setting",
                config_value(&settings, key),
                settings.parsed,
                &env,
            )
        })
        .collect();
    for (key, path) in [
        (INSTALL, &game.install_dir),
        (PREFIX, &game.prefix.path),
        (STEAM_SHADER, &game.steam_shader_cache.path),
    ] {
        rows.push(comparison(
            key,
            "discovered_host_path",
            path.to_str().map(str::to_owned),
            true,
            &env,
        ));
    }
    Ok(ShaderRuntimeReport {
        schema_version: 1,
        app_id: game.app_id,
        name: game.name.clone(),
        pid,
        start_ticks: identity.start,
        library: game.library.clone(),
        launch_inspection: settings.status,
        account: settings.account,
        mount_namespace: mount_namespace.into(),
        observation: "matching_steam_markers_and_stable_initial_environment_observation".into(),
        settings: rows,
        notes: vec![
            "Explicit same-user PID only; AppID/install markers corroborate association but do not authenticate a game executable.".into(),
            "Linux proc environ exposes initial environment, not later in-process changes or proof the graphics layer consumed values.".into(),
            "A path match compares literal host discovery/configuration and initial environment; no runtime namespace path resolution or file access is verified.".into(),
            "Unknown or absent variables do not establish disabled caching. No unrelated environment values or command lines are reported.".into(),
            "No renderer, driver version, cache hits, persistence, or performance improvement proven. No process or Steam changes.".into(),
        ],
        read_only: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CachePresence;
    fn game() -> Game {
        let missing = |path: &str| CachePresence {
            path: path.into(),
            state: "missing".into(),
            resolved_path: None,
            mount: None,
        };
        Game {
            app_id: 2694490,
            name: "Fixture".into(),
            install_dir: "/library/common/Game".into(),
            install_present: true,
            manifest_size_bytes: None,
            library: "/library".into(),
            steam_root: "/steam".into(),
            prefix: missing("/library/compatdata/2694490"),
            steam_shader_cache: missing("/library/shadercache/2694490"),
        }
    }
    fn stat(pid: u32, start: u64) -> String {
        format!(
            "{pid} (name with ) paren) S {} {start} 0",
            ["0"; 18].join(" ")
        )
    }
    fn matching_env() -> &'static [u8] {
        b"STEAM_COMPAT_APP_ID=2694490\0STEAM_COMPAT_INSTALL_PATH=/library/common/Game\0SteamAppId=2694490\0SECRET=never-export\0VKD3D_SHADER_CACHE_PATH=/cache/fast\0"
    }
    #[test]
    fn observes_explicit_matching_process_fixture_and_ignores_unrelated_values() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("stat"), stat(42, 99)).unwrap();
        fs::write(tmp.path().join("status"), "Uid:\t1000 1000 1000 1000\n").unwrap();
        fs::write(tmp.path().join("environ"), matching_env()).unwrap();
        let (id, env) = observe(tmp.path(), 42, 1000, &game()).unwrap();
        assert_eq!(id.start, 99);
        assert!(!env.contains_key("SECRET"));
        assert_eq!(valid(&env, launch::VKD3D_PATH), Some("/cache/fast"));
        assert!(observe(tmp.path(), 42, 2000, &game()).is_err());
        assert!(observe(tmp.path(), 43, 1000, &game()).is_err());
        fs::write(tmp.path().join("environ"), b"STEAM_COMPAT_APP_ID=1\0").unwrap();
        assert!(observe(tmp.path(), 42, 1000, &game()).is_err());
    }
    #[test]
    fn refuses_conflicting_markers_duplicates_and_overlarge_environment() {
        let mut bytes = matching_env().to_vec();
        bytes.extend(b"SteamGameId=42\0");
        assert!(corroborate(&parse_environment(&bytes).unwrap(), &game()).is_err());
        bytes.extend(b"SteamAppId=2694490\0");
        assert!(parse_environment(&bytes).is_err());
        assert!(parse_environment(&vec![0; ENV_LIMIT as usize + 1]).is_err());
        let mut env = parse_environment(matching_env()).unwrap();
        env.insert(INSTALL.into(), EnvValue::Valid("/other".into()));
        assert!(corroborate(&env, &game()).is_err());
    }
    #[test]
    fn differentiates_matching_changed_disabled_missing_and_unverified_values() {
        let env = parse_environment(b"VKD3D_SHADER_CACHE_PATH=0\0DXVK_SHADER_CACHE_PATH=relative\0__GL_SHADER_DISK_CACHE_SIZE=21474836480\0TOKEN=private\0").unwrap();
        assert_eq!(
            comparison(launch::VKD3D_PATH, "literal", Some("0".into()), true, &env).observation,
            "matches_reference"
        );
        assert_eq!(
            comparison(
                launch::VKD3D_PATH,
                "literal",
                Some("/cache".into()),
                true,
                &env
            )
            .observation,
            "differs_from_reference"
        );
        let invalid = comparison(launch::DXVK_PATH, "literal", None, true, &env);
        assert_eq!(invalid.observation, "invalid_initial_value");
        assert!(invalid.process_initial_value.is_none());
        assert_eq!(
            comparison(
                launch::NVIDIA_PATH,
                "literal",
                Some("/cache".into()),
                true,
                &env
            )
            .observation,
            "reference_not_observed"
        );
        assert_eq!(
            comparison(launch::NVIDIA_SIZE, "literal", None, false, &env).observation,
            "reference_unverified"
        );
    }
}
