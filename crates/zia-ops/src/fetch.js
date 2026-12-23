(() => {
  const nativeFetch = globalThis.__ziaFetch;
  delete globalThis.__ziaFetch;

  globalThis.fetch = async function fetch(input, init = {}) {
    const req = new Request(input, init);
    const pairs = [];
    req.headers.forEach((v, k) => pairs.push([k, v]));
    const body = req._hasBody ? await req.bytes() : new Uint8Array(0);
    const raw = await nativeFetch(req.url, req.method, pairs, body);
    return new Response(raw.body.length > 0 ? raw.body : null, {
      status: raw.status,
      statusText: raw.statusText,
      headers: raw.headers,
    });
  };
})();
