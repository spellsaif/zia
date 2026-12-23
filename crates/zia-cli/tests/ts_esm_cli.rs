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
    let dir =
        std::env::temp_dir().join(format!("zia-cli-ts-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_run_executes_typescript_file_with_types_and_generics() {
    let dir = unique_temp_dir("ts-basic");
    let script = dir.join("app.ts");
    fs::write(
        &script,
        r#"
        interface Greeting {
            target: string;
        }
        function format<T extends Greeting>(g: T): string {
            return `hello ${g.target}`;
        }
        console.log(format({ target: "typescript" }));
        "#,
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .args(["run", script.to_str().unwrap()])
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
        "hello typescript\n"
    );
}

#[test]
fn cli_run_executes_ts_with_esm_relative_import_and_js_extension_alias() {
    let dir = unique_temp_dir("ts-esm");
    fs::write(
        dir.join("math.ts"),
        r#"
        export function double(n: number): number {
            return n * 2;
        }
        "#,
    )
    .unwrap();
    let entry = dir.join("main.ts");
    fs::write(
        &entry,
        r#"
        import { double } from "./math.js";
        console.log(double(21));
        "#,
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");
}

#[test]
fn cli_run_executes_node_modules_esm_package() {
    let dir = unique_temp_dir("node-modules");
    let pkg_dir = dir.join("node_modules/greet-pkg");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        r#"{ "name": "greet-pkg", "type": "module", "exports": { ".": "./index.mjs" } }"#,
    )
    .unwrap();
    fs::write(
        pkg_dir.join("index.mjs"),
        r#"export const shout = (s) => s.toUpperCase() + "!";"#,
    )
    .unwrap();
    let entry = dir.join("app.ts");
    fs::write(
        &entry,
        r#"
        import { shout } from "greet-pkg";
        console.log(shout("zia"));
        "#,
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ZIA!\n");
}

#[test]
fn cli_run_executes_async_module_with_timers_and_fs() {
    let dir = unique_temp_dir("ts-async");
    let data = dir.join("note.txt");
    fs::write(&data, "module-io-ok").unwrap();
    let entry = dir.join("app.ts");
    fs::write(
        &entry,
        format!(
            r#"
            const text: string = await Zia.readTextFile({:?});
            setTimeout(() => console.log(text), 5);
            "#,
            data.to_string_lossy()
        ),
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "module-io-ok\n");
}

#[test]
fn cli_run_executes_dynamic_import_ts_module() {
    let dir = unique_temp_dir("ts-dyn-import");
    fs::write(dir.join("lazy.ts"), r#"export const answer: number = 99;"#).unwrap();
    let entry = dir.join("app.ts");
    fs::write(
        &entry,
        r#"
        const mod = await import("./lazy.ts");
        console.log(mod.answer);
        "#,
    )
    .unwrap();

    let output = Command::new(zia_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "99\n");
}

#[test]
fn cli_run_typescript_syntax_error_exits_nonzero() {
    let dir = unique_temp_dir("ts-bad");
    let entry = dir.join("bad.ts");
    fs::write(&entry, "const x: = ;").unwrap();

    let output = Command::new(zia_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
}

#[test]
fn cli_run_missing_import_exits_nonzero() {
    let dir = unique_temp_dir("ts-missing-import");
    let entry = dir.join("app.ts");
    fs::write(&entry, r#"import { x } from "./nope.ts"; console.log(x);"#).unwrap();

    let output = Command::new(zia_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
}
