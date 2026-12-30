(() => {
  const nativeFetch = globalThis.__ziaFetch;
  const nativeFetchCancel = globalThis.__ziaFetchCancel;
  delete globalThis.__ziaFetch;
  delete globalThis.__ziaFetchCancel;

  globalThis.fetch = async function fetch(input, init = {}) {
    const req = new Request(input, init);
    const signal =
      init !== null && typeof init === "object" && init.signal !== undefined
        ? init.signal
        : req.signal;

    if (signal !== null && signal !== undefined && !(signal instanceof AbortSignal)) {
      throw new TypeError("fetch signal must be an AbortSignal");
    }
    if (signal && signal.aborted) {
      throw signal.reason;
    }

    const pairs = [];
    req.headers.forEach((v, k) => pairs.push([k, v]));
    const body = req._hasBody ? await req.bytes() : new Uint8Array(0);
    if (signal && signal.aborted) {
      throw signal.reason;
    }

    const handle = nativeFetch(req.url, req.method, pairs, body);
    const fetchId = handle[0];
    const reqPromise = handle[1];

    const raw = await new Promise((resolve, reject) => {
      let settled = false;
      const onAbort = () => {
        if (settled) return;
        settled = true;
        nativeFetchCancel(fetchId);
        reject(signal.reason);
      };
      if (signal) {
        signal.addEventListener("abort", onAbort, { once: true });
      }
      reqPromise.then(
        (res) => {
          if (signal) signal.removeEventListener("abort", onAbort);
          if (settled) return;
          settled = true;
          resolve(res);
        },
        (err) => {
          if (signal) signal.removeEventListener("abort", onAbort);
          if (settled) return;
          settled = true;
          reject(err);
        }
      );
    });

    return new Response(raw.body.length > 0 ? raw.body : null, {
      status: raw.status,
      statusText: raw.statusText,
      headers: raw.headers,
    });
  };
})();
