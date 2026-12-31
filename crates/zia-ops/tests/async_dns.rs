use zia_core::Runtime;
use zia_ops::install_core;

#[test]
fn fetch_resolves_localhost_on_io_task() {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime
        .eval_script(
            r#"
            globalThis.result = "";
            const server = Zia.serve({hostname:"127.0.0.1", port:0},
                () => new Response("resolved"));
            (async () => {
                try {
                    const response = await fetch("http://localhost:" + server.port + "/");
                    globalThis.result = await response.text();
                } finally {
                    server.close();
                }
            })();
            "#,
        )
        .expect("localhost fetch");
    assert_eq!(runtime.eval_script("result").expect("result"), "resolved");
}
