(() => {
  const nativeFetchStream = globalThis.__ziaFetchStream;
  const nativeFetchReadChunk = globalThis.__ziaFetchReadChunk;
  const nativeFetchClose = globalThis.__ziaFetchClose;
  const nativeFetchCancel = globalThis.__ziaFetchCancel;
  const subscribeAbort = globalThis.__ziaSubscribeAbort;
  delete globalThis.__ziaSubscribeAbort;
  delete globalThis.__ziaFetchStream;
  delete globalThis.__ziaFetchReadChunk;
  delete globalThis.__ziaFetchClose;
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

    const handle = nativeFetchStream(req.url, req.method, pairs, body);
    const fetchId = handle[0];
    const reqPromise = handle[1];

    let headersSettled = false;
    let bodyDone = false;
    let activeController = null;
    let unsubscribe = () => {};

    const onAbort = () => {
      nativeFetchCancel(fetchId);
      if (headersSettled && !bodyDone) {
        bodyDone = true;
        unsubscribe();
        if (activeController) {
          try {
            activeController.error(signal.reason);
          } catch (_) {}
        }
      }
    };

    const raw = await new Promise((resolve, reject) => {
      let rejected = false;
      const abortBeforeHeaders = () => {
        if (headersSettled || rejected) return;
        rejected = true;
        nativeFetchCancel(fetchId);
        reject(signal.reason);
      };
      unsubscribe = signal ? subscribeAbort(signal, () => {
        if (!headersSettled) {
          abortBeforeHeaders();
        } else {
          onAbort();
        }
      }) : () => {};
      reqPromise.then(
        (res) => {
          if (rejected) {
            nativeFetchClose(fetchId);
            unsubscribe();
            return;
          }
          headersSettled = true;
          resolve(res);
        },
        (err) => {
          unsubscribe();
          if (rejected) return;
          rejected = true;
          reject(err);
        }
      );
    });

    if (raw.bodyId === null || raw.bodyId === undefined) {
      bodyDone = true;
      unsubscribe();
      return new Response(null, {
        status: raw.status,
        statusText: raw.statusText,
        headers: raw.headers,
      });
    }

    const stream = new ReadableStream(
      {
        start(controller) {
          activeController = controller;
          if (signal && signal.aborted) {
            bodyDone = true;
            unsubscribe();
            nativeFetchCancel(fetchId);
            controller.error(signal.reason);
          }
        },
        async pull(controller) {
          if (bodyDone) return;
          try {
            const chunk = await nativeFetchReadChunk(fetchId);
            if (bodyDone) return;
            if (chunk === null) {
              bodyDone = true;
              unsubscribe();
              controller.close();
              return;
            }
            if (chunk.byteLength > 0) {
              controller.enqueue(chunk);
            }
          } catch (err) {
            if (bodyDone) return;
            bodyDone = true;
            unsubscribe();
            controller.error(signal && signal.aborted ? signal.reason : err);
          }
        },
        cancel() {
          if (bodyDone) return;
          bodyDone = true;
          unsubscribe();
          nativeFetchClose(fetchId);
        },
      },
      { highWaterMark: 0 }
    );

    return new Response(stream, {
      status: raw.status,
      statusText: raw.statusText,
      headers: raw.headers,
    });
  };
})();
