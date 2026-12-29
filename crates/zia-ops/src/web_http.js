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

  class TextDecoder {
    constructor(label = "utf-8") {
      this.encoding = String(label).toLowerCase();
    }
    decode(input) {
      if (input === undefined || input === null) {
        return "";
      }
      return utf8Decode(input);
    }
  }

  function encodeQueryComponent(value) {
    return encodeURIComponent(String(value)).replace(/%20/g, "+");
  }

  function decodeQueryComponent(value) {
    return decodeURIComponent(String(value).replace(/\+/g, " "));
  }

  class URLSearchParams {
    constructor(init = "", onChange = null) {
      this._pairs = [];
      this._onChange = onChange;

      if (init instanceof URLSearchParams) {
        for (const [k, v] of init._pairs) {
          this._pairs.push([k, v]);
        }
      } else if (Array.isArray(init)) {
        for (const entry of init) {
          if (!Array.isArray(entry) || entry.length !== 2) {
            throw new TypeError("URLSearchParams sequence entry must have 2 elements");
          }
          this._pairs.push([String(entry[0]), String(entry[1])]);
        }
      } else if (init && typeof init === "object") {
        for (const key of Object.keys(init)) {
          this._pairs.push([String(key), String(init[key])]);
        }
      } else {
        let query = String(init);
        if (query.startsWith("?")) {
          query = query.slice(1);
        }
        if (query.length > 0) {
          for (const part of query.split("&")) {
            if (!part) continue;
            const eq = part.indexOf("=");
            if (eq === -1) {
              this._pairs.push([decodeQueryComponent(part), ""]);
            } else {
              this._pairs.push([
                decodeQueryComponent(part.slice(0, eq)),
                decodeQueryComponent(part.slice(eq + 1)),
              ]);
            }
          }
        }
      }
    }

    _notify() {
      if (this._onChange) {
        this._onChange(this.toString());
      }
    }

    get size() {
      return this._pairs.length;
    }

    append(name, value) {
      this._pairs.push([String(name), String(value)]);
      this._notify();
    }

    delete(name) {
      const target = String(name);
      this._pairs = this._pairs.filter(([k]) => k !== target);
      this._notify();
    }

    get(name) {
      const target = String(name);
      for (const [k, v] of this._pairs) {
        if (k === target) return v;
      }
      return null;
    }

    getAll(name) {
      const target = String(name);
      const out = [];
      for (const [k, v] of this._pairs) {
        if (k === target) out.push(v);
      }
      return out;
    }

    has(name) {
      const target = String(name);
      return this._pairs.some(([k]) => k === target);
    }

    set(name, value) {
      const target = String(name);
      const val = String(value);
      let replaced = false;
      const next = [];
      for (const [k, v] of this._pairs) {
        if (k === target) {
          if (!replaced) {
            next.push([target, val]);
            replaced = true;
          }
        } else {
          next.push([k, v]);
        }
      }
      if (!replaced) {
        next.push([target, val]);
      }
      this._pairs = next;
      this._notify();
    }

    sort() {
      this._pairs.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
      this._notify();
    }

    entries() {
      return this._pairs.map(([k, v]) => [k, v])[Symbol.iterator]();
    }

    keys() {
      return this._pairs.map(([k]) => k)[Symbol.iterator]();
    }

    values() {
      return this._pairs.map(([, v]) => v)[Symbol.iterator]();
    }

    forEach(callback, thisArg) {
      for (const [k, v] of this._pairs) {
        callback.call(thisArg, v, k, this);
      }
    }

    [Symbol.iterator]() {
      return this.entries();
    }

    toString() {
      return this._pairs
        .map(([k, v]) => `${encodeQueryComponent(k)}=${encodeQueryComponent(v)}`)
        .join("&");
    }
  }

  class URL {
    constructor(input, base) {
      const parsed =
        base === undefined ? urlParse(String(input)) : urlParse(String(input), String(base));
      this.href = parsed.href;
      this.origin = parsed.origin;
      this.protocol = parsed.protocol;
      this.username = parsed.username;
      this.password = parsed.password;
      this.host = parsed.host;
      this.hostname = parsed.hostname;
      this.port = parsed.port;
      this.pathname = parsed.pathname;
      this.search = parsed.search;
      this.hash = parsed.hash;
      this.searchParams = new URLSearchParams(parsed.search, (qs) => {
        this.search = qs ? `?${qs}` : "";
        const updated = urlParse(
          `${this.protocol}//${this.username}${this.password ? ":" + this.password : ""}${this.username || this.password ? "@" : ""}${this.host}${this.pathname}${this.search}${this.hash}`
        );
        this.href = updated.href;
      });
    }

    toString() {
      return this.href;
    }

    toJSON() {
      return this.href;
    }
  }

  class Headers {
    constructor(init) {
      this._map = new Map();
      this._setCookies = null;
      if (init instanceof Headers) {
        for (const [k, v] of init._map.entries()) {
          this._map.set(k, v);
        }
        if (init._setCookies !== null && init._setCookies.length > 0) {
          this._setCookies = init._setCookies.slice();
        }
      } else if (Array.isArray(init)) {
        for (const pair of init) {
          if (!Array.isArray(pair) || pair.length !== 2) {
            throw new TypeError("Headers sequence entry must have 2 elements");
          }
          this.append(pair[0], pair[1]);
        }
      } else if (init && typeof init === "object") {
        for (const key of Object.keys(init)) {
          this.append(key, init[key]);
        }
      }
    }

    append(name, value) {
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
      if (this._map.has(key)) {
        this._map.set(key, `${this._map.get(key)}, ${val}`);
      } else {
        this._map.set(key, val);
      }
    }

    delete(name) {
      const key = String(name).toLowerCase();
      if (key === "set-cookie") {
        this._setCookies = null;
        return;
      }
      this._map.delete(key);
    }

    get(name) {
      const key = String(name).toLowerCase();
      if (key === "set-cookie") {
        return this._setCookies !== null && this._setCookies.length > 0
          ? this._setCookies.join(", ")
          : null;
      }
      return this._map.has(key) ? this._map.get(key) : null;
    }

    getSetCookie() {
      return this._setCookies !== null ? this._setCookies.slice() : [];
    }

    has(name) {
      const key = String(name).toLowerCase();
      if (key === "set-cookie") {
        return this._setCookies !== null && this._setCookies.length > 0;
      }
      return this._map.has(key);
    }

    set(name, value) {
      const key = String(name).toLowerCase();
      const val = String(value);
      if (key === "set-cookie") {
        this._setCookies = [val];
        return;
      }
      this._map.set(key, val);
    }

    entries() {
      if (this._setCookies === null || this._setCookies.length === 0) {
        return this._map.entries();
      }
      const out = [];
      for (const pair of this._map.entries()) {
        out.push(pair);
      }
      for (let i = 0; i < this._setCookies.length; i++) {
        out.push(["set-cookie", this._setCookies[i]]);
      }
      return out[Symbol.iterator]();
    }

    keys() {
      if (this._setCookies === null || this._setCookies.length === 0) {
        return this._map.keys();
      }
      const out = [];
      for (const k of this._map.keys()) {
        out.push(k);
      }
      for (let i = 0; i < this._setCookies.length; i++) {
        out.push("set-cookie");
      }
      return out[Symbol.iterator]();
    }

    values() {
      if (this._setCookies === null || this._setCookies.length === 0) {
        return this._map.values();
      }
      const out = [];
      for (const v of this._map.values()) {
        out.push(v);
      }
      for (let i = 0; i < this._setCookies.length; i++) {
        out.push(this._setCookies[i]);
      }
      return out[Symbol.iterator]();
    }

    forEach(callback, thisArg) {
      for (const [k, v] of this._map.entries()) {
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

  function appendFlatHeader(flat, name, value) {
    const key = String(name).toLowerCase();
    const val = String(value);
    if (key !== "set-cookie") {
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
      const keys = Object.keys(init);
      if (keys.length === 0) return null;
      const flat = [];
      for (let i = 0; i < keys.length; i++) {
        const k = keys[i];
        appendFlatHeader(flat, k, init[k]);
      }
      return flat.length > 0 ? flat : null;
    }
    return null;
  }

  function bodyToBytes(body) {
    if (body === undefined || body === null) {
      return EMPTY_BYTES;
    }
    if (body instanceof Uint8Array) {
      return new Uint8Array(body);
    }
    if (body instanceof URLSearchParams) {
      return utf8Encode(body.toString());
    }
    return utf8Encode(String(body));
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
      if (body === undefined || body === null) {
        this._hasBody = false;
        this._strBody = null;
        this._bytes = EMPTY_BYTES;
      } else if (typeof body === "string") {
        this._hasBody = true;
        this._strBody = body;
        this._bytes = null;
      } else {
        this._hasBody = true;
        this._strBody = null;
        this._bytes = bodyToBytes(body);
      }
      this.bodyUsed = false;
    }

    get headers() {
      if (this._headers === null) {
        const h = new Headers();
        const flat = this._flatHeaders;
        if (flat !== null) {
          for (let i = 0; i < flat.length; i += 2) {
            h.append(flat[i], flat[i + 1]);
          }
          this._flatHeaders = null;
        }
        this._headers = h;
      }
      return this._headers;
    }

    _ensureBytes() {
      if (this._bytes === null) {
        this._bytes = this._strBody !== null ? utf8Encode(this._strBody) : EMPTY_BYTES;
      }
      return this._bytes;
    }

    async text() {
      this.bodyUsed = true;
      if (this._strBody !== null) {
        return this._strBody;
      }
      return utf8Decode(this._ensureBytes());
    }

    async json() {
      const raw = await this.text();
      return JSON.parse(raw);
    }

    async bytes() {
      this.bodyUsed = true;
      return new Uint8Array(this._ensureBytes());
    }

    async arrayBuffer() {
      const b = await this.bytes();
      return b.buffer;
    }

    clone() {
      const bodyCopy = !this._hasBody
        ? null
        : this._strBody !== null
        ? this._strBody
        : new Uint8Array(this._ensureBytes());
      return new Response(bodyCopy, {
        status: this.status,
        statusText: this.statusText,
        headers: this.headers,
      });
    }

    static json(data, init = {}) {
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
        headers: { location: parsed.href },
      });
    }
  }

  class Request {
    constructor(input, init, _inMethod, _inReqId, _inBody) {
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
        this.bodyUsed = false;
        return;
      }
      if (init === undefined) init = {};

      const isReq = input instanceof Request;
      const rawUrl = isReq ? input.url : input instanceof URL ? input.href : String(input);
      this.url = urlParse(rawUrl).href;

      const method = init.method !== undefined ? init.method : isReq ? input.method : "GET";
      this.method = String(method).toUpperCase();

      this._headers = new Headers(
        init.headers !== undefined ? init.headers : isReq ? input.headers : undefined
      );
      this._reqId = null;
      this._rawHeaders = undefined;

      const hasExplicitBody = init.body !== undefined && init.body !== null;
      if ((this.method === "GET" || this.method === "HEAD") && hasExplicitBody) {
        throw new TypeError("Request with GET/HEAD method cannot have body.");
      }

      if (hasExplicitBody) {
        this._hasBody = true;
        this._bytes = bodyToBytes(init.body);
      } else if (isReq && input._hasBody) {
        this._hasBody = true;
        this._bytes = new Uint8Array(input._bytes);
      } else {
        this._hasBody = false;
        this._bytes = EMPTY_BYTES;
      }
      this.bodyUsed = false;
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
        }
        const h = new Headers();
        if (flat !== null) {
          for (let i = 0; i < flat.length; i += 2) {
            h.append(flat[i], flat[i + 1]);
          }
        } else if (this._rawHeaders !== undefined) {
          this._headers = new Headers(this._rawHeaders);
          this._rawHeaders = undefined;
          return this._headers;
        }
        this._headers = h;
      }
      return this._headers;
    }

    async text() {
      this.bodyUsed = true;
      return utf8Decode(this._bytes);
    }

    async json() {
      const raw = await this.text();
      return JSON.parse(raw);
    }

    async bytes() {
      this.bodyUsed = true;
      return new Uint8Array(this._bytes);
    }

    async arrayBuffer() {
      const b = await this.bytes();
      return b.buffer;
    }

    clone() {
      return new Request(this);
    }
  }

  const INTERNAL_INCOMING = Symbol("zia.incoming");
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
