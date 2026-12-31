(() => {
  const nativePerfNow = globalThis.__ziaPerfNow;
  const nativeDigest = globalThis.__ziaSubtleDigest;
  const nativeHmacSign = globalThis.__ziaHmacSign;
  const nativeHmacVerify = globalThis.__ziaHmacVerify;
  const nativeAsymGenerateKey = globalThis.__ziaAsymGenerateKey;
  const nativeAsymImportKey = globalThis.__ziaAsymImportKey;
  const nativeAsymSign = globalThis.__ziaAsymSign;
  const nativeAsymVerify = globalThis.__ziaAsymVerify;
  const nativeAesGcmEncrypt = globalThis.__ziaAesGcmEncrypt;
  const nativeAesGcmDecrypt = globalThis.__ziaAesGcmDecrypt;
  const nativeHkdfDeriveBits = globalThis.__ziaHkdfDeriveBits;
  const nativePbkdf2DeriveBits = globalThis.__ziaPbkdf2DeriveBits;
  delete globalThis.__ziaPerfNow;
  delete globalThis.__ziaSubtleDigest;
  delete globalThis.__ziaHmacSign;
  delete globalThis.__ziaHmacVerify;
  delete globalThis.__ziaAsymGenerateKey;
  delete globalThis.__ziaAsymImportKey;
  delete globalThis.__ziaAsymSign;
  delete globalThis.__ziaAsymVerify;
  delete globalThis.__ziaAesGcmEncrypt;
  delete globalThis.__ziaAesGcmDecrypt;
  delete globalThis.__ziaHkdfDeriveBits;
  delete globalThis.__ziaPbkdf2DeriveBits;

  const B64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const B64_MAP = new Int16Array(128);
  B64_MAP.fill(-1);
  for (let i = 0; i < B64_CHARS.length; i++) {
    B64_MAP[B64_CHARS.charCodeAt(i)] = i;
  }

  function makeDomError(name, message) {
    if (typeof globalThis.DOMException === "function") {
      return new globalThis.DOMException(message, name);
    }
    const err = new Error(message);
    err.name = name;
    return err;
  }

  function btoa(input) {
    const str = String(input);
    const len = str.length;
    let out = "";
    for (let i = 0; i < len; i += 3) {
      const c1 = str.charCodeAt(i);
      if (c1 > 0xff) {
        throw makeDomError("InvalidCharacterError", "btoa: string contains characters outside Latin-1");
      }
      const has2 = i + 1 < len;
      const has3 = i + 2 < len;
      const c2 = has2 ? str.charCodeAt(i + 1) : 0;
      const c3 = has3 ? str.charCodeAt(i + 2) : 0;
      if (c2 > 0xff || c3 > 0xff) {
        throw makeDomError("InvalidCharacterError", "btoa: string contains characters outside Latin-1");
      }
      const triple = (c1 << 16) | (c2 << 8) | c3;
      out += B64_CHARS[(triple >> 18) & 0x3f];
      out += B64_CHARS[(triple >> 12) & 0x3f];
      out += has2 ? B64_CHARS[(triple >> 6) & 0x3f] : "=";
      out += has3 ? B64_CHARS[triple & 0x3f] : "=";
    }
    return out;
  }

  function atob(input) {
    let str = String(input).replace(/[\t\n\f\r ]+/g, "");
    if (str.length === 0) return "";
    if (str.length % 4 === 1) {
      throw makeDomError("InvalidCharacterError", "atob: invalid base64 string length");
    }
    if (str.length % 4 === 2) str += "==";
    else if (str.length % 4 === 3) str += "=";

    const len = str.length;
    let out = "";
    for (let i = 0; i < len; i += 4) {
      const ch0 = str.charCodeAt(i);
      const ch1 = str.charCodeAt(i + 1);
      const ch2 = str.charCodeAt(i + 2);
      const ch3 = str.charCodeAt(i + 3);
      if (ch0 >= 128 || ch1 >= 128 || ch2 >= 128 || ch3 >= 128) {
        throw makeDomError("InvalidCharacterError", "atob: invalid base64 character");
      }
      const v0 = B64_MAP[ch0];
      const v1 = B64_MAP[ch1];
      const pad2 = ch2 === 61; // '='
      const pad3 = ch3 === 61;
      const v2 = pad2 ? 0 : B64_MAP[ch2];
      const v3 = pad3 ? 0 : B64_MAP[ch3];
      if (v0 < 0 || v1 < 0 || (!pad2 && v2 < 0) || (!pad3 && v3 < 0) || (pad2 && !pad3)) {
        throw makeDomError("InvalidCharacterError", "atob: invalid base64 character");
      }
      if ((pad2 || pad3) && i + 4 !== len) {
        throw makeDomError("InvalidCharacterError", "atob: invalid padding position");
      }
      const triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
      out += String.fromCharCode((triple >> 16) & 0xff);
      if (!pad2) out += String.fromCharCode((triple >> 8) & 0xff);
      if (!pad3) out += String.fromCharCode(triple & 0xff);
    }
    return out;
  }

  function bytesToB64Url(bytes) {
    let bin = "";
    for (let i = 0; i < bytes.byteLength; i++) {
      bin += String.fromCharCode(bytes[i]);
    }
    return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function b64UrlToBytes(str) {
    const std = String(str).replace(/-/g, "+").replace(/_/g, "/");
    const bin = atob(std);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) {
      out[i] = bin.charCodeAt(i);
    }
    return out;
  }

  function toBytes(data) {
    if (data instanceof Uint8Array) {
      return data;
    }
    if (data instanceof ArrayBuffer) {
      return new Uint8Array(data);
    }
    if (ArrayBuffer.isView(data)) {
      return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    }
    throw new TypeError("Expected BufferSource (ArrayBuffer or TypedArray)");
  }

  function algoName(alg) {
    if (typeof alg === "string") return alg.toUpperCase();
    if (alg && typeof alg === "object" && typeof alg.name === "string") {
      return alg.name.toUpperCase();
    }
    return "";
  }

  function hmacHashToJwkAlg(hash) {
    if (hash === "SHA-256") return "HS256";
    if (hash === "SHA-384") return "HS384";
    if (hash === "SHA-512") return "HS512";
    return "";
  }

  function hmacHashDefaultBytes(hash) {
    if (hash === "SHA-256") return 32;
    if (hash === "SHA-384") return 48;
    if (hash === "SHA-512") return 64;
    return 32;
  }

  function ecdsaCurveSize(curve) {
    if (curve === "P-256") return 32;
    if (curve === "P-384") return 48;
    return 0;
  }

  function ecdsaCurveToJwkAlg(curve) {
    if (curve === "P-256") return "ES256";
    if (curve === "P-384") return "ES384";
    return "";
  }

  const EMPTY_BYTES = new Uint8Array(0);
  const KEY_DATA = Symbol("zia.cryptoKeyData");
  const INTERNAL_KEY = Symbol("zia.cryptoKeyInternal");

  class CryptoKey {
    constructor(token, type, extractable, algorithm, usages, data) {
      if (token !== INTERNAL_KEY) {
        throw new TypeError("Illegal constructor");
      }
      this.type = type;
      this.extractable = Boolean(extractable);
      this.algorithm = algorithm;
      this.usages = usages;
      this[KEY_DATA] = data;
    }
  }

  const subtle = {
    async digest(algorithm, data) {
      const name = algoName(algorithm);
      const bytes = toBytes(data);
      try {
        const out = nativeDigest(name, bytes);
        return out.buffer;
      } catch (err) {
        throw makeDomError("NotSupportedError", err && err.message ? err.message : String(err));
      }
    },

    async generateKey(algorithm, extractable, keyUsages) {
      const name = algoName(algorithm);
      const usages = Array.isArray(keyUsages) ? keyUsages.slice() : [];
      if (name === "HMAC") {
        const hash = algoName(algorithm.hash);
        if (hash !== "SHA-256" && hash !== "SHA-384" && hash !== "SHA-512") {
          throw makeDomError("NotSupportedError", `Unsupported HMAC hash: ${hash}`);
        }
        const byteLen =
          algorithm.length !== undefined
            ? Math.ceil(Number(algorithm.length) / 8)
            : hmacHashDefaultBytes(hash);
        if (!Number.isInteger(byteLen) || byteLen <= 0 || byteLen > 1024) {
          throw makeDomError("OperationError", `Invalid HMAC key length: ${algorithm.length}`);
        }
        const raw = new Uint8Array(byteLen);
        globalThis.crypto.getRandomValues(raw);
        return new CryptoKey(
          INTERNAL_KEY,
          "secret",
          extractable,
          { name: "HMAC", hash: { name: hash }, length: byteLen * 8 },
          usages,
          { raw }
        );
      }

      if (name === "ECDSA") {
        const curve = String(algorithm.namedCurve || "");
        if (curve !== "P-256" && curve !== "P-384") {
          throw makeDomError("NotSupportedError", `Unsupported ECDSA curve: ${curve}`);
        }
        const [pubRaw, pkcs8, privD] = nativeAsymGenerateKey("ECDSA", curve);
        const algObj = { name: "ECDSA", namedCurve: curve };
        const privUsages = usages.filter((u) => u === "sign");
        const pubUsages = usages.filter((u) => u === "verify");
        return {
          publicKey: new CryptoKey(INTERNAL_KEY, "public", true, algObj, pubUsages, {
            pubRaw,
            pkcs8: EMPTY_BYTES,
            privD: EMPTY_BYTES,
          }),
          privateKey: new CryptoKey(INTERNAL_KEY, "private", extractable, algObj, privUsages, {
            pubRaw,
            pkcs8,
            privD,
          }),
        };
      }

      if (name === "ED25519") {
        const [pubRaw, pkcs8, privD] = nativeAsymGenerateKey("ED25519", "");
        const algObj = { name: "Ed25519" };
        const privUsages = usages.filter((u) => u === "sign");
        const pubUsages = usages.filter((u) => u === "verify");
        return {
          publicKey: new CryptoKey(INTERNAL_KEY, "public", true, algObj, pubUsages, {
            pubRaw,
            pkcs8: EMPTY_BYTES,
            privD: EMPTY_BYTES,
          }),
          privateKey: new CryptoKey(INTERNAL_KEY, "private", extractable, algObj, privUsages, {
            pubRaw,
            pkcs8,
            privD,
          }),
        };
      }

      if (name === "AES-GCM") {
        const len = Number(algorithm.length);
        if (len === 192) {
          throw makeDomError("NotSupportedError", "AES-192-GCM is not supported");
        }
        if (len !== 128 && len !== 256) {
          throw makeDomError("OperationError", `Invalid AES-GCM key length: ${algorithm.length}`);
        }
        const raw = new Uint8Array(len / 8);
        globalThis.crypto.getRandomValues(raw);
        return new CryptoKey(
          INTERNAL_KEY,
          "secret",
          extractable,
          { name: "AES-GCM", length: len },
          usages,
          { raw }
        );
      }

      throw makeDomError("NotSupportedError", `Unsupported generateKey algorithm: ${name}`);
    },

    async exportKey(format, key) {
      if (!(key instanceof CryptoKey) || !key[KEY_DATA]) {
        throw new TypeError("exportKey requires a valid CryptoKey");
      }
      if (!key.extractable) {
        throw makeDomError("InvalidAccessError", "Key is not extractable");
      }
      const data = key[KEY_DATA];
      const name = algoName(key.algorithm);

      if (name === "HMAC") {
        if (format === "raw") {
          return new Uint8Array(data.raw).buffer;
        }
        if (format === "jwk") {
          return {
            kty: "oct",
            k: bytesToB64Url(data.raw),
            alg: hmacHashToJwkAlg(key.algorithm.hash.name),
            ext: key.extractable,
            key_ops: key.usages.slice(),
          };
        }
        throw makeDomError("NotSupportedError", `Unsupported HMAC export format: ${format}`);
      }

      if (name === "ECDSA") {
        const curve = key.algorithm.namedCurve;
        const coordLen = ecdsaCurveSize(curve);
        if (format === "raw") {
          if (key.type !== "public") {
            throw makeDomError("InvalidAccessError", "Cannot export private ECDSA key as raw");
          }
          return new Uint8Array(data.pubRaw).buffer;
        }
        if (format === "pkcs8") {
          if (key.type !== "private" || !data.pkcs8 || data.pkcs8.byteLength === 0) {
            throw makeDomError("InvalidAccessError", "PKCS#8 export requires a PKCS#8 private key");
          }
          return new Uint8Array(data.pkcs8).buffer;
        }
        if (format === "jwk") {
          const x = bytesToB64Url(data.pubRaw.subarray(1, 1 + coordLen));
          const y = bytesToB64Url(data.pubRaw.subarray(1 + coordLen, 1 + coordLen * 2));
          const jwk = {
            kty: "EC",
            crv: curve,
            x,
            y,
            alg: ecdsaCurveToJwkAlg(curve),
            ext: key.extractable,
            key_ops: key.usages.slice(),
          };
          if (key.type === "private") {
            jwk.d = bytesToB64Url(data.privD);
          }
          return jwk;
        }
        throw makeDomError("NotSupportedError", `Unsupported ECDSA export format: ${format}`);
      }

      if (name === "ED25519") {
        if (format === "raw") {
          if (key.type !== "public") {
            throw makeDomError("InvalidAccessError", "Cannot export private Ed25519 key as raw");
          }
          return new Uint8Array(data.pubRaw).buffer;
        }
        if (format === "pkcs8") {
          if (key.type !== "private" || !data.pkcs8 || data.pkcs8.byteLength === 0) {
            throw makeDomError("InvalidAccessError", "PKCS#8 export requires a private Ed25519 key");
          }
          return new Uint8Array(data.pkcs8).buffer;
        }
        if (format === "jwk") {
          const jwk = {
            kty: "OKP",
            crv: "Ed25519",
            x: bytesToB64Url(data.pubRaw),
            ext: key.extractable,
            key_ops: key.usages.slice(),
          };
          if (key.type === "private") {
            jwk.d = bytesToB64Url(data.privD);
          }
          return jwk;
        }
        throw makeDomError("NotSupportedError", `Unsupported Ed25519 export format: ${format}`);
      }

      if (name === "AES-GCM") {
        if (format === "raw") {
          return new Uint8Array(data.raw).buffer;
        }
        if (format === "jwk") {
          return {
            kty: "oct",
            k: bytesToB64Url(data.raw),
            alg: key.algorithm.length === 128 ? "A128GCM" : "A256GCM",
            ext: key.extractable,
            key_ops: key.usages.slice(),
          };
        }
        throw makeDomError("NotSupportedError", `Unsupported AES-GCM export format: ${format}`);
      }

      throw makeDomError("NotSupportedError", `Unsupported exportKey algorithm: ${name}`);
    },

    async importKey(format, keyData, algorithm, extractable, keyUsages) {
      const name = algoName(algorithm);
      const usages = Array.isArray(keyUsages) ? keyUsages.slice() : [];

      if (name === "HMAC") {
        const hash = algoName(algorithm.hash);
        if (hash !== "SHA-256" && hash !== "SHA-384" && hash !== "SHA-512") {
          throw makeDomError("NotSupportedError", `Unsupported HMAC hash: ${hash}`);
        }
        let raw;
        if (format === "raw") {
          raw = new Uint8Array(toBytes(keyData));
        } else if (format === "jwk") {
          if (!keyData || keyData.kty !== "oct" || typeof keyData.k !== "string") {
            throw makeDomError("DataError", "Invalid HMAC JWK");
          }
          raw = b64UrlToBytes(keyData.k);
        } else {
          throw makeDomError("NotSupportedError", `Unsupported key format: ${format}`);
        }
        return new CryptoKey(
          INTERNAL_KEY,
          "secret",
          extractable,
          { name: "HMAC", hash: { name: hash }, length: raw.byteLength * 8 },
          usages,
          { raw }
        );
      }

      if (name === "ECDSA") {
        const curve = String(algorithm.namedCurve || "");
        const coordLen = ecdsaCurveSize(curve);
        if (coordLen === 0) {
          throw makeDomError("NotSupportedError", `Unsupported ECDSA curve: ${curve}`);
        }
        const algObj = { name: "ECDSA", namedCurve: curve };
        try {
          if (format === "raw") {
            const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ECDSA", curve, "raw", toBytes(keyData), EMPTY_BYTES);
            return new CryptoKey(INTERNAL_KEY, "public", extractable, algObj, usages, { pubRaw, pkcs8, privD });
          }
          if (format === "pkcs8") {
            const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ECDSA", curve, "pkcs8", toBytes(keyData), EMPTY_BYTES);
            return new CryptoKey(INTERNAL_KEY, "private", extractable, algObj, usages, { pubRaw, pkcs8, privD });
          }
          if (format === "jwk") {
            if (!keyData || keyData.kty !== "EC" || keyData.crv !== curve || !keyData.x || !keyData.y) {
              throw makeDomError("DataError", "Invalid ECDSA JWK");
            }
            const x = b64UrlToBytes(keyData.x);
            const y = b64UrlToBytes(keyData.y);
            if (x.byteLength !== coordLen || y.byteLength !== coordLen) {
              throw makeDomError("DataError", `Invalid ${curve} coordinate length in JWK`);
            }
            const sec1 = new Uint8Array(1 + coordLen * 2);
            sec1[0] = 0x04;
            sec1.set(x, 1);
            sec1.set(y, 1 + coordLen);
            if (typeof keyData.d === "string") {
              const d = b64UrlToBytes(keyData.d);
              const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ECDSA", curve, "jwk-priv", d, sec1);
              return new CryptoKey(INTERNAL_KEY, "private", extractable, algObj, usages, { pubRaw, pkcs8, privD });
            }
            const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ECDSA", curve, "raw", sec1, EMPTY_BYTES);
            return new CryptoKey(INTERNAL_KEY, "public", extractable, algObj, usages, { pubRaw, pkcs8, privD });
          }
        } catch (err) {
          if (err && err.name === "DataError") throw err;
          throw makeDomError("DataError", err && err.message ? err.message : String(err));
        }
        throw makeDomError("NotSupportedError", `Unsupported ECDSA key format: ${format}`);
      }

      if (name === "ED25519") {
        const algObj = { name: "Ed25519" };
        try {
          if (format === "raw") {
            const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ED25519", "", "raw", toBytes(keyData), EMPTY_BYTES);
            return new CryptoKey(INTERNAL_KEY, "public", extractable, algObj, usages, { pubRaw, pkcs8, privD });
          }
          if (format === "pkcs8") {
            const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ED25519", "", "pkcs8", toBytes(keyData), EMPTY_BYTES);
            return new CryptoKey(INTERNAL_KEY, "private", extractable, algObj, usages, { pubRaw, pkcs8, privD });
          }
          if (format === "jwk") {
            if (!keyData || keyData.kty !== "OKP" || keyData.crv !== "Ed25519" || !keyData.x) {
              throw makeDomError("DataError", "Invalid Ed25519 JWK");
            }
            const x = b64UrlToBytes(keyData.x);
            if (typeof keyData.d === "string") {
              const d = b64UrlToBytes(keyData.d);
              const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ED25519", "", "jwk-priv", d, x);
              return new CryptoKey(INTERNAL_KEY, "private", extractable, algObj, usages, { pubRaw, pkcs8, privD });
            }
            const [pubRaw, pkcs8, privD] = nativeAsymImportKey("ED25519", "", "raw", x, EMPTY_BYTES);
            return new CryptoKey(INTERNAL_KEY, "public", extractable, algObj, usages, { pubRaw, pkcs8, privD });
          }
        } catch (err) {
          if (err && err.name === "DataError") throw err;
          throw makeDomError("DataError", err && err.message ? err.message : String(err));
        }
        throw makeDomError("NotSupportedError", `Unsupported Ed25519 key format: ${format}`);
      }

      if (name === "AES-GCM") {
        let raw;
        if (format === "raw") {
          raw = new Uint8Array(toBytes(keyData));
        } else if (format === "jwk") {
          if (!keyData || keyData.kty !== "oct" || typeof keyData.k !== "string") {
            throw makeDomError("DataError", "Invalid AES-GCM JWK");
          }
          raw = b64UrlToBytes(keyData.k);
          if (keyData.alg !== undefined) {
            const expectedAlg = raw.byteLength === 16 ? "A128GCM" : raw.byteLength === 32 ? "A256GCM" : "";
            if (!expectedAlg || keyData.alg !== expectedAlg) {
              throw makeDomError("DataError", `AES-GCM JWK alg '${keyData.alg}' does not match key length`);
            }
          }
        } else {
          throw makeDomError("NotSupportedError", `Unsupported AES-GCM key format: ${format}`);
        }
        if (raw.byteLength === 24) {
          throw makeDomError("NotSupportedError", "AES-192-GCM is not supported");
        }
        if (raw.byteLength !== 16 && raw.byteLength !== 32) {
          throw makeDomError("DataError", `Invalid AES-GCM key length: ${raw.byteLength} bytes`);
        }
        return new CryptoKey(
          INTERNAL_KEY,
          "secret",
          extractable,
          { name: "AES-GCM", length: raw.byteLength * 8 },
          usages,
          { raw }
        );
      }

      if (name === "HKDF" || name === "PBKDF2") {
        if (format !== "raw") {
          throw makeDomError("NotSupportedError", `Unsupported ${name} key format: ${format}`);
        }
        if (extractable) {
          throw makeDomError("SyntaxError", `${name} keys cannot be extractable`);
        }
        const raw = new Uint8Array(toBytes(keyData));
        return new CryptoKey(INTERNAL_KEY, "secret", false, { name }, usages, { raw });
      }

      throw makeDomError("NotSupportedError", `Unsupported key algorithm: ${name}`);
    },

    async sign(algorithm, key, data) {
      const name = algoName(algorithm);
      if (!(key instanceof CryptoKey) || !key[KEY_DATA]) {
        throw new TypeError("sign requires a valid CryptoKey");
      }
      if (!key.usages.includes("sign")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'sign' usage");
      }
      const bytes = toBytes(data);
      const kd = key[KEY_DATA];
      if (name === "HMAC") {
        const out = nativeHmacSign(key.algorithm.hash.name, kd.raw, bytes);
        return out.buffer;
      }
      if (name === "ECDSA") {
        if (key.type !== "private") {
          throw makeDomError("InvalidAccessError", "ECDSA sign requires a private key");
        }
        const hash = algoName(algorithm.hash);
        const out = nativeAsymSign(
          "ECDSA",
          key.algorithm.namedCurve,
          hash,
          kd.pkcs8,
          kd.privD,
          kd.pubRaw,
          bytes
        );
        return out.buffer;
      }
      if (name === "ED25519") {
        if (key.type !== "private") {
          throw makeDomError("InvalidAccessError", "Ed25519 sign requires a private key");
        }
        const out = nativeAsymSign("ED25519", "", "", kd.pkcs8, kd.privD, kd.pubRaw, bytes);
        return out.buffer;
      }
      throw makeDomError("NotSupportedError", `Unsupported sign algorithm: ${name}`);
    },

    async verify(algorithm, key, signature, data) {
      const name = algoName(algorithm);
      if (!(key instanceof CryptoKey) || !key[KEY_DATA]) {
        throw new TypeError("verify requires a valid CryptoKey");
      }
      if (!key.usages.includes("verify")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'verify' usage");
      }
      const kd = key[KEY_DATA];
      const sigBytes = toBytes(signature);
      const dataBytes = toBytes(data);
      if (name === "HMAC") {
        return nativeHmacVerify(key.algorithm.hash.name, kd.raw, sigBytes, dataBytes);
      }
      if (name === "ECDSA") {
        if (key.type !== "public") {
          throw makeDomError("InvalidAccessError", "ECDSA verify requires a public key");
        }
        const hash = algoName(algorithm.hash);
        return nativeAsymVerify(
          "ECDSA",
          key.algorithm.namedCurve,
          hash,
          kd.pubRaw,
          sigBytes,
          dataBytes
        );
      }
      if (name === "ED25519") {
        if (key.type !== "public") {
          throw makeDomError("InvalidAccessError", "Ed25519 verify requires a public key");
        }
        return nativeAsymVerify("ED25519", "", "", kd.pubRaw, sigBytes, dataBytes);
      }
      throw makeDomError("NotSupportedError", `Unsupported verify algorithm: ${name}`);
    },

    async encrypt(algorithm, key, data) {
      const name = algoName(algorithm);
      if (!(key instanceof CryptoKey) || !key[KEY_DATA]) {
        throw new TypeError("encrypt requires a valid CryptoKey");
      }
      if (!key.usages.includes("encrypt")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'encrypt' usage");
      }
      if (name !== "AES-GCM" || algoName(key.algorithm) !== "AES-GCM") {
        throw makeDomError("NotSupportedError", `Unsupported encrypt algorithm: ${name}`);
      }
      const tagLen = algorithm.tagLength === undefined ? 128 : Number(algorithm.tagLength);
      if (tagLen !== 128) {
        throw makeDomError("NotSupportedError", `Unsupported AES-GCM tagLength: ${tagLen}`);
      }
      const iv = toBytes(algorithm.iv);
      const aad = algorithm.additionalData !== undefined ? toBytes(algorithm.additionalData) : EMPTY_BYTES;
      const plaintext = toBytes(data);
      try {
        const out = nativeAesGcmEncrypt(key[KEY_DATA].raw, iv, aad, plaintext);
        return out.buffer;
      } catch (err) {
        throw makeDomError("OperationError", err && err.message ? err.message : String(err));
      }
    },

    async decrypt(algorithm, key, data) {
      const name = algoName(algorithm);
      if (!(key instanceof CryptoKey) || !key[KEY_DATA]) {
        throw new TypeError("decrypt requires a valid CryptoKey");
      }
      if (!key.usages.includes("decrypt")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'decrypt' usage");
      }
      if (name !== "AES-GCM" || algoName(key.algorithm) !== "AES-GCM") {
        throw makeDomError("NotSupportedError", `Unsupported decrypt algorithm: ${name}`);
      }
      const tagLen = algorithm.tagLength === undefined ? 128 : Number(algorithm.tagLength);
      if (tagLen !== 128) {
        throw makeDomError("NotSupportedError", `Unsupported AES-GCM tagLength: ${tagLen}`);
      }
      const iv = toBytes(algorithm.iv);
      const aad = algorithm.additionalData !== undefined ? toBytes(algorithm.additionalData) : EMPTY_BYTES;
      const ciphertext = toBytes(data);
      try {
        const out = nativeAesGcmDecrypt(key[KEY_DATA].raw, iv, aad, ciphertext);
        return out.buffer;
      } catch (err) {
        throw makeDomError("OperationError", err && err.message ? err.message : String(err));
      }
    },

    async deriveBits(algorithm, baseKey, length) {
      if (!(baseKey instanceof CryptoKey) || !baseKey[KEY_DATA]) {
        throw new TypeError("deriveBits requires a valid CryptoKey");
      }
      if (!baseKey.usages.includes("deriveBits")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'deriveBits' usage");
      }
      return deriveBitsRaw(algorithm, baseKey, length);
    },

    async deriveKey(algorithm, baseKey, derivedKeyType, extractable, keyUsages) {
      if (!(baseKey instanceof CryptoKey) || !baseKey[KEY_DATA]) {
        throw new TypeError("deriveKey requires a valid CryptoKey");
      }
      if (!baseKey.usages.includes("deriveKey")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'deriveKey' usage");
      }
      const targetName = algoName(derivedKeyType);
      let bitLen;
      if (targetName === "AES-GCM") {
        bitLen = Number(derivedKeyType.length);
        if (bitLen === 192) {
          throw makeDomError("NotSupportedError", "AES-192-GCM is not supported");
        }
        if (bitLen !== 128 && bitLen !== 256) {
          throw makeDomError("OperationError", `Invalid AES-GCM key length: ${derivedKeyType.length}`);
        }
      } else if (targetName === "HMAC") {
        const h = algoName(derivedKeyType.hash);
        if (h !== "SHA-256" && h !== "SHA-384" && h !== "SHA-512") {
          throw makeDomError("NotSupportedError", `Unsupported HMAC hash: ${h}`);
        }
        bitLen = derivedKeyType.length !== undefined ? Number(derivedKeyType.length) : hmacHashDefaultBytes(h) * 8;
      } else {
        throw makeDomError("NotSupportedError", `Unsupported derived key algorithm: ${targetName}`);
      }
      const bits = deriveBitsRaw(algorithm, baseKey, bitLen);
      return subtle.importKey("raw", bits, derivedKeyType, extractable, keyUsages);
    },
  };

  function deriveBitsRaw(algorithm, baseKey, length) {
    const name = algoName(algorithm);
    if (typeof length !== "number" || !Number.isInteger(length) || length < 0 || length % 8 !== 0) {
      throw makeDomError("OperationError", `Invalid deriveBits length: ${length}`);
    }
    const byteLen = length / 8;
    const hash = algoName(algorithm.hash);
    if (hash !== "SHA-256" && hash !== "SHA-384" && hash !== "SHA-512") {
      throw makeDomError("NotSupportedError", `Unsupported ${name} hash: ${hash}`);
    }
    const salt = algorithm.salt !== undefined ? toBytes(algorithm.salt) : EMPTY_BYTES;
    if (name === "HKDF" && algoName(baseKey.algorithm) === "HKDF") {
      const info = algorithm.info !== undefined ? toBytes(algorithm.info) : EMPTY_BYTES;
      try {
        return nativeHkdfDeriveBits(hash, baseKey[KEY_DATA].raw, salt, info, byteLen).buffer;
      } catch (err) {
        throw makeDomError("OperationError", err && err.message ? err.message : String(err));
      }
    }
    if (name === "PBKDF2" && algoName(baseKey.algorithm) === "PBKDF2") {
      const iterations = Number(algorithm.iterations);
      if (!Number.isInteger(iterations) || iterations < 1) {
        throw makeDomError("OperationError", `Invalid PBKDF2 iterations: ${algorithm.iterations}`);
      }
      try {
        return nativePbkdf2DeriveBits(hash, baseKey[KEY_DATA].raw, salt, iterations, byteLen).buffer;
      } catch (err) {
        throw makeDomError("OperationError", err && err.message ? err.message : String(err));
      }
    }
    throw makeDomError("NotSupportedError", `Unsupported deriveBits algorithm: ${name}`);
  }

  function cloneValue(value, seen) {
    if (value === null || typeof value !== "object") {
      return value;
    }
    if (seen.has(value)) {
      return seen.get(value);
    }
    if (value instanceof CryptoKey) {
      return value;
    }
    if (value instanceof Date) {
      return new Date(value.getTime());
    }
    if (value instanceof RegExp) {
      return new RegExp(value.source, value.flags);
    }
    if (value instanceof ArrayBuffer) {
      const copy = value.slice(0);
      seen.set(value, copy);
      return copy;
    }
    if (ArrayBuffer.isView(value)) {
      const bufCopy = cloneValue(value.buffer, seen);
      let copy;
      if (value instanceof DataView) {
        copy = new DataView(bufCopy, value.byteOffset, value.byteLength);
      } else {
        const Ctor = value.constructor;
        copy = new Ctor(bufCopy, value.byteOffset, value.length);
      }
      seen.set(value, copy);
      return copy;
    }
    if (value instanceof Map) {
      const copy = new Map();
      seen.set(value, copy);
      for (const [k, v] of value.entries()) {
        copy.set(cloneValue(k, seen), cloneValue(v, seen));
      }
      return copy;
    }
    if (value instanceof Set) {
      const copy = new Set();
      seen.set(value, copy);
      for (const v of value.values()) {
        copy.add(cloneValue(v, seen));
      }
      return copy;
    }
    if (Array.isArray(value)) {
      const copy = new Array(value.length);
      seen.set(value, copy);
      for (let i = 0; i < value.length; i++) {
        if (i in value) {
          copy[i] = cloneValue(value[i], seen);
        }
      }
      return copy;
    }
    const copy = {};
    seen.set(value, copy);
    const keys = Object.keys(value);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      copy[k] = cloneValue(value[k], seen);
    }
    return copy;
  }

  function structuredClone(value) {
    return cloneValue(value, new WeakMap());
  }

  globalThis.btoa = btoa;
  globalThis.atob = atob;
  globalThis.structuredClone = structuredClone;
  globalThis.performance = {
    now: () => nativePerfNow(),
  };
  globalThis.CryptoKey = CryptoKey;
  if (!globalThis.crypto || typeof globalThis.crypto !== "object") {
    globalThis.crypto = {};
  }
  globalThis.crypto.subtle = subtle;
})();
