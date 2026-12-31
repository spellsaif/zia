# Zia npm & Web API Compatibility

This page documents real, end-to-end smoke-test results run against Zia (`main`, pure-ESM `oxc_resolver` + `oxc_transformer`).

Zia targets **pure-ESM, Web-standard libraries** (WinterTC-aligned). It intentionally does **not** ship `node:*` built-ins, CommonJS `require()`, N-API addons, or a built-in package manager (see [PRD.md](PRD.md)).

## Verified Packages (Dec 2026)

Installed in an isolated temp project and executed with `target/release/zia run`:

| Package | Version | Status | Notes |
| :--- | :--- | :--- | :--- |
| **`zod`** | `^4.6.7` | **Works** | `z.object`, `parse`, `safeParse`, regex/email validation pass out of the box. |
| **`valibot`** | `^1.6.0` | **Works** | `v.object`, `v.pipe`, `v.parse`, `v.safeParse` pass out of the box. |
| **`hono`** | `^5.0.7` | **Works** | Core routing, `app.request()`, `Zia.serve(opts, (req) => app.fetch(req))`, `hono/cors`, `hono/jsx` (`/** @jsxImportSource hono/jsx */`). |
| `hono/timing` | `^5.0.7` | **Works** | Verified `server-timing` header via `performance.now()`. |
| `hono/etag` | `^5.0.7` | **Works** | Verified `etag` generation via `crypto.subtle.digest` and `304` on `if-none-match`. |
| `hono/basic-auth` | `^5.0.7` | **Works** | Verified `401` / `200` via `btoa` / `atob`. |
| `hono/jwt` | `^5.0.7` | **Works** | Verified `HS256`, `ES256` (P-256 JWK), and `EdDSA` (Ed25519 JWK) sign & verify. |
| `hono/streaming` (`streamSSE`) | `^5.0.7` | **Works** | Verified SSE output over `ReadableStream` and chunked HTTP/1.1 / HTTP/2 streaming. |
| `FormData` upload in Hono | `^5.0.7` | **Works** | Verified `c.req.formData()` multipart upload with `File` text/name round-trip. |
| **`jose`** | `^6.3.1` | **Works** | `ES256`, `EdDSA`, and `HS256` `SignJWT`/`jwtVerify` pass out of the box (unblocked by `structuredClone` in #35). |
| **`react` / `react-dom`** | — | **Not supported** | npm builds rely on CommonJS (`require()`), `process.env.NODE_ENV`, and `MessageChannel` for SSR streaming. Use pure-ESM JSX (such as `hono/jsx`) instead. |

## Currently Implemented Web Standards

- `URL`, `URLSearchParams`, `Headers` (incl. `getSetCookie()`), `Request`, `Response` (incl. `.blob()`, `.formData()`), `fetch()` (`http://` & `https://`)
- `TextEncoder`, `TextDecoder`, `atob`, `btoa`, `performance.now()`, `structuredClone`
- `AbortController`, `AbortSignal`, `DOMException` (with in-flight `fetch()` cancellation); `Event`, `EventTarget`, `CustomEvent` (standalone targets, no DOM tree)
- `ReadableStream`, `WritableStream`, `TransformStream`, `TextEncoderStream`, `TextDecoderStream` (plus chunked HTTP/1.1 & native HTTP/2 streaming in `Zia.serve`)
- `Blob`, `File`, `FormData` (RFC 7578 `multipart/form-data` & `application/x-www-form-urlencoded`; in-memory `FormData` parsing is bounded to `16 MiB` / `1024` parts, distinct from the `10 MiB` HTTP transport body limit in `zia-core`)
- `crypto.randomUUID()`, `crypto.getRandomValues()`, `CryptoKey`, `crypto.subtle` (`digest`, `generateKey`, `importKey`/`exportKey` for `raw`/`pkcs8`/`jwk`, `sign`/`verify` for `HMAC`, `ECDSA` P-256/P-384, and `Ed25519` via `ring`)
- `WebSocket` client (`ws://`, with `--allow-net` enforced pre-DNS) and `Zia.upgradeWebSocket(req)` server upgrade (RFC 6455, lock-free duplex TCP, `1 MiB` frame cap)

## Known Gaps / Post-`v0.1.0`

- Incoming HTTP/1.1 `Transfer-Encoding: chunked` request uploads are currently rejected (`400 Bad Request`) until upload decoding is implemented.
- Browser DOM event propagation and global error-event reporting are not implemented.
- `wss://` / TLS WebSocket upgrades (currently plaintext TCP only)
- Streaming outbound `fetch()` response bodies (currently buffered)
- `TextDecoder` supports UTF-8 labels only; legacy encodings and UTF-16 decoding are not implemented.
- `crypto.subtle` symmetric ciphers (`AES-GCM`) and `RSA`
- `new Worker` (blocked on upstream `lumen` lacking an execution interrupt/cancel hook)
