use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn zia_bin() -> &'static str {
    env!("CARGO_BIN_EXE_zia")
}

fn temp_script(name: &str, contents: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("zia-test-{name}-{}-{nanos}.js", std::process::id()));
    fs::write(&path, contents).expect("should write temp script");
    path
}

#[test]
fn cli_version_flag_prints_version_and_exits_zero() {
    for flag in ["--version", "-V"] {
        let output = Command::new(zia_bin()).arg(flag).output().unwrap();
        assert!(output.status.success(), "{flag} failed: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!("zia {}", env!("CARGO_PKG_VERSION"))),
            "unexpected stdout for {flag}: {stdout:?}"
        );
    }
}

#[test]
fn cli_help_flag_prints_usage_and_exits_zero() {
    for flag in ["--help", "-h"] {
        let output = Command::new(zia_bin()).arg(flag).output().unwrap();
        assert!(output.status.success(), "{flag} failed: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("zia run"), "missing run usage: {stdout:?}");
        assert!(
            stdout.contains("zia eval"),
            "missing eval usage: {stdout:?}"
        );
    }
}

#[test]
fn cli_run_executes_js_file_with_console_and_microtask() {
    let script = temp_script(
        "hello",
        r#"
        console.log("hello from zia");
        queueMicrotask(() => console.log("microtask done"));
        "#,
    );

    let output = Command::new(zia_bin())
        .args(["run", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&script);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "hello from zia\nmicrotask done\n");
}

#[test]
fn cli_eval_executes_inline_js() {
    let output = Command::new(zia_bin())
        .args(["eval", r#"console.log("sum", 20 + 22)"#])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "sum 42\n");
}

#[test]
fn cli_run_missing_file_exits_nonzero() {
    let output = Command::new(zia_bin())
        .args(["run", "/nonexistent/path/to/zia-missing.js"])
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
}

#[test]
fn cli_run_syntax_error_exits_nonzero() {
    let script = temp_script("syntax-err", "function ( {");
    let output = Command::new(zia_bin())
        .args(["run", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&script);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("SyntaxError"), "stderr: {stderr:?}");
}

#[test]
fn cli_run_thrown_error_exits_nonzero() {
    let script = temp_script("throw-err", r#"throw new Error("kaboom");"#);
    let output = Command::new(zia_bin())
        .args(["run", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&script);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("kaboom"), "stderr: {stderr:?}");
}

#[test]
fn cli_run_unhandled_rejection_exits_nonzero() {
    let script = temp_script("reject", r#"Promise.reject(new Error("nope"));"#);
    let output = Command::new(zia_bin())
        .args(["run", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_file(&script);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("nope"), "stderr: {stderr:?}");
}

#[test]
fn cli_unknown_command_exits_with_usage_error() {
    let output = Command::new(zia_bin()).arg("bogus").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!output.stderr.is_empty());
}
