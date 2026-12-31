//! Release-only diagnostic fixture invoked by the draft evidence workflow.
//! No profiling globals are installed in the distributed runtime.
use super::{install_core, zia_utf8_decode};
use zia_core::{Ctx, Runtime, Value};

fn view_length(ctx: &mut Ctx, _this: Value, args: &[Value]) -> Result<Value, Value> {
    let raw = args.first().unwrap_or(&Value::Undefined);
    if let Some(bytes) = ctx.uint8array_bytes(raw) {
        return Ok(Value::Num(bytes.len() as f64));
    }
    Err(ctx.make_error("TypeError", "Expected a Uint8Array"))
}

#[test]
#[ignore = "release-mode diagnostic; run explicitly in evidence workflow"]
fn decoder_boundary_evidence() {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime.define_global("__ziaProfileDecode", 3, zia_utf8_decode);
    runtime.define_global("__ziaProfileView", 1, view_length);
    let result = runtime
        .eval_script(
            r#"
            (() => {
              const decoder = new TextDecoder();
              const bytes = new Uint8Array(4096);
              bytes.fill(65);
              const n = 3000;
              function measure(fn) {
                let total = 0;
                const start = performance.now();
                for (let i = 0; i < n; i++) total += fn();
                const elapsed = performance.now() - start;
                if (total !== n * bytes.length) throw new Error("wrong decode/view length");
                return elapsed;
              }
              const wrapper = measure(() => decoder.decode(bytes).length);
              const direct = measure(() => __ziaProfileDecode(bytes, false, true).length);
              const view = measure(() => __ziaProfileView(bytes));
              return JSON.stringify({wrapper, direct, view, operations:n, bytes:bytes.length});
            })()
            "#,
        )
        .expect("decoder diagnostic failed");
    println!("ZIA_DECODER_BOUNDARY {result}");
}
