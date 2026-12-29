(() => {
  const httpStart = globalThis.__ziaHttpStart;
  const httpClose = globalThis.__ziaHttpClose;
  const httpReply = globalThis.__ziaHttpReply;
  const httpFail = globalThis.__ziaHttpFail;
  const makeIncomingRequest = Request._fromIncoming;

  delete globalThis.__ziaHttpStart;
  delete globalThis.__ziaHttpClose;
  delete globalThis.__ziaHttpReply;
  delete globalThis.__ziaHttpFail;
  delete Request._fromIncoming;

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
      const m = res._headers._map;
      if (m.size === 0) return null;
      const flat = [];
      for (const [k, v] of m) {
        flat.push(k, v);
      }
      return flat;
    }
    return res._flatHeaders;
  }

  function sendResponse(requestId, res) {
    if (!(res instanceof Response)) {
      httpFail(requestId, "Zia.serve handler must return a Response");
      return;
    }
    const flatHeaders = extractFlatHeaders(res);
    const body = res._strBody !== null ? res._strBody : res._bytes;
    res.bodyUsed = true;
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
        sendResponse(requestId, out);
      } else {
        Promise.resolve(out).then(
          (res) => sendResponse(requestId, res),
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
