//! Precompiles Zia's static JS bootstrap modules to `lumen` embedded AST snapshots at build time
//! so cold start decodes deferred static views under `Tier::Interp` instead of re-lexing,
//! re-parsing, and bytecode-compiling 100+ KB of JS on every boot.

use std::path::PathBuf;

const JS_MODULES: &[&str] = &[
    "abort",
    "streams",
    "form_data",
    "web_http",
    "ws",
    "serve",
    "fetch",
    "crypto",
    "web_apis",
];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src_dir = manifest.join("src");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    for name in JS_MODULES {
        let path = src_dir.join(format!("{name}.js"));
        println!("cargo:rerun-if-changed={}", path.display());
        let src = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let snap = lumen::compile_snapshot(&src)
            .unwrap_or_else(|e| panic!("{name}.js failed to parse for snapshot: {e}"));
        let index = lumen::embedded_index(&snap)
            .unwrap_or_else(|e| panic!("{name}.js snapshot failed index validation: {e}"));
        std::fs::write(out_dir.join(format!("{name}.snap")), &snap)
            .unwrap_or_else(|e| panic!("failed to write {name}.snap: {e}"));
        std::fs::write(out_dir.join(format!("{name}_index.rs")), index)
            .unwrap_or_else(|e| panic!("failed to write {name}_index.rs: {e}"));
    }
    println!("cargo:rerun-if-changed=build.rs");
}
