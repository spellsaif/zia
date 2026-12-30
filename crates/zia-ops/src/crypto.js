(() => {
  const nativeRandomBytes = globalThis.__ziaRandomBytes;
  delete globalThis.__ziaRandomBytes;

  const MAX_RANDOM_BYTES = 65536;
  const HEX = [];
  for (let i = 0; i < 256; i++) {
    HEX.push(i.toString(16).padStart(2, "0"));
  }

  function makeCryptoError(name, message) {
    if (typeof globalThis.DOMException === "function") {
      return new globalThis.DOMException(message, name);
    }
    const err = new Error(message);
    err.name = name;
    return err;
  }

  function isIntegerTypedArray(value) {
    return (
      value instanceof Int8Array ||
      value instanceof Uint8Array ||
      value instanceof Uint8ClampedArray ||
      value instanceof Int16Array ||
      value instanceof Uint16Array ||
      value instanceof Int32Array ||
      value instanceof Uint32Array ||
      (typeof BigInt64Array === "function" && value instanceof BigInt64Array) ||
      (typeof BigUint64Array === "function" && value instanceof BigUint64Array)
    );
  }

  const crypto = {
    randomUUID() {
      const b = nativeRandomBytes(16);
      b[6] = (b[6] & 0x0f) | 0x40;
      b[8] = (b[8] & 0x3f) | 0x80;
      return (
        HEX[b[0]] +
        HEX[b[1]] +
        HEX[b[2]] +
        HEX[b[3]] +
        "-" +
        HEX[b[4]] +
        HEX[b[5]] +
        "-" +
        HEX[b[6]] +
        HEX[b[7]] +
        "-" +
        HEX[b[8]] +
        HEX[b[9]] +
        "-" +
        HEX[b[10]] +
        HEX[b[11]] +
        HEX[b[12]] +
        HEX[b[13]] +
        HEX[b[14]] +
        HEX[b[15]]
      );
    },

    getRandomValues(typedArray) {
      if (!isIntegerTypedArray(typedArray)) {
        throw makeCryptoError(
          "TypeMismatchError",
          "The provided ArrayBufferView must be an integer TypedArray."
        );
      }
      if (typedArray.byteLength > MAX_RANDOM_BYTES) {
        throw makeCryptoError(
          "QuotaExceededError",
          "The ArrayBufferView's byte length exceeds the 65536 byte limit."
        );
      }
      if (typedArray.byteLength === 0) {
        return typedArray;
      }
      const bytes = nativeRandomBytes(typedArray.byteLength);
      const target = new Uint8Array(
        typedArray.buffer,
        typedArray.byteOffset,
        typedArray.byteLength
      );
      target.set(bytes);
      return typedArray;
    },
  };

  globalThis.crypto = crypto;
})();
