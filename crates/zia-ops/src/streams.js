(() => {
  const INTERNAL_BODY_OWNER = Symbol("zia.bodyOwner");

  function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  class ReadableStreamDefaultController {
    constructor(stream) {
      this._stream = stream;
    }

    get desiredSize() {
      const s = this._stream;
      if (s._state === "errored") return null;
      if (s._state === "closed") return 0;
      return s._highWaterMark - s._queueSize;
    }

    enqueue(chunk) {
      const s = this._stream;
      if (s._closeRequested || s._state !== "readable") {
        throw new TypeError("Cannot enqueue into a closed or errored ReadableStream");
      }
      const size = s._sizeFn ? Number(s._sizeFn(chunk)) : 1;
      if (s._readRequests.length > 0) {
        const req = s._readRequests.shift();
        req.resolve({ value: chunk, done: false });
      } else {
        s._queue.push({ value: chunk, size });
        s._queueSize += size;
      }
      s._callPullIfNeeded();
    }

    close() {
      const s = this._stream;
      if (s._closeRequested || s._state !== "readable") {
        throw new TypeError("Cannot close a closed or errored ReadableStream");
      }
      s._closeRequested = true;
      if (s._queue.length === 0) {
        s._finishClose();
      }
    }

    error(reason) {
      this._stream._errorStream(reason);
    }
  }

  class ReadableStreamDefaultReader {
    constructor(stream) {
      if (!(stream instanceof ReadableStream)) {
        throw new TypeError("ReadableStreamDefaultReader requires a ReadableStream");
      }
      if (stream.locked) {
        throw new TypeError("ReadableStream is already locked to a reader");
      }
      this._stream = stream;
      this._closedDeferred = createDeferred();
      stream._reader = this;
      if (stream._state === "closed") {
        this._closedDeferred.resolve(undefined);
      } else if (stream._state === "errored") {
        this._closedDeferred.reject(stream._storedError);
      }
    }

    get closed() {
      return this._closedDeferred.promise;
    }

    read() {
      const s = this._stream;
      if (s === null) {
        return Promise.reject(new TypeError("Reader has released its lock"));
      }
      s._disturbed = true;
      if (s._state === "errored") {
        return Promise.reject(s._storedError);
      }
      if (s._queue.length > 0) {
        const entry = s._queue.shift();
        s._queueSize -= entry.size;
        if (s._closeRequested && s._queue.length === 0) {
          s._finishClose();
        } else {
          s._callPullIfNeeded();
        }
        return Promise.resolve({ value: entry.value, done: false });
      }
      if (s._state === "closed") {
        return Promise.resolve({ value: undefined, done: true });
      }
      const d = createDeferred();
      s._readRequests.push(d);
      s._callPullIfNeeded();
      return d.promise;
    }

    cancel(reason) {
      if (this._stream === null) {
        return Promise.reject(new TypeError("Reader has released its lock"));
      }
      return this._stream._cancelInternal(reason);
    }

    releaseLock() {
      const s = this._stream;
      if (s === null) return;
      if (s._readRequests.length > 0) {
        throw new TypeError("Cannot release lock while read requests are pending");
      }
      s._reader = null;
      this._stream = null;
    }
  }

  class ReadableStream {
    constructor(underlyingSource = {}, queuingStrategy = {}) {
      if (underlyingSource === null) {
        underlyingSource = {};
      }
      this._source = underlyingSource;
      this._highWaterMark =
        queuingStrategy && queuingStrategy.highWaterMark !== undefined
          ? Number(queuingStrategy.highWaterMark)
          : 1;
      this._sizeFn =
        queuingStrategy && typeof queuingStrategy.size === "function"
          ? queuingStrategy.size
          : null;
      this._disturbed = false;
      this._state = "readable";
      this._storedError = undefined;
      this._queue = [];
      this._queueSize = 0;
      this._readRequests = [];
      this._reader = null;
      this._closeRequested = false;
      this._started = false;
      this._pulling = false;
      this._pullAgain = false;
      this._controller = new ReadableStreamDefaultController(this);

      if (typeof underlyingSource.start === "function") {
        let startResult;
        try {
          startResult = underlyingSource.start(this._controller);
        } catch (err) {
          this._errorStream(err);
          return;
        }
        if (startResult && typeof startResult.then === "function") {
          startResult.then(
            () => {
              this._started = true;
              this._callPullIfNeeded();
            },
            (err) => {
              this._errorStream(err);
            }
          );
          return;
        }
      }
      this._started = true;
      this._callPullIfNeeded();
    }

    get locked() {
      return this._reader !== null;
    }

    _finishClose() {
      if (this._state !== "readable") return;
      this._state = "closed";
      const pending = this._readRequests;
      this._readRequests = [];
      for (let i = 0; i < pending.length; i++) {
        pending[i].resolve({ value: undefined, done: true });
      }
      if (this._reader !== null) {
        this._reader._closedDeferred.resolve(undefined);
      }
    }

    _errorStream(reason) {
      if (this._state !== "readable") return;
      this._state = "errored";
      this._storedError = reason;
      this._queue = [];
      this._queueSize = 0;
      const pending = this._readRequests;
      this._readRequests = [];
      for (let i = 0; i < pending.length; i++) {
        pending[i].reject(reason);
      }
      if (this._reader !== null) {
        if (pending.length > 0) {
          this._reader._closedDeferred.promise.catch(() => {});
        }
        this._reader._closedDeferred.reject(reason);
      }
    }

    _callPullIfNeeded() {
      if (
        this._state !== "readable" ||
        !this._started ||
        this._closeRequested ||
        typeof this._source.pull !== "function"
      ) {
        return;
      }
      const shouldPull =
        this._readRequests.length > 0 || this._controller.desiredSize > 0;
      if (!shouldPull) return;
      if (this._pulling) {
        this._pullAgain = true;
        return;
      }
      this._pulling = true;
      let pullPromise;
      try {
        pullPromise = Promise.resolve(this._source.pull(this._controller));
      } catch (err) {
        this._pulling = false;
        this._errorStream(err);
        return;
      }
      pullPromise.then(
        () => {
          this._pulling = false;
          if (this._pullAgain) {
            this._pullAgain = false;
            this._callPullIfNeeded();
          }
        },
        (err) => {
          this._pulling = false;
          this._errorStream(err);
        }
      );
    }

    _cancelInternal(reason) {
      this._disturbed = true;
      if (this._state === "closed") {
        return Promise.resolve(undefined);
      }
      if (this._state === "errored") {
        return Promise.reject(this._storedError);
      }
      this._queue = [];
      this._queueSize = 0;
      this._closeRequested = true;
      this._finishClose();
      if (typeof this._source.cancel === "function") {
        try {
          return Promise.resolve(this._source.cancel(reason)).then(() => undefined);
        } catch (err) {
          return Promise.reject(err);
        }
      }
      return Promise.resolve(undefined);
    }

    getReader() {
      return new ReadableStreamDefaultReader(this);
    }

    cancel(reason) {
      if (this.locked) {
        return Promise.reject(new TypeError("Cannot cancel a locked ReadableStream"));
      }
      return this._cancelInternal(reason);
    }

    tee() {
      const reader = this.getReader();
      let reading = false;
      let readAgain = false;
      let canceled1 = false;
      let canceled2 = false;
      let reason1;
      let reason2;
      let branch1Controller;
      let branch2Controller;
      const cancelDeferred = createDeferred();

      function pullAlgorithm() {
        if (reading) {
          readAgain = true;
          return Promise.resolve(undefined);
        }
        reading = true;
        return reader.read().then(
          ({ value, done }) => {
            reading = false;
            if (done) {
              if (!canceled1) branch1Controller.close();
              if (!canceled2) branch2Controller.close();
              cancelDeferred.resolve(undefined);
              return;
            }
            if (!canceled1) branch1Controller.enqueue(value);
            if (!canceled2) branch2Controller.enqueue(value);
            if (readAgain) {
              readAgain = false;
              return pullAlgorithm();
            }
          },
          (err) => {
            reading = false;
            if (!canceled1) branch1Controller.error(err);
            if (!canceled2) branch2Controller.error(err);
            cancelDeferred.resolve(undefined);
          }
        );
      }

      const branch1 = new ReadableStream({
        start(c) {
          branch1Controller = c;
        },
        pull: pullAlgorithm,
        cancel(reason) {
          canceled1 = true;
          reason1 = reason;
          if (canceled2) {
            return reader.cancel([reason1, reason2]).then(
              () => cancelDeferred.resolve(undefined),
              (err) => cancelDeferred.reject(err)
            );
          }
          return cancelDeferred.promise;
        },
      });

      const branch2 = new ReadableStream({
        start(c) {
          branch2Controller = c;
        },
        pull: pullAlgorithm,
        cancel(reason) {
          canceled2 = true;
          reason2 = reason;
          if (canceled1) {
            return reader.cancel([reason1, reason2]).then(
              () => cancelDeferred.resolve(undefined),
              (err) => cancelDeferred.reject(err)
            );
          }
          return cancelDeferred.promise;
        },
      });

      return [branch1, branch2];
    }

    async pipeTo(dest, options = {}) {
      if (!(dest instanceof WritableStream)) {
        throw new TypeError("pipeTo destination must be a WritableStream");
      }
      const preventClose = Boolean(options && options.preventClose);
      const preventAbort = Boolean(options && options.preventAbort);
      const preventCancel = Boolean(options && options.preventCancel);
      const reader = this.getReader();
      const writer = dest.getWriter();
      try {
        while (true) {
          const { value, done } = await reader.read();
          if (done) {
            if (!preventClose) {
              await writer.close();
            }
            break;
          }
          await writer.write(value);
        }
      } catch (err) {
        if (!preventAbort) {
          try {
            await writer.abort(err);
          } catch (_) {}
        }
        if (!preventCancel) {
          try {
            await reader.cancel(err);
          } catch (_) {}
        }
        throw err;
      } finally {
        try {
          reader.releaseLock();
        } catch (_) {}
        try {
          writer.releaseLock();
        } catch (_) {}
      }
    }

    pipeThrough(transform, options) {
      if (!transform || !transform.writable || !transform.readable) {
        throw new TypeError("pipeThrough requires an object with readable and writable streams");
      }
      const promise = this.pipeTo(transform.writable, options);
      promise.catch(() => {});
      return transform.readable;
    }

    values(options = {}) {
      const preventCancel = Boolean(options && options.preventCancel);
      const reader = this.getReader();
      let finished = false;
      return {
        async next() {
          if (finished) {
            return { value: undefined, done: true };
          }
          const result = await reader.read();
          if (result.done) {
            finished = true;
            reader.releaseLock();
            return { value: undefined, done: true };
          }
          return result;
        },
        async return(value) {
          if (!finished) {
            finished = true;
            if (!preventCancel) {
              await reader.cancel();
            }
            reader.releaseLock();
          }
          return { value, done: true };
        },
        [Symbol.asyncIterator]() {
          return this;
        },
      };
    }

    [Symbol.asyncIterator](options) {
      return this.values(options);
    }
  }

  class WritableStreamDefaultController {
    constructor(stream) {
      this._stream = stream;
    }

    error(reason) {
      this._stream._errorStream(reason);
    }
  }

  class WritableStreamDefaultWriter {
    constructor(stream) {
      if (!(stream instanceof WritableStream)) {
        throw new TypeError("WritableStreamDefaultWriter requires a WritableStream");
      }
      if (stream.locked) {
        throw new TypeError("WritableStream is already locked to a writer");
      }
      this._stream = stream;
      this._closedDeferred = createDeferred();
      stream._writer = this;
      if (stream._state === "closed") {
        this._closedDeferred.resolve(undefined);
      } else if (stream._state === "errored") {
        this._closedDeferred.reject(stream._storedError);
      }
    }

    get closed() {
      return this._closedDeferred.promise;
    }

    get ready() {
      if (this._stream === null) {
        return Promise.reject(new TypeError("Writer has released its lock"));
      }
      if (this._stream._state === "errored") {
        return Promise.reject(this._stream._storedError);
      }
      return this._stream._startPromise;
    }

    get desiredSize() {
      if (this._stream === null || this._stream._state === "errored") return null;
      if (this._stream._state === "closed") return 0;
      return 1;
    }

    write(chunk) {
      const s = this._stream;
      if (s === null) {
        return Promise.reject(new TypeError("Writer has released its lock"));
      }
      if (s._state === "errored") {
        return Promise.reject(s._storedError);
      }
      if (s._closeQueued || s._state === "closed") {
        return Promise.reject(new TypeError("Cannot write to a closed WritableStream"));
      }
      const next = s._opChain.then(() => {
        if (s._state === "errored") throw s._storedError;
        if (typeof s._sink.write === "function") {
          return s._sink.write(chunk, s._controller);
        }
      });
      s._opChain = next.catch(() => {});
      return next.catch((err) => {
        s._errorStream(err);
        throw err;
      });
    }

    close() {
      const s = this._stream;
      if (s === null) {
        return Promise.reject(new TypeError("Writer has released its lock"));
      }
      if (s._state === "errored") {
        return Promise.reject(s._storedError);
      }
      if (s._closeQueued || s._state === "closed") {
        return Promise.reject(new TypeError("WritableStream is already closed"));
      }
      s._closeQueued = true;
      const next = s._opChain.then(async () => {
        if (s._state === "errored") throw s._storedError;
        if (typeof s._sink.close === "function") {
          await s._sink.close();
        }
        s._finishClose();
      });
      s._opChain = next.catch(() => {});
      return next.catch((err) => {
        s._errorStream(err);
        throw err;
      });
    }

    abort(reason) {
      if (this._stream === null) {
        return Promise.reject(new TypeError("Writer has released its lock"));
      }
      return this._stream._abortInternal(reason);
    }

    releaseLock() {
      const s = this._stream;
      if (s === null) return;
      s._writer = null;
      this._stream = null;
    }
  }

  class WritableStream {
    constructor(underlyingSink = {}) {
      if (underlyingSink === null) {
        underlyingSink = {};
      }
      this._sink = underlyingSink;
      this._state = "writable";
      this._storedError = undefined;
      this._closeQueued = false;
      this._writer = null;
      this._controller = new WritableStreamDefaultController(this);
      this._startPromise = Promise.resolve(undefined);
      if (typeof underlyingSink.start === "function") {
        try {
          this._startPromise = Promise.resolve(underlyingSink.start(this._controller));
        } catch (err) {
          this._errorStream(err);
          this._startPromise = Promise.reject(err);
          this._startPromise.catch(() => {});
        }
      }
      this._opChain = this._startPromise.catch(() => {});
    }

    get locked() {
      return this._writer !== null;
    }

    _finishClose() {
      if (this._state !== "writable") return;
      this._state = "closed";
      if (this._writer !== null) {
        this._writer._closedDeferred.resolve(undefined);
      }
    }

    _errorStream(reason) {
      if (this._state !== "writable") return;
      this._state = "errored";
      this._storedError = reason;
      if (this._writer !== null) {
        this._writer._closedDeferred.reject(reason);
      }
    }

    _abortInternal(reason) {
      if (this._state === "closed") return Promise.resolve(undefined);
      if (this._state === "errored") return Promise.resolve(undefined);
      this._errorStream(reason);
      if (typeof this._sink.abort === "function") {
        try {
          return Promise.resolve(this._sink.abort(reason)).then(() => undefined);
        } catch (err) {
          return Promise.reject(err);
        }
      }
      return Promise.resolve(undefined);
    }

    getWriter() {
      return new WritableStreamDefaultWriter(this);
    }

    abort(reason) {
      if (this.locked) {
        return Promise.reject(new TypeError("Cannot abort a locked WritableStream"));
      }
      return this._abortInternal(reason);
    }

    close() {
      if (this.locked) {
        return Promise.reject(new TypeError("Cannot close a locked WritableStream"));
      }
      const writer = this.getWriter();
      return writer.close().finally(() => writer.releaseLock());
    }
  }

  class TransformStream {
    constructor(transformer = {}, writableStrategy, readableStrategy) {
      if (transformer === null) {
        transformer = {};
      }
      let readableController;
      const startDeferred = createDeferred();

      const transformController = {
        get desiredSize() {
          return readableController.desiredSize;
        },
        enqueue(chunk) {
          readableController.enqueue(chunk);
        },
        error(reason) {
          readableController.error(reason);
        },
        terminate() {
          readableController.close();
        },
      };

      this.readable = new ReadableStream(
        {
          start(c) {
            readableController = c;
            return startDeferred.promise;
          },
          cancel(reason) {
            transformController.error(reason);
          },
        },
        readableStrategy
      );

      this.writable = new WritableStream(
        {
          start() {
            if (typeof transformer.start === "function") {
              try {
                return Promise.resolve(transformer.start(transformController)).then(
                  () => startDeferred.resolve(undefined),
                  (err) => {
                    startDeferred.reject(err);
                    throw err;
                  }
                );
              } catch (err) {
                startDeferred.reject(err);
                throw err;
              }
            }
            startDeferred.resolve(undefined);
          },
          write(chunk) {
            if (typeof transformer.transform === "function") {
              return transformer.transform(chunk, transformController);
            }
            transformController.enqueue(chunk);
          },
          async close() {
            if (typeof transformer.flush === "function") {
              await transformer.flush(transformController);
            }
            if (readableController._stream._state === "readable" && !readableController._stream._closeRequested) {
              readableController.close();
            }
          },
          abort(reason) {
            readableController.error(reason);
          },
        },
        writableStrategy
      );
    }
  }

  class TextEncoderStream {
    constructor() {
      const encoder = new globalThis.TextEncoder();
      const ts = new TransformStream({
        transform(chunk, controller) {
          controller.enqueue(encoder.encode(String(chunk)));
        },
      });
      this.encoding = "utf-8";
      this.readable = ts.readable;
      this.writable = ts.writable;
    }
  }

  class TextDecoderStream {
    constructor(label = "utf-8", options = {}) {
      const decoder = new globalThis.TextDecoder(label, options);
      const ts = new TransformStream({
        transform(chunk, controller) {
          const text = decoder.decode(chunk, { stream: true });
          if (text.length > 0) {
            controller.enqueue(text);
          }
        },
        flush(controller) {
          const tail = decoder.decode();
          if (tail.length > 0) {
            controller.enqueue(tail);
          }
        },
      });
      this.encoding = decoder.encoding;
      this.fatal = Boolean(options && options.fatal);
      this.ignoreBOM = Boolean(options && options.ignoreBOM);
      this.readable = ts.readable;
      this.writable = ts.writable;
    }
  }

  function makeOwnedStream(owner) {
    let emitted = false;
    const stream = new ReadableStream({
      pull(controller) {
        if (emitted || owner._used) {
          controller.close();
          return;
        }
        emitted = true;
        const bytes = owner._ensureBytes();
        if (bytes.byteLength > 0) {
          controller.enqueue(new Uint8Array(bytes));
        }
        controller.close();
      },
      cancel() {
        emitted = true;
      },
    }, {highWaterMark: 0});
    stream[INTERNAL_BODY_OWNER] = owner;
    return stream;
  }

  globalThis.__ziaStreamInternal = {
    OWNER: INTERNAL_BODY_OWNER,
    makeOwnedStream,
  };
  globalThis.ReadableStream = ReadableStream;
  globalThis.ReadableStreamDefaultReader = ReadableStreamDefaultReader;
  globalThis.WritableStream = WritableStream;
  globalThis.WritableStreamDefaultWriter = WritableStreamDefaultWriter;
  globalThis.TransformStream = TransformStream;
  globalThis.TextEncoderStream = TextEncoderStream;
  globalThis.TextDecoderStream = TextDecoderStream;
})();
