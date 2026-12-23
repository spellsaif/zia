//! TypeScript/JSX stripping (`oxc_transformer`) and module resolution (`oxc_resolver`).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_resolver::{ResolveOptions, Resolver, TsconfigDiscovery};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{TransformOptions, Transformer};

/// Error returned when transpiling TypeScript/JSX or resolving ES module specifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsError {
    pub message: String,
}

impl fmt::Display for TsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for TsError {}

/// Returns `true` for TypeScript or JSX source extensions handled by `oxc_transformer`.
pub fn is_transformable_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ts" | "tsx" | "mts" | "cts" | "jsx")
    )
}

/// Strips TypeScript types (and transforms JSX/enums) for `path`.
/// Plain JavaScript files pass through untouched for zero cold-start overhead.
pub fn strip_typescript(source: &str, path: &Path) -> Result<String, TsError> {
    if !is_transformable_path(path) {
        return Ok(source.to_string());
    }

    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();

    if !parsed.diagnostics.is_empty() {
        let message = parsed
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(TsError { message });
    }

    let mut program = parsed.program;
    let semantic = SemanticBuilder::new().with_enum_eval(true).build(&program);
    if !semantic.diagnostics.is_empty() {
        let message = semantic
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(TsError { message });
    }

    let scoping = semantic.semantic.into_scoping();
    let options = TransformOptions::default();
    let transformed =
        Transformer::new(&allocator, path, &options).build_with_scoping(scoping, &mut program);
    if !transformed.diagnostics.is_empty() {
        let message = transformed
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(TsError { message });
    }

    Ok(Codegen::new().build(&program).code)
}

/// ES module resolver backed by `oxc_resolver`.
pub struct ModuleResolver {
    inner: Resolver,
}

impl Default for ModuleResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl ModuleResolver {
    pub fn new() -> Self {
        let options = ResolveOptions {
            extensions: vec![
                ".ts".into(),
                ".tsx".into(),
                ".mts".into(),
                ".cts".into(),
                ".js".into(),
                ".jsx".into(),
                ".mjs".into(),
                ".cjs".into(),
                ".json".into(),
            ],
            extension_alias: vec![
                (
                    ".js".into(),
                    vec![".js".into(), ".ts".into(), ".tsx".into()],
                ),
                (".mjs".into(), vec![".mjs".into(), ".mts".into()]),
                (".jsx".into(), vec![".jsx".into(), ".tsx".into()]),
            ],
            condition_names: vec!["import".into(), "module".into(), "default".into()],
            main_fields: vec!["module".into(), "main".into()],
            tsconfig: Some(TsconfigDiscovery::Auto),
            ..ResolveOptions::default()
        };
        Self {
            inner: Resolver::new(options),
        }
    }

    /// Resolves `specifier` imported from `referrer` into a filesystem path.
    pub fn resolve(&self, specifier: &str, referrer: &Path) -> Result<PathBuf, TsError> {
        let normalized_referrer = referrer
            .to_str()
            .and_then(strip_file_url)
            .map(PathBuf::from);
        let effective_referrer = normalized_referrer.as_deref().unwrap_or(referrer);
        let dir = effective_referrer
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        self.inner
            .resolve(dir, specifier)
            .map(|res| res.full_path())
            .map_err(|err| TsError {
                message: format!(
                    "failed to resolve '{specifier}' from '{}': {err}",
                    referrer.display()
                ),
            })
    }
}

fn strip_file_url(raw: &str) -> Option<&str> {
    let rest = raw.strip_prefix("file://")?;
    // On Windows `file:///C:/foo` has a leading slash before the drive letter.
    let bytes = rest.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        Some(&rest[1..])
    } else {
        Some(rest)
    }
}

/// Reads `path` from disk and transpiles TypeScript/JSX if needed.
/// Returns `(canonical_key, js_source)`.
pub fn load_module_source(path: &Path) -> Result<(String, String), TsError> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = fs::read_to_string(&canonical).map_err(|err| TsError {
        message: format!("failed to read module '{}': {err}", canonical.display()),
    })?;
    let js = strip_typescript(&raw, &canonical)?;
    Ok((canonical.to_string_lossy().into_owned(), js))
}
