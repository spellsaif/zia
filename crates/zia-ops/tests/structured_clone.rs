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
fn structured_clone_handles_primitives_containers_typed_arrays_cycles_and_cryptokey() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            console.log("prim:" + structuredClone(42) + ":" + structuredClone("hi") + ":" + structuredClone(null));

            const orig = {
                a: [1, { b: 2 }],
                d: new Date(1700000000000),
                r: /zia+/gi,
                u: new Uint8Array([10, 20, 30]),
                m: new Map([["k", { v: 7 }]]),
                s: new Set([1, 2]),
            };
            orig.self = orig;
            const copy = structuredClone(orig);
            copy.a[1].b = 99;
            copy.u[0] = 255;
            copy.m.get("k").v = 88;
            copy.s.add(3);
            console.log("iso:" + orig.a[1].b + ":" + copy.a[1].b);
            console.log("date:" + (copy.d instanceof Date) + ":" + copy.d.getTime());
            console.log("re:" + (copy.r instanceof RegExp) + ":" + copy.r.source + ":" + copy.r.flags);
            console.log("u8:" + orig.u[0] + ":" + copy.u[0]);
            console.log("map:" + orig.m.get("k").v + ":" + copy.m.get("k").v);
            console.log("set:" + orig.s.size + ":" + copy.s.size);
            console.log("cycle:" + (copy.self === copy));

            const pair = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
            const pubCopy = structuredClone(pair.publicKey);
            console.log("key:" + (pubCopy instanceof CryptoKey) + ":" + pubCopy.algorithm.name);
        })();
        "#,
    )
    .expect("structuredClone test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "prim:42:hi:null",
            "iso:2:99",
            "date:true:1700000000000",
            "re:true:zia+:gi",
            "u8:10:255",
            "map:7:88",
            "set:2:3",
            "cycle:true",
            "key:true:Ed25519",
        ]
    );
}
