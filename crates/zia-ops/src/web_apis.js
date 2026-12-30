(() => {
  const nativePerfNow = globalThis.__ziaPerfNow;
  const nativeDigest = globalThis.__ziaSubtleDigest;
  const nativeHmacSign = globalThis.__ziaHmacSign;
  const nativeHmacVerify = globalThis.__ziaHmacVerify;
  delete globalThis.__ziaPerfNow;
  delete globalThis.__ziaSubtleDigest;
  delete globalThis.__ziaHmacSign;
  delete globalThis.__ziaHmacVerify;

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

  const KEY_BYTES = Symbol("zia.cryptoKeyBytes");
  const INTERNAL_KEY = Symbol("zia.cryptoKeyInternal");

  class CryptoKey {
    constructor(token, type, extractable, algorithm, usages, raw) {
      if (token !== INTERNAL_KEY) {
        throw new TypeError("Illegal constructor");
      }
      this.type = type;
      this.extractable = Boolean(extractable);
      this.algorithm = algorithm;
      this.usages = usages;
      this[KEY_BYTES] = raw;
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

    async importKey(format, keyData, algorithm, extractable, keyUsages) {
      if (format !== "raw") {
        throw makeDomError("NotSupportedError", `Unsupported key format: ${format}`);
      }
      const name = algoName(algorithm);
      if (name !== "HMAC") {
        throw makeDomError("NotSupportedError", `Unsupported key algorithm: ${name}`);
      }
      const hash = algoName(algorithm.hash);
      if (hash !== "SHA-256" && hash !== "SHA-384" && hash !== "SHA-512") {
        throw makeDomError("NotSupportedError", `Unsupported HMAC hash: ${hash}`);
      }
      const raw = new Uint8Array(toBytes(keyData));
      const usages = Array.isArray(keyUsages) ? keyUsages.slice() : [];
      return new CryptoKey(
        INTERNAL_KEY,
        "secret",
        extractable,
        { name: "HMAC", hash: { name: hash } },
        usages,
        raw
      );
    },

    async sign(algorithm, key, data) {
      const name = algoName(algorithm);
      if (name !== "HMAC") {
        throw makeDomError("NotSupportedError", `Unsupported sign algorithm: ${name}`);
      }
      if (!(key instanceof CryptoKey) || !key[KEY_BYTES]) {
        throw new TypeError("sign requires a valid CryptoKey");
      }
      if (!key.usages.includes("sign")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'sign' usage");
      }
      const bytes = toBytes(data);
      const out = nativeHmacSign(key.algorithm.hash.name, key[KEY_BYTES], bytes);
      return out.buffer;
    },

    async verify(algorithm, key, signature, data) {
      const name = algoName(algorithm);
      if (name !== "HMAC") {
        throw makeDomError("NotSupportedError", `Unsupported verify algorithm: ${name}`);
      }
      if (!(key instanceof CryptoKey) || !key[KEY_BYTES]) {
        throw new TypeError("verify requires a valid CryptoKey");
      }
      if (!key.usages.includes("verify")) {
        throw makeDomError("InvalidAccessError", "Key does not support 'verify' usage");
      }
      return nativeHmacVerify(
        key.algorithm.hash.name,
        key[KEY_BYTES],
        toBytes(signature),
        toBytes(data)
      );
    },
  };

  globalThis.btoa = btoa;
  globalThis.atob = atob;
  globalThis.performance = {
    now: () => nativePerfNow(),
  };
  globalThis.CryptoKey = CryptoKey;
  if (!globalThis.crypto || typeof globalThis.crypto !== "object") {
    globalThis.crypto = {};
  }
  globalThis.crypto.subtle = subtle;
})();
