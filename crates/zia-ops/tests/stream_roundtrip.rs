use zia_core::Runtime;
use zia_ops::install_core;

#[test]
fn streamed_response_preserves_bytes_across_native_chunk_boundaries() {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime
        .eval_script(
            r#"
            globalThis.result = "not completed";
            const expected = "a".repeat(65536) + "b".repeat(65536) + "tail" + "end";
            const server = Zia.serve({hostname:"127.0.0.1", port:0}, () => {
                const encoder = new TextEncoder();
                return new Response(new ReadableStream({
                    start(controller) {
                        controller.enqueue(encoder.encode(expected.slice(0, -3)));
                        controller.enqueue(encoder.encode("end"));
                        controller.close();
                    }
                }));
            });
            (async () => {
                try {
                    const response = await fetch("http://127.0.0.1:" + server.port + "/");
                    const received = await response.text();
                    globalThis.result = received === expected ? "ok" : "body mismatch";
                } catch (error) {
                    globalThis.result = String(error);
                } finally {
                    server.close();
                }
            })();
            "#,
        )
        .expect("streamed response");
    assert_eq!(runtime.eval_script("result").expect("result"), "ok");
}
