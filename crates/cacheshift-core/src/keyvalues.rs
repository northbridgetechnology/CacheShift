//! A bounded parser for the Valve KeyValues text subset used by Steam manifests.
//! Keeps duplicate keys so callers can reject ambiguous identity fields.
use std::{fs, io::Read, path::Path};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

#[derive(Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    Object(Vec<(String, Value)>),
}

impl Value {
    pub(crate) fn object(&self) -> Option<&[(String, Value)]> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn field(&self, key: &str) -> Result<Option<&Value>, String> {
        let mut matches = self
            .object()
            .ok_or_else(|| "expected object".to_string())?
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key));
        let first = matches.next().map(|(_, value)| value);
        if matches.next().is_some() {
            return Err(format!("duplicate field: {key}"));
        }
        Ok(first)
    }

    pub(crate) fn text(&self) -> Result<&str, String> {
        match self {
            Self::Text(s) => Ok(s),
            _ => Err("expected text".into()),
        }
    }

    pub(crate) fn required(&self, key: &str) -> Result<&Value, String> {
        self.field(key)?
            .ok_or_else(|| format!("missing field: {key}"))
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Open,
    Close,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut chars = input.trim_start_matches('\u{feff}').chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            '"' => {
                let mut word = String::new();
                let mut closed = false;
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some(next @ ('"' | '\\')) => word.push(next),
                            Some(next) => {
                                word.push('\\');
                                word.push(next);
                            }
                            None => return Err("unterminated escape".into()),
                        },
                        _ => word.push(ch),
                    }
                }
                if !closed {
                    return Err("unterminated quoted string".into());
                }
                tokens.push(Token::Word(word));
            }
            _ => {
                let mut word = String::from(c);
                while let Some(next) = chars.peek().copied() {
                    if next.is_whitespace() || matches!(next, '{' | '}' | '"') {
                        break;
                    }
                    word.push(chars.next().unwrap());
                }
                tokens.push(Token::Word(word));
            }
        }
    }
    Ok(tokens)
}

fn parse_object(
    tokens: &[Token],
    index: &mut usize,
    nested: bool,
    depth: usize,
) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err("KeyValues nesting limit exceeded".into());
    }
    let mut entries = Vec::new();
    loop {
        let key = match tokens.get(*index) {
            Some(Token::Word(key)) => {
                *index += 1;
                key.clone()
            }
            Some(Token::Close) if nested => {
                *index += 1;
                break;
            }
            None if !nested => break,
            _ => return Err("expected key or closing brace".into()),
        };
        if key.starts_with('#') || key.starts_with('[') {
            return Err("unsupported KeyValues directive or conditional".into());
        }
        let value = match tokens.get(*index) {
            Some(Token::Word(word)) => {
                *index += 1;
                Value::Text(word.clone())
            }
            Some(Token::Open) => {
                *index += 1;
                parse_object(tokens, index, true, depth + 1)?
            }
            _ => return Err(format!("missing value for {key}")),
        };
        entries.push((key, value));
    }
    Ok(Value::Object(entries))
}

pub(crate) fn parse(input: &str) -> Result<Value, String> {
    if input.len() as u64 > MAX_BYTES {
        return Err("KeyValues input exceeds limit".into());
    }
    let tokens = tokenize(input)?;
    let mut index = 0;
    parse_object(&tokens, &mut index, false, 0)
}

pub(crate) fn read(path: &Path) -> Result<Value, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err("not a regular metadata file or exceeds read limit".into());
    }
    let mut data = String::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut data)
        .map_err(|e| e.to_string())?;
    parse(&data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_fields_and_escaped_strings() {
        let raw = r#""root" { // comment
            "path" "C:\\Games\\Steam Library"
            "name" "A \"quoted\" game"
            "apps" { "123" "500" }
        }"#;
        let root = parse(raw).unwrap();
        let root = root.required("root").unwrap();
        assert_eq!(
            root.required("path").unwrap().text().unwrap(),
            r"C:\Games\Steam Library"
        );
        assert_eq!(
            root.required("name").unwrap().text().unwrap(),
            "A \"quoted\" game"
        );
    }

    #[test]
    fn rejects_truncation_and_duplicate_identity() {
        assert!(parse(r#""a" { "b" "c""#).is_err());
        let v = parse(r#""path" "a" "path" "b""#).unwrap();
        assert!(v.field("path").is_err());
    }
}
