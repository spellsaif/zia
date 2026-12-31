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
fn hmac_generate_export_import_raw_and_jwk_roundtrip() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const key = await crypto.subtle.generateKey(
                { name: "HMAC", hash: "SHA-256" },
                true,
                ["sign", "verify"]
            );
            console.log("isKey:" + (key instanceof CryptoKey) + ":" + key.type + ":" + key.extractable);

            const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));
            console.log("rawLen:" + raw.length);

            const jwk = await crypto.subtle.exportKey("jwk", key);
            console.log("jwk:" + jwk.kty + ":" + jwk.alg + ":" + (typeof jwk.k === "string"));

            const imported = await crypto.subtle.importKey(
                "jwk",
                jwk,
                { name: "HMAC", hash: "SHA-256" },
                false,
                ["sign", "verify"]
            );
            const msg = new TextEncoder().encode("zia-jwt");
            const sig = await crypto.subtle.sign("HMAC", imported, msg);
            console.log("verifyOrig:" + await crypto.subtle.verify("HMAC", key, sig, msg));

            try {
                await crypto.subtle.exportKey("raw", imported);
                console.log("unexpected-export");
            } catch (err) {
                console.log("nonExtractable:" + err.name);
            }
        })();
        "#,
    )
    .expect("HMAC generate/export/import test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "isKey:true:secret:true",
            "rawLen:32",
            "jwk:oct:HS256:true",
            "verifyOrig:true",
            "nonExtractable:InvalidAccessError",
        ]
    );
}

#[test]
fn ecdsa_p256_and_p384_generate_sign_verify_and_jwk_roundtrip() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const msg = new TextEncoder().encode("hello ecdsa");
            const tampered = new TextEncoder().encode("hello ecdsa!");

            for (const [curve, hash, expectedAlg] of [
                ["P-256", "SHA-256", "ES256"],
                ["P-384", "SHA-384", "ES384"],
            ]) {
                const pair = await crypto.subtle.generateKey(
                    { name: "ECDSA", namedCurve: curve },
                    true,
                    ["sign", "verify"]
                );
                const sig = await crypto.subtle.sign(
                    { name: "ECDSA", hash },
                    pair.privateKey,
                    msg
                );
                const ok = await crypto.subtle.verify(
                    { name: "ECDSA", hash },
                    pair.publicKey,
                    sig,
                    msg
                );
                const bad = await crypto.subtle.verify(
                    { name: "ECDSA", hash },
                    pair.publicKey,
                    sig,
                    tampered
                );
                console.log(curve + ":ok=" + ok + ":bad=" + bad + ":sigLen=" + sig.byteLength);

                // Export & re-import public key as raw and JWK
                const rawPub = await crypto.subtle.exportKey("raw", pair.publicKey);
                const pubFromRaw = await crypto.subtle.importKey(
                    "raw",
                    rawPub,
                    { name: "ECDSA", namedCurve: curve },
                    true,
                    ["verify"]
                );
                const pubJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
                const pubFromJwk = await crypto.subtle.importKey(
                    "jwk",
                    pubJwk,
                    { name: "ECDSA", namedCurve: curve },
                    true,
                    ["verify"]
                );
                console.log(
                    curve +
                        ":reimport=" +
                        (await crypto.subtle.verify({ name: "ECDSA", hash }, pubFromRaw, sig, msg)) +
                        ":" +
                        (await crypto.subtle.verify({ name: "ECDSA", hash }, pubFromJwk, sig, msg)) +
                        ":" +
                        pubJwk.kty +
                        ":" +
                        pubJwk.crv +
                        ":" +
                        expectedAlg
                );

                // Wrong key must fail verification
                const other = await crypto.subtle.generateKey(
                    { name: "ECDSA", namedCurve: curve },
                    true,
                    ["sign", "verify"]
                );
                console.log(
                    curve +
                        ":wrongKey=" +
                        (await crypto.subtle.verify({ name: "ECDSA", hash }, other.publicKey, sig, msg))
                );

                // Private JWK roundtrip
                const privJwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
                const privFromJwk = await crypto.subtle.importKey(
                    "jwk",
                    privJwk,
                    { name: "ECDSA", namedCurve: curve },
                    false,
                    ["sign"]
                );
                const sig2 = await crypto.subtle.sign({ name: "ECDSA", hash }, privFromJwk, msg);
                console.log(
                    curve +
                        ":privJwk=" +
                        (await crypto.subtle.verify({ name: "ECDSA", hash }, pair.publicKey, sig2, msg))
                );
            }
        })();
        "#,
    )
    .expect("ECDSA tests should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "P-256:ok=true:bad=false:sigLen=64",
            "P-256:reimport=true:true:EC:P-256:ES256",
            "P-256:wrongKey=false",
            "P-256:privJwk=true",
            "P-384:ok=true:bad=false:sigLen=96",
            "P-384:reimport=true:true:EC:P-384:ES384",
            "P-384:wrongKey=false",
            "P-384:privJwk=true",
        ]
    );
}

#[test]
fn ed25519_generate_sign_verify_raw_pkcs8_and_jwk_roundtrip() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const msg = new TextEncoder().encode("hello ed25519");
            const pair = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
            const sig = await crypto.subtle.sign("Ed25519", pair.privateKey, msg);
            console.log("sigLen:" + sig.byteLength);
            console.log("ok:" + await crypto.subtle.verify("Ed25519", pair.publicKey, sig, msg));

            const tamperedSig = new Uint8Array(sig.slice(0));
            tamperedSig[0] ^= 0xff;
            console.log("tampered:" + await crypto.subtle.verify("Ed25519", pair.publicKey, tamperedSig, msg));

            // Raw public key roundtrip
            const rawPub = await crypto.subtle.exportKey("raw", pair.publicKey);
            console.log("rawPubLen:" + rawPub.byteLength);
            const pub2 = await crypto.subtle.importKey("raw", rawPub, "Ed25519", true, ["verify"]);
            console.log("rawOk:" + await crypto.subtle.verify("Ed25519", pub2, sig, msg));

            // PKCS8 private key roundtrip
            const pkcs8 = await crypto.subtle.exportKey("pkcs8", pair.privateKey);
            const priv2 = await crypto.subtle.importKey("pkcs8", pkcs8, "Ed25519", true, ["sign"]);
            const sig2 = await crypto.subtle.sign("Ed25519", priv2, msg);
            console.log("pkcs8Ok:" + await crypto.subtle.verify("Ed25519", pair.publicKey, sig2, msg));

            // JWK roundtrip
            const pubJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
            const privJwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
            console.log("jwk:" + pubJwk.kty + ":" + pubJwk.crv + ":" + (typeof privJwk.d === "string"));
            const pub3 = await crypto.subtle.importKey("jwk", pubJwk, "Ed25519", true, ["verify"]);
            const priv3 = await crypto.subtle.importKey("jwk", privJwk, "Ed25519", true, ["sign"]);
            const sig3 = await crypto.subtle.sign("Ed25519", priv3, msg);
            console.log("jwkOk:" + await crypto.subtle.verify("Ed25519", pub3, sig3, msg));
        })();
        "#,
    )
    .expect("Ed25519 tests should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "sigLen:64",
            "ok:true",
            "tampered:false",
            "rawPubLen:32",
            "rawOk:true",
            "pkcs8Ok:true",
            "jwk:OKP:Ed25519:true",
            "jwkOk:true",
        ]
    );
}

#[test]
fn asymmetric_usage_checks_reject_misuse() {
    let (mut rt, out) = new_runtime();
    rt.eval_script(
        r#"
        (async () => {
            const pair = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
            const msg = new TextEncoder().encode("x");
            try {
                await crypto.subtle.sign("Ed25519", pair.publicKey, msg);
                console.log("unexpected-sign");
            } catch (err) {
                console.log("signWithPub:" + err.name);
            }
            try {
                await crypto.subtle.verify("Ed25519", pair.privateKey, new Uint8Array(64), msg);
                console.log("unexpected-verify");
            } catch (err) {
                console.log("verifyWithPriv:" + err.name);
            }
        })();
        "#,
    )
    .expect("Usage check test should succeed");

    assert_eq!(
        out.stdout(),
        vec![
            "signWithPub:InvalidAccessError",
            "verifyWithPriv:InvalidAccessError",
        ]
    );
}
