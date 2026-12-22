use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use zia_core::{ConsoleSink, Permissions, Runtime, RuntimeConfig, RuntimeError};
use zia_ops::install_core;

struct CaptureSink {
    stdout: Rc<RefCell<Vec<String>>>,
}

impl ConsoleSink for CaptureSink {
    fn write_stdout(&mut self, line: &str) {
        self.stdout.borrow_mut().push(line.to_string());
    }

    fn write_stderr(&mut self, _line: &str) {}
}

fn new_runtime(permissions: Permissions) -> (Runtime, Rc<RefCell<Vec<String>>>) {
    let mut rt = Runtime::with_config(RuntimeConfig {
        permissions,
        ..RuntimeConfig::default()
    });
    let stdout = Rc::new(RefCell::new(Vec::new()));
    rt.set_console_sink(Box::new(CaptureSink {
        stdout: Rc::clone(&stdout),
    }));
    install_core(&mut rt);
    (rt, stdout)
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zia-sbx-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn js_quote(path: &std::path::Path) -> String {
    format!("{:?}", path.to_string_lossy())
}

#[test]
fn sandbox_denies_unauthorized_read_with_permission_denied() {
    let dir = unique_temp_dir("deny-read");
    let file = dir.join("secret.txt");
    fs::write(&file, "secret").unwrap();

    let (mut rt, _) = new_runtime(Permissions::sandboxed());
    let err = rt
        .eval_script(&format!(r#"Zia.readTextFile({});"#, js_quote(&file)))
        .expect_err("sandbox must deny unauthorized read");
    let _ = fs::remove_dir_all(&dir);

    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("PermissionDenied"), "got: {message}");
        }
        other => panic!("expected Thrown PermissionDenied, got {other:?}"),
    }
}

#[test]
fn sandbox_denies_unauthorized_write_with_permission_denied() {
    let dir = unique_temp_dir("deny-write");
    let file = dir.join("blocked.txt");

    let (mut rt, _) = new_runtime(Permissions::sandboxed());
    let err = rt
        .eval_script(&format!(r#"Zia.writeFile({}, "nope");"#, js_quote(&file)))
        .expect_err("sandbox must deny unauthorized write");
    assert!(!file.exists(), "blocked write must never create the file");
    let _ = fs::remove_dir_all(&dir);

    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("PermissionDenied"), "got: {message}");
        }
        other => panic!("expected Thrown PermissionDenied, got {other:?}"),
    }
}

#[test]
fn sandbox_denies_stat_without_read_permission() {
    let dir = unique_temp_dir("deny-stat");
    let file = dir.join("info.txt");
    fs::write(&file, "data").unwrap();

    let (mut rt, _) = new_runtime(Permissions::sandboxed());
    let err = rt
        .eval_script(&format!(r#"Zia.stat({});"#, js_quote(&file)))
        .expect_err("sandbox must deny stat without read permission");
    let _ = fs::remove_dir_all(&dir);

    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("PermissionDenied"), "got: {message}");
        }
        other => panic!("expected Thrown PermissionDenied, got {other:?}"),
    }
}

#[test]
fn sandbox_allows_scoped_read_and_blocks_traversal_and_sibling() {
    let root = unique_temp_dir("scoped-fs");
    let allowed = root.join("data");
    let sibling = root.join("data-evil");
    fs::create_dir_all(&allowed).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    let ok_file = allowed.join("ok.txt");
    let evil_file = sibling.join("evil.txt");
    let parent_file = root.join("parent.txt");
    fs::write(&ok_file, "allowed-ok").unwrap();
    fs::write(&evil_file, "nope").unwrap();
    fs::write(&parent_file, "nope").unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_read(&allowed, &root);

    let (mut rt, out) = new_runtime(perms);
    let script = format!(
        r#"
        (async () => {{
            const text = await Zia.readTextFile({ok});
            console.log(text);
            for (const bad of [{sibling}, {traversal}]) {{
                try {{
                    await Zia.readTextFile(bad);
                    console.log("LEAKED");
                }} catch (e) {{
                    console.log("blocked:" + e.message.includes("PermissionDenied"));
                }}
            }}
        }})();
        "#,
        ok = js_quote(&ok_file),
        sibling = js_quote(&evil_file),
        traversal = js_quote(&allowed.join("../parent.txt")),
    );
    let res = rt.eval_script(&script);
    let _ = fs::remove_dir_all(&root);

    res.expect("scoped read script should succeed");
    assert_eq!(
        *out.borrow(),
        vec!["allowed-ok", "blocked:true", "blocked:true"]
    );
}

#[cfg(unix)]
#[test]
fn sandbox_blocks_symlink_escape_on_read_and_write() {
    let root = unique_temp_dir("sym-fs");
    let allowed = root.join("data");
    fs::create_dir_all(&allowed).unwrap();
    let outside = root.join("outside.txt");
    fs::write(&outside, "secret").unwrap();
    let link = allowed.join("link.txt");
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    let mut perms = Permissions::sandboxed();
    perms.allow_read(&allowed, &root);
    perms.allow_write(&allowed, &root);

    let (mut rt, out) = new_runtime(perms);
    let script = format!(
        r#"
        (async () => {{
            try {{
                await Zia.readTextFile({link});
                console.log("READ-LEAK");
            }} catch (e) {{
                console.log("read-denied:" + e.message.includes("PermissionDenied"));
            }}
            try {{
                await Zia.writeFile({link}, "pwned");
                console.log("WRITE-LEAK");
            }} catch (e) {{
                console.log("write-denied:" + e.message.includes("PermissionDenied"));
            }}
        }})();
        "#,
        link = js_quote(&link),
    );
    let res = rt.eval_script(&script);
    let outside_contents = fs::read_to_string(&outside).unwrap();
    let _ = fs::remove_dir_all(&root);

    res.expect("symlink escape checks should succeed");
    assert_eq!(outside_contents, "secret");
    assert_eq!(*out.borrow(), vec!["read-denied:true", "write-denied:true"]);
}

#[test]
fn sandbox_two_phase_checks_permission_only_after_coercing_path() {
    let dir = unique_temp_dir("coerce-order");
    let file = dir.join("secret.txt");
    fs::write(&file, "secret").unwrap();

    let (mut rt, out) = new_runtime(Permissions::sandboxed());
    let script = format!(
        r#"
        const p = {{
            toString() {{
                console.log("coerced-first");
                return {file};
            }}
        }};
        try {{
            Zia.readFile(p);
        }} catch (e) {{
            console.log("denied:" + e.message.includes("PermissionDenied"));
        }}
        "#,
        file = js_quote(&file),
    );
    let res = rt.eval_script(&script);
    let _ = fs::remove_dir_all(&dir);

    res.expect("coercion order test should succeed");
    assert_eq!(*out.borrow(), vec!["coerced-first", "denied:true"]);
}
