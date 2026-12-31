use zia_core::Runtime;
use zia_ops::install_core;

#[test]
fn cancelled_hostname_fetch_does_not_prevent_next_loopback_fetch() {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime
        .eval_script(
            r#"
            globalThis.result = "not completed";
            const server = Zia.serve({hostname:"127.0.0.1", port:0},
                () => new Response("ok"));
            (async () => {
                try {
                    const url = "http://localhost:" + server.port + "/";
                    const controller = new AbortController();
                    const cancelled = fetch(url, {signal: controller.signal});
                    controller.abort("cancelled");
                    let reason;
                    try {
                        await cancelled;
                    } catch (error) {
                        reason = error;
                    }
                    const response = await fetch(url);
                    globalThis.result =
                        reason === "cancelled" && await response.text() === "ok"
                            ? "ok" : "unexpected outcome";
                } catch (error) {
                    globalThis.result = String(error);
                } finally {
                    server.close();
                }
            })();
            "#,
        )
        .expect("cancelled hostname fetch");
    assert_eq!(runtime.eval_script("result").expect("result"), "ok");
}
