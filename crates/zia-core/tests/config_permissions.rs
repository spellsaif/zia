use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use zia_core::{JitMode, Permissions, Tier, ZiaConfig};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zia-cfg-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn jsonc_parses_line_comments_block_comments_and_trailing_commas() {
    let input = r#"{
        // schema reference
        "$schema": "./docs/zia.schema.json",
        /* block comment
           spanning lines */
        "permissions": {
            "read": ["./data",],
            "write": ["./out",],
            "net": ["api.example.com",],
            "env": ["API_KEY",],
        },
        "jit": "jit", // enable native tier
    }"#;

    let cfg = ZiaConfig::parse_jsonc(input).expect("valid JSONC should parse");
    assert_eq!(cfg.schema.as_deref(), Some("./docs/zia.schema.json"));
    assert_eq!(cfg.permissions.read, vec!["./data"]);
    assert_eq!(cfg.permissions.write, vec!["./out"]);
    assert_eq!(cfg.permissions.net, vec!["api.example.com"]);
    assert_eq!(cfg.permissions.env, vec!["API_KEY"]);
    assert_eq!(cfg.jit, JitMode::Jit);
}

#[test]
fn jsonc_preserves_comment_like_sequences_inside_strings() {
    let input = r#"{
        "permissions": {
            "net": ["https://api.example.com/*keep*/path"],
        },
        "jit": "auto"
    }"#;

    let cfg = ZiaConfig::parse_jsonc(input).expect("strings containing // and /* must stay intact");
    assert_eq!(
        cfg.permissions.net,
        vec!["https://api.example.com/*keep*/path"]
    );
    assert_eq!(cfg.jit, JitMode::Auto);
}

#[test]
fn config_rejects_unknown_fields_and_invalid_jit_mode() {
    assert!(ZiaConfig::parse_jsonc(r#"{ "typo": true }"#).is_err());
    assert!(ZiaConfig::parse_jsonc(r#"{ "jit": "turbo" }"#).is_err());
}

#[test]
fn config_discovers_zia_jsonc_before_zia_json() {
    let dir = unique_temp_dir("discover");
    fs::write(dir.join("zia.json"), r#"{ "jit": "bytecode" }"#).unwrap();
    fs::write(dir.join("zia.jsonc"), r#"{ "jit": "jit", }"#).unwrap();

    let (path, cfg) = ZiaConfig::discover_in_dir(&dir)
        .expect("discover should succeed")
        .expect("config should exist");
    let _ = fs::remove_dir_all(&dir);

    assert!(path.ends_with("zia.jsonc"));
    assert_eq!(cfg.jit, JitMode::Jit);
}

#[test]
fn config_jit_mode_maps_to_expected_tier() {
    assert_eq!(JitMode::Auto.to_tier(), Tier::Bytecode);
    assert_eq!(JitMode::Bytecode.to_tier(), Tier::Bytecode);
    assert_eq!(JitMode::Jit.to_tier(), Tier::Jit);
}

#[test]
fn unrestricted_permissions_allow_everything() {
    let perms = Permissions::unrestricted();
    assert!(!perms.is_sandboxed());
    assert!(perms.check_read("/etc/hosts".as_ref()).is_ok());
    assert!(perms.check_write("/tmp/anything".as_ref()).is_ok());
    assert!(perms.check_net("example.com").is_ok());
    assert!(perms.check_env("HOME").is_ok());
}

#[test]
fn sandbox_default_denies_all_capabilities() {
    let perms = Permissions::sandboxed();
    assert!(perms.is_sandboxed());
    assert!(perms
        .check_read("/etc/hosts".as_ref())
        .unwrap_err()
        .to_string()
        .contains("PermissionDenied"));
    assert!(perms
        .check_write("/tmp/out".as_ref())
        .unwrap_err()
        .to_string()
        .contains("PermissionDenied"));
    assert!(perms
        .check_net("example.com")
        .unwrap_err()
        .to_string()
        .contains("PermissionDenied"));
    assert!(perms
        .check_env("SECRET")
        .unwrap_err()
        .to_string()
        .contains("PermissionDenied"));
}

#[test]
fn sandbox_allows_scoped_read_and_write_paths() {
    let root = unique_temp_dir("scoped");
    let data = root.join("data");
    let out = root.join("out");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&out).unwrap();
    let sample = data.join("hello.txt");
    fs::write(&sample, "hi").unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_read("./data", &root);
    perms.allow_write("./out", &root);

    assert!(perms.check_read(&sample).is_ok());
    assert!(perms.check_write(&sample).is_err());
    assert!(perms.check_write(&out.join("new.txt")).is_ok());
    assert!(perms.check_read(&out.join("new.txt")).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sandbox_blocks_prefix_confusion_siblings() {
    let root = unique_temp_dir("sibling");
    let data = root.join("data");
    let sibling = root.join("data-evil");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    let secret = sibling.join("secret.txt");
    fs::write(&secret, "nope").unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_read(&data, &root);

    assert!(perms.check_read(&secret).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sandbox_blocks_dotdot_traversal_outside_allowed_dir() {
    let root = unique_temp_dir("traversal");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let secret = root.join("secret.txt");
    fs::write(&secret, "top-secret").unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_read(&data, &root);

    assert!(perms.check_read(&data.join("../secret.txt")).is_err());
    assert!(perms
        .check_read(&data.join("sub/../../secret.txt"))
        .is_err());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn sandbox_blocks_symlink_escaping_allowed_dir() {
    let root = unique_temp_dir("symlink");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let outside = root.join("outside.txt");
    fs::write(&outside, "secret").unwrap();
    let link = data.join("escape.txt");
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_read(&data, &root);
    perms.allow_write(&data, &root);

    assert!(perms.check_read(&link).is_err());
    assert!(perms.check_write(&link).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sandbox_allows_nonexistent_target_inside_allowed_dir() {
    let root = unique_temp_dir("nonexistent");
    let out = root.join("out");
    fs::create_dir_all(&out).unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_write(&out, &root);

    assert!(perms.check_write(&out.join("nested/deep/file.txt")).is_ok());
    assert!(perms
        .check_write(&out.join("nested/../../escape.txt"))
        .is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sandbox_checks_net_and_env_capabilities() {
    let mut perms = Permissions::sandboxed();
    perms.allow_net("api.example.com");
    perms.allow_env("PUBLIC_KEY");

    assert!(perms.check_net("api.example.com").is_ok());
    assert!(perms.check_net("evil.example.com").is_err());
    assert!(perms.check_env("PUBLIC_KEY").is_ok());
    assert!(perms.check_env("SECRET_TOKEN").is_err());
}

#[test]
fn sandbox_bare_allow_all_grants_capability() {
    let mut perms = Permissions::sandboxed();
    perms.allow_all_read();
    perms.allow_all_write();
    perms.allow_all_net();
    perms.allow_all_env();

    assert!(perms.check_read("/any/path".as_ref()).is_ok());
    assert!(perms.check_write("/any/path".as_ref()).is_ok());
    assert!(perms.check_net("any.host").is_ok());
    assert!(perms.check_env("ANY_VAR").is_ok());
}
