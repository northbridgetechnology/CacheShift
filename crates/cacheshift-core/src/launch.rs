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

pub(crate) struct LaunchEvidence {
    pub status: String,
    pub account: Option<u64>,
    pub paths: BTreeMap<String, PathBuf>,
}

impl LaunchEvidence {
    fn unavailable(status: impl Into<String>) -> Self {
        Self {
            status: status.into(),
            account: None,
            paths: BTreeMap::new(),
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
        if matches!(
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
        ) {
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

fn paths_from_options(raw: &str) -> Result<BTreeMap<String, PathBuf>, String> {
    let words = literal_words(raw)?;
    let mut paths = BTreeMap::new();
    if words.is_empty() {
        return Ok(paths);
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
        if matches!(key, NVIDIA_PATH | VKD3D_PATH) {
            let path = PathBuf::from(value);
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err("non-absolute or ambiguous cache path".into());
            }
            paths.insert(key.to_owned(), path);
        }
    }
    Ok(paths)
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
    match paths_from_options(raw) {
        Ok(paths) => LaunchEvidence {
            status: if raw.trim().is_empty() {
                "empty launch settings"
            } else {
                "literal assignments inspected; runtime not verified"
            }
            .into(),
            account: Some(*account),
            paths,
        },
        Err(reason) => LaunchEvidence {
            status: reason,
            account: Some(*account),
            paths: BTreeMap::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_literal_assignments() {
        let paths = paths_from_options(
            r#"__GL_SHADER_DISK_CACHE=1 __GL_SHADER_DISK_CACHE_PATH="/home/test/cache with spaces" VKD3D_SHADER_CACHE_PATH=/home/test/vkd3d %command%"#,
        ).unwrap();
        assert_eq!(
            paths[NVIDIA_PATH].as_path(),
            Path::new("/home/test/cache with spaces")
        );
        assert_eq!(paths[VKD3D_PATH].as_path(), Path::new("/home/test/vkd3d"));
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
            assert!(paths_from_options(raw).is_err(), "{raw}");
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
