(() => {
  const INTERNAL_ABORT = Symbol("ZiaAbortInternal");

  const DOM_ERROR_CODES = {
    IndexSizeError: 1,
    HierarchyRequestError: 3,
    WrongDocumentError: 4,
    InvalidCharacterError: 5,
    NoModificationAllowedError: 7,
    NotFoundError: 8,
    NotSupportedError: 9,
    InvalidStateError: 11,
    SyntaxError: 12,
    InvalidModificationError: 13,
    NamespaceError: 14,
    InvalidAccessError: 15,
    TypeMismatchError: 17,
    SecurityError: 18,
    NetworkError: 19,
    AbortError: 20,
    URLMismatchError: 21,
    QuotaExceededError: 22,
    TimeoutError: 23,
    DataCloneError: 25,
  };

  if (typeof globalThis.DOMException === "undefined") {
    class DOMException extends Error {
      constructor(message = "", name = "Error") {
        super(String(message));
        this.name = String(name);
        this.code = DOM_ERROR_CODES[this.name] || 0;
      }
    }
    globalThis.DOMException = DOMException;
  }

  class AbortSignal {
    constructor(token) {
      if (token !== INTERNAL_ABORT) {
        throw new TypeError("Illegal constructor");
      }
      this._aborted = false;
      this._reason = undefined;
      this._onabort = null;
      this._listeners = [];
      this._timeoutId = null;
    }

    get aborted() {
      return this._aborted;
    }

    get reason() {
      return this._reason;
    }

    get onabort() {
      return this._onabort;
    }

    set onabort(fn) {
      this._onabort = typeof fn === "function" ? fn : null;
    }

    addEventListener(type, listener, options) {
      if (String(type) !== "abort" || typeof listener !== "function") {
        return;
      }
      const once =
        options !== null &&
        typeof options === "object" &&
        Boolean(options.once);
      for (let i = 0; i < this._listeners.length; i++) {
        if (this._listeners[i].fn === listener) {
          return;
        }
      }
      this._listeners.push({ fn: listener, once });
    }

    removeEventListener(type, listener) {
      if (String(type) !== "abort" || typeof listener !== "function") {
        return;
      }
      for (let i = 0; i < this._listeners.length; i++) {
        if (this._listeners[i].fn === listener) {
          this._listeners.splice(i, 1);
          return;
        }
      }
    }

    dispatchEvent(event) {
      if (!event || String(event.type) !== "abort") {
        return true;
      }
      if (this._onabort) {
        this._onabort.call(this, event);
      }
      const snapshot = this._listeners.slice();
      for (let i = 0; i < snapshot.length; i++) {
        const entry = snapshot[i];
        if (entry.once) {
          this.removeEventListener("abort", entry.fn);
        }
        entry.fn.call(this, event);
      }
      return true;
    }

    throwIfAborted() {
      if (this._aborted) {
        throw this._reason;
      }
    }

    _abort(reason) {
      if (this._aborted) {
        return;
      }
      if (this._timeoutId !== null) {
        clearTimeout(this._timeoutId);
        this._timeoutId = null;
      }
      this._aborted = true;
      this._reason =
        reason !== undefined
          ? reason
          : new DOMException("The operation was aborted.", "AbortError");
      this.dispatchEvent({
        type: "abort",
        target: this,
        currentTarget: this,
      });
    }

    static abort(reason) {
      const sig = new AbortSignal(INTERNAL_ABORT);
      sig._aborted = true;
      sig._reason =
        reason !== undefined
          ? reason
          : new DOMException("The operation was aborted.", "AbortError");
      return sig;
    }

    static timeout(milliseconds) {
      const ms = Number(milliseconds);
      if (!Number.isFinite(ms) || ms < 0) {
        throw new TypeError("AbortSignal.timeout requires a non-negative finite number");
      }
      const sig = new AbortSignal(INTERNAL_ABORT);
      sig._timeoutId = setTimeout(() => {
        sig._timeoutId = null;
        sig._abort(new DOMException("The operation timed out.", "TimeoutError"));
      }, Math.trunc(ms));
      return sig;
    }
  }

  class AbortController {
    constructor() {
      this.signal = new AbortSignal(INTERNAL_ABORT);
    }

    abort(reason) {
      this.signal._abort(reason);
    }
  }

  globalThis.AbortSignal = AbortSignal;
  globalThis.AbortController = AbortController;
})();
