(() => {
  const wsUpgrade = globalThis.__ziaWsUpgrade;
  const wsConnect = globalThis.__ziaWsConnect;
  const wsSendText = globalThis.__ziaWsSendText;
  const wsSendBinary = globalThis.__ziaWsSendBinary;
  const wsClose = globalThis.__ziaWsClose;
  const wsBufferedAmount = globalThis.__ziaWsBufferedAmount;

  delete globalThis.__ziaWsUpgrade;
  delete globalThis.__ziaWsConnect;
  delete globalThis.__ziaWsSendText;
  delete globalThis.__ziaWsSendBinary;
  delete globalThis.__ziaWsClose;
  delete globalThis.__ziaWsBufferedAmount;

  const CONNECTING = 0;
  const OPEN = 1;
  const CLOSING = 2;
  const CLOSED = 3;

  const sockets = new Map();
  const INTERNAL_SERVER_WS = Symbol("zia.serverWs");
  const WS_UPGRADE_TOKEN = Symbol("zia.wsUpgrade");

  function emitEvent(ws, type, event) {
    event.type = type;
    event.target = ws;
    const handler = ws[`on${type}`];
    if (typeof handler === "function") {
      handler.call(ws, event);
    }
    const list = ws._listeners.get(type);
    if (list) {
      const copy = list.slice();
      for (let i = 0; i < copy.length; i++) {
        copy[i].call(ws, event);
      }
    }
  }

  function dispatchWs(wsId, kind, arg1, arg2, arg3) {
    const ws = sockets.get(wsId);
    if (!ws) return;
    if (kind === "open") {
      ws.readyState = OPEN;
      emitEvent(ws, "open", {});
    } else if (kind === "text") {
      emitEvent(ws, "message", { data: arg1 });
    } else if (kind === "binary") {
      const data = ws.binaryType === "arraybuffer" ? arg1.buffer : arg1;
      emitEvent(ws, "message", { data });
    } else if (kind === "error") {
      emitEvent(ws, "error", { message: arg1 });
    } else if (kind === "close") {
      ws.readyState = CLOSED;
      sockets.delete(wsId);
      emitEvent(ws, "close", {
        code: arg1,
        reason: arg2,
        wasClean: Boolean(arg3),
      });
    }
  }

  class WebSocket {
    constructor(url, protocols) {
      this._listeners = new Map();
      this.onopen = null;
      this.onmessage = null;
      this.onerror = null;
      this.onclose = null;
      this.binaryType = "arraybuffer";
      this.protocol = "";
      this.readyState = CONNECTING;
      this._id = null;

      if (url === INTERNAL_SERVER_WS) {
        this.url = String(protocols || "");
        return;
      }

      const parsed = new URL(String(url));
      if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") {
        throw new SyntaxError(`Unsupported WebSocket URL scheme: ${parsed.protocol}`);
      }
      this.url = parsed.href;
      const id = wsConnect(parsed.href);
      this._id = id;
      sockets.set(id, this);
    }

    addEventListener(type, listener) {
      if (typeof listener !== "function") return;
      let list = this._listeners.get(type);
      if (!list) {
        list = [];
        this._listeners.set(type, list);
      }
      if (!list.includes(listener)) {
        list.push(listener);
      }
    }

    removeEventListener(type, listener) {
      const list = this._listeners.get(type);
      if (!list) return;
      const idx = list.indexOf(listener);
      if (idx !== -1) list.splice(idx, 1);
    }

    get bufferedAmount() {
      if (this._id === null || this.readyState === CLOSED) {
        return 0;
      }
      return wsBufferedAmount(this._id);
    }

    send(data) {
      if (this.readyState !== OPEN || this._id === null) {
        throw new Error("WebSocket is not open");
      }
      let ok;
      if (typeof data === "string") {
        ok = wsSendText(this._id, data);
      } else if (data instanceof Uint8Array) {
        ok = wsSendBinary(this._id, data);
      } else if (ArrayBuffer.isView(data)) {
        ok = wsSendBinary(this._id, new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
      } else if (data instanceof ArrayBuffer) {
        ok = wsSendBinary(this._id, new Uint8Array(data));
      } else {
        ok = wsSendText(this._id, String(data));
      }
      if (!ok) {
        throw new RangeError("WebSocket send queue limit exceeded");
      }
    }

    close(code = 1000, reason = "") {
      if (this.readyState === CLOSED || this.readyState === CLOSING) return;
      this.readyState = CLOSING;
      if (this._id !== null) {
        wsClose(this._id, Number(code), String(reason));
      }
    }
  }

  WebSocket.CONNECTING = CONNECTING;
  WebSocket.OPEN = OPEN;
  WebSocket.CLOSING = CLOSING;
  WebSocket.CLOSED = CLOSED;

  globalThis.WebSocket = WebSocket;
  globalThis.Zia.upgradeWebSocket = function upgradeWebSocket(req) {
    if (!(req instanceof Request)) {
      throw new TypeError("Zia.upgradeWebSocket requires a Request");
    }
    const upgrade = (req.headers.get("upgrade") || "").toLowerCase();
    const key = req.headers.get("sec-websocket-key");
    if (upgrade !== "websocket" || !key) {
      throw new TypeError("Request is not a valid WebSocket upgrade request");
    }
    const socket = new WebSocket(INTERNAL_SERVER_WS, req.url);
    const response = new Response(null, { status: 200 });
    response.status = 101;
    response.statusText = "Switching Protocols";
    response[WS_UPGRADE_TOKEN] = { key, socket };
    return { socket, response };
  };

  globalThis.__ziaWsUpgradeHook = {
    token: WS_UPGRADE_TOKEN,
    start(requestId, info) {
      const id = wsUpgrade(requestId, info.key);
      if (id === null || id === undefined) {
        return false;
      }
      info.socket._id = id;
      sockets.set(id, info.socket);
      return true;
    },
  };

  return dispatchWs;
})();
