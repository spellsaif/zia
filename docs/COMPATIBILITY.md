# Zia npm & Web API Compatibility

This page documents real, end-to-end smoke-test results run against Zia (`main`, pure-ESM `oxc_resolver` + `oxc_transformer`).

Zia targets **pure-ESM, Web-standard libraries** (WinterTC-aligned). It intentionally does **not** ship `node:*` built-ins, CommonJS `require()`, N-API addons, or a built-in package manager (see [PRD.md](PRD.md)).

## Verified Packages (Dec 2026)

Installed in an isolated temp project with `npm install hono zod valibot` and executed with `zia run`:

| Package | Version | Status | Notes |
| :--- | :--- | :--- | :--- |
| **`zod`** | `^4.6.7` | **Works** | `z.object`, `parse`, `safeParse`, regex/email validation all pass out of the box. |
| **`valibot`** | `^1.6.0` | **Works** | `v.object`, `v.pipe`, `v.parse`, `v.safeParse` all pass out of the box. |
| **`hono`** | `^5.0.7` | **Works (core + CORS + JSX)** | Routing, `app.request()`, `Zia.serve(opts, (req) => app.fetch(req))`, `hono/cors`, and `hono/jsx` (with `/** @jsxImportSource hono/jsx */`) work. `Response.body` / `Request.body` re-wrapping (`new Response(res.body, res)`) fixed in this PR. |
| `hono/basic-auth` | `^5.0.7` | **Blocked** | Needs `btoa` / `atob` (tracked in follow-up Web API PR). |
| `hono/jwt` | `^5.0.7` | **Blocked** | Needs `btoa` / `atob` and `crypto.subtle` (SHA/HMAC) (tracked in follow-up Web API PR). |
| `hono/etag` | `^5.0.7` | **Partial** | Returns `200`, but `etag` header is `null` without `crypto.subtle.digest`. |
| Hono timing middleware | `^5.0.7` | **Blocked** | Needs `performance.now()` (tracked in follow-up Web API PR). |
| **`react` / `react-dom`** | — | **Not supported** | npm builds rely on CommonJS (`require()`), `process.env.NODE_ENV`, and `ReadableStream` / `MessageChannel` for SSR streaming. Use pure-ESM JSX (such as `hono/jsx`) instead. |

## Currently Missing Web APIs

- `atob` / `btoa`
- `performance.now()`
- `crypto.subtle` (`digest`, HMAC `importKey` / `sign` / `verify`)
- `ReadableStream` / `WritableStream` / `TransformStream` (streaming responses, SSE)
- `FormData` / `Blob` / `File`
- `WebSocket`
- `Event` / `EventTarget`
