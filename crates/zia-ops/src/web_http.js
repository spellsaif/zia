(() => {
  const urlParse = globalThis.__ziaUrlParse;
  const utf8Encode = globalThis.__ziaUtf8Encode;
  const utf8Decode = globalThis.__ziaUtf8Decode;
  const httpRequestHeaders = globalThis.__ziaHttpRequestHeaders;

  delete globalThis.__ziaUrlParse;
  delete globalThis.__ziaUtf8Encode;
  delete globalThis.__ziaUtf8Decode;
  delete globalThis.__ziaHttpRequestHeaders;

  class TextEncoder {
    constructor() {
      this.encoding = "utf-8";
    }
    encode(input = "") {
      return utf8Encode(String(input));
    }
  }

  // A valid but incomplete UTF-8 sequence can retain at most three bytes.
  function incompleteUtf8Tail(bytes) {
    const end = bytes.length;
    let start = end - 1;
    while (start >= 0 && end - start <= 3 &&
           (bytes[start] & 0xc0) === 0x80) start--;
    if (start < 0 || end - start > 3) return 0;
    const lead = bytes[start];
    const width = lead >= 0xc2 && lead <= 0xdf ? 2 :
      lead >= 0xe0 && lead <= 0xef ? 3 :
      lead >= 0xf0 && lead <= 0xf4 ? 4 : 0;
    const count = end - start;
    if (width <= count) return 0;
    if (count > 1) {
      const next = bytes[start + 1];
      if ((lead === 0xe0 && next < 0xa0) ||
          (lead === 0xed && next > 0x9f) ||
          (lead === 0xf0 && next < 0x90) ||
          (lead === 0xf4 && next > 0x8f)) return 0;
    }
    return count;
  }

  function normalizeEncodingLabel(label) {
    const raw = label === "utf-8" ? label :
      String(label).replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "").toLowerCase();
    if (raw === "utf-8" || raw === "utf8" ||
        raw === "unicode-1-1-utf-8" || raw === "unicode11utf8" ||
        raw === "unicode20utf8" || raw === "x-unicode20utf8") {
      return "utf-8";
    }
    if (raw === "utf-16le" || raw === "utf-16" || raw === "ucs-2" ||
        raw === "unicode" || raw === "csunicode" ||
        raw === "iso-10646-ucs-2" || raw === "unicodefeff") {
      return "utf-16le";
    }
    if (raw === "utf-16be" || raw === "unicodefffe") {
      return "utf-16be";
    }
    throw new RangeError("Unsupported encoding: " + raw);
  }

  function decodeUtf16(bytes, littleEndian, state, streaming) {
    if (!state.streaming) {
      state.pending = null;
      state.bomSeen = false;
    }
    state.streaming = streaming;
    if (state.pending !== null) {
      const merged = new Uint8Array(state.pending.length + bytes.length);
      merged.set(state.pending);
      merged.set(bytes, state.pending.length);
      bytes = merged;
      state.pending = null;
    }
    let end = bytes.length;
    let hasTrailingByte = false;
    let trailingByte = -1;
    if (end & 1) {
      if (streaming) {
        end -= 1;
        trailingByte = bytes[end];
        state.pending = new Uint8Array([trailingByte]);
        bytes = bytes.subarray(0, end);
      } else {
        end -= 1;
        hasTrailingByte = true;
      }
    }
    let out = "";
    let i = 0;
    while (i < end) {
      const unit = littleEndian
        ? bytes[i] | (bytes[i + 1] << 8)
        : (bytes[i] << 8) | bytes[i + 1];
      i += 2;
      if (unit >= 0xd800 && unit <= 0xdbff) {
        if (i + 1 < end) {
          const next = littleEndian
            ? bytes[i] | (bytes[i + 1] << 8)
            : (bytes[i] << 8) | bytes[i + 1];
          if (next >= 0xdc00 && next <= 0xdfff) {
            i += 2;
            out += String.fromCodePoint(0x10000 + ((unit - 0xd800) << 10) + (next - 0xdc00));
            continue;
          }
          if (state.fatal) throw new TypeError("Invalid UTF-16 sequence");
          out += "\uFFFD";
        } else if (streaming) {
          state.pending = trailingByte >= 0
            ? new Uint8Array([bytes[i - 2], bytes[i - 1], trailingByte])
            : new Uint8Array([bytes[i - 2], bytes[i - 1]]);
          break;
        } else {
          if (state.fatal) throw new TypeError("Invalid UTF-16 sequence");
          out += "\uFFFD";
        }
      } else if (unit >= 0xdc00 && unit <= 0xdfff) {
        if (state.fatal) throw new TypeError("Invalid UTF-16 sequence");
        out += "\uFFFD";
      } else {
        out += String.fromCharCode(unit);
      }
    }
    if (hasTrailingByte) {
      if (state.fatal) throw new TypeError("Truncated UTF-16 byte sequence");
      out += "\uFFFD";
    }
    if (!state.bomSeen && out.length > 0) {
      state.bomSeen = true;
      if (!state.ignoreBOM && out.charCodeAt(0) === 0xfeff) out = out.slice(1);
    }
    if (!streaming) {
      state.pending = null;
      state.bomSeen = false;
    }
    return out;
  }

  const decoderStates = new WeakMap();
  class TextDecoder {
    constructor(label = "utf-8", options = {}) {
      const encoding = normalizeEncodingLabel(label);
      decoderStates.set(this, {
        encoding,
        fatal: Boolean(options && options.fatal),
        ignoreBOM: Boolean(options && options.ignoreBOM),
        pending: null, bomSeen: false, streaming: false,
      });
    }
    get encoding() { return decoderStates.get(this).encoding; }
    get fatal() { return decoderStates.get(this).fatal; }
    get ignoreBOM() { return decoderStates.get(this).ignoreBOM; }
    decode(input, options) {
      const state = decoderStates.get(this);
      if (!state) throw new TypeError("Expected TextDecoder");
      // Ordinary UTF-8 decode calls never need stream state or JS-side BOM handling.
      // The native op validates bytes, strips a leading BOM and decodes in one pass.
      if (state.encoding === "utf-8" && options === undefined && !state.streaming && input instanceof Uint8Array) {
        return utf8Decode(input, state.fatal, !state.ignoreBOM);
      }
      let bytes;
      if (input === undefined) bytes = new Uint8Array(0);
      else if (input instanceof Uint8Array) bytes = input;
      else if (input instanceof ArrayBuffer) bytes = new Uint8Array(input);
      else if (ArrayBuffer.isView(input)) {
        bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      } else throw new TypeError("Expected BufferSource");
      const streaming = Boolean(options && options.stream);
      if (state.encoding !== "utf-8") {
        return decodeUtf16(bytes, state.encoding === "utf-16le", state, streaming);
      }
      if (!streaming && !state.streaming) {
        return utf8Decode(bytes, state.fatal, !state.ignoreBOM);
      }
      if (!state.streaming) {
        state.pending = null;
        state.bomSeen = false;
      }
      state.streaming = streaming;
      if (state.pending !== null) {
        const merged = new Uint8Array(state.pending.length + bytes.length);
        merged.set(state.pending);
        merged.set(bytes, state.pending.length);
        bytes = merged;
        state.pending = null;
      }
      const tail = streaming ? incompleteUtf8Tail(bytes) : 0;
      if (tail > 0) {
        const end = bytes.length - tail;
        state.pending = new Uint8Array(bytes.subarray(end));
        bytes = bytes.subarray(0, end);
      }
      let text = utf8Decode(bytes, state.fatal);
      if (!state.bomSeen && text.length > 0) {
        state.bomSeen = true;
        if (!state.ignoreBOM && text.charCodeAt(0) === 0xfeff) text = text.slice(1);
      }
      return text;
    }
  }

  function encodeQueryComponent(value) {
    return encodeURIComponent(String(value)).replace(/%20/g, "+");
  }

  function decodeQueryComponent(value) {
    if (value.indexOf("%") === -1 && value.indexOf("+") === -1) {
      return value;
    }
    return decodeURIComponent(value.replace(/\+/g, " "));
  }

  function scanQueryGet(raw, target) {
    if (raw.length === 0) return null;
    let start = raw.charCodeAt(0) === 63 ? 1 : 0;
    const len = raw.length;
    while (start < len) {
      let amp = raw.indexOf("&", start);
      if (amp === -1) amp = len;
      if (amp > start) {
        const eq = raw.indexOf("=", start);
        if (eq === -1 || eq >= amp) {
          const k = decodeQueryComponent(raw.slice(start, amp));
          if (k === target) return "";
        } else {
          const k = decodeQueryComponent(raw.slice(start, eq));
          if (k === target) {
            return decodeQueryComponent(raw.slice(eq + 1, amp));
          }
        }
      }
      start = amp + 1;
    }
    return null;
  }

  function parseQueryPairs(raw) {
    const pairs = [];
    if (raw.length === 0) return pairs;
    let start = raw.charCodeAt(0) === 63 ? 1 : 0;
    const len = raw.length;
    while (start < len) {
      let amp = raw.indexOf("&", start);
      if (amp === -1) amp = len;
      if (amp > start) {
        const eq = raw.indexOf("=", start);
        if (eq === -1 || eq >= amp) {
          pairs.push([decodeQueryComponent(raw.slice(start, amp)), ""]);
        } else {
          pairs.push([
            decodeQueryComponent(raw.slice(start, eq)),
            decodeQueryComponent(raw.slice(eq + 1, amp)),
          ]);
        }
      }
      start = amp + 1;
    }
    return pairs;
  }

  class URLSearchParams {
    constructor(init = "", onChange = null, owner = null) {
      this._onChange = onChange;
      this._owner = owner;
      if (typeof init === "string") {
        this._raw = init;
        this._pairs = null;
        return;
      }
      this._raw = null;
      this._pairs = [];
      if (init instanceof URLSearchParams) {
        const src = init._ensurePairs();
        for (let i = 0; i < src.length; i++) {
          this._pairs.push([src[i][0], src[i][1]]);
        }
      } else if (Array.isArray(init)) {
        for (let i = 0; i < init.length; i++) {
          const entry = init[i];
          if (!Array.isArray(entry) || entry.length !== 2) {
            throw new TypeError("URLSearchParams sequence entry must have 2 elements");
          }
          this._pairs.push([String(entry[0]), String(entry[1])]);
        }
      } else if (init && typeof init === "object") {
        const keys = Object.keys(init);
        for (let i = 0; i < keys.length; i++) {
          const key = keys[i];
          this._pairs.push([String(key), String(init[key])]);
        }
      } else {
        this._raw = String(init);
        this._pairs = null;
      }
    }

    _ensurePairs() {
      if (this._pairs === null) {
        this._pairs = parseQueryPairs(this._raw || "");
        this._raw = null;
      }
      return this._pairs;
    }

    _notify() {
      if (this._onChange !== null) {
        this._onChange(this.toString());
      } else if (this._owner !== null) {
        this._owner._syncSearch(this.toString());
      }
    }

    get size() {
      return this._ensurePairs().length;
    }

    append(name, value) {
      this._ensurePairs().push([String(name), String(value)]);
      this._notify();
    }

    delete(name) {
      const target = String(name);
      this._pairs = this._ensurePairs().filter(([k]) => k !== target);
      this._notify();
    }

    get(name) {
      const target = String(name);
      if (this._pairs === null) {
        return scanQueryGet(this._raw || "", target);
      }
      const pairs = this._pairs;
      for (let i = 0; i < pairs.length; i++) {
        if (pairs[i][0] === target) return pairs[i][1];
      }
      return null;
    }

    getAll(name) {
      const target = String(name);
      const pairs = this._ensurePairs();
      const out = [];
      for (let i = 0; i < pairs.length; i++) {
        if (pairs[i][0] === target) out.push(pairs[i][1]);
      }
      return out;
    }

    has(name) {
      const target = String(name);
      if (this._pairs === null) {
        return scanQueryGet(this._raw || "", target) !== null;
      }
      const pairs = this._pairs;
      for (let i = 0; i < pairs.length; i++) {
        if (pairs[i][0] === target) return true;
      }
      return false;
    }

    set(name, value) {
      const target = String(name);
      const val = String(value);
      const pairs = this._ensurePairs();
      let replaced = false;
      const next = [];
      for (let i = 0; i < pairs.length; i++) {
        const pair = pairs[i];
        if (pair[0] === target) {
          if (!replaced) {
            next.push([target, val]);
            replaced = true;
          }
        } else {
          next.push(pair);
        }
      }
      if (!replaced) {
        next.push([target, val]);
      }
      this._pairs = next;
      this._notify();
    }

    sort() {
      this._ensurePairs().sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
      this._notify();
    }

    entries() {
      return this._ensurePairs().map(([k, v]) => [k, v])[Symbol.iterator]();
    }

    keys() {
      return this._ensurePairs().map(([k]) => k)[Symbol.iterator]();
    }

    values() {
      return this._ensurePairs().map(([, v]) => v)[Symbol.iterator]();
    }

    forEach(callback, thisArg) {
      const pairs = this._ensurePairs();
      for (let i = 0; i < pairs.length; i++) {
        callback.call(thisArg, pairs[i][1], pairs[i][0], this);
      }
    }

    [Symbol.iterator]() {
      return this.entries();
    }

    toString() {
      const pairs = this._ensurePairs();
      return pairs.map(([k, v]) => `${encodeQueryComponent(k)}=${encodeQueryComponent(v)}`).join("&");
    }
  }

  function tryFastParseHttpUrl(s) {
    if (
      !s.startsWith("http://") ||
      s.indexOf("@") !== -1 ||
      s.indexOf("#") !== -1 ||
      s.indexOf("%") !== -1 ||
      s.indexOf("\\") !== -1
    ) {
      return null;
    }
    const len = s.length;
    let slash = s.indexOf("/", 7);
    let q = s.indexOf("?", 7);
    if (slash === -1 || (q !== -1 && q < slash)) {
      return null;
    }
    const hostEnd = slash === -1 ? len : slash;
    const host = s.slice(7, hostEnd);
    if (host.length === 0 || host !== host.toLowerCase()) {
      return null;
    }
    let hostname = host;
    let port = "";
    const colon = host.indexOf(":");
    if (colon !== -1) {
      if (host.indexOf(":", colon + 1) !== -1) return null;
      hostname = host.slice(0, colon);
      port = host.slice(colon + 1);
      if (hostname.length === 0 || port.length === 0) return null;
      for (let i = 0; i < port.length; i++) {
        const c = port.charCodeAt(i);
        if (c < 48 || c > 57) return null;
      }
      if (Number(port) > 65535) return null;
      if (port === "80") return null;
    }
    const pathname = q === -1 ? s.slice(slash) : s.slice(slash, q);
    if (pathname.indexOf("..") !== -1 || pathname.indexOf("/.") !== -1) {
      return null;
    }
    const search = q === -1 ? "" : s.slice(q);
    return [s, `http://${host}`, "http:", "", "", host, hostname, port, pathname, search, ""];
  }

  class URL {
    constructor(input, base) {
      const raw = String(input);
      let p = null;
      if (base === undefined) {
        p = tryFastParseHttpUrl(raw);
      }
      if (p === null) {
        p = base === undefined ? urlParse(raw) : urlParse(raw, String(base));
      }
      this.href = p[0];
      this.origin = p[1];
      this.protocol = p[2];
      this.username = p[3];
      this.password = p[4];
      this.host = p[5];
      this.hostname = p[6];
      this.port = p[7];
      this.pathname = p[8];
      this.search = p[9];
      this.hash = p[10];
      this._searchParams = null;
    }

    _syncSearch(qs) {
      this.search = qs ? `?${qs}` : "";
      const updated = urlParse(
        `${this.protocol}//${this.username}${this.password ? ":" + this.password : ""}${this.username || this.password ? "@" : ""}${this.host}${this.pathname}${this.search}${this.hash}`
      );
      this.href = updated[0];
    }

    get searchParams() {
      if (this._searchParams === null) {
        this._searchParams = new URLSearchParams(this.search, null, this);
      }
      return this._searchParams;
    }

    toString() {
      return this.href;
    }

    toJSON() {
      return this.href;
    }
  }

  function scanFlatGet(flat, key) {
    if (flat === null) return null;
    let found = null;
    for (let i = 0; i < flat.length; i += 2) {
      if (flat[i] === key) {
        found = found === null ? flat[i + 1] : `${found}, ${flat[i + 1]}`;
      }
    }
    return found;
  }

  function scanFlatHas(flat, key) {
    if (flat === null) return false;
    for (let i = 0; i < flat.length; i += 2) {
      if (flat[i] === key) return true;
    }
    return false;
  }

  class Headers {
    constructor(init, _internalFlat) {
      if (init === INTERNAL_FLAT_HEADERS) {
        this._map = null;
        this._setCookies = null;
        this._rawFlat = _internalFlat;
        return;
      }
      this._map = new Map();
      this._setCookies = null;
      this._rawFlat = null;
      if (init instanceof Headers) {
        const src = init._hydrate();
        for (const [k, v] of src.entries()) {
          this._map.set(k, v);
        }
        if (init._setCookies !== null && init._setCookies.length > 0) {
          this._setCookies = init._setCookies.slice();
        }
      } else if (Array.isArray(init)) {
        for (let i = 0; i < init.length; i++) {
          const pair = init[i];
          if (!Array.isArray(pair) || pair.length !== 2) {
            throw new TypeError("Headers sequence entry must have 2 elements");
          }
          this.append(pair[0], pair[1]);
        }
      } else if (init && typeof init === "object") {
        const keys = Object.keys(init);
        for (let i = 0; i < keys.length; i++) {
          const key = keys[i];
          this.append(key, init[key]);
        }
      }
    }

    _hydrate() {
      if (this._map === null) {
        this._map = new Map();
        const flat = this._rawFlat;
        this._rawFlat = null;
        if (flat !== null) {
          for (let i = 0; i < flat.length; i += 2) {
            this.append(flat[i], flat[i + 1]);
          }
        }
      }
      return this._map;
    }

    append(name, value) {
      const map = this._hydrate();
      const key = String(name).toLowerCase();
      const val = String(value);
      if (key === "set-cookie") {
        if (this._setCookies === null) {
          this._setCookies = [val];
        } else {
          this._setCookies.push(val);
        }
        return;
      }
      if (map.has(key)) {
        map.set(key, `${map.get(key)}, ${val}`);
      } else {
        map.set(key, val);
      }
    }

    delete(name) {
      const map = this._hydrate();
      const key = String(name).toLowerCase();
      if (key === "set-cookie") {
        this._setCookies = null;
        return;
      }
      map.delete(key);
    }

    get(name) {
      const key = String(name).toLowerCase();
      if (this._map === null) {
        return scanFlatGet(this._rawFlat, key);
      }
      if (key === "set-cookie") {
        return this._setCookies !== null && this._setCookies.length > 0
          ? this._setCookies.join(", ")
          : null;
      }
      return this._map.has(key) ? this._map.get(key) : null;
    }

    getSetCookie() {
      this._hydrate();
      return this._setCookies !== null ? this._setCookies.slice() : [];
    }

    has(name) {
      const key = String(name).toLowerCase();
      if (this._map === null) {
        return scanFlatHas(this._rawFlat, key);
      }
      if (key === "set-cookie") {
        return this._setCookies !== null && this._setCookies.length > 0;
      }
      return this._map.has(key);
    }

    set(name, value) {
      const map = this._hydrate();
      const key = String(name).toLowerCase();
      const val = String(value);
      if (key === "set-cookie") {
        this._setCookies = [val];
        return;
      }
      map.set(key, val);
    }

    entries() {
      const map = this._hydrate();
      if (this._setCookies === null || this._setCookies.length === 0) {
        return map.entries();
      }
      const out = [];
      for (const pair of map.entries()) {
        out.push(pair);
      }
      for (let i = 0; i < this._setCookies.length; i++) {
        out.push(["set-cookie", this._setCookies[i]]);
      }
      return out[Symbol.iterator]();
    }

    keys() {
      const map = this._hydrate();
      if (this._setCookies === null || this._setCookies.length === 0) {
        return map.keys();
      }
      const out = [];
      for (const k of map.keys()) {
        out.push(k);
      }
      for (let i = 0; i < this._setCookies.length; i++) {
        out.push("set-cookie");
      }
      return out[Symbol.iterator]();
    }

    values() {
      const map = this._hydrate();
      if (this._setCookies === null || this._setCookies.length === 0) {
        return map.values();
      }
      const out = [];
      for (const v of map.values()) {
        out.push(v);
      }
      for (let i = 0; i < this._setCookies.length; i++) {
        out.push(this._setCookies[i]);
      }
      return out[Symbol.iterator]();
    }

    forEach(callback, thisArg) {
      const map = this._hydrate();
      for (const [k, v] of map.entries()) {
        callback.call(thisArg, v, k, this);
      }
      if (this._setCookies !== null) {
        for (let i = 0; i < this._setCookies.length; i++) {
          callback.call(thisArg, this._setCookies[i], "set-cookie", this);
        }
      }
    }

    [Symbol.iterator]() {
      return this.entries();
    }
  }

  const EMPTY_BYTES = new Uint8Array(0);

  const hasOwn = Object.prototype.hasOwnProperty;

  function appendFlatHeader(flat, name, value) {
    const key = (typeof name === "string" ? name : String(name)).toLowerCase();
    const val = typeof value === "string" ? value : String(value);
    if (flat.length > 0 && key !== "set-cookie") {
      for (let i = 0; i < flat.length; i += 2) {
        if (flat[i] === key) {
          flat[i + 1] = `${flat[i + 1]}, ${val}`;
          return;
        }
      }
    }
    flat.push(key, val);
  }

  function snapshotHeadersFlat(init) {
    if (Array.isArray(init)) {
      if (init.length === 0) return null;
      const flat = [];
      for (let i = 0; i < init.length; i++) {
        const pair = init[i];
        if (!Array.isArray(pair) || pair.length !== 2) {
          throw new TypeError("Headers sequence entry must have 2 elements");
        }
        appendFlatHeader(flat, pair[0], pair[1]);
      }
      return flat.length > 0 ? flat : null;
    }
    if (typeof init === "object") {
      let flat = null;
      for (const k in init) {
        if (!hasOwn.call(init, k)) continue;
        const v = init[k];
        if (flat === null) {
          flat = [k.toLowerCase(), typeof v === "string" ? v : String(v)];
        } else {
          appendFlatHeader(flat, k, v);
        }
      }
      return flat;
    }
    return null;
  }

  const { OWNER: INTERNAL_BODY_OWNER, makeOwnedStream: makeBodyStream } =
    globalThis.__ziaStreamInternal;
  delete globalThis.__ziaStreamInternal;

  const { serializeMultipart, parseMultipart, MAX_BODY_BYTES } =
    globalThis.__ziaFormDataInternal;
  delete globalThis.__ziaFormDataInternal;

  function ensureDefaultContentType(target, mimeType) {
    if (!mimeType) return;
    if (target._headers !== null) {
      if (!target._headers.has("content-type")) {
        target._headers.set("content-type", mimeType);
      }
      return;
    }
    if (target._flatHeaders === null) {
      target._flatHeaders = ["content-type", mimeType];
      return;
    }
    if (!scanFlatHas(target._flatHeaders, "content-type")) {
      target._flatHeaders.push("content-type", mimeType);
    }
  }

  async function parseBodyFormData(bytes, contentType) {
    const ct = (contentType || "").toLowerCase();
    if (ct.includes("multipart/form-data")) {
      return parseMultipart(bytes, contentType);
    }
    if (ct.includes("application/x-www-form-urlencoded")) {
      if (bytes.byteLength > MAX_BODY_BYTES) {
        throw new RangeError(
          `form-urlencoded body exceeds maximum size of ${MAX_BODY_BYTES} bytes`
        );
      }
      const params = new URLSearchParams(utf8Decode(bytes));
      const fd = new FormData();
      for (const [k, v] of params) {
        fd.append(k, v);
      }
      return fd;
    }
    throw new TypeError(`Unsupported Content-Type for formData(): ${contentType || "(missing)"}`);
  }

  function bodyToBytes(body) {
    if (body === undefined || body === null) {
      return EMPTY_BYTES;
    }
    if (typeof body === "object" && body[INTERNAL_BODY_OWNER]) {
      return new Uint8Array(body[INTERNAL_BODY_OWNER]._ensureBytes());
    }
    if (body instanceof Blob) {
      return new Uint8Array(body._bytes);
    }
    if (body instanceof Uint8Array) {
      return new Uint8Array(body);
    }
    if (body instanceof ArrayBuffer) {
      return new Uint8Array(body.slice(0));
    }
    if (ArrayBuffer.isView(body)) {
      return new Uint8Array(
        new Uint8Array(body.buffer, body.byteOffset, body.byteLength)
      );
    }
    if (body instanceof URLSearchParams) {
      return utf8Encode(body.toString());
    }
    return utf8Encode(String(body));
  }

  function concatByteChunks(chunks) {
    if (chunks.length === 0) return EMPTY_BYTES;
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

  async function drainReadableStream(stream) {
    const reader = stream.getReader();
    const chunks = [];
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        if (value === undefined || value === null) continue;
        if (value instanceof Uint8Array) {
          chunks.push(value);
        } else if (ArrayBuffer.isView(value)) {
          chunks.push(
            new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
          );
        } else if (value instanceof ArrayBuffer) {
          chunks.push(new Uint8Array(value));
        } else if (typeof value === "string") {
          chunks.push(utf8Encode(value));
        } else {
          chunks.push(utf8Encode(String(value)));
        }
      }
    } finally {
      try {
        reader.releaseLock();
      } catch (_) {}
    }
    return concatByteChunks(chunks);
  }

  // Do not allocate a stream for ordinary buffered text/byte reads.
  function bodyUsed(owner) {
    const stream = owner._stream || owner._bodyStream;
    return owner._used || Boolean(stream && stream._disturbed);
  }

  function checkBody(owner) {
    const stream = owner._stream || owner._bodyStream;
    if (bodyUsed(owner) || (stream && stream.locked)) {
      throw new TypeError("Body has already been consumed or is locked");
    }
  }

  function checkStream(stream) {
    if (stream.locked || stream._disturbed) {
      throw new TypeError("Cannot use a locked or disturbed body stream");
    }
    return stream;
  }

  async function consumeBody(owner) {
    if (!owner._hasBody) return EMPTY_BYTES;
    checkBody(owner);
    const stream = owner._stream || owner._bodyStream;
    if (stream) return drainReadableStream(stream);
    owner._used = true;
    return owner._ensureBytes();
  }

  class Response {
    constructor(body = null, init) {
      let status = 200;
      let statusText = "";
      let rawHeaders = undefined;
      if (init !== undefined && init !== null) {
        if (init.status !== undefined) {
          status = Number(init.status);
          if (!Number.isInteger(status) || status < 200 || status > 599) {
            throw new RangeError(`Invalid HTTP status code: ${status}`);
          }
        }
        if (init.statusText !== undefined) {
          statusText = String(init.statusText);
        }
        rawHeaders = init.headers;
      }
      if (body != null && (status === 204 || status === 205 || status === 304)) {
        throw new TypeError("Response status does not allow a body");
      }
      this.status = status;
      this.statusText = statusText;
      this.ok = status >= 200 && status <= 299;
      if (rawHeaders === undefined || rawHeaders === null) {
        this._headers = null;
        this._flatHeaders = null;
      } else if (rawHeaders instanceof Headers) {
        this._headers = new Headers(rawHeaders);
        this._flatHeaders = null;
      } else {
        this._headers = null;
        this._flatHeaders = snapshotHeadersFlat(rawHeaders);
      }
      this._stream = null;
      this._bodyStream = null;
      if (body === undefined || body === null) {
        this._hasBody = false;
        this._strBody = null;
        this._bytes = EMPTY_BYTES;
      } else if (typeof body === "string") {
        this._hasBody = true;
        this._strBody = body;
        this._bytes = null;
      } else if (body instanceof ReadableStream) {
        this._hasBody = true;
        this._strBody = null;
        this._bytes = null;
        this._stream = checkStream(body);
      } else if (body instanceof FormData) {
        const serialized = serializeMultipart(body);
        this._hasBody = true;
        this._strBody = null;
        this._bytes = serialized.body;
        ensureDefaultContentType(this, serialized.contentType);
      } else if (body instanceof Blob) {
        this._hasBody = true;
        this._strBody = null;
        this._bytes = new Uint8Array(body._bytes);
        if (body.type) {
          ensureDefaultContentType(this, body.type);
        }
      } else {
        this._hasBody = true;
        this._strBody = null;
        this._bytes = bodyToBytes(body);
      }
      this._used = false;
    }

    get headers() {
      if (this._headers === null) {
        const flat = this._flatHeaders;
        this._flatHeaders = null;
        this._headers = new Headers(INTERNAL_FLAT_HEADERS, flat);
      }
      return this._headers;
    }

    get bodyUsed() {
      return bodyUsed(this);
    }

    get body() {
      if (!this._hasBody) {
        return null;
      }
      if (this._stream !== null) {
        return this._stream;
      }
      if (this._bodyStream === null) {
        this._bodyStream = makeBodyStream(this);
      }
      return this._bodyStream;
    }

    _ensureBytes() {
      if (this._bytes === null) {
        this._bytes = this._strBody !== null ? utf8Encode(this._strBody) : EMPTY_BYTES;
      }
      return this._bytes;
    }

    async text() {
      if (this._stream === null && this._bodyStream === null && this._strBody !== null) {
        checkBody(this);
        this._used = true;
        return this._strBody;
      }
      return utf8Decode(await consumeBody(this));
    }

    async json() {
      const raw = await this.text();
      return JSON.parse(raw);
    }

    async bytes() {
      return new Uint8Array(await consumeBody(this));
    }

    async arrayBuffer() {
      const b = await this.bytes();
      return b.buffer;
    }

    async blob() {
      const bytes = await this.bytes();
      const ct = this.headers.get("content-type") || "";
      return new Blob([bytes], { type: ct });
    }

    async formData() {
      const bytes = await this.bytes();
      const ct = this.headers.get("content-type") || "";
      return parseBodyFormData(bytes, ct);
    }

    clone() {
      checkBody(this);
      let bodyCopy;
      if (!this._hasBody) {
        bodyCopy = null;
      } else if (this._stream !== null) {
        const [b1, b2] = this._stream.tee();
        this._stream = b1;
        bodyCopy = b2;
      } else if (this._strBody !== null) {
        bodyCopy = this._strBody;
      } else {
        bodyCopy = new Uint8Array(this._ensureBytes());
      }
      return new Response(bodyCopy, {
        status: this.status,
        statusText: this.statusText,
        headers: this.headers,
      });
    }

    static json(data, init) {
      const hasHeaders =
        init !== undefined &&
        init !== null &&
        init.headers !== undefined &&
        init.headers !== null;
      if (!hasHeaders) {
        const res = new Response(JSON.stringify(data), init);
        res._flatHeaders = ["content-type", "application/json"];
        return res;
      }
      const headers = new Headers(init.headers);
      if (!headers.has("content-type")) {
        headers.set("content-type", "application/json");
      }
      return new Response(JSON.stringify(data), {
        status: init.status,
        statusText: init.statusText,
        headers,
      });
    }

    static redirect(url, status = 302) {
      if (![301, 302, 303, 307, 308].includes(status)) {
        throw new RangeError(`Invalid redirect status: ${status}`);
      }
      const parsed = urlParse(String(url));
      return new Response(null, {
        status,
        headers: { location: parsed[0] },
      });
    }
  }

  class Request {
    constructor(input, init, _inMethod, _inReqId, _inBody) {
      this._stream = null;
      this._bodyStream = null;
      if (input === INTERNAL_INCOMING) {
        this.url = init;
        this.method = _inMethod;
        this._headers = null;
        this._reqId = _inReqId;
        this._rawHeaders = undefined;
        if (_inBody !== null) {
          this._hasBody = true;
          this._bytes = _inBody;
        } else {
          this._hasBody = false;
          this._bytes = EMPTY_BYTES;
        }
        this._used = false;
        this.signal = null;
        return;
      }
      if (init === undefined) init = {};

      const isReq = input instanceof Request;
      const rawUrl = isReq ? input.url : input instanceof URL ? input.href : String(input);
      this.url = urlParse(rawUrl)[0];

      const method = init.method !== undefined ? init.method : isReq ? input.method : "GET";
      this.method = String(method).toUpperCase();

      this._headers = new Headers(
        init.headers !== undefined ? init.headers : isReq ? input.headers : undefined
      );
      this._reqId = null;
      this._rawHeaders = undefined;

      const rawSignal = init.signal !== undefined ? init.signal : isReq ? input.signal : null;
      if (rawSignal !== null && rawSignal !== undefined && !(rawSignal instanceof AbortSignal)) {
        throw new TypeError("Failed to construct 'Request': member signal is not an AbortSignal.");
      }
      this.signal = rawSignal || null;

      const hasExplicitBody = init.body !== undefined && init.body !== null;
      if ((this.method === "GET" || this.method === "HEAD") && (hasExplicitBody || (isReq && input._hasBody))) {
        throw new TypeError("Request with GET/HEAD method cannot have body.");
      }

      if (hasExplicitBody) {
        if (init.body instanceof ReadableStream) {
          this._hasBody = true;
          this._stream = checkStream(init.body);
          this._bytes = null;
        } else if (init.body instanceof FormData) {
          const serialized = serializeMultipart(init.body);
          this._hasBody = true;
          this._bytes = serialized.body;
          ensureDefaultContentType(this, serialized.contentType);
        } else if (init.body instanceof Blob) {
          this._hasBody = true;
          this._bytes = new Uint8Array(init.body._bytes);
          if (init.body.type) {
            ensureDefaultContentType(this, init.body.type);
          }
        } else {
          this._hasBody = true;
          this._bytes = bodyToBytes(init.body);
        }
      } else if (isReq && input._hasBody) {
        this._hasBody = true;
        checkBody(input);
        if (input._stream || input._bodyStream) {
          const reader = input.body.getReader();
          this._stream = new ReadableStream({
            async pull(controller) {
              const part = await reader.read();
              if (part.done) controller.close();
              else controller.enqueue(part.value);
            },
            cancel(reason) { return reader.cancel(reason); },
          }, {highWaterMark: 0});
          this._bytes = null;
        } else {
          this._bytes = input._bytes;
        }
        input._used = true;
      } else {
        this._hasBody = false;
        this._bytes = EMPTY_BYTES;
      }
      this._used = false;
    }

    get headers() {
      if (this._headers === null) {
        let flat = null;
        if (this._reqId !== null) {
          flat = httpRequestHeaders(this._reqId);
          this._reqId = null;
        } else if (this._rawFlatHeaders !== undefined) {
          flat = this._rawFlatHeaders;
          this._rawFlatHeaders = undefined;
        } else if (this._rawHeaders !== undefined) {
          this._headers = new Headers(this._rawHeaders);
          this._rawHeaders = undefined;
          return this._headers;
        }
        this._headers = new Headers(INTERNAL_FLAT_HEADERS, flat);
      }
      return this._headers;
    }

    async text() {
      return utf8Decode(await consumeBody(this));
    }

    get bodyUsed() {
      return bodyUsed(this);
    }

    get body() {
      if (!this._hasBody) {
        return null;
      }
      if (this._stream) return this._stream;
      if (!this._bodyStream) {
        this._bodyStream = makeBodyStream(this);
      }
      return this._bodyStream;
    }

    _ensureBytes() {
      return this._bytes;
    }

    async json() {
      const raw = await this.text();
      return JSON.parse(raw);
    }

    async bytes() {
      return new Uint8Array(await consumeBody(this));
    }

    async arrayBuffer() {
      const b = await this.bytes();
      return b.buffer;
    }

    async blob() {
      const bytes = await this.bytes();
      const ct = this.headers.get("content-type") || "";
      return new Blob([bytes], { type: ct });
    }

    async formData() {
      const bytes = await this.bytes();
      const ct = this.headers.get("content-type") || "";
      return parseBodyFormData(bytes, ct);
    }

    clone() {
      checkBody(this);
      if (this._stream) {
        const [left, right] = this._stream.tee();
        this._stream = left;
        return new Request(this, {body: right});
      }
      return new Request(this, {body: this._hasBody ? this._bytes : null});
    }
  }

  const INTERNAL_INCOMING = Symbol("zia.incoming");
  const INTERNAL_FLAT_HEADERS = Symbol("zia.flatHeaders");
  Request._fromIncoming = function (url, method, reqId, body) {
    return new Request(INTERNAL_INCOMING, url, method, reqId, body);
  };
  Request._detachIncoming = function (req) {
    if (req._reqId !== null && req._headers === null) {
      req._rawFlatHeaders = httpRequestHeaders(req._reqId);
      req._reqId = null;
    }
  };

  globalThis.TextEncoder = TextEncoder;
  globalThis.TextDecoder = TextDecoder;
  globalThis.URLSearchParams = URLSearchParams;
  globalThis.URL = URL;
  globalThis.Headers = Headers;
  globalThis.Response = Response;
  globalThis.Request = Request;
})();
