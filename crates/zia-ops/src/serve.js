(() => {
  const httpStart = globalThis.__ziaHttpStart;
  const httpClose = globalThis.__ziaHttpClose;
  const httpReply = globalThis.__ziaHttpReply;
  const httpFail = globalThis.__ziaHttpFail;
  const httpStreamStart = globalThis.__ziaHttpStreamStart;
  const httpStreamChunk = globalThis.__ziaHttpStreamChunk;
  const httpStreamClose = globalThis.__ziaHttpStreamClose;
  const httpStreamAbort = globalThis.__ziaHttpStreamAbort;
  const makeIncomingRequest = Request._fromIncoming;
  const detachIncomingHeaders = Request._detachIncoming;
  const wsUpgradeHook = globalThis.__ziaWsUpgradeHook;

  delete globalThis.__ziaHttpStart;
  delete globalThis.__ziaHttpClose;
  delete globalThis.__ziaHttpReply;
  delete globalThis.__ziaHttpFail;
  delete globalThis.__ziaHttpStreamStart;
  delete globalThis.__ziaHttpStreamChunk;
  delete globalThis.__ziaHttpStreamClose;
  delete globalThis.__ziaHttpStreamAbort;
  delete globalThis.__ziaWsUpgradeHook;
  delete Request._fromIncoming;
  delete Request._detachIncoming;

  globalThis.Zia.serve = function serve(optionsOrHandler, maybeHandler) {
    let options = {};
    let handler = maybeHandler;
    if (typeof optionsOrHandler === "function") {
      handler = optionsOrHandler;
    } else if (optionsOrHandler && typeof optionsOrHandler === "object") {
      options = optionsOrHandler;
    }

    if (typeof handler !== "function") {
      throw new TypeError("Zia.serve requires a handler function");
    }

    const hostname = options.hostname === undefined ? "127.0.0.1" : String(options.hostname);
    const port = options.port === undefined ? 8000 : Number(options.port);
    if (!Number.isInteger(port) || port < 0 || port > 65535) {
      throw new RangeError(`Invalid port: ${port}`);
    }

    const hasCert = options.cert !== undefined && options.cert !== null;
    const hasKey = options.key !== undefined && options.key !== null;
    if (hasCert !== hasKey) {
      throw new TypeError("Zia.serve TLS requires both cert and key");
    }
    const cert = hasCert ? String(options.cert) : undefined;
    const key = hasKey ? String(options.key) : undefined;

    const info = httpStart(hostname, port, handler, cert, key);
    return {
      hostname: info.hostname,
      port: info.port,
      close() {
        httpClose(info.id);
      },
    };
  };

  function extractFlatHeaders(res) {
    if (res._headers !== null) {
      if (res._headers._map === null) {
        return res._headers._rawFlat;
      }
      const m = res._headers._map;
      const sc = res._headers._setCookies;
      if (m.size === 0 && (sc === null || sc.length === 0)) return null;
      const flat = [];
      for (const [k, v] of m) {
        flat.push(k, v);
      }
      if (sc !== null) {
        for (let i = 0; i < sc.length; i++) {
          flat.push("set-cookie", sc[i]);
        }
      }
      return flat;
    }
    return res._flatHeaders;
  }

  let sharedEncoder = null;

  function toStreamBytes(chunk) {
    if (chunk instanceof Uint8Array) return chunk;
    if (ArrayBuffer.isView(chunk)) {
      return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    }
    if (chunk instanceof ArrayBuffer) {
      return new Uint8Array(chunk);
    }
    if (sharedEncoder === null) {
      sharedEncoder = new TextEncoder();
    }
    return sharedEncoder.encode(typeof chunk === "string" ? chunk : String(chunk));
  }

  async function pumpStream(requestId, stream) {
    let reader;
    try {
      reader = stream.getReader();
    } catch (_) {
      httpStreamAbort(requestId);
      return;
    }
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) {
          httpStreamClose(requestId);
          return;
        }
        if (value === undefined || value === null) continue;
        const bytes = toStreamBytes(value);
        if (bytes.byteLength === 0) continue;
        // Bound the native queue independently of the application stream's chunk size.
        for (let offset = 0; offset < bytes.byteLength; offset += 65536) {
          const part = bytes.subarray(offset, Math.min(offset + 65536, bytes.byteLength));
          const admission = httpStreamChunk(requestId, part);
          const accepted = typeof admission === "boolean" ? admission : await admission;
          if (!accepted) {
            httpStreamAbort(requestId);
            try {
              await reader.cancel();
            } catch (_) {}
            return;
          }
        }
      }
    } catch (_) {
      httpStreamAbort(requestId);
    } finally {
      try {
        reader.releaseLock();
      } catch (_) {}
    }
  }

  function sendResponse(requestId, req, res) {
    if (!(res instanceof Response)) {
      httpFail(requestId, "Zia.serve handler must return a Response");
      return;
    }
    detachIncomingHeaders(req);
    const upgradeInfo = wsUpgradeHook ? res[wsUpgradeHook.token] : undefined;
    if (upgradeInfo !== undefined) {
      if (!wsUpgradeHook.start(requestId, upgradeInfo)) {
        httpFail(requestId, "Failed to upgrade WebSocket connection");
      }
      return;
    }
    if (res.bodyUsed || (res._stream && res._stream.locked) ||
        (res._bodyStream && res._bodyStream.locked)) {
      httpFail(requestId, "Response body is already used or locked");
      return;
    }
    const flatHeaders = extractFlatHeaders(res);
    if (res._stream !== null) {
      const stream = res._stream;
      res._used = res._hasBody;
      if (!httpStreamStart(requestId, res.status, res.statusText || "", flatHeaders)) {
        return;
      }
      pumpStream(requestId, stream);
      return;
    }
    const body = res._strBody !== null ? res._strBody : res._bytes;
    res._used = res._hasBody;
    httpReply(requestId, res.status, res.statusText || "", flatHeaders, body);
  }

  return function dispatchHttp(requestId, handler, fullUrl, method, bodyBytes) {
    try {
      const req = makeIncomingRequest(
        fullUrl,
        method,
        requestId,
        bodyBytes !== null && method !== "GET" && method !== "HEAD" ? bodyBytes : null
      );
      const out = handler(req);
      if (out instanceof Response) {
        sendResponse(requestId, req, out);
      } else {
        Promise.resolve(out).then(
          (res) => sendResponse(requestId, req, res),
          (err) => {
            const msg = err && err.message ? String(err.message) : String(err);
            httpFail(requestId, msg);
          }
        );
      }
    } catch (err) {
      const msg = err && err.message ? String(err.message) : String(err);
      httpFail(requestId, msg);
    }
  };
})();
