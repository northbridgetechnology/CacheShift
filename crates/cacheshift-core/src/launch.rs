//! Read-only inspection of account-scoped Steam launch settings.
//! No shell execution and no disclosure of full launch option strings.
use crate::keyvalues::{self, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) const NVIDIA_PATH: &str = "__GL_SHADER_DISK_CACHE_PATH";
pub(crate) const VKD3D_PATH: &str = "VKD3D_SHADER_CACHE_PATH";

pub(crate) const DXVK_PATH: &str = "DXVK_SHADER_CACHE_PATH";
pub(crate) const DXVK_LEGACY_PATH: &str = "DXVK_STATE_CACHE_PATH";
pub(crate) const NVIDIA_ENABLE: &str = "__GL_SHADER_DISK_CACHE";
pub(crate) const NVIDIA_SIZE: &str = "__GL_SHADER_DISK_CACHE_SIZE";
pub(crate) const DXVK_ENABLE: &str = "DXVK_SHADER_CACHE";
pub(crate) const DXVK_LEGACY_ENABLE: &str = "DXVK_STATE_CACHE";

#[derive(Default)]
struct LiteralSettings {
    paths: BTreeMap<String, PathBuf>,
    values: BTreeMap<String, u64>,
    other_assignments: bool,
}

pub(crate) struct LaunchEvidence {
    pub status: String,
    pub account: Option<u64>,
    pub paths: BTreeMap<String, PathBuf>,
    pub values: BTreeMap<String, u64>,
    pub parsed: bool,
    pub other_assignments: bool,
}

impl LaunchEvidence {
    pub(crate) fn unavailable(status: impl Into<String>) -> Self {
        Self {
            status: status.into(),
            account: None,
            paths: BTreeMap::new(),
            values: BTreeMap::new(),
            parsed: false,
            other_assignments: false,
        }
    }
}

fn option_value(file: &Path, app_id: u32) -> Result<Option<String>, String> {
    let root = keyvalues::read(file)?;
    let mut value = &root;
    let id = app_id.to_string();
    for field in [
        "UserLocalConfigStore",
        "Software",
        "Valve",
        "Steam",
        "apps",
        id.as_str(),
    ] {
        match value.field(field)? {
            Some(next) => value = next,
            None => return Ok(None),
        }
    }
    Ok(Some(
        value
            .field("LaunchOptions")?
            .map(Value::text)
            .transpose()?
            .unwrap_or_default()
            .to_owned(),
    ))
}

// Conservative subset only: whitespace and literal quotes.
// Reject expansion, redirection, compound commands and unsupported syntax.
fn literal_words(raw: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for ch in raw.chars() {
        if (ch.is_control() && ch != '\t')
            || matches!(
                ch,
                '$' | '`'
                    | ';'
                    | '|'
                    | '&'
                    | '<'
                    | '>'
                    | '('
                    | ')'
                    | '\\'
                    | '\n'
                    | '\r'
                    | '*'
                    | '?'
                    | '['
                    | ']'
                    | '~'
                    | '#'
            )
        {
            return Err("complex launch syntax; manual review required".into());
        }
        match quote {
            Some(q) if q == ch => quote = None,
            Some(_) => word.push(ch),
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                started = true;
            }
            None if ch.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(ch);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("unterminated launch-option quote".into());
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

fn settings_from_options(raw: &str) -> Result<LiteralSettings, String> {
    let words = literal_words(raw)?;
    let mut settings = LiteralSettings::default();
    if words.is_empty() {
        return Ok(settings);
    }
    let commands: Vec<_> = words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.as_str() == "%command%")
        .map(|(i, _)| i)
        .collect();
    let [command] = commands.as_slice() else {
        return Err("unsupported or ambiguous %command% placeholder".into());
    };
    let mut keys = std::collections::BTreeSet::new();
    for (i, word) in words[..*command].iter().enumerate() {
        if i == 0 && word == "env" {
            continue;
        }
        let Some((key, value)) = word.split_once('=') else {
            return Err("wrapper or non-assignment launch prefix; manual review required".into());
        };
        let mut chars = key.chars();
        if !matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            || !keys.insert(key)
        {
            return Err("invalid or duplicate launch assignment".into());
        }
        if key == VKD3D_PATH && value == "0" {
            settings.values.insert(key.into(), 0);
        } else if matches!(
            key,
            NVIDIA_ENABLE | DXVK_ENABLE | DXVK_LEGACY_ENABLE | NVIDIA_SIZE
        ) {
            let n: u64 = value
                .parse()
                .map_err(|_| "unsupported cache control value")?;
            if key != NVIDIA_SIZE && n > 1 {
                return Err("unsupported cache toggle value".into());
            }
            settings.values.insert(key.into(), n);
        } else if matches!(key, NVIDIA_PATH | VKD3D_PATH | DXVK_PATH | DXVK_LEGACY_PATH) {
            let path = PathBuf::from(value);
            if !path.is_absolute()
                || value.chars().any(char::is_control)
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err("non-absolute or ambiguous cache path".into());
            }
            settings.paths.insert(key.to_owned(), path);
        } else {
            settings.other_assignments = true;
        }
    }
    Ok(settings)
}

pub(crate) fn inspect(root: &Path, app_id: u32, selected: Option<u64>) -> LaunchEvidence {
    let entries = match fs::read_dir(root.join("userdata")) {
        Ok(entries) => entries,
        Err(_) => return LaunchEvidence::unavailable("Steam userdata unavailable"),
    };
    let mut candidates = Vec::new();
    let mut unreadable = false;
    for entry in entries {
        let Ok(entry) = entry else {
            unreadable = true;
            continue;
        };
        let Some(account) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        if selected.is_some() && selected != Some(account) {
            continue;
        }
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            unreadable = true;
            continue;
        }
        let file = entry.path().join("config/localconfig.vdf");
        match option_value(&file, app_id) {
            Ok(Some(options)) => candidates.push((account, options)),
            Ok(None) => {}
            Err(_) => unreadable = true,
        }
    }
    if unreadable {
        return LaunchEvidence::unavailable(
            "one or more account configs unreadable; select account or review manually",
        );
    }
    let [(account, raw)] = candidates.as_slice() else {
        return LaunchEvidence::unavailable(if candidates.is_empty() {
            "no account-scoped app settings found"
        } else {
            "multiple account settings; use --account with the local userdata account ID"
        });
    };
    match settings_from_options(raw) {
        Ok(settings) => LaunchEvidence {
            status: if raw.trim().is_empty() {
                "empty launch settings"
            } else {
                "literal assignments inspected; runtime not verified"
            }
            .into(),
            account: Some(*account),
            paths: settings.paths,
            values: settings.values,
            parsed: true,
            other_assignments: settings.other_assignments,
        },
        Err(reason) => LaunchEvidence {
            status: reason,
            account: Some(*account),
            paths: BTreeMap::new(),
            values: BTreeMap::new(),
            parsed: false,
            other_assignments: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_literal_assignments() {
        let paths = settings_from_options(
            r#"__GL_SHADER_DISK_CACHE=1 __GL_SHADER_DISK_CACHE_PATH="/home/test/cache with spaces" VKD3D_SHADER_CACHE_PATH=/home/test/vkd3d %command%"#,
        ).unwrap();
        assert_eq!(
            paths.paths[NVIDIA_PATH].as_path(),
            Path::new("/home/test/cache with spaces")
        );
        assert_eq!(
            paths.paths[VKD3D_PATH].as_path(),
            Path::new("/home/test/vkd3d")
        );
    }

    #[test]
    fn recognizes_version_specific_cache_controls_without_unrelated_values() {
        let settings = settings_from_options(
            "__GL_SHADER_DISK_CACHE=0 __GL_SHADER_DISK_CACHE_SIZE=21474836480 VKD3D_SHADER_CACHE_PATH=0 DXVK_SHADER_CACHE_PATH=/cache/dxvk DXVK_STATE_CACHE_PATH=/cache/legacy DXVK_SHADER_CACHE=1 DXVK_STATE_CACHE=0 SECRET=example %command%",
        ).unwrap();
        assert_eq!(settings.paths.len(), 2);
        assert_eq!(settings.paths[DXVK_PATH], Path::new("/cache/dxvk"));
        assert_eq!(settings.paths[DXVK_LEGACY_PATH], Path::new("/cache/legacy"));
        assert_eq!(settings.values[NVIDIA_ENABLE], 0);
        assert_eq!(settings.values[NVIDIA_SIZE], 21474836480);
        assert_eq!(settings.values[VKD3D_PATH], 0);
        assert_eq!(settings.values[DXVK_ENABLE], 1);
        assert_eq!(settings.values[DXVK_LEGACY_ENABLE], 0);
        assert!(!settings.values.contains_key("SECRET"));
        assert!(settings.other_assignments);
        assert!(settings_from_options("DXVK_SHADER_CACHE=maybe %command%").is_err());
        assert!(settings_from_options("DXVK_SHADER_CACHE_PATH=relative %command%").is_err());
    }

    #[test]
    fn rejects_ambiguous_or_dynamic_options() {
        for raw in [
            "__GL_SHADER_DISK_CACHE_PATH=$HOME/cache %command%",
            "gamemoderun %command%",
            "__GL_SHADER_DISK_CACHE_PATH=/a __GL_SHADER_DISK_CACHE_PATH=/b %command%",
            "%command% ; echo example",
            "__GL_SHADER_DISK_CACHE_PATH=relative %command%",
        ] {
            assert!(settings_from_options(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn reads_scoped_fixture_without_returning_unrelated_options() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("userdata/123/config");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("localconfig.vdf"),
            r#"
        "UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
            "2694490" { "LaunchOptions" "__GL_SHADER_DISK_CACHE_PATH=/tmp/cache %command%" }
        } } } } }"#,
        )
        .unwrap();
        let evidence = inspect(tmp.path(), 2694490, Some(123));
        assert_eq!(evidence.account, Some(123));
        assert_eq!(
            evidence.paths[NVIDIA_PATH].as_path(),
            Path::new("/tmp/cache")
        );
    }
}
