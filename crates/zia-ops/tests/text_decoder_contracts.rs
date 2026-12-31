//! Small spec-derived contracts; these are not the official WPT suite.
use zia_core::Runtime;
use zia_ops::install_core;

fn contract(source: &str) {
    let mut runtime = Runtime::new();
    install_core(&mut runtime);
    runtime.eval_script(source).expect("web contract failed");
}

#[test]
fn utf8_decoder_contracts() {
    contract(
        r#"
        const eq = (a, b) => { if (a !== b) throw new Error("decode mismatch: " + a); };
        const d = new TextDecoder(" UTF8 ");
        eq(d.encoding, "utf-8");
        eq(d.decode(new Uint8Array([0xef]), {stream:true}), "");
        eq(d.decode(new Uint8Array([0xbb, 0xbf, 65]), {stream:true}), "A");
        eq(d.decode(new Uint8Array([0xef, 0xbb, 0xbf])), "\uFEFF");
        eq(d.decode(new Uint8Array([0xef, 0xbb, 0xbf, 66]).buffer), "B");
        eq(new TextDecoder("utf-8", {ignoreBOM:true}).decode(
            new Uint8Array([0xef, 0xbb, 0xbf])), "\uFEFF");
        eq(d.decode(new Uint8Array([0xe2, 0x82]), {stream:true}), "");
        eq(d.decode(), "\uFFFD");
        eq(d.decode(new Uint8Array([0xe0, 0x80]), {stream:true}), "\uFFFD\uFFFD");
        eq(d.decode(), "");
        eq(d.decode(new Uint8Array([0xe2]), {stream:true}), "");
        eq(d.decode(new Uint8Array([65])), "\uFFFDA");
        const bytes = new Uint8Array([0, 65, 66, 0]);
        eq(d.decode(new DataView(bytes.buffer, 1, 2)), "AB");
        const pending = new Uint8Array([0xc3]);
        eq(d.decode(pending, {stream:true}), "");
        pending[0] = 0;
        eq(d.decode(new Uint8Array([0xa9])), "é");
        const fatal = new TextDecoder("utf-8", {fatal:true});
        eq(fatal.fatal, true);
        eq(fatal.decode(new Uint8Array([0xf0, 0x9f]), {stream:true}), "");
        let threw = false;
        try { fatal.decode(); } catch (error) { threw = error instanceof TypeError; }
        eq(threw, true);
        eq(fatal.decode(new Uint8Array([65])), "A");
        threw = false;
        try { new TextDecoder("utf-16le"); } catch (error) { threw = error instanceof RangeError; }
        eq(threw, true);
        const stream = new TextDecoderStream("utf-8", {fatal:true, ignoreBOM:true});
        eq(stream.fatal, true);
        eq(stream.ignoreBOM, true);
        "#,
    );
}
