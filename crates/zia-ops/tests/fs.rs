use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use zia_core::{ConsoleSink, Runtime, RuntimeError};
use zia_ops::install_core;

#[derive(Default, Clone)]
struct CapturedOutput {
    stdout: Rc<RefCell<Vec<String>>>,
}

impl CapturedOutput {
    fn stdout(&self) -> Vec<String> {
        self.stdout.borrow().clone()
    }
}

struct CaptureSink {
    stdout: Rc<RefCell<Vec<String>>>,
}

impl ConsoleSink for CaptureSink {
    fn write_stdout(&mut self, line: &str) {
        self.stdout.borrow_mut().push(line.to_string());
    }

    fn write_stderr(&mut self, _line: &str) {}
}

fn new_test_runtime() -> (Runtime, CapturedOutput) {
    let mut rt = Runtime::new();
    let captured = CapturedOutput::default();
    rt.set_console_sink(Box::new(CaptureSink {
        stdout: Rc::clone(&captured.stdout),
    }));
    install_core(&mut rt);
    (rt, captured)
}

fn unique_temp_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("zia-fs-{label}-{}-{nanos}", std::process::id()))
}

fn js_quote_path(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    format!("{raw:?}")
}

#[test]
fn write_and_read_text_file_roundtrip() {
    let path = unique_temp_path("text");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            await Zia.writeFile({path_js}, "hello zia fs");
            const text = await Zia.readTextFile({path_js});
            console.log(text);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path);

    result.expect("text roundtrip should succeed");
    assert_eq!(out.stdout(), vec!["hello zia fs"]);
}

#[test]
fn write_and_read_binary_file_small_payload() {
    let path = unique_temp_path("bin-small");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            const payload = new Uint8Array([0, 1, 2, 127, 255]);
            await Zia.writeFile({path_js}, payload);
            const data = await Zia.readFile({path_js});
            console.log(data.length, data[0], data[3], data[4]);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path);

    result.expect("small binary roundtrip should succeed");
    assert_eq!(out.stdout(), vec!["5 0 127 255"]);
}

#[test]
fn write_and_read_binary_file_large_payload() {
    let path = unique_temp_path("bin-large");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            const size = 65536;
            const payload = new Uint8Array(size);
            for (let i = 0; i < size; i++) {{
                payload[i] = i % 251;
            }}
            await Zia.writeFile({path_js}, payload);
            const data = await Zia.readFile({path_js});
            let ok = data.length === size;
            for (let i = 0; i < size; i++) {{
                if (data[i] !== (i % 251)) {{ ok = false; break; }}
            }}
            console.log(data.length, ok);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path);

    result.expect("64KB binary roundtrip should succeed");
    assert_eq!(out.stdout(), vec!["65536 true"]);
}

#[test]
fn write_file_copies_typed_array_before_js_mutation() {
    let path = unique_temp_path("copy-safe");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            const buf = new Uint8Array([10, 20, 30, 40]);
            const writePromise = Zia.writeFile({path_js}, buf);
            buf[0] = 99;
            buf[3] = 88;
            await writePromise;
            const disk = await Zia.readFile({path_js});
            console.log(disk[0], disk[1], disk[2], disk[3]);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path);

    result.expect("writeFile must snapshot buffer before async I/O");
    assert_eq!(out.stdout(), vec!["10 20 30 40"]);
}

#[test]
fn read_file_missing_path_rejects_promise() {
    let path = unique_temp_path("does-not-exist");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        Zia.readFile({path_js}).then(
            () => console.log("unexpected-ok"),
            (err) => console.log("rejected:" + (err && err.message ? "msg" : "none"))
        );
        "#
    );
    rt.eval_script(&script)
        .expect("caught rejection should succeed");
    assert_eq!(out.stdout(), vec!["rejected:msg"]);
}

#[test]
fn read_text_file_invalid_utf8_rejects_promise() {
    let path = unique_temp_path("bad-utf8");
    fs::write(&path, [0xFF, 0xFE, 0xFD]).expect("should write invalid utf8");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        Zia.readTextFile({path_js}).then(
            () => console.log("unexpected-ok"),
            (err) => console.log("utf8-err:" + err.message.toLowerCase().includes("utf"))
        );
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path);

    result.expect("caught UTF-8 rejection should succeed");
    assert_eq!(out.stdout(), vec!["utf8-err:true"]);
}

#[test]
fn stat_reports_file_and_directory_metadata() {
    let dir = unique_temp_path("stat-dir");
    fs::create_dir_all(&dir).expect("create temp dir");
    let file = dir.join("sample.txt");
    fs::write(&file, "1234567890").expect("write temp file");

    let file_js = js_quote_path(&file);
    let dir_js = js_quote_path(&dir);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            const f = await Zia.stat({file_js});
            const d = await Zia.stat({dir_js});
            console.log(f.size, f.isFile, f.isDir, f.isSymlink);
            console.log(d.isFile, d.isDir, d.isSymlink);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_dir_all(&dir);

    result.expect("stat should succeed");
    assert_eq!(
        out.stdout(),
        vec!["10 true false false", "false true false"]
    );
}

#[test]
fn stat_missing_path_rejects_promise() {
    let path = unique_temp_path("stat-missing");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        Zia.stat({path_js}).catch(() => console.log("stat-rejected"));
        "#
    );
    rt.eval_script(&script)
        .expect("caught stat rejection should succeed");
    assert_eq!(out.stdout(), vec!["stat-rejected"]);
}

#[test]
fn fs_ops_run_concurrently_without_blocking() {
    let path_a = unique_temp_path("conc-a");
    let path_b = unique_temp_path("conc-b");
    let a_js = js_quote_path(&path_a);
    let b_js = js_quote_path(&path_b);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            await Promise.all([
                Zia.writeFile({a_js}, "alpha"),
                Zia.writeFile({b_js}, "beta"),
            ]);
            const [a, b] = await Promise.all([
                Zia.readTextFile({a_js}),
                Zia.readTextFile({b_js}),
            ]);
            console.log(a, b);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path_a);
    let _ = fs::remove_file(&path_b);

    result.expect("concurrent fs ops should succeed");
    assert_eq!(out.stdout(), vec!["alpha beta"]);
}

#[test]
fn fs_ops_two_phase_coercion_propagates_throwing_to_string() {
    let path = unique_temp_path("never-created");
    let path_js = js_quote_path(&path);
    let (mut rt, _) = new_test_runtime();

    let err_read = rt
        .eval_script(r#"Zia.readFile({ toString() { throw new Error("bad path"); } });"#)
        .expect_err("throwing path coercion must fail");
    match err_read {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("bad path"), "got: {message}");
        }
        other => panic!("expected Thrown, got {other:?}"),
    }

    let script_write = format!(
        r#"Zia.writeFile({path_js}, {{ toString() {{ throw new Error("bad data"); }} }});"#
    );
    let err_write = rt
        .eval_script(&script_write)
        .expect_err("throwing data coercion must fail");
    match err_write {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("bad data"), "got: {message}");
        }
        other => panic!("expected Thrown, got {other:?}"),
    }
    assert!(
        !path.exists(),
        "file must never be created when Phase 1 coercion throws"
    );
}

#[test]
fn fs_ops_two_phase_coercion_coerces_path_and_data_objects() {
    let path = unique_temp_path("coerced");
    let path_js = js_quote_path(&path);
    let (mut rt, out) = new_test_runtime();

    let script = format!(
        r#"
        (async () => {{
            const pathObj = {{
                toString() {{
                    console.log("path-coerced");
                    return {path_js};
                }}
            }};
            const dataObj = {{
                toString() {{
                    console.log("data-coerced");
                    return "coerced-content";
                }}
            }};
            await Zia.writeFile(pathObj, dataObj);
            const text = await Zia.readTextFile(pathObj);
            console.log(text);
        }})();
        "#
    );
    let result = rt.eval_script(&script);
    let _ = fs::remove_file(&path);

    result.expect("coerced path/data objects should succeed");
    assert_eq!(
        out.stdout(),
        vec![
            "path-coerced",
            "data-coerced",
            "path-coerced",
            "coerced-content"
        ]
    );
}
