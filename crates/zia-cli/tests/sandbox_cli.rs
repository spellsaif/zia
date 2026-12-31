use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn zia_bin() -> &'static str {
    env!("CARGO_BIN_EXE_zia")
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "zia-cli-sbx-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn js_quote(path: &std::path::Path) -> String {
    format!("{:?}", path.to_string_lossy())
}

#[test]
fn cli_sandbox_denies_read_by_default() {
    let dir = unique_temp_dir("deny-default");
    let data = dir.join("secret.txt");
    fs::write(&data, "top-secret").unwrap();
    let script = dir.join("app.js");
    fs::write(
        &script,
        format!(
            r#"Zia.readTextFile({}).then(console.log);"#,
            js_quote(&data)
        ),
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .current_dir(&dir)
        .args(["run", "--sandbox", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("PermissionDenied"), "stderr: {stderr:?}");
}

#[test]
fn cli_sandbox_allow_read_flag_permits_scoped_read_only() {
    let dir = unique_temp_dir("allow-read");
    let allowed = dir.join("data");
    let other = dir.join("other");
    fs::create_dir_all(&allowed).unwrap();
    fs::create_dir_all(&other).unwrap();
    let ok_file = allowed.join("ok.txt");
    let denied_file = other.join("no.txt");
    fs::write(&ok_file, "permitted").unwrap();
    fs::write(&denied_file, "denied").unwrap();

    let script = dir.join("app.js");
    fs::write(
        &script,
        format!(
            r#"
            (async () => {{
                console.log(await Zia.readTextFile({ok}));
                try {{
                    await Zia.readTextFile({no});
                    console.log("LEAK");
                }} catch (e) {{
                    console.log("blocked:" + e.message.includes("PermissionDenied"));
                }}
            }})();
            "#,
            ok = js_quote(&ok_file),
            no = js_quote(&denied_file),
        ),
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .current_dir(&dir)
        .args([
            "run",
            "--sandbox",
            &format!("--allow-read={}", allowed.display()),
            script.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "permitted\nblocked:true\n"
    );
}

#[test]
fn cli_sandbox_allow_write_bare_flag_permits_write() {
    let dir = unique_temp_dir("allow-write-all");
    let out_file = dir.join("out.txt");
    let script = dir.join("app.js");
    fs::write(
        &script,
        format!(
            r#"(async () => {{ await Zia.writeFile({}, "written"); console.log("ok"); }})();"#,
            js_quote(&out_file)
        ),
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .current_dir(&dir)
        .args([
            "run",
            "--sandbox",
            "--allow-write",
            script.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let written = fs::read_to_string(&out_file).unwrap_or_default();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(written, "written");
}

#[test]
fn cli_sandbox_loads_zia_jsonc_permissions() {
    let dir = unique_temp_dir("jsonc");
    let data_dir = dir.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let file = data_dir.join("msg.txt");
    fs::write(&file, "from-jsonc").unwrap();
    fs::write(
        dir.join("zia.jsonc"),
        r#"{
            // Allow reading ./data under --sandbox
            "permissions": {
                "read": ["./data",],
            },
            "jit": "auto",
        }"#,
    )
    .unwrap();
    let script = dir.join("app.js");
    fs::write(
        &script,
        format!(
            r#"(async () => {{ console.log(await Zia.readTextFile({})); }})();"#,
            js_quote(&file)
        ),
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .current_dir(&dir)
        .args(["run", "--sandbox", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "from-jsonc\n");
}

#[test]
fn cli_without_sandbox_ignores_config_permissions_restrictions() {
    let dir = unique_temp_dir("default-unrestricted");
    let secret = dir.join("secret.txt");
    fs::write(&secret, "open-by-default").unwrap();
    fs::write(
        dir.join("zia.jsonc"),
        r#"{ "permissions": { "read": [] } }"#,
    )
    .unwrap();
    let script = dir.join("app.js");
    fs::write(
        &script,
        format!(
            r#"(async () => {{ console.log(await Zia.readTextFile({})); }})();"#,
            js_quote(&secret)
        ),
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .current_dir(&dir)
        .args(["run", script.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "open-by-default\n");
}

#[test]
fn cli_jit_flag_accepted_and_runs_script() {
    let output = Command::new(zia_bin())
        .args(["eval", "--jit", r#"console.log("jit-ok", 6 * 7)"#])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "jit-ok 42\n");
}

#[test]
fn cli_invalid_flag_exits_with_usage_error() {
    let output = Command::new(zia_bin())
        .args(["run", "--nonexistent-flag", "app.js"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(!output.stderr.is_empty());
}

#[test]
fn cli_sandbox_allow_env_flag_permits_only_listed_var() {
    let output = Command::new(zia_bin())
        .env("ZIA_CLI_OK", "yes")
        .env("ZIA_CLI_SECRET", "no")
        .args([
            "eval",
            "--sandbox",
            "--allow-env=ZIA_CLI_OK",
            r#"
            console.log(Zia.env.get("ZIA_CLI_OK"));
            try {
                Zia.env.get("ZIA_CLI_SECRET");
                console.log("LEAK");
            } catch (e) {
                console.log("blocked:" + e.message.includes("PermissionDenied"));
            }
            console.log(Object.keys(Zia.env.toObject()).join(","));
            "#,
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "yes\nblocked:true\nZIA_CLI_OK\n"
    );
}

#[test]
fn imported_modules_require_read_permission_even_beside_the_entry() {
    let dir = unique_temp_dir("module-policy");
    fs::write(dir.join("dep.js"), "export const answer = 42;").unwrap();
    for source in [
        r#"import {answer} from "./dep.js"; console.log(answer);"#,
        r#"import("./dep.js").then(m => console.log(m.answer), () => console.log("denied"));"#,
    ] {
        fs::write(dir.join("entry.js"), source).unwrap();
        for (flags, allowed) in [
            (vec!["--sandbox"], false),
            (vec!["--sandbox", "--allow-read=./dep.js"], true),
            (vec![], true),
        ] {
            let run = Command::new(zia_bin())
                .current_dir(&dir)
                .arg("run")
                .args(flags)
                .arg("entry.js")
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&run.stdout);
            if allowed {
                assert!(run.status.success(), "{run:?}");
                assert_eq!(output.trim(), "42");
            } else {
                assert!(
                    !run.status.success() || output.trim() == "denied",
                    "{run:?}"
                );
                assert!(!output.contains("42"));
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
