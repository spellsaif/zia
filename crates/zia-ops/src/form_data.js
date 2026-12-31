(() => {
  const MAX_BODY_BYTES = 16 * 1024 * 1024;
  const MAX_PARTS = 1024;

  function utf8Enc(str) {
    return new globalThis.TextEncoder().encode(str);
  }

  function utf8Dec(bytes) {
    return new globalThis.TextDecoder().decode(bytes);
  }

  function concatBytes(chunks) {
    if (chunks.length === 0) return new Uint8Array(0);
    if (chunks.length === 1) return chunks[0];
    let total = 0;
    for (let i = 0; i < chunks.length; i++) {
      total += chunks[i].byteLength;
    }
    const out = new Uint8Array(total);
    let offset = 0;
    for (let i = 0; i < chunks.length; i++) {
      out.set(chunks[i], offset);
      offset += chunks[i].byteLength;
    }
    return out;
  }

  function normalizeMimeType(raw) {
    if (raw === undefined || raw === null) return "";
    const s = String(raw);
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c < 0x20 || c > 0x7e) return "";
    }
    return s.toLowerCase();
  }

  function partsToBytes(parts) {
    if (parts === undefined || parts === null) {
      return new Uint8Array(0);
    }
    const chunks = [];
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      if (part instanceof Blob) {
        chunks.push(part._bytes);
      } else if (part instanceof Uint8Array) {
        chunks.push(new Uint8Array(part));
      } else if (ArrayBuffer.isView(part)) {
        chunks.push(
          new Uint8Array(new Uint8Array(part.buffer, part.byteOffset, part.byteLength))
        );
      } else if (part instanceof ArrayBuffer) {
        chunks.push(new Uint8Array(part.slice(0)));
      } else {
        chunks.push(utf8Enc(String(part)));
      }
    }
    return concatBytes(chunks);
  }

  class Blob {
    constructor(blobParts = [], options = {}) {
      this._bytes = partsToBytes(blobParts);
      this.type = normalizeMimeType(options && options.type);
    }

    get size() {
      return this._bytes.byteLength;
    }

    slice(start = 0, end = this.size, contentType = "") {
      const size = this.size;
      let relStart = start === undefined ? 0 : Number(start);
      let relEnd = end === undefined ? size : Number(end);
      if (!Number.isFinite(relStart)) relStart = relStart < 0 ? 0 : size;
      if (!Number.isFinite(relEnd)) relEnd = relEnd < 0 ? 0 : size;
      relStart = relStart < 0 ? Math.max(size + Math.trunc(relStart), 0) : Math.min(Math.trunc(relStart), size);
      relEnd = relEnd < 0 ? Math.max(size + Math.trunc(relEnd), 0) : Math.min(Math.trunc(relEnd), size);
      const span = Math.max(relEnd - relStart, 0);
      const sliced = this._bytes.slice(relStart, relStart + span);
      const out = new Blob([], { type: contentType });
      out._bytes = sliced;
      return out;
    }

    async text() {
      return utf8Dec(this._bytes);
    }

    async bytes() {
      return new Uint8Array(this._bytes);
    }

    async arrayBuffer() {
      return new Uint8Array(this._bytes).buffer;
    }

    stream() {
      const copy = new Uint8Array(this._bytes);
      return new ReadableStream({
        start(controller) {
          if (copy.byteLength > 0) {
            controller.enqueue(copy);
          }
          controller.close();
        },
      });
    }
  }

  class File extends Blob {
    constructor(fileBits, fileName, options = {}) {
      if (arguments.length < 2) {
        throw new TypeError("File constructor requires at least 2 arguments");
      }
      super(fileBits, options);
      this.name = String(fileName);
      this.lastModified =
        options && options.lastModified !== undefined
          ? Number(options.lastModified)
          : Date.now();
    }
  }

  function normalizeFormValue(value, filename) {
    if (value instanceof File) {
      if (filename !== undefined) {
        return new File([value], String(filename), {
          type: value.type,
          lastModified: value.lastModified,
        });
      }
      return value;
    }
    if (value instanceof Blob) {
      const name = filename !== undefined ? String(filename) : "blob";
      return new File([value], name, { type: value.type });
    }
    if (filename !== undefined) {
      throw new TypeError("FormData: filename argument is only valid for Blob values");
    }
    return String(value);
  }

  class FormData {
    constructor() {
      this._entries = [];
    }

    append(name, value, filename) {
      this._entries.push([String(name), normalizeFormValue(value, filename)]);
    }

    set(name, value, filename) {
      const target = String(name);
      const val = normalizeFormValue(value, filename);
      const next = [];
      let replaced = false;
      for (let i = 0; i < this._entries.length; i++) {
        const entry = this._entries[i];
        if (entry[0] === target) {
          if (!replaced) {
            next.push([target, val]);
            replaced = true;
          }
        } else {
          next.push(entry);
        }
      }
      if (!replaced) {
        next.push([target, val]);
      }
      this._entries = next;
    }

    delete(name) {
      const target = String(name);
      this._entries = this._entries.filter(([k]) => k !== target);
    }

    get(name) {
      const target = String(name);
      for (let i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === target) return this._entries[i][1];
      }
      return null;
    }

    getAll(name) {
      const target = String(name);
      const out = [];
      for (let i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === target) out.push(this._entries[i][1]);
      }
      return out;
    }

    has(name) {
      const target = String(name);
      for (let i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === target) return true;
      }
      return false;
    }

    entries() {
      return this._entries.map(([k, v]) => [k, v])[Symbol.iterator]();
    }

    keys() {
      return this._entries.map(([k]) => k)[Symbol.iterator]();
    }

    values() {
      return this._entries.map(([, v]) => v)[Symbol.iterator]();
    }

    forEach(callback, thisArg) {
      for (let i = 0; i < this._entries.length; i++) {
        callback.call(thisArg, this._entries[i][1], this._entries[i][0], this);
      }
    }

    [Symbol.iterator]() {
      return this.entries();
    }
  }

  function indexOfBytes(haystack, needle, fromIndex = 0) {
    const hLen = haystack.byteLength;
    const nLen = needle.byteLength;
    if (nLen === 0) return fromIndex;
    const limit = hLen - nLen;
    const first = needle[0];
    for (let i = fromIndex; i <= limit; i++) {
      if (haystack[i] !== first) continue;
      let match = true;
      for (let j = 1; j < nLen; j++) {
        if (haystack[i + j] !== needle[j]) {
          match = false;
          break;
        }
      }
      if (match) return i;
    }
    return -1;
  }

  function escapeQuotedParam(value) {
    return String(value)
      .replace(/\\/g, "\\\\")
      .replace(/\r/g, "%0D")
      .replace(/\n/g, "%0A")
      .replace(/"/g, "%22");
  }

  function makeBoundary() {
    if (globalThis.crypto && typeof globalThis.crypto.randomUUID === "function") {
      return `----ziaform-${globalThis.crypto.randomUUID().replace(/-/g, "")}`;
    }
    const r = Math.random().toString(36).slice(2);
    return `----ziaform-${Date.now().toString(36)}${r}`;
  }

  function serializeMultipart(formData) {
    const boundary = makeBoundary();
    const chunks = [];
    for (let i = 0; i < formData._entries.length; i++) {
      const [name, value] = formData._entries[i];
      if (value instanceof Blob) {
        const fname = value instanceof File ? value.name : "blob";
        const ctype = value.type || "application/octet-stream";
        chunks.push(
          utf8Enc(
            `--${boundary}\r\nContent-Disposition: form-data; name="${escapeQuotedParam(name)}"; filename="${escapeQuotedParam(fname)}"\r\nContent-Type: ${ctype}\r\n\r\n`
          )
        );
        chunks.push(value._bytes);
        chunks.push(utf8Enc("\r\n"));
      } else {
        chunks.push(
          utf8Enc(
            `--${boundary}\r\nContent-Disposition: form-data; name="${escapeQuotedParam(name)}"\r\n\r\n${value}\r\n`
          )
        );
      }
    }
    chunks.push(utf8Enc(`--${boundary}--\r\n`));
    const body = concatBytes(chunks);
    return {
      body,
      contentType: `multipart/form-data; boundary=${boundary}`,
    };
  }

  function extractBoundary(contentType) {
    const match = /;\s*boundary=(?:"([^"]+)"|([^;\s]+))/i.exec(contentType);
    if (!match) return null;
    const b = match[1] !== undefined ? match[1] : match[2];
    if (!b || b.length > 200) return null;
    return b;
  }

  function parseDispositionParam(headerVal, paramName) {
    const re = new RegExp(`;\\s*${paramName}=(?:(?:"((?:\\\\.|[^"])*)")|([^;\\s]+))`, "i");
    const m = re.exec(headerVal);
    if (!m) return undefined;
    if (m[1] !== undefined) {
      return m[1].replace(/\\(.)/g, "$1");
    }
    return m[2];
  }

  const CRLF_CRLF = new Uint8Array([13, 10, 13, 10]);

  function parseMultipart(bytes, contentType) {
    if (bytes.byteLength > MAX_BODY_BYTES) {
      throw new RangeError(`multipart/form-data body exceeds maximum size of ${MAX_BODY_BYTES} bytes`);
    }
    const boundary = extractBoundary(contentType);
    if (!boundary) {
      throw new TypeError("Missing or invalid boundary in multipart/form-data Content-Type");
    }
    const delim = utf8Enc(`--${boundary}`);
    const fd = new FormData();
    let pos = indexOfBytes(bytes, delim, 0);
    if (pos === -1) {
      throw new TypeError("Malformed multipart/form-data body: boundary not found");
    }
    let partCount = 0;
    while (true) {
      pos += delim.byteLength;
      if (pos + 2 <= bytes.byteLength && bytes[pos] === 45 && bytes[pos + 1] === 45) {
        // Closing "--"
        break;
      }
      if (pos + 2 <= bytes.byteLength && bytes[pos] === 13 && bytes[pos + 1] === 10) {
        pos += 2;
      } else if (pos < bytes.byteLength && bytes[pos] === 10) {
        pos += 1;
      } else {
        throw new TypeError("Malformed multipart/form-data body: expected CRLF after boundary");
      }

      const nextBoundary = indexOfBytes(bytes, delim, pos);
      if (nextBoundary === -1) {
        throw new TypeError("Malformed multipart/form-data body: missing closing boundary");
      }

      partCount++;
      if (partCount > MAX_PARTS) {
        throw new RangeError(`multipart/form-data exceeds maximum of ${MAX_PARTS} parts`);
      }

      // Trim single trailing CRLF before next boundary
      let partEnd = nextBoundary;
      if (partEnd >= pos + 2 && bytes[partEnd - 2] === 13 && bytes[partEnd - 1] === 10) {
        partEnd -= 2;
      } else if (partEnd >= pos + 1 && bytes[partEnd - 1] === 10) {
        partEnd -= 1;
      }

      const headerEnd = indexOfBytes(bytes, CRLF_CRLF, pos);
      if (headerEnd === -1 || headerEnd > partEnd) {
        throw new TypeError("Malformed multipart/form-data part: missing header terminator");
      }

      const headerText = utf8Dec(bytes.subarray(pos, headerEnd));
      const payload = bytes.slice(headerEnd + 4, partEnd);

      let disposition = "";
      let partContentType = "";
      const lines = headerText.split(/\r?\n/);
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        const colon = line.indexOf(":");
        if (colon === -1) continue;
        const key = line.slice(0, colon).trim().toLowerCase();
        const val = line.slice(colon + 1).trim();
        if (key === "content-disposition") {
          disposition = val;
        } else if (key === "content-type") {
          partContentType = val;
        }
      }

      const fieldName = parseDispositionParam(disposition, "name");
      if (fieldName === undefined) {
        continue;
      }
      const fileName = parseDispositionParam(disposition, "filename");
      if (fileName !== undefined) {
        const file = new File([payload], fileName, { type: partContentType });
        fd.append(fieldName, file);
      } else {
        fd.append(fieldName, utf8Dec(payload));
      }

      pos = nextBoundary;
    }
    return fd;
  }

  globalThis.__ziaFormDataInternal = {
    serializeMultipart,
    parseMultipart,
    MAX_BODY_BYTES,
    MAX_PARTS,
  };
  globalThis.Blob = Blob;
  globalThis.File = File;
  globalThis.FormData = FormData;
})();
