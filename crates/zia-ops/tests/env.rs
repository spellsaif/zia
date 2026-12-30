use std::cell::RefCell;
use std::rc::Rc;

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

#[test]
fn env_get_has_and_to_object_unrestricted() {
    let ok_key = format!("ZIA_ENV_TEST_OK_{}", std::process::id());
    let missing_key = format!("ZIA_ENV_TEST_MISSING_{}", std::process::id());
    std::env::set_var(&ok_key, "hello-zia");
    std::env::remove_var(&missing_key);

    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    let script = format!(
        r#"
        console.log("get:" + Zia.env.get("{ok_key}"));
        console.log("missing:" + String(Zia.env.get("{missing_key}")));
        console.log("has-ok:" + Zia.env.has("{ok_key}"));
        console.log("has-missing:" + Zia.env.has("{missing_key}"));
        const obj = Zia.env.toObject();
        console.log("obj:" + obj["{ok_key}"]);
        console.log("obj-missing:" + String(obj["{missing_key}"]));
        "#
    );
    let res = rt.eval_script(&script);
    std::env::remove_var(&ok_key);

    res.expect("unrestricted Zia.env should succeed");
    assert_eq!(
        *out.borrow(),
        vec![
            "get:hello-zia",
            "missing:undefined",
            "has-ok:true",
            "has-missing:false",
            "obj:hello-zia",
            "obj-missing:undefined",
        ]
    );
}

#[test]
fn env_rejects_empty_or_null_key() {
    let (mut rt, _) = new_runtime(Permissions::unrestricted());
    let err = rt
        .eval_script(r#"Zia.env.get("");"#)
        .expect_err("empty env key must throw TypeError");
    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("empty"), "got: {message}");
        }
        other => panic!("expected Thrown, got {other:?}"),
    }

    let (mut rt, _) = new_runtime(Permissions::unrestricted());
    let err = rt
        .eval_script(r#"Zia.env.get("A\0B");"#)
        .expect_err("NUL env key must throw TypeError");
    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("NUL"), "got: {message}");
        }
        other => panic!("expected Thrown, got {other:?}"),
    }
}

#[test]
fn sandbox_denies_env_access_by_default() {
    let (mut rt, out) = new_runtime(Permissions::sandboxed());
    let script = r#"
        for (const [label, fn] of [
            ["get", () => Zia.env.get("PATH")],
            ["has", () => Zia.env.has("PATH")],
            ["toObject", () => Zia.env.toObject()],
        ]) {
            try {
                fn();
                console.log(label + ":LEAK");
            } catch (e) {
                console.log(label + ":" + e.message.includes("PermissionDenied"));
            }
        }
    "#;
    rt.eval_script(script)
        .expect("sandbox error checks should complete");
    assert_eq!(*out.borrow(), vec!["get:true", "has:true", "toObject:true"]);
}

#[test]
fn sandbox_allows_only_listed_env_vars_and_filters_to_object() {
    let ok_key = format!("ZIA_ENV_ALLOW_{}", std::process::id());
    let secret_key = format!("ZIA_ENV_SECRET_{}", std::process::id());
    std::env::set_var(&ok_key, "public");
    std::env::set_var(&secret_key, "hidden");

    let mut perms = Permissions::sandboxed();
    perms.allow_env(&ok_key);

    let (mut rt, out) = new_runtime(perms);
    let script = format!(
        r#"
        console.log("ok:" + Zia.env.get("{ok_key}"));
        console.log("has-ok:" + Zia.env.has("{ok_key}"));
        try {{
            Zia.env.get("{secret_key}");
            console.log("secret:LEAK");
        }} catch (e) {{
            console.log("secret:" + e.message.includes("PermissionDenied"));
        }}
        const all = Zia.env.toObject();
        console.log("keys:" + Object.keys(all).join(","));
        console.log("val:" + all["{ok_key}"]);
        console.log("has-secret:" + ("{secret_key}" in all));
        "#
    );
    let res = rt.eval_script(&script);
    std::env::remove_var(&ok_key);
    std::env::remove_var(&secret_key);

    res.expect("scoped env script should succeed");
    assert_eq!(
        *out.borrow(),
        vec![
            "ok:public".to_string(),
            "has-ok:true".to_string(),
            "secret:true".to_string(),
            format!("keys:{ok_key}"),
            "val:public".to_string(),
            "has-secret:false".to_string(),
        ]
    );
}

#[test]
fn env_two_phase_coerces_key_before_permission_check() {
    let (mut rt, out) = new_runtime(Permissions::sandboxed());
    let script = r#"
        const k = {
            toString() {
                console.log("coerced-first");
                return "SECRET_TOKEN";
            }
        };
        try {
            Zia.env.get(k);
        } catch (e) {
            console.log("denied:" + e.message.includes("PermissionDenied"));
        }
    "#;
    rt.eval_script(script)
        .expect("coercion order test should succeed");
    assert_eq!(*out.borrow(), vec!["coerced-first", "denied:true"]);
}
