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

  // This runtime has no DOM tree: dispatch is at the target only.
  const events = new WeakMap();
  const targets = new WeakMap();
  // A signal with no internal subscriptions needs no Set allocation.
  const abortAlgorithms = new WeakMap();

  function eventState(event) {
    const state = events.get(event);
    if (!state) throw new TypeError("Expected Event");
    return state;
  }

  function listeners(target) {
    const list = targets.get(target);
    if (!list) throw new TypeError("Expected EventTarget");
    return list;
  }

  function eventType(value) {
    if (typeof value === "symbol") throw new TypeError("Invalid event type");
    return String(value);
  }

  function captureOption(options) {
    return options !== null && typeof options === "object"
      ? Boolean(options.capture) : Boolean(options);
  }

  function reportListenerError(error) {
    // No Window/global error-event machinery exists in Zia.
    console.error(error);
  }

  class Event {
    constructor(type, options) {
      if (arguments.length === 0) throw new TypeError("Event requires a type");
      const name = eventType(type);
      events.set(this, {
        type: name, bubbles: !!(options && options.bubbles),
        cancelable: !!(options && options.cancelable),
        composed: !!(options && options.composed),
        timeStamp: globalThis.performance ? globalThis.performance.now() : 0,
        target: null, currentTarget: null, dispatching: false, trusted: false,
        stopped: false, immediate: false, passive: false, canceled: false,
      });
    }
    get type() { return eventState(this).type; }
    get bubbles() { return eventState(this).bubbles; }
    get cancelable() { return eventState(this).cancelable; }
    get composed() { return eventState(this).composed; }
    get timeStamp() { return eventState(this).timeStamp; }
    get isTrusted() { return eventState(this).trusted; }
    get target() { return eventState(this).target; }
    get srcElement() { return this.target; }
    get currentTarget() { return eventState(this).currentTarget; }
    get eventPhase() { return this.currentTarget === null ? 0 : 2; }
    get defaultPrevented() { return eventState(this).canceled; }
    get cancelBubble() { return eventState(this).stopped; }
    set cancelBubble(value) { if (value) this.stopPropagation(); }
    get returnValue() { return !eventState(this).canceled; }
    set returnValue(value) { if (!value) this.preventDefault(); }
    stopPropagation() { eventState(this).stopped = true; }
    stopImmediatePropagation() {
      const state = eventState(this);
      state.stopped = true;
      state.immediate = true;
    }
    preventDefault() {
      const state = eventState(this);
      if (state.cancelable && !state.passive) state.canceled = true;
    }
    composedPath() {
      const target = eventState(this).currentTarget;
      return target === null ? [] : [target];
    }
    initEvent(type, bubbles = false, cancelable = false) {
      const state = eventState(this);
      if (state.dispatching) return;
      state.type = eventType(type);
      state.trusted = false;
      state.bubbles = Boolean(bubbles);
      state.cancelable = Boolean(cancelable);
      state.target = null;
      state.stopped = false;
      state.immediate = false;
      state.canceled = false;
    }
  }

  for (const [name, value] of [["NONE", 0], ["CAPTURING_PHASE", 1],
                              ["AT_TARGET", 2], ["BUBBLING_PHASE", 3]]) {
    Object.defineProperty(Event, name, { value, enumerable: true });
    Object.defineProperty(Event.prototype, name, { value, enumerable: true });
  }

  const details = new WeakMap();
  class CustomEvent extends Event {
    constructor(type, options = {}) {
      if (arguments.length === 0) throw new TypeError("CustomEvent requires a type");
      super(type, options);
      const detail = options == null ? undefined : options.detail;
      details.set(this, detail === undefined ? null : detail);
    }
    get detail() { return details.get(this); }
    initCustomEvent(type, bubbles = false, cancelable = false, detail = null) {
      if (eventState(this).dispatching) return;
      this.initEvent(type, bubbles, cancelable);
      details.set(this, detail);
    }
  }

  // Abort algorithms are separate from public listeners: dispatchEvent() and
  // stopImmediatePropagation() must not control native operation cancellation.
  function subscribeAbort(signal, callback) {
    let algorithms = abortAlgorithms.get(signal);
    if (algorithms === undefined) throw new TypeError("Expected AbortSignal");
    if (signal.aborted) {
      callback();
      return () => {};
    }
    if (algorithms === null) {
      algorithms = new Set();
      abortAlgorithms.set(signal, algorithms);
    }
    algorithms.add(callback);
    return () => algorithms.delete(callback);
  }

  function removeEntry(list, entry) {
    if (entry.removed) return;
    entry.removed = true;
    if (list.length === 1 && list[0] === entry) list.length = 0;
    else {
      const index = list.indexOf(entry);
      if (index !== -1) list.splice(index, 1);
    }
    if (entry.unsubscribe) {
      entry.unsubscribe();
      entry.unsubscribe = null;
    }
  }

  class EventTarget {
    constructor() { targets.set(this, []); }
    addEventListener(type, callback, options = false) {
      const list = listeners(this);
      if (arguments.length < 2) throw new TypeError("Listener required");
      type = eventType(type);
      if (callback === null || callback === undefined) return;
      if (typeof callback !== "function" && typeof callback !== "object")
        throw new TypeError("Invalid listener");
      const dict = options !== null && typeof options === "object";
      const capture = dict ? !!options.capture : !!options;
      const once = dict && !!options.once;
      const passive = dict && !!options.passive;
      const signal = dict ? options.signal : undefined;
      if (signal !== undefined && !abortAlgorithms.has(signal))
        throw new TypeError("Expected AbortSignal");
      if (signal && signal.aborted) return;
      for (let i = 0; i < list.length; i++) {
        const entry = list[i];
        if (entry.type === type && entry.callback === callback && entry.capture === capture) return;
      }
      const entry = { type, callback, capture, once, passive, removed: false, unsubscribe: null };
      list.push(entry);
      if (signal) entry.unsubscribe = subscribeAbort(signal, () => removeEntry(list, entry));
    }
    removeEventListener(type, callback, options = false) {
      const list = listeners(this);
      if (arguments.length < 2) throw new TypeError("Listener required");
      type = eventType(type);
      const capture = captureOption(options);
      for (let i = 0; i < list.length; i++) {
        const entry = list[i];
        if (entry.type === type && entry.callback === callback && entry.capture === capture) {
          removeEntry(list, entry);
          return;
        }
      }
    }
    dispatchEvent(event) { return dispatch(this, event, false); }
  }

  function invokeListener(target, event, state, list, entry) {
    if (entry.once) removeEntry(list, entry);
    state.passive = entry.passive;
    try {
      if (typeof entry.callback === "function") entry.callback.call(target, event);
      else entry.callback.handleEvent(event);
    } catch (error) {
      reportListenerError(error);
    } finally {
      state.passive = false;
    }
  }

  function dispatch(target, event, trusted, list = listeners(target)) {
    const state = eventState(event);
    if (state.dispatching) throw new DOMException("Event is already dispatching", "InvalidStateError");
    state.dispatching = true;
    state.trusted = trusted;
    state.target = target;
    state.currentTarget = target;
    try {
      // The common single non-capture listener has no earlier capture phase
      // and no remaining listeners to snapshot. Additions during this call
      // must not be dispatched in the same phase.
      if (!state.stopped && list.length === 1 && !list[0].capture) {
        const entry = list[0];
        if (!entry.removed && entry.type === state.type) {
          invokeListener(target, event, state, list, entry);
        }
      } else {
        for (let phase = 0; phase < 2; phase++) {
          if (state.stopped || list.length === 0) break;
          const capture = phase === 0;
          const snapshot = list.slice();
          for (let i = 0; i < snapshot.length; i++) {
            if (state.immediate) break;
            const entry = snapshot[i];
            if (entry.removed || entry.type !== state.type || entry.capture !== capture) continue;
            invokeListener(target, event, state, list, entry);
          }
        }
      }
    } finally {
      state.currentTarget = null;
      state.dispatching = false;
      state.stopped = false;
      state.immediate = false;
    }
    return !state.canceled;
  }

  class AbortSignal extends EventTarget {
    constructor(token) {
      if (token !== INTERNAL_ABORT) throw new TypeError("Illegal constructor");
      super();
      abortAlgorithms.set(this, null);
      this._aborted = false;
      this._reason = undefined;
      this._onabort = null;
      this._onabortListener = null;
      this._timeoutId = null;
    }

    get aborted() { return this._aborted; }
    get reason() { return this._reason; }
    get onabort() { return this._onabort; }
    set onabort(fn) {
      const handler = typeof fn === "function" ? fn : null;
      this._onabort = handler;
      if (handler && !this._onabortListener) {
        this._onabortListener = (event) => {
          if (this._onabort) this._onabort.call(this, event);
        };
        this.addEventListener("abort", this._onabortListener);
      } else if (!handler && this._onabortListener) {
        this.removeEventListener("abort", this._onabortListener);
        this._onabortListener = null;
      }
    }

    throwIfAborted() {
      if (this._aborted) throw this._reason;
    }

    _abort(reason) {
      if (this._aborted) return;
      if (this._timeoutId !== null) {
        clearTimeout(this._timeoutId);
        this._timeoutId = null;
      }
      this._aborted = true;
      this._reason = reason !== undefined
        ? reason : new DOMException("The operation was aborted.", "AbortError");
      const algorithms = abortAlgorithms.get(this);
      if (algorithms !== null) {
        abortAlgorithms.set(this, null);
        const pending = Array.from(algorithms);
        algorithms.clear();
        for (const algorithm of pending) {
          try { algorithm(); } catch (error) { reportListenerError(error); }
        }
      }
      const list = listeners(this);
      if (list.length !== 0) dispatch(this, new Event("abort"), true, list);
    }

    static abort(reason) {
      const sig = new AbortSignal(INTERNAL_ABORT);
      sig._aborted = true;
      sig._reason = reason !== undefined
        ? reason : new DOMException("The operation was aborted.", "AbortError");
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

  globalThis.Event = Event;
  globalThis.EventTarget = EventTarget;
  globalThis.CustomEvent = CustomEvent;
  globalThis.__ziaSubscribeAbort = subscribeAbort;
  globalThis.AbortSignal = AbortSignal;
  globalThis.AbortController = AbortController;
})();
