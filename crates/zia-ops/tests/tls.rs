use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use zia_core::{ConsoleSink, Permissions, Runtime, RuntimeConfig, RuntimeError};
use zia_ops::install_core;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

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

struct TempCertPair {
    dir: PathBuf,
    cert_path: PathBuf,
    key_path: PathBuf,
    cert_pem: String,
}

impl Drop for TempCertPair {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn generate_self_signed_cert() -> TempCertPair {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("zia-tls-test-{}-{seq}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp cert dir");

    let cert =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("generate self-signed cert");
    let cert_pem = cert.cert.pem();
    let key_pem = cert.signing_key.serialize_pem();

    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    fs::write(&cert_path, &cert_pem).expect("write cert.pem");
    fs::write(&key_path, &key_pem).expect("write key.pem");

    TempCertPair {
        dir,
        cert_path,
        key_path,
        cert_pem,
    }
}

fn js_escape_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}

fn new_runtime(permissions: Permissions) -> (Runtime, CapturedOutput) {
    let mut rt = Runtime::with_config(RuntimeConfig {
        permissions,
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
fn https_fetch_and_zia_serve_roundtrip_with_trusted_ca() {
    let pair = generate_self_signed_cert();
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.set_tls_ca_pem(pair.cert_pem.as_bytes())
        .expect("custom CA PEM should load cleanly");

    let cert_js = js_escape_path(&pair.cert_path);
    let key_js = js_escape_path(&pair.key_path);

    rt.eval_script(&format!(
        r#"
        (async () => {{
            const srv = Zia.serve({{
                hostname: "127.0.0.1",
                port: 0,
                cert: "{cert_js}",
                key: "{key_js}",
            }}, (req) => {{
                const url = new URL(req.url);
                return Response.json({{
                    proto: url.protocol,
                    path: url.pathname,
                    method: req.method,
                }});
            }});
            try {{
                const res = await fetch(`https://127.0.0.1:${{srv.port}}/secure`);
                const data = await res.json();
                console.log(res.status, data.proto, data.path, data.method);
            }} finally {{
                srv.close();
            }}
        }})();
        "#
    ))
    .expect("HTTPS roundtrip should succeed");

    assert_eq!(out.stdout(), vec!["200 https: /secure GET"]);
}

#[test]
fn https_fetch_rejects_untrusted_self_signed_certificate_by_default() {
    let pair = generate_self_signed_cert();
    let (mut rt, out) = new_runtime(Permissions::unrestricted());

    let cert_js = js_escape_path(&pair.cert_path);
    let key_js = js_escape_path(&pair.key_path);

    rt.eval_script(&format!(
        r#"
        (async () => {{
            const srv = Zia.serve({{
                hostname: "127.0.0.1",
                port: 0,
                cert: "{cert_js}",
                key: "{key_js}",
            }}, () => new Response("secret"));
            try {{
                await fetch(`https://127.0.0.1:${{srv.port}}/`);
                console.log("UNEXPECTED_TRUST");
            }} catch (e) {{
                console.log("rejected:" + (String(e.message).toLowerCase().includes("tls") || String(e.message).toLowerCase().includes("cert")));
            }} finally {{
                srv.close();
            }}
        }})();
        "#
    ))
    .expect("rejected untrusted cert should be caught in JS");

    assert_eq!(out.stdout(), vec!["rejected:true"]);
}

#[test]
fn https_serve_enforces_read_permission_on_cert_and_key() {
    let pair = generate_self_signed_cert();
    let mut perms = Permissions::sandboxed();
    perms.allow_net("127.0.0.1");
    let (mut rt, _out) = new_runtime(perms);

    let cert_js = js_escape_path(&pair.cert_path);
    let key_js = js_escape_path(&pair.key_path);

    let err = rt
        .eval_script(&format!(
            r#"
            Zia.serve({{
                hostname: "127.0.0.1",
                port: 0,
                cert: "{cert_js}",
                key: "{key_js}",
            }}, () => new Response("no"));
            "#
        ))
        .expect_err("sandbox without --allow-read must deny reading cert/key");

    match err {
        RuntimeError::Thrown { message } => {
            assert!(message.contains("PermissionDenied"), "got: {message}");
        }
        other => panic!("expected PermissionDenied, got {other:?}"),
    }
}

#[test]
fn https_serve_rejects_partial_tls_options() {
    let pair = generate_self_signed_cert();
    let (mut rt, _out) = new_runtime(Permissions::unrestricted());
    let cert_js = js_escape_path(&pair.cert_path);

    let err = rt
        .eval_script(&format!(
            r#"
            Zia.serve({{
                hostname: "127.0.0.1",
                port: 0,
                cert: "{cert_js}",
            }}, () => new Response("no"));
            "#
        ))
        .expect_err("cert without key must throw TypeError");

    match err {
        RuntimeError::Thrown { message } => {
            assert!(
                message.contains("cert") && message.contains("key"),
                "got: {message}"
            );
        }
        other => panic!("expected TypeError mentioning cert and key, got {other:?}"),
    }
}

#[test]
fn https_fetch_sandbox_denies_before_network_access() {
    let (mut rt, out) = new_runtime(Permissions::sandboxed());
    rt.eval_script(
        r#"
        (async () => {
            try {
                await fetch("https://example.com/private");
                console.log("LEAKED");
            } catch (e) {
                console.log("denied:" + e.message.includes("PermissionDenied"));
            }
        })();
        "#,
    )
    .expect("sandbox denial should reject cleanly");

    assert_eq!(out.stdout(), vec!["denied:true"]);
}

#[test]
fn https_fetch_post_sends_headers_and_body_over_tls() {
    let pair = generate_self_signed_cert();
    let (mut rt, out) = new_runtime(Permissions::unrestricted());
    rt.set_tls_ca_pem(pair.cert_pem.as_bytes())
        .expect("custom CA PEM should load cleanly");

    let cert_js = js_escape_path(&pair.cert_path);
    let key_js = js_escape_path(&pair.key_path);

    rt.eval_script(&format!(
        r#"
        (async () => {{
            const srv = Zia.serve({{
                hostname: "127.0.0.1",
                port: 0,
                cert: "{cert_js}",
                key: "{key_js}",
            }}, async (req) => {{
                const body = await req.json();
                return Response.json(
                    {{ echo: body.msg, hdr: req.headers.get("x-zia-tls") }},
                    {{ status: 201 }}
                );
            }});
            try {{
                const res = await fetch(`https://127.0.0.1:${{srv.port}}/echo`, {{
                    method: "POST",
                    headers: {{ "content-type": "application/json", "X-Zia-Tls": "yes" }},
                    body: JSON.stringify({{ msg: "encrypted" }}),
                }});
                const data = await res.json();
                console.log(res.status, data.echo, data.hdr);
            }} finally {{
                srv.close();
            }}
        }})();
        "#
    ))
    .expect("HTTPS POST roundtrip should succeed");

    assert_eq!(out.stdout(), vec!["201 encrypted yes"]);
}
