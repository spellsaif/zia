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
        try { new TextDecoder("shift_jis"); } catch (error) { threw = error instanceof RangeError; }
        eq(threw, true);
        const stream = new TextDecoderStream("utf-8", {fatal:true, ignoreBOM:true});
        eq(stream.fatal, true);
        eq(stream.ignoreBOM, true);
        "#,
    );
}

#[test]
fn utf8_scalar_boundary_and_fast_path() {
    contract(
        r#"
        const eq = (a, b) => { if (a !== b) throw new Error("scalar boundary mismatch"); };
        const encoder = new TextEncoder();
        const decoder = new TextDecoder();
        eq(Array.from(encoder.encode("\uD800")).join(","), "239,191,189");
        eq(decoder.decode(encoder.encode("\uDC00\uD800")), "\uFFFD\uFFFD");
        eq(decoder.decode(encoder.encode("\uD834\uDD1E")), "\uD834\uDD1E");
        const scalar = String.fromCodePoint(0x10ffff);
        eq(decoder.decode(new Uint8Array([0xf4, 0x8f, 0xbf, 0xbf])), scalar);
        eq(Array.from(encoder.encode(scalar)).join(","), "244,143,191,191");
        const bom = new Uint8Array([0xef, 0xbb, 0xbf, 65]);
        eq(decoder.decode(bom), "A");
        eq(decoder.decode(bom, {}), "A");
        eq(decoder.decode(bom, {stream:true}), "A");
        eq(decoder.decode(bom), "\uFEFFA");
        eq(decoder.decode(bom), "A");
        const fatal = new TextDecoder("utf-8", {fatal:true});
        let threw = false;
        try { fatal.decode(new Uint8Array([0xff])); }
        catch (error) { threw = error instanceof TypeError; }
        eq(threw, true);
        eq(fatal.decode(new Uint8Array([65])), "A");
        "#,
    );
}

#[test]
fn utf8_view_and_stream_state_contract() {
    contract(
        r#"
        const d = new TextDecoder();
        const eq = (a, b) => { if (a !== b) throw new Error("view or stream state mismatch"); };
        const raw = new Uint8Array([0, 65, 66, 0]);
        eq(d.decode(raw.subarray(1, 3)), "AB");
        eq(d.decode(new Uint16Array(raw.buffer, 0, 2)), "\u0000AB\u0000");
        eq(d.decode(new DataView(raw.buffer, 1, 2)), "AB");
        eq(d.decode(new Uint8Array([65]).buffer), "A");
        for (const bad of [null, 7, {}, "A"]) {
            let threw = false;
            try { d.decode(bad); } catch (error) { threw = error instanceof TypeError; }
            eq(threw, true);
        }
        const middle = new Uint8Array([0xc3]);
        eq(d.decode(middle, {stream:true}), "");
        eq(d.decode(new Uint8Array([0xa9])), "é");
        eq(d.decode(), "");
        eq(d.decode(new Uint8Array([0xef, 0xbb, 0xbf, 65])), "A");
        const opts = {get stream() {
            eq(d.decode(new Uint8Array([0xc3]), {stream:true}), "");
            return false;
        }};
        eq(d.decode(new Uint8Array([0xa9]), opts), "é");
        "#,
    );
}

#[test]
fn utf16_decoder_contracts() {
    contract(
        r#"
        const eq = (a, b) => { if (a !== b) throw new Error("utf16 mismatch: " + JSON.stringify(a) + " !== " + JSON.stringify(b)); };
        const le = new TextDecoder("utf-16le");
        const leAlias = new TextDecoder("utf-16");
        const be = new TextDecoder("utf-16be");
        eq(le.encoding, "utf-16le");
        eq(leAlias.encoding, "utf-16le");
        eq(be.encoding, "utf-16be");

        // BOM stripping and ignoreBOM.
        const bomLe = new Uint8Array([0xff, 0xfe, 0x41, 0x00, 0x42, 0x00]);
        eq(le.decode(bomLe), "AB");
        eq(new TextDecoder("utf-16le", { ignoreBOM: true }).decode(bomLe), "\uFEFFAB");
        const bomBe = new Uint8Array([0xfe, 0xff, 0x00, 0x41, 0x00, 0x42]);
        eq(be.decode(bomBe), "AB");

        // Surrogate pair (U+1F600 😀 = D83D DE00).
        const emojiLe = new Uint8Array([0x3d, 0xd8, 0x00, 0xde]);
        eq(le.decode(emojiLe), "\uD83D\uDE00");
        const emojiBe = new Uint8Array([0xd8, 0x3d, 0xde, 0x00]);
        eq(be.decode(emojiBe), "\uD83D\uDE00");

        // Streaming split across both odd byte and surrogate pair boundary.
        eq(le.decode(emojiLe.subarray(0, 1), { stream: true }), "");
        eq(le.decode(emojiLe.subarray(1, 2), { stream: true }), "");
        eq(le.decode(emojiLe.subarray(2, 3), { stream: true }), "");
        eq(le.decode(emojiLe.subarray(3, 4)), "\uD83D\uDE00");

        // Replacement mode on lone surrogate and trailing odd byte.
        eq(le.decode(new Uint8Array([0x00, 0xd8])), "\uFFFD");
        eq(le.decode(new Uint8Array([0x41, 0x00, 0x42])), "A\uFFFD");

        // Fatal mode throws TypeError on lone surrogate or odd trailing byte.
        const fatal = new TextDecoder("utf-16le", { fatal: true });
        for (const bad of [new Uint8Array([0x00, 0xd8]), new Uint8Array([0x41])]) {
            let threw = false;
            try { fatal.decode(bad); } catch (e) { threw = e instanceof TypeError; }
            eq(threw, true);
        }
        "#,
    );
}
