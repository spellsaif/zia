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
fn blob_and_file_support_slice_text_bytes_arraybuffer_and_stream() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const b = new Blob(["hello ", new Uint8Array([119, 111, 114, 108, 100])], {
                type: "TEXT/PLAIN",
            });
            console.log("size:" + b.size);
            console.log("type:" + b.type);
            console.log("text:" + await b.text());
            console.log("slice:" + await b.slice(6, 11).text());
            console.log("negSlice:" + await b.slice(-5).text());
            console.log("bytes:" + (await b.bytes()).length);
            console.log("ab:" + (await b.arrayBuffer()).byteLength);
            console.log("streamIsRS:" + (b.stream() instanceof ReadableStream));
            const dec = new TextDecoder();
            let streamed = "";
            for await (const chunk of b.stream()) {
                streamed += dec.decode(chunk);
            }
            console.log("streamed:" + streamed);

            const nested = new Blob([b, "!"]);
            console.log("nested:" + await nested.text());

            const f = new File(["abc", "def"], "note.txt", {
                type: "text/plain",
                lastModified: 1700000000000,
            });
            console.log("fileIsBlob:" + (f instanceof Blob));
            console.log("fileName:" + f.name);
            console.log("fileLM:" + f.lastModified);
            console.log("fileText:" + await f.text());
        })();
        "#,
    )
    .expect("Blob and File tests should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "size:11",
            "type:text/plain",
            "text:hello world",
            "slice:world",
            "negSlice:world",
            "bytes:11",
            "ab:11",
            "streamIsRS:true",
            "streamed:hello world",
            "nested:hello world!",
            "fileIsBlob:true",
            "fileName:note.txt",
            "fileLM:1700000000000",
            "fileText:abcdef",
        ]
    );
}

#[test]
fn form_data_crud_and_iteration() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        const fd = new FormData();
        fd.append("a", "1");
        fd.append("a", "2");
        fd.append("b", new Blob(["hi"], { type: "text/plain" }), "hi.txt");
        console.log("hasA:" + fd.has("a"));
        console.log("getA:" + fd.get("a"));
        console.log("getAllA:" + fd.getAll("a").join(","));
        const f = fd.get("b");
        console.log("bIsFile:" + (f instanceof File) + ":" + f.name);
        fd.set("a", "only");
        console.log("afterSet:" + fd.getAll("a").join(","));
        fd.delete("b");
        console.log("hasB:" + fd.has("b"));
        const keys = [];
        for (const [k, v] of fd) {
            keys.push(k + "=" + v);
        }
        console.log("iter:" + keys.join("&"));
        "#,
    )
    .expect("FormData CRUD test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "hasA:true",
            "getA:1",
            "getAllA:1,2",
            "bIsFile:true:hi.txt",
            "afterSet:only",
            "hasB:false",
            "iter:a=only",
        ]
    );
}

#[test]
fn response_and_request_roundtrip_blob_multipart_and_urlencoded() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            // Blob response preserves content-type and supports .blob()
            const blobRes = new Response(new Blob(["payload"], { type: "application/octet-stream" }));
            console.log("blobCT:" + blobRes.headers.get("content-type"));
            const gotBlob = await blobRes.blob();
            console.log("gotBlob:" + (gotBlob instanceof Blob) + ":" + await gotBlob.text());

            // multipart/form-data roundtrip via Response
            const fd = new FormData();
            fd.append("name", "zia");
            fd.append("tag", "fast");
            fd.append("tag", "rust");
            fd.append("file", new File(["hello\r\nworld"], "greet.txt", { type: "text/plain" }));
            const mpRes = new Response(fd);
            const mpCT = mpRes.headers.get("content-type");
            const mpCloneBytes = await mpRes.clone().bytes();
            console.log("mpHasBoundary:" + mpCT.includes("multipart/form-data; boundary="));
            const parsedMp = await mpRes.formData();
            console.log("mpName:" + parsedMp.get("name"));
            console.log("mpTags:" + parsedMp.getAll("tag").join(","));
            const pf = parsedMp.get("file");
            console.log("mpFile:" + pf.name + ":" + pf.type + ":" + await pf.text());

            // application/x-www-form-urlencoded roundtrip via Request
            const urlReq = new Request("http://example.com/submit", {
                method: "POST",
                body: new URLSearchParams([["x", "1"], ["y", "two words"]]),
                headers: { "content-type": "application/x-www-form-urlencoded" },
            });
            const parsedUrl = await urlReq.formData();
            console.log("urlXY:" + parsedUrl.get("x") + "|" + parsedUrl.get("y"));

            // Also works when multipart arrives on Request
            const mpReq = new Request("http://example.com/upload", {
                method: "POST",
                body: mpCloneBytes,
                headers: { "content-type": mpCT },
            });
            const reqMp = await mpReq.formData();
            console.log("reqMpName:" + reqMp.get("name") + ":" + await reqMp.get("file").text());
        })();
        "#,
    )
    .expect("Response/Request Blob & FormData tests should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "blobCT:application/octet-stream",
            "gotBlob:true:payload",
            "mpHasBoundary:true",
            "mpName:zia",
            "mpTags:fast,rust",
            "mpFile:greet.txt:text/plain:hello\r\nworld",
            "urlXY:1|two words",
            "reqMpName:zia:hello\r\nworld",
        ]
    );
}

#[test]
fn multipart_parser_enforces_body_and_part_limits() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const boundary = "----ziaTestBoundary";
            let body = "";
            for (let i = 0; i < 1100; i++) {
                body += "--" + boundary + "\r\nContent-Disposition: form-data; name=\"k" + i + "\"\r\n\r\nv\r\n";
            }
            body += "--" + boundary + "--\r\n";
            const res = new Response(body, {
                headers: { "content-type": "multipart/form-data; boundary=" + boundary },
            });
            try {
                await res.formData();
                console.log("unexpected-ok");
            } catch (err) {
                console.log("partErr:" + (err instanceof RangeError && /part/i.test(err.message)));
            }

            // Missing boundary
            const bad = new Response("x", {
                headers: { "content-type": "multipart/form-data" },
            });
            try {
                await bad.formData();
                console.log("unexpected-ok-2");
            } catch (err) {
                console.log("missingBoundary:" + (err instanceof TypeError && /boundary/i.test(err.message)));
            }
        })();
        "#,
    )
    .expect("Multipart limits test should succeed");

    assert_eq!(out.stdout(), vec!["partErr:true", "missingBoundary:true"]);
}
