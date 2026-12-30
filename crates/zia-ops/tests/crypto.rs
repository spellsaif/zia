use std::cell::RefCell;
use std::rc::Rc;

use zia_core::{ConsoleSink, Permissions, Runtime, RuntimeConfig};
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

fn new_runtime() -> (Runtime, CapturedOutput) {
    let mut rt = Runtime::with_config(RuntimeConfig {
        permissions: Permissions::unrestricted(),
        ..RuntimeConfig::default()
    });
    let captured = CapturedOutput::default();
    rt.set_console_sink(Box::new(CaptureSink {
        stdout: Rc::clone(&captured.stdout),
    }));
    install_core(&mut rt);
    (rt, captured)
}

#[test]
fn crypto_random_uuid_matches_rfc4122_v4_and_is_unique() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        const re = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
        const seen = new Set();
        let allValid = true;
        for (let i = 0; i < 64; i++) {
            const id = crypto.randomUUID();
            if (!re.test(id)) allValid = false;
            seen.add(id);
        }
        console.log("valid:" + allValid);
        console.log("unique:" + seen.size);
        "#,
    )
    .expect("crypto.randomUUID should succeed");

    assert_eq!(out.stdout(), vec!["valid:true", "unique:64"]);
}

#[test]
fn crypto_get_random_values_fills_integer_views_and_respects_offsets() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        const u8 = new Uint8Array(32);
        const ret = crypto.getRandomValues(u8);
        console.log("same:" + (ret === u8));
        console.log("nonzero:" + u8.some((b) => b !== 0));

        const backing = new Uint8Array(24);
        const sub = backing.subarray(8, 20);
        crypto.getRandomValues(sub);
        const headZero = backing.subarray(0, 8).every((b) => b === 0);
        const tailZero = backing.subarray(20, 24).every((b) => b === 0);
        const midNonZero = sub.some((b) => b !== 0);
        console.log("subarray:" + headZero + ":" + midNonZero + ":" + tailZero);

        const i32 = new Int32Array(8);
        const ret32 = crypto.getRandomValues(i32);
        console.log("i32:" + (ret32 === i32) + ":" + i32.some((n) => n !== 0));

        const empty = new Uint8Array(0);
        console.log("empty:" + (crypto.getRandomValues(empty) === empty));
        "#,
    )
    .expect("crypto.getRandomValues should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "same:true",
            "nonzero:true",
            "subarray:true:true:true",
            "i32:true:true",
            "empty:true",
        ]
    );
}

#[test]
fn crypto_get_random_values_rejects_invalid_types_and_oversized_buffers() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        for (const [label, val] of [
            ["float32", new Float32Array(4)],
            ["float64", new Float64Array(4)],
            ["dataview", new DataView(new ArrayBuffer(8))],
            ["array", [1, 2, 3]],
            ["null", null],
        ]) {
            try {
                crypto.getRandomValues(val);
                console.log(label + ":MISS");
            } catch (e) {
                console.log(label + ":" + e.name);
            }
        }
        try {
            crypto.getRandomValues(new Uint8Array(65537));
            console.log("quota:MISS");
        } catch (e) {
            console.log("quota:" + e.name);
        }
        "#,
    )
    .expect("validation checks should complete");

    assert_eq!(
        out.stdout(),
        vec![
            "float32:TypeMismatchError",
            "float64:TypeMismatchError",
            "dataview:TypeMismatchError",
            "array:TypeMismatchError",
            "null:TypeMismatchError",
            "quota:QuotaExceededError",
        ]
    );
}
