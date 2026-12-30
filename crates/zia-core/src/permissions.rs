//! Capability-based permissions enforced when `--sandbox` is enabled.

use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Scope for a single capability (`read`, `write`, `net`, `env`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowRule<T> {
    None,
    All,
    List(Vec<T>),
}

/// Error returned when a sandboxed script attempts an unauthorized operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDenied {
    pub capability: &'static str,
    pub target: String,
}

impl fmt::Display for PermissionDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PermissionDenied: {} access to '{}' is denied",
            self.capability, self.target
        )
    }
}

impl std::error::Error for PermissionDenied {}

/// Effective capability policy attached to a [`crate::Runtime`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permissions {
    sandboxed: bool,
    read: AllowRule<PathBuf>,
    write: AllowRule<PathBuf>,
    net: AllowRule<String>,
    env: AllowRule<String>,
}

impl Default for Permissions {
    fn default() -> Self {
        Self::unrestricted()
    }
}

impl Permissions {
    /// Zero-friction default: full local system access when `--sandbox` is not passed.
    pub fn unrestricted() -> Self {
        Self {
            sandboxed: false,
            read: AllowRule::All,
            write: AllowRule::All,
            net: AllowRule::All,
            env: AllowRule::All,
        }
    }

    /// Opt-in default-deny sandbox: zero OS privileges until explicitly granted.
    pub fn sandboxed() -> Self {
        Self {
            sandboxed: true,
            read: AllowRule::None,
            write: AllowRule::None,
            net: AllowRule::None,
            env: AllowRule::None,
        }
    }

    pub fn is_sandboxed(&self) -> bool {
        self.sandboxed
    }

    pub fn allow_all_read(&mut self) {
        self.read = AllowRule::All;
    }

    pub fn allow_read(&mut self, path: impl AsRef<Path>, base_dir: &Path) {
        push_path_rule(
            &mut self.read,
            resolve_and_canonicalize(path.as_ref(), base_dir),
        );
    }

    pub fn allow_all_write(&mut self) {
        self.write = AllowRule::All;
    }

    pub fn allow_write(&mut self, path: impl AsRef<Path>, base_dir: &Path) {
        push_path_rule(
            &mut self.write,
            resolve_and_canonicalize(path.as_ref(), base_dir),
        );
    }

    pub fn allow_all_net(&mut self) {
        self.net = AllowRule::All;
    }

    pub fn allow_net(&mut self, host: impl Into<String>) {
        let host = host.into().trim().to_ascii_lowercase();
        if !host.is_empty() {
            push_string_rule(&mut self.net, host);
        }
    }

    pub fn allow_all_env(&mut self) {
        self.env = AllowRule::All;
    }

    pub fn allow_env(&mut self, var: impl Into<String>) {
        let var = var.into().trim().to_string();
        if !var.is_empty() {
            push_string_rule(&mut self.env, var);
        }
    }

    pub fn check_read(&self, path: &Path) -> Result<(), PermissionDenied> {
        check_path(&self.read, "read", path)
    }

    pub fn check_write(&self, path: &Path) -> Result<(), PermissionDenied> {
        check_path(&self.write, "write", path)
    }

    pub fn check_net(&self, host: &str) -> Result<(), PermissionDenied> {
        match &self.net {
            AllowRule::All => Ok(()),
            AllowRule::None => Err(PermissionDenied {
                capability: "net",
                target: host.to_string(),
            }),
            AllowRule::List(allowed) => {
                let candidate = host.trim().to_ascii_lowercase();
                if allowed.iter().any(|entry| entry == &candidate) {
                    Ok(())
                } else {
                    Err(PermissionDenied {
                        capability: "net",
                        target: host.to_string(),
                    })
                }
            }
        }
    }

    pub fn check_env(&self, var: &str) -> Result<(), PermissionDenied> {
        match &self.env {
            AllowRule::All => Ok(()),
            AllowRule::None => Err(PermissionDenied {
                capability: "env",
                target: var.to_string(),
            }),
            AllowRule::List(allowed) => {
                if allowed.iter().any(|entry| entry == var) {
                    Ok(())
                } else {
                    Err(PermissionDenied {
                        capability: "env",
                        target: var.to_string(),
                    })
                }
            }
        }
    }

    pub fn env_rule(&self) -> &AllowRule<String> {
        &self.env
    }
}

fn push_path_rule(rule: &mut AllowRule<PathBuf>, entry: PathBuf) {
    match rule {
        AllowRule::All => {}
        AllowRule::None => *rule = AllowRule::List(vec![entry]),
        AllowRule::List(list) => list.push(entry),
    }
}

fn push_string_rule(rule: &mut AllowRule<String>, entry: String) {
    match rule {
        AllowRule::All => {}
        AllowRule::None => *rule = AllowRule::List(vec![entry]),
        AllowRule::List(list) => list.push(entry),
    }
}

fn check_path(
    rule: &AllowRule<PathBuf>,
    capability: &'static str,
    target: &Path,
) -> Result<(), PermissionDenied> {
    match rule {
        AllowRule::All => Ok(()),
        AllowRule::None => Err(PermissionDenied {
            capability,
            target: target.display().to_string(),
        }),
        AllowRule::List(allowed) => {
            if target.to_string_lossy().contains('\0') {
                return Err(PermissionDenied {
                    capability,
                    target: target.display().to_string(),
                });
            }
            let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let resolved = resolve_and_canonicalize(target, &base);
            if allowed.iter().any(|root| resolved.starts_with(root)) {
                Ok(())
            } else {
                Err(PermissionDenied {
                    capability,
                    target: target.display().to_string(),
                })
            }
        }
    }
}

/// Resolves `path` against `base_dir`, canonicalizes existing ancestors (resolving symlinks),
/// and lexically replays any non-existent tail components so `..` traversal and symlink escapes
/// cannot bypass component-wise `starts_with` checks.
fn resolve_and_canonicalize(path: &Path, base_dir: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    };

    if let Ok(canon) = fs::canonicalize(&abs) {
        return canon;
    }

    let mut existing = abs.as_path();
    let mut tail: Vec<Component<'_>> = Vec::new();
    while let Some(file_name) = existing.components().next_back() {
        if let Ok(canon) = fs::canonicalize(existing) {
            let mut out = canon;
            for comp in tail.into_iter().rev() {
                match comp {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        out.pop();
                    }
                    Component::Normal(seg) => out.push(seg),
                    Component::RootDir | Component::Prefix(_) => {}
                }
            }
            return out;
        }
        tail.push(file_name);
        match existing.parent() {
            Some(parent) if parent != existing => existing = parent,
            _ => break,
        }
    }

    normalize_lexical(&abs)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
