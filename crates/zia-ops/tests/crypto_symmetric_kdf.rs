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
fn aes_gcm_roundtrip_jwk_aad_and_error_cases() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const key = await crypto.subtle.generateKey(
                { name: "AES-GCM", length: 256 },
                true,
                ["encrypt", "decrypt"]
            );
            const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));
            const jwk = await crypto.subtle.exportKey("jwk", key);
            console.log("meta:" + raw.length + ":" + jwk.kty + ":" + jwk.alg);

            const imported = await crypto.subtle.importKey("jwk", jwk, "AES-GCM", true, ["encrypt", "decrypt"]);
            const iv = new Uint8Array(12);
            iv.set([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
            const aad = new TextEncoder().encode("header-aad");
            const pt = new TextEncoder().encode("secret zia payload");

            const ct = new Uint8Array(await crypto.subtle.encrypt(
                { name: "AES-GCM", iv, additionalData: aad },
                imported,
                pt
            ));
            console.log("ctLen:" + (ct.length - pt.length));

            const dec = await crypto.subtle.decrypt(
                { name: "AES-GCM", iv, additionalData: aad },
                imported,
                ct
            );
            console.log("dec:" + new TextDecoder().decode(dec));

            // Tampered ciphertext must fail.
            const bad = new Uint8Array(ct);
            bad[0] ^= 0xff;
            try {
                await crypto.subtle.decrypt({ name: "AES-GCM", iv, additionalData: aad }, imported, bad);
                console.log("tamper:unexpected-ok");
            } catch (e) {
                console.log("tamper:" + e.name);
            }

            // Wrong AAD must fail.
            try {
                await crypto.subtle.decrypt(
                    { name: "AES-GCM", iv, additionalData: new TextEncoder().encode("wrong") },
                    imported,
                    ct
                );
                console.log("aad:unexpected-ok");
            } catch (e) {
                console.log("aad:" + e.name);
            }

            // Unsupported 192-bit key and non-128 tagLength.
            try {
                await crypto.subtle.generateKey({ name: "AES-GCM", length: 192 }, true, ["encrypt"]);
                console.log("k192:unexpected-ok");
            } catch (e) {
                console.log("k192:" + e.name);
            }
            try {
                await crypto.subtle.encrypt({ name: "AES-GCM", iv, tagLength: 96 }, key, pt);
                console.log("tag96:unexpected-ok");
            } catch (e) {
                console.log("tag96:" + e.name);
            }

            // Wrong IV length.
            try {
                await crypto.subtle.encrypt({ name: "AES-GCM", iv: new Uint8Array(16) }, key, pt);
                console.log("iv16:unexpected-ok");
            } catch (e) {
                console.log("iv16:" + e.name);
            }
        })();
        "#,
    )
    .expect("aes-gcm script should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "meta:32:oct:A256GCM",
            "ctLen:16",
            "dec:secret zia payload",
            "tamper:OperationError",
            "aad:OperationError",
            "k192:NotSupportedError",
            "tag96:NotSupportedError",
            "iv16:OperationError",
        ]
    );
}

#[test]
fn hkdf_and_pbkdf2_match_rfc_vectors_and_derive_keys() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        function hex(buf) {
            return Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");
        }
        (async () => {
            // RFC 5869 Test Case 1 (SHA-256)
            const ikm = new Uint8Array(22).fill(0x0b);
            const salt = Uint8Array.from([0x00,0x01,0x02,0x03,0x04,0x05,0x06,0x07,0x08,0x09,0x0a,0x0b,0x0c]);
            const info = Uint8Array.from([0xf0,0xf1,0xf2,0xf3,0xf4,0xf5,0xf6,0xf7,0xf8,0xf9]);
            const hkdfKey = await crypto.subtle.importKey("raw", ikm, "HKDF", false, ["deriveBits", "deriveKey"]);
            const okm = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt, info }, hkdfKey, 42 * 8);
            console.log("hkdf:" + hex(okm));

            // extractable: true must fail for HKDF.
            try {
                await crypto.subtle.importKey("raw", ikm, "HKDF", true, ["deriveBits"]);
                console.log("hkdfExt:unexpected-ok");
            } catch (e) {
                console.log("hkdfExt:" + e.name);
            }

            // PBKDF2-HMAC-SHA256 vector: ("password", "salt", 1, 256 bits)
            const pw = await crypto.subtle.importKey(
                "raw",
                new TextEncoder().encode("password"),
                "PBKDF2",
                false,
                ["deriveBits", "deriveKey"]
            );
            const pbBits = await crypto.subtle.deriveBits(
                { name: "PBKDF2", hash: "SHA-256", salt: new TextEncoder().encode("salt"), iterations: 1 },
                pw,
                256
            );
            console.log("pbkdf2:" + hex(pbBits));

            // Strict usage check: deriveKey-only key cannot call deriveBits directly.
            const dkOnly = await crypto.subtle.importKey("raw", ikm, "HKDF", false, ["deriveKey"]);
            try {
                await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt, info }, dkOnly, 128);
                console.log("usage:unexpected-ok");
            } catch (e) {
                console.log("usage:" + e.name);
            }

            // deriveKey -> AES-GCM-128 roundtrip
            const aesKey = await crypto.subtle.deriveKey(
                { name: "HKDF", hash: "SHA-256", salt, info },
                dkOnly,
                { name: "AES-GCM", length: 128 },
                false,
                ["encrypt", "decrypt"]
            );
            const iv = new Uint8Array(12);
            const ct = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, aesKey, new TextEncoder().encode("kdf-ok"));
            const pt = await crypto.subtle.decrypt({ name: "AES-GCM", iv }, aesKey, ct);
            console.log("derivedAes:" + new TextDecoder().decode(pt));

            // PBKDF2 iterations=0 rejected
            try {
                await crypto.subtle.deriveBits(
                    { name: "PBKDF2", hash: "SHA-256", salt: new TextEncoder().encode("salt"), iterations: 0 },
                    pw,
                    128
                );
                console.log("iter0:unexpected-ok");
            } catch (e) {
                console.log("iter0:" + e.name);
            }
        })();
        "#,
    )
    .expect("kdf script should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "hkdf:3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
            "hkdfExt:SyntaxError",
            "pbkdf2:120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            "usage:InvalidAccessError",
            "derivedAes:kdf-ok",
            "iter0:OperationError",
        ]
    );
}
