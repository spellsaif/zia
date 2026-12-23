(() => {
  const httpStart = globalThis.__ziaHttpStart;
  const httpClose = globalThis.__ziaHttpClose;
  const httpReply = globalThis.__ziaHttpReply;
  const httpFail = globalThis.__ziaHttpFail;

  delete globalThis.__ziaHttpStart;
  delete globalThis.__ziaHttpClose;
  delete globalThis.__ziaHttpReply;
  delete globalThis.__ziaHttpFail;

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

  return function dispatchHttp(requestId, handler, fullUrl, method, headersObj, bodyBytes) {
    const fail = (err) => {
      const msg = err && err.message ? String(err.message) : String(err);
      httpFail(requestId, msg);
    };

    try {
      const init = { method, headers: headersObj };
      if (bodyBytes !== null && method !== "GET" && method !== "HEAD") {
        init.body = bodyBytes;
      }
      const req = new Request(fullUrl, init);
      Promise.resolve(handler(req)).then(async (res) => {
        if (!(res instanceof Response)) {
          httpFail(requestId, "Zia.serve handler must return a Response");
          return;
        }
        const pairs = [];
        res.headers.forEach((v, k) => pairs.push([k, v]));
        const body = await res.bytes();
        httpReply(requestId, res.status, res.statusText || "", pairs, body);
      }, fail);
    } catch (err) {
      fail(err);
    }
  };
})();
