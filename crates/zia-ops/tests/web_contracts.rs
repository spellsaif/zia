//! Small spec-derived contracts; these are not the official WPT suite.
use zia_core::Runtime;
use zia_ops::install_core;

fn contract(source: &str) {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime.eval_script(source).expect("web contract failed");
}

#[test]
fn abort_reason_is_stable() {
    contract(
        r#"
        const c = new AbortController();
        let n = 0;
        c.signal.addEventListener("abort", () => n++);
        const reason = { tag: "stop" };
        c.abort(reason);
        c.abort("other");
        if (!c.signal.aborted || c.signal.reason !== reason || n !== 1)
            throw new Error("abort lifecycle");
        "#,
    );
}

#[test]
fn clone_preserves_cycles_and_identity() {
    contract(
        r#"
        const child = { x: 1 };
        const original = { a: child, b: child };
        original.self = original;
        const clone = structuredClone(original);
        if (clone === original || clone.a === child || clone.a !== clone.b ||
            clone.self !== clone || clone.a.x !== 1) throw new Error("clone graph");
        "#,
    );
}

#[test]
fn utf8_roundtrip() {
    contract(
        r#"
        const text = "a😀é";
        const bytes = new TextEncoder().encode(text);
        if (bytes.length !== 7 || new TextDecoder().decode(bytes) !== text)
            throw new Error("UTF-8 roundtrip");
        "#,
    );
}

#[test]
#[ignore = "known documented gap: run explicitly to measure streaming decode"]
fn utf8_streaming_split_sequence() {
    contract(
        r#"
        const decoder = new TextDecoder();
        const first = decoder.decode(new Uint8Array([0xf0, 0x9f]), {stream:true});
        const second = decoder.decode(new Uint8Array([0x98, 0x80]), {stream:true});
        const final = decoder.decode();
        if (first + second + final !== "😀") throw new Error("split UTF-8");
        "#,
    );
}

#[test]
#[ignore = "known documented gap: run explicitly to measure EventTarget"]
fn event_target_dispatch() {
    contract(
        r#"
        const target = new EventTarget();
        let count = 0;
        target.addEventListener("ready", () => count++, {once:true});
        target.dispatchEvent(new Event("ready"));
        target.dispatchEvent(new Event("ready"));
        if (count !== 1) throw new Error("event lifecycle");
        "#,
    );
}
