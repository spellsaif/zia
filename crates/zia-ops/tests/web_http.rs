use std::cell::RefCell;
use std::rc::Rc;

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

#[test]
fn internal_bootstrap_helpers_do_not_pollute_global_this() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        console.log(
            typeof globalThis.__ziaUrlParse,
            typeof globalThis.__ziaUtf8Encode,
            typeof globalThis.__ziaUtf8Decode
        );
        "#,
    )
    .expect("script should succeed");
    assert_eq!(out.stdout(), vec!["undefined undefined undefined"]);
}

#[test]
fn url_parses_absolute_and_relative_urls() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        const u = new URL("https://user:pass@Example.COM:8443/api/v1/items?a=1&b=two#top");
        console.log(u.protocol, u.hostname, u.port, u.host);
        console.log(u.pathname, u.search, u.hash);
        console.log(u.origin);
        console.log(u.searchParams.get("a"), u.searchParams.get("b"));

        const rel = new URL("../health?ok=1", "https://api.zia.dev/v1/users");
        console.log(rel.href);
        "#,
    )
    .expect("URL parsing should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "https: example.com 8443 example.com:8443",
            "/api/v1/items ?a=1&b=two #top",
            "https://example.com:8443",
            "1 two",
            "https://api.zia.dev/health?ok=1",
        ]
    );
}

#[test]
fn url_rejects_invalid_input_with_type_error() {
    let (mut rt, _) = new_test_runtime();
    let err = rt
        .eval_script(r#"new URL("not a valid url");"#)
        .expect_err("invalid URL must throw TypeError");
    match err {
        RuntimeError::Thrown { message } => {
            assert!(
                message.contains("Invalid URL") || message.contains("TypeError"),
                "got: {message}"
            );
        }
        other => panic!("expected Thrown, got {other:?}"),
    }
}

#[test]
fn url_search_params_supports_crud_and_iteration() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        const p = new URLSearchParams("?b=2&a=1&b=3");
        console.log(p.get("b"), p.getAll("b").join(","), p.has("a"), p.has("z"));
        p.append("c", "hi there");
        p.set("a", "10");
        p.delete("b");
        console.log(p.toString());
        const pairs = [];
        for (const [k, v] of p) {
            pairs.push(k + "=" + v);
        }
        console.log(pairs.join("|"));
        "#,
    )
    .expect("URLSearchParams should succeed");

    assert_eq!(
        out.stdout(),
        vec!["2 2,3 true false", "a=10&c=hi+there", "a=10|c=hi there"]
    );
}

#[test]
fn headers_are_case_insensitive_and_support_append_delete_iteration() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        const h = new Headers({ "Content-Type": "application/json", "X-One": "1" });
        console.log(h.get("content-type"), h.has("X-ONE"));
        h.append("x-one", "2");
        console.log(h.get("X-One"));
        h.set("X-Two", "two");
        h.delete("Content-Type");
        console.log(h.has("content-type"), h.get("x-two"));
        const seen = [];
        h.forEach((v, k) => seen.push(k + ":" + v));
        console.log(seen.join(";"));
        "#,
    )
    .expect("Headers should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "application/json true",
            "1, 2",
            "false two",
            "x-one:1, 2;x-two:two",
        ]
    );
}

#[test]
fn response_supports_text_json_bytes_status_and_helpers() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const r = Response.json({ ok: true, msg: "zia 🚀" }, { status: 201 });
            console.log(r.status, r.ok, r.headers.get("content-type"));
            const cloned = r.clone();
            const obj = await r.json();
            console.log(obj.ok, obj.msg);
            const raw = await cloned.bytes();
            console.log(raw instanceof Uint8Array, raw.length > 0);

            const redir = Response.redirect("https://example.com/next", 301);
            console.log(redir.status, redir.ok, redir.headers.get("location"));

            const errRes = new Response("not found", { status: 404, statusText: "Not Found" });
            console.log(errRes.status, errRes.ok, errRes.statusText, await errRes.text());
        })();
        "#,
    )
    .expect("Response APIs should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "201 true application/json",
            "true zia 🚀",
            "true true",
            "301 false https://example.com/next",
            "404 false Not Found not found",
        ]
    );
}

#[test]
fn request_normalizes_method_headers_body_and_rejects_get_body() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const req = new Request("https://api.zia.dev/items", {
                method: "post",
                headers: { "X-Api": "abc" },
                body: JSON.stringify({ name: "widget" }),
            });
            console.log(req.method, req.url, req.headers.get("x-api"));
            const cloned = req.clone();
            const data = await req.json();
            console.log(data.name, await cloned.text());

            try {
                new Request("https://api.zia.dev", { method: "GET", body: "bad" });
                console.log("SHOULD-HAVE-THROWN");
            } catch (e) {
                console.log("rejected-get-body:" + (e instanceof TypeError));
            }
        })();
        "#,
    )
    .expect("Request APIs should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "POST https://api.zia.dev/items abc",
            "widget {\"name\":\"widget\"}",
            "rejected-get-body:true",
        ]
    );
}

#[test]
fn text_encoder_and_decoder_roundtrip_utf8() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        const enc = new TextEncoder();
        const dec = new TextDecoder();
        const bytes = enc.encode("Zia नमस्ते 🚀");
        console.log(bytes instanceof Uint8Array, bytes.length);
        console.log(dec.decode(bytes));
        "#,
    )
    .expect("UTF-8 codec should succeed");

    let expected_len = "Zia नमस्ते 🚀".len();
    assert_eq!(
        out.stdout(),
        vec![format!("true {expected_len}"), "Zia नमस्ते 🚀".to_string()]
    );
}

#[test]
fn response_snapshots_headers_and_merges_mixed_case_duplicates() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        const raw = { "X-Custom": "one", "x-custom": "two" };
        const res = new Response("ok", { headers: raw });
        raw["X-Custom"] = "mutated";
        console.log(res.headers.get("x-custom"));
        "#,
    )
    .unwrap();

    assert_eq!(out.stdout(), vec!["one, two"]);
}

#[test]
fn shared_kv_supports_ttl_expiration() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        Zia.kv.set("temp", "alive", { ttlMs: 30 });
        console.log("before:" + Zia.kv.get("temp"));
        setTimeout(() => {
            console.log("after:" + Zia.kv.get("temp"));
        }, 60);
        "#,
    )
    .unwrap();

    assert_eq!(out.stdout(), vec!["before:alive", "after:null"]);
}

#[test]
fn response_and_headers_preserve_separate_set_cookie_values() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        const res = new Response("ok", {
            headers: [
                ["Set-Cookie", "a=1"],
                ["set-cookie", "b=2"],
                ["X-Test", "one"],
                ["x-test", "two"],
            ],
        });
        console.log("cookies:" + JSON.stringify(res.headers.getSetCookie()));
        console.log("get:" + res.headers.get("set-cookie"));
        console.log("other:" + res.headers.get("x-test"));
        const entries = [];
        res.headers.forEach((v, k) => entries.push(`${k}=${v}`));
        console.log("entries:" + entries.join("|"));
        res.headers.set("Set-Cookie", "c=3");
        console.log("afterSet:" + JSON.stringify(res.headers.getSetCookie()));
        res.headers.delete("set-cookie");
        console.log("afterDel:" + res.headers.has("set-cookie") + ":" + res.headers.get("set-cookie"));
        "#,
    )
    .unwrap();

    assert_eq!(
        out.stdout(),
        vec![
            r#"cookies:["a=1","b=2"]"#,
            "get:a=1, b=2",
            "other:one, two",
            "entries:x-test=one, two|set-cookie=a=1|set-cookie=b=2",
            r#"afterSet:["c=3"]"#,
            "afterDel:false:null",
        ]
    );
}

#[test]
fn url_lazy_search_params_scans_and_syncs_mutations() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        const u = new URL("http://127.0.0.1:8080/api/items?a=1&name=hello+world&enc=a%20b&a=2");
        console.log("get:" + u.searchParams.get("a"), u.searchParams.get("name"), u.searchParams.get("enc"), u.searchParams.get("missing"));
        console.log("has:" + u.searchParams.has("name"), u.searchParams.has("nope"));
        u.searchParams.set("a", "99");
        console.log("mut:" + u.search, u.href);

        const empty = new URL("http://127.0.0.1:8080");
        console.log("empty:" + empty.pathname, empty.href, empty.search);
        "#,
    )
    .expect("lazy URL.searchParams test must succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "get:1 hello world a b null",
            "has:true false",
            "mut:?a=99&name=hello+world&enc=a+b http://127.0.0.1:8080/api/items?a=99&name=hello+world&enc=a+b",
            "empty:/ http://127.0.0.1:8080/ ",
        ]
    );
}

#[test]
fn response_json_fast_path_is_isolated_and_preserves_status() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        const r1 = Response.json({ ok: true }, { status: 201, statusText: "Created" });
        r1.headers.set("x-only", "r1");
        const r2 = Response.json({ ok: false });
        console.log(r1.status, r1.statusText, r1.headers.get("content-type"), r1.headers.get("x-only"));
        console.log(r2.status, r2.headers.get("content-type"), r2.headers.get("x-only"));
        "#,
    )
    .expect("Response.json fast path test must succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "201 Created application/json r1",
            "200 application/json null",
        ]
    );
}

#[test]
fn url_search_params_handles_plus_and_trailing_empty_and_raw_mutation() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        const p = new URLSearchParams("?flag&x=1&y=two%2Fthree&k=a+b");
        console.log(p.get("flag"), p.get("x"), p.get("y"), p.get("k"), p.has("flag"));
        p.delete("x");
        console.log(p.toString());
        "#,
    )
    .expect("URLSearchParams raw scan test must succeed");

    assert_eq!(
        out.stdout(),
        vec![" 1 two/three a b true", "flag=&y=two%2Fthree&k=a+b"]
    );
}

#[test]
fn response_headers_object_reads_getters_once_and_skips_inherited() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        let calls = 0;
        const proto = { "x-inherited": "nope" };
        const headersObj = Object.create(proto);
        Object.defineProperty(headersObj, "X-One", {
            enumerable: true,
            get() { calls += 1; return "first"; },
        });
        headersObj["x-one"] = "second";
        const r = new Response("ok", { headers: headersObj });
        console.log("calls:" + calls, r.headers.get("x-one"), r.headers.get("x-inherited"));
        "#,
    )
    .expect("Response headers getter test must succeed");

    assert_eq!(out.stdout(), vec!["calls:1 first, second null"]);
}

#[test]
fn response_headers_object_coerces_non_string_first_value() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        const r = new Response("ok", { headers: { "X-Count": 42, "X-Flag": true } });
        console.log(r.headers.get("x-count"), r.headers.get("x-flag"));
        "#,
    )
    .expect("Response non-string header coercion test must succeed");

    assert_eq!(out.stdout(), vec!["42 true"]);
}

#[test]
fn response_and_request_body_preserve_bytes_and_reader() {
    let (mut rt, out) = new_test_runtime();

    rt.eval_script(
        r#"
        (async () => {
            const empty = new Response(null);
            console.log("empty:" + (empty.body === null));

            const orig = Response.json({ id: 42, ok: true }, { status: 201, headers: { "x-a": "1" } });
            const wrapped = new Response(orig.body, orig);
            console.log("wrapped:" + wrapped.status + ":" + wrapped.headers.get("content-type") + ":" + wrapped.headers.get("x-a") + ":" + await wrapped.text());

            const reader = new Response("streamed").body.getReader();
            const first = await reader.read();
            const second = await reader.read();
            console.log("reader:" + new TextDecoder().decode(first.value) + ":" + first.done + ":" + second.done);

            const req = new Request("http://example.com/x", { method: "POST", body: "req-data" });
            const req2 = new Request("http://example.com/y", { method: "POST", body: req.body });
            console.log("req:" + await req2.text());

            const ab = new TextEncoder().encode("ab-ok").buffer;
            console.log("ab:" + await new Response(ab).text());
        })();
        "#,
    )
    .expect("Response/Request body test must succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "empty:true",
            r#"wrapped:201:application/json:1:{"id":42,"ok":true}"#,
            "reader:streamed:false:true",
            "req:req-data",
            "ab:ab-ok",
        ]
    );
}

#[test]
fn body_consumption_locking_and_cloning() {
    let (mut rt, out) = new_test_runtime();
    rt.eval_script(
        r#"
        (async () => {
          function assert(ok) { if (!ok) throw new Error("body assertion failed"); }
          async function rejects(fn) {
            try { await fn(); } catch (e) { if (e instanceof TypeError) return; throw e; }
            throw new Error("expected TypeError");
          }
          for (const status of [204, 205, 304]) {
            await rejects(() => new Response("", {status}));
            assert(new Response(null, {status}).body === null);
          }
          const empty = new Response(null);
          await empty.text();
          assert(!empty.bodyUsed && (await empty.bytes()).length === 0);
          const url = "http://localhost/";
          for (const make of [b => new Response(b), b => new Request(url, {method:"POST", body:b})]) {
            const b = make("hello");
            const copy = b.clone();
            assert(await b.text() === "hello" && b.bodyUsed);
            await rejects(() => b.bytes());
            await rejects(() => b.clone());
            assert((await b.body.getReader().read()).done);
            assert(await copy.text() === "hello");
            const owner = make("locked");
            const reader = owner.body.getReader();
            assert(!owner.bodyUsed);
            await rejects(() => owner.text());
            await rejects(() => owner.clone());
            reader.releaseLock();
            assert(await owner.text() === "locked");
            const canceled = make("unused");
            await canceled.body.cancel();
            assert(canceled.bodyUsed);
            await rejects(() => canceled.text());
            const streamed = make(new ReadableStream({
              start(c) { c.enqueue(new Uint8Array([65])); c.close(); }
            }));
            const other = streamed.clone();
            assert(await streamed.text() === "A" && await other.text() === "A");
            await rejects(() => streamed.text());
            const read = make("read");
            const r = read.body.getReader();
            await r.read();
            r.releaseLock();
            assert(read.bodyUsed);
            await rejects(() => read.text());
          }
          const original = new Request(url, {method:"POST", body:"moved"});
          const moved = new Request(original);
          assert(original.bodyUsed && await moved.text() === "moved");
          console.log("body-contracts-ok");
        })();
        "#,
    )
    .unwrap();
    assert_eq!(out.stdout(), vec!["body-contracts-ok"]);
}
