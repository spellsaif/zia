//! Asymmetric Web Crypto helpers backed by the already-linked `ring` crate.
//!
//! Supports `ECDSA` (`P-256`/`ES256`, `P-384`/`ES384`) and `Ed25519` key generation,
//! PKCS#8 / raw / JWK component extraction & validation, signing, and verification.

use ring::rand::SystemRandom;
use ring::signature::{
    self, EcdsaKeyPair, EcdsaSigningAlgorithm, EcdsaVerificationAlgorithm, Ed25519KeyPair, KeyPair,
    UnparsedPublicKey,
};

/// Generated or imported asymmetric key material.
#[derive(Debug, Clone)]
pub struct AsymKeyMaterial {
    /// Raw public key bytes (uncompressed SEC1 point for ECDSA; 32 bytes for Ed25519).
    pub public_raw: Vec<u8>,
    /// PKCS#8 DER bytes if available (empty for JWK-imported ECDSA keys).
    pub pkcs8: Vec<u8>,
    /// Raw private scalar/seed bytes (`d` for JWK export).
    pub private_d: Vec<u8>,
}

fn ecdsa_sign_alg(curve: &str) -> Result<&'static EcdsaSigningAlgorithm, String> {
    match curve {
        "P-256" => Ok(&signature::ECDSA_P256_SHA256_FIXED_SIGNING),
        "P-384" => Ok(&signature::ECDSA_P384_SHA384_FIXED_SIGNING),
        other => Err(format!("Unsupported ECDSA curve: {other}")),
    }
}

fn ecdsa_verify_alg(curve: &str) -> Result<&'static EcdsaVerificationAlgorithm, String> {
    match curve {
        "P-256" => Ok(&signature::ECDSA_P256_SHA256_FIXED),
        "P-384" => Ok(&signature::ECDSA_P384_SHA384_FIXED),
        other => Err(format!("Unsupported ECDSA curve: {other}")),
    }
}

fn validate_ecdsa_hash(curve: &str, hash: &str) -> Result<(), String> {
    let expected = match curve {
        "P-256" => "SHA-256",
        "P-384" => "SHA-384",
        other => return Err(format!("Unsupported ECDSA curve: {other}")),
    };
    if hash != expected {
        return Err(format!(
            "Unsupported ECDSA hash {hash} for curve {curve} (expected {expected})"
        ));
    }
    Ok(())
}

/// Minimal DER TLV reader returning `(tag, value_slice, rest)` without panicking.
fn read_der_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), String> {
    let (&tag, rest) = input
        .split_first()
        .ok_or_else(|| "Truncated DER input".to_string())?;
    let (&len_byte, rest) = rest
        .split_first()
        .ok_or_else(|| "Truncated DER length".to_string())?;
    let (len, rest) = if len_byte & 0x80 == 0 {
        (len_byte as usize, rest)
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 || rest.len() < count {
            return Err("Invalid DER length encoding".to_string());
        }
        let mut val = 0usize;
        for &b in &rest[..count] {
            val = (val << 8) | (b as usize);
        }
        (val, &rest[count..])
    };
    if rest.len() < len {
        return Err("DER value exceeds input length".to_string());
    }
    Ok((tag, &rest[..len], &rest[len..]))
}

/// Extracts the inner private key octet string from a PKCS#8 `PrivateKeyInfo`
/// for either ECDSA (`ECPrivateKey`) or Ed25519 (`CurvePrivateKey`).
fn extract_pkcs8_private_d(pkcs8: &[u8], is_ed25519: bool) -> Result<Vec<u8>, String> {
    let (seq_tag, pki, _) = read_der_tlv(pkcs8)?;
    if seq_tag != 0x30 {
        return Err("PKCS#8 outer SEQUENCE missing".to_string());
    }
    // version INTEGER
    let (ver_tag, _, rest) = read_der_tlv(pki)?;
    if ver_tag != 0x02 {
        return Err("PKCS#8 version INTEGER missing".to_string());
    }
    // AlgorithmIdentifier SEQUENCE
    let (alg_tag, _, rest) = read_der_tlv(rest)?;
    if alg_tag != 0x30 {
        return Err("PKCS#8 AlgorithmIdentifier missing".to_string());
    }
    // privateKey OCTET STRING
    let (pk_tag, inner, _) = read_der_tlv(rest)?;
    if pk_tag != 0x04 {
        return Err("PKCS#8 privateKey OCTET STRING missing".to_string());
    }
    if is_ed25519 {
        let (seed_tag, seed, _) = read_der_tlv(inner)?;
        if seed_tag != 0x04 || seed.len() != 32 {
            return Err("Invalid Ed25519 PKCS#8 seed".to_string());
        }
        Ok(seed.to_vec())
    } else {
        // ECPrivateKey ::= SEQUENCE { version INTEGER, privateKey OCTET STRING, ... }
        let (ec_tag, ec_seq, _) = read_der_tlv(inner)?;
        if ec_tag != 0x30 {
            return Err("Invalid ECPrivateKey SEQUENCE".to_string());
        }
        let (ec_ver_tag, _, rest) = read_der_tlv(ec_seq)?;
        if ec_ver_tag != 0x02 {
            return Err("Invalid ECPrivateKey version".to_string());
        }
        let (d_tag, d_bytes, _) = read_der_tlv(rest)?;
        if d_tag != 0x04 {
            return Err("Invalid ECPrivateKey scalar".to_string());
        }
        Ok(d_bytes.to_vec())
    }
}

/// Generates a new asymmetric key pair for `ECDSA` (`P-256`/`P-384`) or `ED25519`.
pub fn generate_asym_key(alg: &str, curve: &str) -> Result<AsymKeyMaterial, String> {
    let rng = SystemRandom::new();
    match alg {
        "ECDSA" => {
            let sign_alg = ecdsa_sign_alg(curve)?;
            let doc = EcdsaKeyPair::generate_pkcs8(sign_alg, &rng)
                .map_err(|_| "Failed to generate ECDSA key pair".to_string())?;
            let pkcs8 = doc.as_ref().to_vec();
            let kp = EcdsaKeyPair::from_pkcs8(sign_alg, &pkcs8, &rng)
                .map_err(|_| "Failed to parse generated ECDSA key pair".to_string())?;
            let public_raw = kp.public_key().as_ref().to_vec();
            let private_d = extract_pkcs8_private_d(&pkcs8, false)?;
            Ok(AsymKeyMaterial {
                public_raw,
                pkcs8,
                private_d,
            })
        }
        "ED25519" => {
            let doc = Ed25519KeyPair::generate_pkcs8(&rng)
                .map_err(|_| "Failed to generate Ed25519 key pair".to_string())?;
            let pkcs8 = doc.as_ref().to_vec();
            let kp = Ed25519KeyPair::from_pkcs8(&pkcs8)
                .map_err(|_| "Failed to parse generated Ed25519 key pair".to_string())?;
            let public_raw = kp.public_key().as_ref().to_vec();
            let private_d = extract_pkcs8_private_d(&pkcs8, true)?;
            Ok(AsymKeyMaterial {
                public_raw,
                pkcs8,
                private_d,
            })
        }
        other => Err(format!("Unsupported asymmetric algorithm: {other}")),
    }
}

/// Imports and validates asymmetric key material from `raw`, `pkcs8`, or JWK components.
pub fn import_asym_key(
    alg: &str,
    curve: &str,
    format: &str,
    data: &[u8],
    extra_pub: &[u8],
) -> Result<AsymKeyMaterial, String> {
    let rng = SystemRandom::new();
    match (alg, format) {
        ("ECDSA", "raw") => {
            let expected = match curve {
                "P-256" => 65,
                "P-384" => 97,
                other => return Err(format!("Unsupported ECDSA curve: {other}")),
            };
            if data.len() != expected || data.first() != Some(&0x04) {
                return Err(format!("Invalid uncompressed {curve} public key"));
            }
            Ok(AsymKeyMaterial {
                public_raw: data.to_vec(),
                pkcs8: Vec::new(),
                private_d: Vec::new(),
            })
        }
        ("ECDSA", "pkcs8") => {
            let sign_alg = ecdsa_sign_alg(curve)?;
            let kp = EcdsaKeyPair::from_pkcs8(sign_alg, data, &rng)
                .map_err(|_| "Invalid ECDSA PKCS#8 private key".to_string())?;
            let private_d = extract_pkcs8_private_d(data, false)?;
            Ok(AsymKeyMaterial {
                public_raw: kp.public_key().as_ref().to_vec(),
                pkcs8: data.to_vec(),
                private_d,
            })
        }
        ("ECDSA", "jwk-priv") => {
            let sign_alg = ecdsa_sign_alg(curve)?;
            let kp = EcdsaKeyPair::from_private_key_and_public_key(sign_alg, data, extra_pub, &rng)
                .map_err(|_| "Invalid ECDSA JWK private key".to_string())?;
            Ok(AsymKeyMaterial {
                public_raw: kp.public_key().as_ref().to_vec(),
                pkcs8: Vec::new(),
                private_d: data.to_vec(),
            })
        }
        ("ED25519", "raw") => {
            if data.len() != 32 {
                return Err("Ed25519 raw public key must be 32 bytes".to_string());
            }
            Ok(AsymKeyMaterial {
                public_raw: data.to_vec(),
                pkcs8: Vec::new(),
                private_d: Vec::new(),
            })
        }
        ("ED25519", "pkcs8") => {
            let kp = Ed25519KeyPair::from_pkcs8(data)
                .map_err(|_| "Invalid Ed25519 PKCS#8 private key".to_string())?;
            let private_d = extract_pkcs8_private_d(data, true)?;
            Ok(AsymKeyMaterial {
                public_raw: kp.public_key().as_ref().to_vec(),
                pkcs8: data.to_vec(),
                private_d,
            })
        }
        ("ED25519", "jwk-priv") => {
            if data.len() != 32 || extra_pub.len() != 32 {
                return Err("Ed25519 JWK private key requires 32-byte 'd' and 'x'".to_string());
            }
            let kp = Ed25519KeyPair::from_seed_and_public_key(data, extra_pub)
                .map_err(|_| "Invalid Ed25519 JWK key pair".to_string())?;
            Ok(AsymKeyMaterial {
                public_raw: kp.public_key().as_ref().to_vec(),
                pkcs8: Vec::new(),
                private_d: data.to_vec(),
            })
        }
        _ => Err(format!(
            "Unsupported key import format '{format}' for algorithm '{alg}'"
        )),
    }
}

/// Signs `data` with an asymmetric private key (`ECDSA` or `ED25519`).
pub fn asym_sign(
    alg: &str,
    curve: &str,
    hash: &str,
    pkcs8: &[u8],
    private_d: &[u8],
    public_raw: &[u8],
    data: &[u8],
) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    match alg {
        "ECDSA" => {
            validate_ecdsa_hash(curve, hash)?;
            let sign_alg = ecdsa_sign_alg(curve)?;
            let kp = if !pkcs8.is_empty() {
                EcdsaKeyPair::from_pkcs8(sign_alg, pkcs8, &rng)
            } else {
                EcdsaKeyPair::from_private_key_and_public_key(sign_alg, private_d, public_raw, &rng)
            }
            .map_err(|_| "Invalid ECDSA signing key".to_string())?;
            let sig = kp
                .sign(&rng, data)
                .map_err(|_| "ECDSA signing failed".to_string())?;
            Ok(sig.as_ref().to_vec())
        }
        "ED25519" => {
            let kp = if !pkcs8.is_empty() {
                Ed25519KeyPair::from_pkcs8(pkcs8)
            } else {
                Ed25519KeyPair::from_seed_and_public_key(private_d, public_raw)
            }
            .map_err(|_| "Invalid Ed25519 signing key".to_string())?;
            Ok(kp.sign(data).as_ref().to_vec())
        }
        other => Err(format!("Unsupported signing algorithm: {other}")),
    }
}

/// Verifies `signature` over `data` with an asymmetric public key (`ECDSA` or `ED25519`).
pub fn asym_verify(
    alg: &str,
    curve: &str,
    hash: &str,
    public_raw: &[u8],
    signature: &[u8],
    data: &[u8],
) -> Result<bool, String> {
    match alg {
        "ECDSA" => {
            validate_ecdsa_hash(curve, hash)?;
            let verify_alg = ecdsa_verify_alg(curve)?;
            let key = UnparsedPublicKey::new(verify_alg, public_raw);
            Ok(key.verify(data, signature).is_ok())
        }
        "ED25519" => {
            let key = UnparsedPublicKey::new(&signature::ED25519, public_raw);
            Ok(key.verify(data, signature).is_ok())
        }
        other => Err(format!("Unsupported verification algorithm: {other}")),
    }
}

fn aes_gcm_alg(key: &[u8]) -> Result<&'static ring::aead::Algorithm, String> {
    match key.len() {
        16 => Ok(&ring::aead::AES_128_GCM),
        32 => Ok(&ring::aead::AES_256_GCM),
        24 => Err("AES-192-GCM is not supported by ring".to_string()),
        other => Err(format!("Invalid AES-GCM key length: {other} bytes")),
    }
}

fn parse_aes_gcm_nonce(iv: &[u8]) -> Result<ring::aead::Nonce, String> {
    if iv.len() != ring::aead::NONCE_LEN {
        return Err(format!(
            "AES-GCM IV must be {} bytes (got {})",
            ring::aead::NONCE_LEN,
            iv.len()
        ));
    }
    ring::aead::Nonce::try_assume_unique_for_key(iv)
        .map_err(|_| "Invalid AES-GCM nonce".to_string())
}

/// Encrypts `plaintext` with `AES-128-GCM` or `AES-256-GCM`, returning `ciphertext || 16-byte tag`.
pub fn aes_gcm_encrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let alg = aes_gcm_alg(key)?;
    let unbound =
        ring::aead::UnboundKey::new(alg, key).map_err(|_| "Invalid AES-GCM key".to_string())?;
    let less_safe = ring::aead::LessSafeKey::new(unbound);
    let nonce = parse_aes_gcm_nonce(iv)?;
    let mut in_out = Vec::with_capacity(plaintext.len() + alg.tag_len());
    in_out.extend_from_slice(plaintext);
    less_safe
        .seal_in_place_append_tag(nonce, ring::aead::Aad::from(aad), &mut in_out)
        .map_err(|_| "AES-GCM encryption failed".to_string())?;
    Ok(in_out)
}

/// Decrypts `ciphertext_and_tag` with `AES-128-GCM` or `AES-256-GCM`, returning the plaintext.
pub fn aes_gcm_decrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    ciphertext_and_tag: &[u8],
) -> Result<Vec<u8>, String> {
    let alg = aes_gcm_alg(key)?;
    if ciphertext_and_tag.len() < alg.tag_len() {
        return Err("AES-GCM ciphertext is shorter than authentication tag".to_string());
    }
    let unbound =
        ring::aead::UnboundKey::new(alg, key).map_err(|_| "Invalid AES-GCM key".to_string())?;
    let less_safe = ring::aead::LessSafeKey::new(unbound);
    let nonce = parse_aes_gcm_nonce(iv)?;
    let mut in_out = ciphertext_and_tag.to_vec();
    let plain = less_safe
        .open_in_place(nonce, ring::aead::Aad::from(aad), &mut in_out)
        .map_err(|_| "AES-GCM decryption failed".to_string())?;
    let plain_len = plain.len();
    in_out.truncate(plain_len);
    Ok(in_out)
}

struct HkdfOutputLen(usize);

impl ring::hkdf::KeyType for HkdfOutputLen {
    fn len(&self) -> usize {
        self.0
    }
}

/// Derives `out_len` bytes using `HKDF` (`SHA-256`, `SHA-384`, or `SHA-512`).
pub fn hkdf_derive_bits(
    hash: &str,
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    out_len: usize,
) -> Result<Vec<u8>, String> {
    let alg = match hash {
        "SHA-256" => ring::hkdf::HKDF_SHA256,
        "SHA-384" => ring::hkdf::HKDF_SHA384,
        "SHA-512" => ring::hkdf::HKDF_SHA512,
        other => return Err(format!("Unsupported HKDF hash: {other}")),
    };
    if out_len == 0 {
        return Ok(Vec::new());
    }
    let max_len = alg.hmac_algorithm().digest_algorithm().output_len() * 255;
    if out_len > max_len {
        return Err(format!(
            "HKDF derived length {out_len} exceeds maximum {max_len} bytes for {hash}"
        ));
    }
    let prk = ring::hkdf::Salt::new(alg, salt).extract(ikm);
    let info_slices = [info];
    let okm = prk
        .expand(&info_slices, HkdfOutputLen(out_len))
        .map_err(|_| "HKDF expand failed".to_string())?;
    let mut out = vec![0u8; out_len];
    okm.fill(&mut out)
        .map_err(|_| "HKDF output generation failed".to_string())?;
    Ok(out)
}

/// Maximum PBKDF2 output bytes accepted per call (1 MiB).
const MAX_PBKDF2_BYTES: usize = 1024 * 1024;
/// Maximum PBKDF2 iterations accepted per call to prevent accidental DoS loops.
const MAX_PBKDF2_ITERATIONS: u32 = 10_000_000;

/// Derives `out_len` bytes using `PBKDF2` (`SHA-256`, `SHA-384`, or `SHA-512`).
pub fn pbkdf2_derive_bits(
    hash: &str,
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    out_len: usize,
) -> Result<Vec<u8>, String> {
    let alg = match hash {
        "SHA-256" => ring::pbkdf2::PBKDF2_HMAC_SHA256,
        "SHA-384" => ring::pbkdf2::PBKDF2_HMAC_SHA384,
        "SHA-512" => ring::pbkdf2::PBKDF2_HMAC_SHA512,
        other => return Err(format!("Unsupported PBKDF2 hash: {other}")),
    };
    if iterations == 0 {
        return Err("PBKDF2 iterations must be at least 1".to_string());
    }
    if iterations > MAX_PBKDF2_ITERATIONS {
        return Err(format!(
            "PBKDF2 iterations {iterations} exceeds maximum {MAX_PBKDF2_ITERATIONS}"
        ));
    }
    if out_len == 0 {
        return Ok(Vec::new());
    }
    if out_len > MAX_PBKDF2_BYTES {
        return Err(format!(
            "PBKDF2 derived length {out_len} exceeds maximum {MAX_PBKDF2_BYTES} bytes"
        ));
    }
    let iters = std::num::NonZeroU32::new(iterations)
        .ok_or_else(|| "PBKDF2 iterations must be at least 1".to_string())?;
    let mut out = vec![0u8; out_len];
    ring::pbkdf2::derive(alg, iters, salt, password, &mut out);
    Ok(out)
}
