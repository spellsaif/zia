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
  const isList = Array.isArray;
  const CAPTURE = 1;
  const ONCE = 2;
  const PASSIVE = 4;
  const REMOVED = 8;
  let eventState, getSlot, setSlot;
  let getAbortAlgorithms, setAbortAlgorithms, hasAbortSignal;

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
    #state;
    static { eventState = event => event.#state; }
    constructor(type, options) {
      if (arguments.length === 0) throw new TypeError("Event requires a type");
      const name = eventType(type);
      this.#state = {
        type: name, bubbles: !!(options && options.bubbles),
        cancelable: !!(options && options.cancelable),
        composed: !!(options && options.composed),
        timeStamp: globalThis.performance ? globalThis.performance.now() : 0,
        target: null, currentTarget: null, dispatching: false, trusted: false,
        stopped: false, immediate: false, passive: false, canceled: false,
      };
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

  class CustomEvent extends Event {
    #detail;
    constructor(type, options = {}) {
      if (arguments.length === 0) throw new TypeError("CustomEvent requires a type");
      super(type, options);
      const detail = options == null ? undefined : options.detail;
      this.#detail = detail === undefined ? null : detail;
    }
    get detail() { return this.#detail; }
    initCustomEvent(type, bubbles = false, cancelable = false, detail = null) {
      if (eventState(this).dispatching) return;
      this.initEvent(type, bubbles, cancelable);
      this.#detail = detail;
    }
  }

  // Abort algorithms are separate from public listeners: dispatchEvent() and
  // stopImmediatePropagation() must not control native operation cancellation.
  function subscribeAbort(signal, callback) {
    let algorithms = getAbortAlgorithms(signal);
    if (signal.aborted) {
      callback();
      return () => {};
    }
    if (algorithms === null) {
      algorithms = new Set();
      setAbortAlgorithms(signal, algorithms);
    }
    algorithms.add(callback);
    return () => algorithms.delete(callback);
  }

  function removeEntry(target, entry) {
    if (entry.flags & REMOVED) return;
    entry.flags |= REMOVED;
    const slot = getSlot(target);
    if (slot === entry) setSlot(target, null);
    else if (slot !== null && isList(slot)) {
      const index = slot.indexOf(entry);
      if (index !== -1) {
        slot.splice(index, 1);
        if (slot.length === 1) setSlot(target, slot[0]);
        else if (slot.length === 0) setSlot(target, null);
      }
    }
    if (entry.unsubscribe) {
      entry.unsubscribe();
      entry.unsubscribe = null;
    }
  }

  function matches(entry, type, callback, capture) {
    return entry.type === type && entry.callback === callback &&
      (entry.flags & CAPTURE) === capture;
  }

  class EventTarget {
    // Empty targets need no list. A single listener occupies the slot directly;
    // promote to an array only when multiple listeners actually exist.
    #slot = null;
    static {
      getSlot = target => target.#slot;
      setSlot = (target, slot) => { target.#slot = slot; };
    }
    addEventListener(type, callback, options = false) {
      // Brand check before coercion; re-read the slot after potentially
      // reentrant dictionary getters, so their listener changes are visible.
      let slot = this.#slot;
      if (arguments.length < 2) throw new TypeError("Listener required");
      type = eventType(type);
      if (callback === null || callback === undefined) return;
      if (typeof callback !== "function" && typeof callback !== "object")
        throw new TypeError("Invalid listener");
      const dict = options !== null && typeof options === "object";
      const capture = (dict ? !!options.capture : !!options) ? CAPTURE : 0;
      const once = dict && !!options.once;
      const passive = dict && !!options.passive;
      const signal = dict ? options.signal : undefined;
      if (signal !== undefined && !hasAbortSignal(signal))
        throw new TypeError("Expected AbortSignal");
      if (signal && signal.aborted) return;
      slot = this.#slot;
      const multiple = slot !== null && isList(slot);
      if (multiple) {
        for (let i = 0; i < slot.length; i++) {
          if (matches(slot[i], type, callback, capture)) return;
        }
      } else if (slot !== null && matches(slot, type, callback, capture)) return;
      const entry = { type, callback, flags: capture | (once ? ONCE : 0) | (passive ? PASSIVE : 0), unsubscribe: null };
      if (slot === null) this.#slot = entry;
      else if (multiple) slot.push(entry);
      else this.#slot = [slot, entry];
      if (signal) entry.unsubscribe = subscribeAbort(signal, () => removeEntry(this, entry));
    }
    removeEventListener(type, callback, options = false) {
      let slot = this.#slot;
      if (arguments.length < 2) throw new TypeError("Listener required");
      type = eventType(type);
      const capture = captureOption(options) ? CAPTURE : 0;
      slot = this.#slot;
      if (slot === null) return;
      if (!isList(slot)) {
        if (matches(slot, type, callback, capture)) removeEntry(this, slot);
        return;
      }
      for (let i = 0; i < slot.length; i++) {
        const entry = slot[i];
        if (matches(entry, type, callback, capture)) {
          removeEntry(this, entry);
          return;
        }
      }
    }
    dispatchEvent(event) { return dispatch(this, event, false, this.#slot); }
  }

  function invokeListener(target, event, state, entry) {
    if (entry.flags & ONCE) removeEntry(target, entry);
    state.passive = !!(entry.flags & PASSIVE);
    try {
      if (typeof entry.callback === "function") entry.callback.call(target, event);
      else entry.callback.handleEvent(event);
    } catch (error) {
      reportListenerError(error);
    } finally {
      state.passive = false;
    }
  }

  function dispatch(target, event, trusted, slot) {
    const state = eventState(event);
    if (state.dispatching) throw new DOMException("Event is already dispatching", "InvalidStateError");
    state.dispatching = true;
    state.trusted = trusted;
    state.target = target;
    state.currentTarget = target;
    try {
      // A single non-capture listener needs neither a list nor a snapshot.
      if (!state.stopped && slot !== null && !isList(slot) && !(slot.flags & CAPTURE)) {
        if (!(slot.flags & REMOVED) && slot.type === state.type) {
          invokeListener(target, event, state, slot);
        }
      } else if (slot !== null) {
        for (let phase = 0; phase < 2; phase++) {
          if (state.stopped) break;
          // Capture listeners can add or remove non-capture listeners.
          const current = getSlot(target);
          if (current === null) break;
          const capture = phase === 0 ? CAPTURE : 0;
          const snapshot = isList(current) ? current.slice() : [current];
          for (let i = 0; i < snapshot.length; i++) {
            if (state.immediate) break;
            const entry = snapshot[i];
            if (entry.flags & REMOVED || entry.type !== state.type ||
                (entry.flags & CAPTURE) !== capture) continue;
            invokeListener(target, event, state, entry);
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
    // Internal operation subscriptions are separate from public event slots.
    #algorithms = null;
    static {
      getAbortAlgorithms = signal => signal.#algorithms;
      setAbortAlgorithms = (signal, algorithms) => { signal.#algorithms = algorithms; };
      hasAbortSignal = signal => signal !== null && typeof signal === "object" &&
        #algorithms in signal;
    }
    constructor(token) {
      if (token !== INTERNAL_ABORT) throw new TypeError("Illegal constructor");
      super();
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
      const algorithms = this.#algorithms;
      if (algorithms !== null) {
        this.#algorithms = null;
        const pending = Array.from(algorithms);
        algorithms.clear();
        for (const algorithm of pending) {
          try { algorithm(); } catch (error) { reportListenerError(error); }
        }
      }
      const slot = getSlot(this);
      if (slot !== null) dispatch(this, new Event("abort"), true, slot);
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
