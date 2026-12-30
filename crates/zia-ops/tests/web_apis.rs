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
fn btoa_and_atob_roundtrip_and_validate() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        console.log(btoa(""));
        console.log(btoa("f"));
        console.log(btoa("fo"));
        console.log(btoa("foo"));
        console.log(btoa("zia:secret"));
        console.log(atob("emlhOnNlY3JldA=="));
        console.log(atob("  Z m \n8= "));

        let bin = "";
        for (let i = 0; i < 256; i++) bin += String.fromCharCode(i);
        console.log("latin1:" + (atob(btoa(bin)) === bin));

        for (const [label, fn] of [
            ["btoa-unicode", () => btoa("😀")],
            ["atob-invalid", () => atob("%%%")],
            ["atob-len1", () => atob("a")],
        ]) {
            try {
                fn();
                console.log(label + ":MISS");
            } catch (e) {
                console.log(label + ":" + e.name);
            }
        }
        "#,
    )
    .expect("btoa/atob test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "",
            "Zg==",
            "Zm8=",
            "Zm9v",
            "emlhOnNlY3JldA==",
            "zia:secret",
            "fo",
            "latin1:true",
            "btoa-unicode:InvalidCharacterError",
            "atob-invalid:InvalidCharacterError",
            "atob-len1:InvalidCharacterError",
        ]
    );
}

#[test]
fn performance_now_is_monotonic_and_advances() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const t0 = performance.now();
            await new Promise((r) => setTimeout(r, 25));
            const t1 = performance.now();
            console.log("type:" + typeof t0);
            console.log("nonneg:" + (t0 >= 0));
            console.log("mono:" + (t1 >= t0));
            console.log("delta:" + (t1 - t0 >= 10));
        })();
        "#,
    )
    .expect("performance.now test should succeed");

    assert_eq!(
        out.stdout(),
        vec!["type:number", "nonneg:true", "mono:true", "delta:true"]
    );
}

#[test]
fn crypto_subtle_digest_matches_known_vectors() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        function toHex(buf) {
            return Array.from(new Uint8Array(buf))
                .map((b) => b.toString(16).padStart(2, "0"))
                .join("");
        }
        (async () => {
            const full = new TextEncoder().encode("xxabcxx");
            const sub = full.subarray(2, 5);
            const sha1 = await crypto.subtle.digest("SHA-1", sub);
            const sha256 = await crypto.subtle.digest({ name: "sha-256" }, sub);
            const sha384 = await crypto.subtle.digest("SHA-384", new TextEncoder().encode("abc").buffer);
            const sha512 = await crypto.subtle.digest("SHA-512", new TextEncoder().encode("abc"));
            console.log("sha1:" + toHex(sha1));
            console.log("sha256:" + toHex(sha256));
            console.log("sha384-len:" + sha384.byteLength);
            console.log("sha512-len:" + sha512.byteLength);

            try {
                await crypto.subtle.digest("MD5", sub);
                console.log("bad:MISS");
            } catch (e) {
                console.log("bad:" + e.name);
            }
        })();
        "#,
    )
    .expect("crypto.subtle.digest test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "sha1:a9993e364706816aba3e25717850c26c9cd0d89d",
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "sha384-len:48",
            "sha512-len:64",
            "bad:NotSupportedError",
        ]
    );
}

#[test]
fn crypto_subtle_hmac_sign_verify_and_usage_checks() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        function toHex(buf) {
            return Array.from(new Uint8Array(buf))
                .map((b) => b.toString(16).padStart(2, "0"))
                .join("");
        }
        (async () => {
            // RFC 4231 test case 2 ("Jefe" / "what do ya want for nothing?")
            const enc = new TextEncoder();
            const key = await crypto.subtle.importKey(
                "raw",
                enc.encode("Jefe"),
                { name: "HMAC", hash: "SHA-256" },
                false,
                ["sign", "verify"]
            );
            const data = enc.encode("what do ya want for nothing?");
            console.log("isKey:" + (key instanceof CryptoKey));
            const sig = await crypto.subtle.sign("HMAC", key, data);
            console.log("sig:" + toHex(sig));
            console.log("ok:" + await crypto.subtle.verify("HMAC", key, sig, data));

            const tampered = enc.encode("what do ya want for nothing!");
            console.log("tampered:" + await crypto.subtle.verify("HMAC", key, sig, tampered));

            const badSig = new Uint8Array(sig.slice(0));
            badSig[0] ^= 1;
            console.log("badsig:" + await crypto.subtle.verify("HMAC", key, badSig, data));

            const signOnly = await crypto.subtle.importKey(
                "raw",
                enc.encode("Jefe"),
                { name: "HMAC", hash: { name: "SHA-256" } },
                false,
                ["sign"]
            );
            try {
                await crypto.subtle.verify("HMAC", signOnly, sig, data);
                console.log("usage:MISS");
            } catch (e) {
                console.log("usage:" + e.name);
            }
        })();
        "#,
    )
    .expect("crypto.subtle HMAC test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "isKey:true",
            "sig:5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            "ok:true",
            "tampered:false",
            "badsig:false",
            "usage:InvalidAccessError",
        ]
    );
}
