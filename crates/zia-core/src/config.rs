//! `zia.json` / `zia.jsonc` configuration parsing and discovery.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use lumen::bytecode::Tier;
use serde::Deserialize;

use crate::permissions::Permissions;

/// Adaptive JIT mode configured via `zia.json` / `zia.jsonc`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JitMode {
    #[default]
    Auto,
    Bytecode,
    Jit,
}

impl JitMode {
    pub fn to_tier(self) -> Tier {
        match self {
            Self::Auto | Self::Bytecode => Tier::Bytecode,
            Self::Jit => Tier::Jit,
        }
    }
}

/// Optional permission entries in `zia.json` / `zia.jsonc`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionsConfig {
    #[serde(default)]
    pub read: Vec<String>,
    #[serde(default)]
    pub write: Vec<String>,
    #[serde(default)]
    pub net: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

/// Parsed `zia.json` / `zia.jsonc` document.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZiaConfig {
    #[serde(rename = "$schema", default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub permissions: PermissionsConfig,
    #[serde(default)]
    pub jit: JitMode,
}

/// Error returned when discovering or parsing `zia.json` / `zia.jsonc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config error: {}", self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Strips JSONC `//` line comments, `/* ... */` block comments, and trailing commas
/// while preserving string literals and escape sequences. Returns the original input
/// on an unterminated block comment. Use ZiaConfig::parse_jsonc for diagnostics.
pub fn strip_jsonc(input: &str) -> String {
    normalize_jsonc(input).unwrap_or_else(|_| input.to_owned())
}

fn normalize_jsonc(input: &str) -> Result<String, ConfigError> {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < bytes.len() {
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }

        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            i += 1;
        } else if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    no_comments.push('\n');
                }
                i += 1;
            }
            if i + 1 >= bytes.len() {
                return Err(ConfigError {
                    message: "unterminated block comment".into(),
                });
            }
            no_comments.push(' ');
            i += 2;
        } else {
            no_comments.push(ch);
            i += ch.len_utf8();
        }
    }

    Ok(strip_trailing_commas(&no_comments))
}

fn strip_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < bytes.len() {
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            i += 1;
            continue;
        }

        if ch == ',' {
            let mut look = i + 1;
            while look < bytes.len() && (bytes[look] as char).is_ascii_whitespace() {
                look += 1;
            }
            if look < bytes.len() && matches!(bytes[look], b'}' | b']') {
                i += 1;
                continue;
            }
        }

        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

impl ZiaConfig {
    /// Parses a `zia.json` or `zia.jsonc` document from text.
    pub fn parse_jsonc(input: &str) -> Result<Self, ConfigError> {
        let normalized = normalize_jsonc(input)?;
        serde_json::from_str(&normalized).map_err(|err| ConfigError {
            message: err.to_string(),
        })
    }

    /// Loads `zia.jsonc` (preferred) or `zia.json` from `dir`, returning `Ok(None)` if absent.
    pub fn discover_in_dir(dir: &Path) -> Result<Option<(PathBuf, Self)>, ConfigError> {
        for candidate in ["zia.jsonc", "zia.json"] {
            let path = dir.join(candidate);
            if path.is_file() {
                let cfg = Self::load_file(&path)?;
                return Ok(Some((path, cfg)));
            }
        }
        Ok(None)
    }

    /// Loads a specific config file path.
    pub fn load_file(path: &Path) -> Result<Self, ConfigError> {
        let text = fs::read_to_string(path).map_err(|err| ConfigError {
            message: format!("failed to read '{}': {err}", path.display()),
        })?;
        Self::parse_jsonc(&text).map_err(|err| ConfigError {
            message: format!("invalid config '{}': {}", path.display(), err.message),
        })
    }

    /// Applies this config's permission lists onto `perms`, resolving relative paths
    /// against `base_dir`.
    pub fn apply_permissions(&self, perms: &mut Permissions, base_dir: &Path) {
        for p in &self.permissions.read {
            perms.allow_read(p, base_dir);
        }
        for p in &self.permissions.write {
            perms.allow_write(p, base_dir);
        }
        for host in &self.permissions.net {
            perms.allow_net(host);
        }
        for var in &self.permissions.env {
            perms.allow_env(var);
        }
    }
}
