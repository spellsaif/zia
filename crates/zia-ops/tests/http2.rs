use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

use bytes::Bytes;
use compio::io::compat::AsyncStream;
use compio::tls::TlsConnector;
use zia_core::h2_server::TokioIo;
use zia_core::{ConsoleSink, Runtime};
use zia_ops::install_core;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct ReadySink(Option<mpsc::Sender<u16>>);

impl ConsoleSink for ReadySink {
    fn write_stdout(&mut self, line: &str) {
        if let Some(port_str) = line.strip_prefix("PORT:") {
            if let Ok(port) = port_str.parse::<u16>() {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(port);
                }
            }
        }
    }

    fn write_stderr(&mut self, _line: &str) {}
}

fn runtime_with_ready_channel() -> (Runtime, mpsc::Receiver<u16>) {
    let mut rt = Runtime::new();
    install_core(&mut rt);
    let (tx, rx) = mpsc::channel();
    rt.set_console_sink(Box::new(ReadySink(Some(tx))));
    (rt, rx)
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
    let dir = std::env::temp_dir().join(format!("zia-h2-test-{}-{seq}", std::process::id()));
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

async fn h2_request(
    client: &mut h2::client::SendRequest<Bytes>,
    req: http::Request<()>,
    body: Option<Bytes>,
) -> (http::StatusCode, String) {
    let end_stream = body.is_none();
    let (resp_fut, mut send_stream) = client
        .send_request(req, end_stream)
        .expect("send h2 request");
    if let Some(bytes) = body {
        send_stream
            .send_data(bytes, true)
            .expect("send h2 request body");
    }
    let resp = resp_fut.await.expect("receive h2 response");
    let status = resp.status();
    let mut recv_body = resp.into_body();
    let mut out = Vec::new();
    while let Some(chunk) = recv_body.data().await {
        let chunk = chunk.expect("read h2 body chunk");
        let _ = recv_body.flow_control().release_capacity(chunk.len());
        out.extend_from_slice(&chunk);
    }
    (status, String::from_utf8_lossy(&out).into_owned())
}

#[test]
fn zia_serve_h2c_multiplexed_requests_and_post_body() {
    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        let rt = compio::runtime::Runtime::new().expect("client compio runtime");
        rt.block_on(async move {
            let tcp = compio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect tcp");
            let io = TokioIo::new(Box::pin(AsyncStream::new(tcp)));
            let (mut send_req, conn) = h2::client::handshake(io).await.expect("h2c handshake");
            compio::runtime::spawn(async move {
                let _ = conn.await;
            })
            .detach();

            // Send two requests concurrently over a single HTTP/2 connection.
            let req1 = http::Request::builder()
                .method("GET")
                .uri(format!("http://127.0.0.1:{port}/one?n=1"))
                .body(())
                .unwrap();
            let req2 = http::Request::builder()
                .method("POST")
                .uri(format!("http://127.0.0.1:{port}/echo"))
                .header("content-type", "application/json")
                .header("x-h2", "mux")
                .body(())
                .unwrap();

            let (f1, _) = send_req.send_request(req1, true).expect("send req1");
            let (f2, mut s2) = send_req.send_request(req2, false).expect("send req2");
            s2.send_data(Bytes::from_static(br#"{"msg":"h2"}"#), true)
                .expect("send req2 body");

            let r1 = f1.await.expect("resp1");
            let r2 = f2.await.expect("resp2");
            let s1 = r1.status();
            let s2 = r2.status();

            let mut b1 = Vec::new();
            let mut body1 = r1.into_body();
            while let Some(chunk) = body1.data().await {
                let c = chunk.unwrap();
                let _ = body1.flow_control().release_capacity(c.len());
                b1.extend_from_slice(&c);
            }
            let mut b2 = Vec::new();
            let mut body2 = r2.into_body();
            while let Some(chunk) = body2.data().await {
                let c = chunk.unwrap();
                let _ = body2.flow_control().release_capacity(c.len());
                b2.extend_from_slice(&c);
            }

            let stop = http::Request::builder()
                .method("POST")
                .uri(format!("http://127.0.0.1:{port}/stop"))
                .body(())
                .unwrap();
            let _ = h2_request(&mut send_req, stop, None).await;

            (
                s1,
                String::from_utf8_lossy(&b1).into_owned(),
                s2,
                String::from_utf8_lossy(&b2).into_owned(),
            )
        })
    });

    rt.eval_script(
        r#"
        const safety = setTimeout(() => server.close(), 2000);
        const server = Zia.serve({ hostname: "127.0.0.1", port: 0 }, async (req) => {
            const url = new URL(req.url);
            if (url.pathname === "/stop") {
                clearTimeout(safety);
                setTimeout(() => server.close(), 10);
                return new Response("bye");
            }
            if (url.pathname === "/echo") {
                const body = await req.json();
                return Response.json({ echoed: body.msg, hdr: req.headers.get("x-h2") }, { status: 201 });
            }
            return Response.json({ path: url.pathname, n: url.searchParams.get("n") });
        });
        console.log("PORT:" + server.port);
        "#,
    )
    .expect("h2c server script should succeed");

    let (s1, b1, s2, b2) = client.join().unwrap();
    assert_eq!(s1, http::StatusCode::OK);
    assert_eq!(b1, r#"{"path":"/one","n":"1"}"#);
    assert_eq!(s2, http::StatusCode::CREATED);
    assert_eq!(b2, r#"{"echoed":"h2","hdr":"mux"}"#);
}

#[test]
fn zia_serve_tls_negotiates_h2_via_alpn() {
    let pair = generate_self_signed_cert();
    let cert_js = js_escape_path(&pair.cert_path);
    let key_js = js_escape_path(&pair.key_path);
    let ca_pem = pair.cert_pem.clone();

    let (mut rt, rx) = runtime_with_ready_channel();
    let client = thread::spawn(move || {
        let port = rx.recv().expect("server port");
        let rt = compio::runtime::Runtime::new().expect("client compio runtime");
        rt.block_on(async move {
            let mut client_cfg =
                (*zia_core::tls::client_config_with_extra_ca_pem(ca_pem.as_bytes())
                    .expect("custom CA config"))
                .clone();
            client_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
            let connector = TlsConnector::from(Arc::new(client_cfg));

            let tcp = compio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect tcp");
            let tls = connector
                .connect("127.0.0.1", tcp)
                .await
                .expect("tls connect");
            let alpn = tls.negotiated_alpn().map(|b| b.to_vec());
            assert_eq!(alpn.as_deref(), Some(b"h2".as_slice()), "expected ALPN h2");

            let io = TokioIo::new(tls);
            let (mut send_req, conn) = h2::client::handshake(io).await.expect("h2 handshake");
            compio::runtime::spawn(async move {
                let _ = conn.await;
            })
            .detach();

            let req = http::Request::builder()
                .method("GET")
                .uri(format!("https://127.0.0.1:{port}/alpn"))
                .body(())
                .unwrap();
            let (status, body) = h2_request(&mut send_req, req, None).await;

            let stop = http::Request::builder()
                .method("GET")
                .uri(format!("https://127.0.0.1:{port}/stop"))
                .body(())
                .unwrap();
            let _ = h2_request(&mut send_req, stop, None).await;

            (status, body)
        })
    });

    rt.eval_script(&format!(
        r#"
        const safety = setTimeout(() => server.close(), 2000);
        const server = Zia.serve({{
            hostname: "127.0.0.1",
            port: 0,
            cert: "{cert_js}",
            key: "{key_js}",
        }}, (req) => {{
            const url = new URL(req.url);
            if (url.pathname === "/stop") {{
                clearTimeout(safety);
                setTimeout(() => server.close(), 10);
                return new Response("bye");
            }}
            return Response.json({{ proto: url.protocol, path: url.pathname }});
        }});
        console.log("PORT:" + server.port);
        "#
    ))
    .expect("TLS h2 server should succeed");

    let (status, body) = client.join().unwrap();
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(body, r#"{"proto":"https:","path":"/alpn"}"#);
}
