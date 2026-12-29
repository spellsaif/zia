window.ZIA_DOCS = [
{ id:"overview",group:"Start here",title:"Introduction",description:"A small, native JavaScript and TypeScript runtime, built entirely around Rust.",source:"README.md",body:`
<h2>What is Zia?</h2><p>Zia combines the standalone <a href="https://github.com/lucid-softworks/lumen">Lumen</a> engine, Compio completion-based I/O and Oxc TypeScript transformation in a single executable. It is designed for scripts and servers with low startup overhead and a small memory footprint. Zia is alpha software: API coverage, compatibility and behavior are still evolving, and the current implementation should not be treated as a drop-in replacement for mature runtimes.</p>
<div class="intro-grid"><a href="#installation"><strong>Install Zia</strong><span>Build from source or check releases.</span></a><a href="#quickstart"><strong>Run your first program</strong><span>JavaScript, TypeScript and HTTP.</span></a><a href="#cli"><strong>CLI reference</strong><span>Commands, flags and execution tiers.</span></a><a href="#architecture"><strong>Architecture</strong><span>Learn how the runtime works.</span></a></div>
<h2>What Zia is not</h2><p>Zia is a focused runtime, not a complete Node.js replacement or an all-in-one toolchain. A package manager, bundler, linter, native Node addons and full Node API compatibility are not provided by the documented v0.1 implementation. TypeScript is transformed, not type-checked.</p>
<h2>Version</h2><p>These docs describe the v0.1.0 alpha code on the repository's main branch inspected for this site. For exact supported features, consult the linked source files.</p>`},
{ id:"installation",group:"Start here",title:"Installation",description:"Build the zia executable locally and verify your installation.",source:"Cargo.toml",body:`
<h2>Build from source</h2><p>Install Rust and Cargo. The workspace declares Rust 1.88 as its minimum version; the resolved dependency toolchain may impose newer requirements. Use a supported platform with a current Rust toolchain.</p>
<pre><code class="language-shell">git clone https://github.com/spellsaif/zia.git
cd zia
cargo build --release -p zia-cli</code></pre>
<p>The binary is written to <code>target/release/zia</code> (<code>zia.exe</code> on Windows). Run it directly, or put the release directory on your PATH.</p><pre><code class="language-shell">./target/release/zia --version
./target/release/zia --help</code></pre>
<h2>Prebuilt releases</h2><p>Check <a href="https://github.com/spellsaif/zia/releases">GitHub Releases</a> for available binaries and release notes. This site does not assume a published installer or a specific downloadable artifact exists.</p><h2>Development builds</h2><pre><code class="language-shell">cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings</code></pre>`},
{ id:"quickstart",group:"Start here",title:"Quickstart",description:"From a tiny script to a local HTTP server in a few commands.",source:"README.md",body:`
<h2>Your first TypeScript file</h2><p>Create <code>app.ts</code>:</p><pre><code class="language-ts">const message: string = "Hello from Zia!";
console.log(message);</code></pre><pre><code class="language-shell">zia run app.ts</code></pre><p>Expected output: <code>Hello from Zia!</code>. Zia removes TypeScript types before executing your file.</p>
<h2>Evaluate JavaScript inline</h2><pre><code class="language-shell">zia eval 'console.log("sum", 20 + 22)'</code></pre><p>Expected output: <code>sum 42</code>.</p>
<h2>Serve an HTTP response</h2><p>Create <code>server.ts</code>:</p><pre><code class="language-js">Zia.serve({ hostname: "127.0.0.1", port: 8000 }, () => {
  return new Response("Hello from Zia!");
});</code></pre><pre><code class="language-shell">zia serve --workers=1 server.ts
# In another terminal:
curl http://127.0.0.1:8000/</code></pre><p>Stop the server with your terminal's interrupt shortcut. See <a href="#http">HTTP servers</a> for JSON responses, TLS and worker behavior.</p>`},
{ id:"cli",group:"Runtime",title:"CLI reference",description:"Commands, flag syntax, exit codes and execution tiers.",source:"crates/zia-cli/src/main.rs",body:`
<h2>Commands</h2><table><thead><tr><th>Command</th><th>Effect</th></tr></thead><tbody><tr><td><code>zia run [flags] file</code></td><td>Execute a JS or TS module.</td></tr><tr><td><code>zia serve [flags] file</code></td><td>Launch a multi-worker HTTP runtime.</td></tr><tr><td><code>zia eval [flags] code</code></td><td>Evaluate inline JavaScript.</td></tr><tr><td><code>zia --version</code>, <code>-V</code></td><td>Display version.</td></tr><tr><td><code>zia --help</code>, <code>-h</code></td><td>Print usage.</td></tr></tbody></table>
<h2>Flags</h2><table><thead><tr><th>Flag</th><th>Meaning</th></tr></thead><tbody><tr><td><code>--sandbox</code></td><td>Enable opt-in capability checks.</td></tr><tr><td><code>--allow-read=paths</code></td><td>Permit specified read paths.</td></tr><tr><td><code>--allow-write=paths</code></td><td>Permit specified write paths.</td></tr><tr><td><code>--allow-net=hosts</code></td><td>Permit specified network hosts.</td></tr><tr><td><code>--allow-env=names</code></td><td>Configure allowed environment names; no public environment accessor is documented.</td></tr><tr><td><code>--jit</code></td><td>Enable the native JIT tier.</td></tr><tr><td><code>--workers=n</code></td><td>Positive worker count for serve.</td></tr><tr><td><code>--config=path</code></td><td>Use the specified JSON or JSONC config.</td></tr></tbody></table><p>Flags must precede the file or code argument. Allow lists are comma-separated. Omitting the value grants that entire capability when the sandbox is active; prefer narrow values.</p><h2>Execution tiers</h2><p>With <code>jit: auto</code> or no config, <code>run</code> and <code>eval</code> use bytecode; unrestricted <code>serve</code> selects JIT. Sandboxed serve defaults to bytecode. Explicit <code>--jit</code> overrides config.</p><h2>Exit codes</h2><p><code>0</code> success; <code>1</code> runtime or configuration failure; <code>2</code> command-line usage error.</p>`},
{ id:"typescript",group:"Runtime",title:"TypeScript and modules",description:"Run TypeScript and ESM directly with the Oxc transformer and resolver.",source:"crates/zia-ts/src/lib.rs",body:`
<h2>Native TypeScript</h2><p>Oxc parses, semantically prepares and transforms <code>.ts</code>, <code>.tsx</code>, <code>.mts</code>, <code>.cts</code> and <code>.jsx</code> files. Plain JavaScript bypasses the transform step. The runtime doesn't perform TypeScript type checking; use your editor or <code>tsc --noEmit</code> separately.</p>
<h2>ES modules</h2><p>Import a function from a sibling TypeScript file.</p><pre><code class="language-ts">// greet.ts
export function greet(name: string): string {
  return "Hello, " + name;
}

// app.ts
import { greet } from "./greet.js";
console.log(greet("Zia"));</code></pre><pre><code class="language-shell">zia run app.ts</code></pre>
<p>The resolver tries <code>.ts</code> and <code>.tsx</code> for a <code>.js</code> specifier when appropriate, discovers tsconfig aliases, and supports ESM resolution in local <code>node_modules</code>. Package resolution does not imply compatibility with Node-specific built-ins or CommonJS APIs.</p>
<h2>Import attributes</h2><p>The CLI loader recognizes JSON, text, and bytes import attributes. Module loading is a separate host path from the public filesystem APIs; do not treat the current capability checks as a complete isolation boundary.</p>`},
{ id:"config",group:"Runtime",title:"Configuration",description:"Use zia.json or zia.jsonc to configure permissions and execution mode.",source:"crates/zia-core/src/config.rs",body:`
<h2>Discovery</h2><p>Zia looks in the current working directory for <code>zia.jsonc</code> first, then <code>zia.json</code>. Use <code>--config=path</code> to select a file explicitly. JSONC accepts comments and trailing commas; unsupported fields cause a configuration error.</p><pre><code class="language-json">{
  "$schema": "https://raw.githubusercontent.com/spellsaif/zia/main/docs/zia.schema.json",
  "permissions": {
    "read": ["./data"],
    "write": ["./out"],
    "net": ["127.0.0.1:8000"]
  },
  "jit": "auto"
}</code></pre><h2>Fields</h2><table><thead><tr><th>Field</th><th>Meaning</th></tr></thead><tbody><tr><td><code>$schema</code></td><td>Optional editor schema reference.</td></tr><tr><td><code>permissions</code></td><td>Arrays of read, write, net and env allow rules, used only with sandbox mode.</td></tr><tr><td><code>jit</code></td><td>auto (default), bytecode, or jit.</td></tr></tbody></table><p>Config-relative file permissions resolve from the config file's directory; CLI-relative paths resolve from the current directory. Explicit CLI permission rules add to config grants.</p><p><a href="https://github.com/spellsaif/zia/blob/main/docs/zia.schema.json">View the configuration schema</a>.</p>`},
{ id:"permissions",group:"Runtime",title:"Permissions",description:"Understand the opt-in capability model and its current scope.",source:"crates/zia-core/src/permissions.rs",body:`
<h2>Opt in deliberately</h2><p>By default Zia runs with unrestricted host API permissions. Add <code>--sandbox</code> to enable the default-deny capability policy for covered host operations.</p><pre><code class="language-shell">zia run --sandbox --allow-read=./data app.ts</code></pre>
<p>Filesystem read, write and stat host operations check relevant permissions. Network operations check host grants before DNS resolution. TLS certificate and key paths also require read permission in sandbox mode.</p><h2>Least privilege</h2><p>Grant only the directories and endpoints that the script actually needs. Supply a comma-separated allow list or use config entries. Relative path interpretation differs between CLI and config.</p><div class="notice"><strong>Scope matters</strong><p>This is a runtime-level capability feature, not a promise of OS-level containment. The code reviewed does not establish comprehensive isolation of every module-loading or engine path. Do not run hostile code relying on this feature alone; use a separate, properly isolated execution environment.</p></div>`},
{ id:"filesystem",group:"API reference",title:"Filesystem",description:"Asynchronous filesystem calls on the Zia namespace.",source:"crates/zia-ops/src/lib.rs",body:`
<h2>Read files</h2><pre><code class="language-js">const text = await Zia.readTextFile("./data/message.txt");
console.log(text);

const bytes = await Zia.readFile("./data/message.txt");
console.log(bytes.length);</code></pre><p><code>readTextFile(path)</code> resolves to text; <code>readFile(path)</code> resolves to a Uint8Array. Both are asynchronous.</p>
<h2>Write files</h2><pre><code class="language-js">await Zia.writeFile("./out/message.txt", "Hello from Zia!");</code></pre><p>Data can be text or typed-array bytes. The implementation converts values into owned Rust data before submitting host I/O. Ensure the parent directory exists.</p>
<h2>File metadata</h2><pre><code class="language-js">const info = await Zia.stat("./data/message.txt");
console.log(info);</code></pre><p>Returns file metadata as an object. In sandbox mode, stat and reads need read access; writes need write access. Filesystem errors can surface as rejected promises or permission errors.</p>`},
{ id:"http",group:"API reference",title:"HTTP servers",description:"Serve Web-standard Request and Response objects using the native HTTP server.",source:"crates/zia-ops/src/serve.js",body:`
<h2>Basic HTTP server</h2><pre><code class="language-js">const server = Zia.serve({ port: 8000 }, (request) => {
  const path = new URL(request.url).pathname;
  if (path === "/health") return Response.json({ ok: true });
  return new Response("Not found", { status: 404 });
});
console.log(server.hostname, server.port);</code></pre><pre><code class="language-shell">zia serve --workers=1 server.ts</code></pre><h2>Signature</h2><p><code>Zia.serve(handler)</code> or <code>Zia.serve(options, handler)</code>. Options include hostname (default <code>127.0.0.1</code>), port (default 8000), and optional paths to both cert and key. The return value exposes hostname, port and <code>close()</code>. The handler must return a Response or a promise resolving to one.</p>
<h2>Multi-worker serving</h2><pre><code class="language-shell">zia serve --workers=4 server.ts</code></pre><p>On supported platforms, isolated worker runtimes can share one listening port. Linux worker detection also considers cgroup CPU limits. Windows defaults to one worker because kernel SO_REUSEPORT load balancing is not supported there.</p>
<h2>HTTP/2 and TLS</h2><p>The server implementation supports HTTP/1.1, cleartext HTTP/2 (h2c), and TLS HTTP/2 through ALPN. Provide PEM certificate and key file paths together:</p><pre><code class="language-js">Zia.serve({
  hostname: "127.0.0.1", port: 8443,
  cert: "./cert.pem", key: "./key.pem"
}, () => new Response("Hello over TLS"));</code></pre><p>Use valid certificate files. In sandbox mode, grant the bind endpoint and certificate/key read paths.</p>`},
{ id:"fetch",group:"API reference",title:"Fetch and Web APIs",description:"Work with HTTP, URLs, headers and encoded bodies.",source:"crates/zia-ops/src/web_http.js",body:`
<h2>Fetch</h2><pre><code class="language-js">const response = await fetch("https://example.com/");
console.log(response.status);
console.log(await response.text());</code></pre><p>The implementation accepts HTTP and HTTPS URLs and returns a Response. TLS uses rustls and WebPKI roots. Inbound HTTP/2 support does not imply HTTP/2 client fetch support; the outbound implementation is HTTP/1.1.</p>
<h2>Requests and responses</h2><pre><code class="language-js">const response = Response.json({ message: "Hello" });
console.log(await response.json());

const headers = new Headers({ "content-type": "application/json" });
console.log(headers.get("content-type"));</code></pre><p>Implemented body readers include <code>text()</code>, <code>json()</code>, <code>bytes()</code> and <code>arrayBuffer()</code>. Headers supports mutation and iteration, including <code>getSetCookie()</code>. These APIs are a documented subset of Web Platform behavior; do not assume browser DOM or every fetch feature exists.</p>
<h2>URLs and encoding</h2><pre><code class="language-js">const url = new URL("https://example.com/?q=zia");
console.log(url.searchParams.get("q"));

const bytes = new TextEncoder().encode("Zia");
console.log(new TextDecoder().decode(bytes));</code></pre>`},
{ id:"timers",group:"API reference",title:"Console and timers",description:"Schedule work and write to the process output streams.",source:"crates/zia-ops/src/lib.rs",body:`
<h2>Console</h2><p><code>console.log(...values)</code> writes to stdout, while <code>console.warn()</code> and <code>console.error()</code> write to stderr. Values are coerced to text.</p><pre><code class="language-js">console.log("Hello");
queueMicrotask(() => console.log("microtask"));
setTimeout(() => console.log("timer"), 100);</code></pre>
<h2>Timers</h2><p>Use <code>setTimeout(callback, delay, ...args)</code> or <code>setInterval(callback, delay, ...args)</code>. Both return numeric IDs; cancel them with <code>clearTimeout(id)</code> or <code>clearInterval(id)</code>.</p><pre><code class="language-js">let count = 0;
const id = setInterval(() => {
  console.log(++count);
  if (count === 3) clearInterval(id);
}, 100);</code></pre><p>Microtasks are drained by the engine. The runtime drives the host event loop while live timers, pending host work or servers remain.</p>`},
{ id:"workers-kv",group:"API reference",title:"Workers and shared KV",description:"Share small, process-local state between isolated server workers.",source:"crates/zia-core/src/lib.rs",body:`
<h2>Worker identity</h2><pre><code class="language-js">console.log(Zia.workerId, Zia.workerCount);</code></pre><p>Worker IDs are zero-based. The default non-server runtime has worker ID 0 and count 1. Each server worker owns its own engine, while the KV is shared inside the process.</p>
<h2>Zia.kv</h2><pre><code class="language-js">Zia.kv.set("greeting", "hello", { ttlMs: 5000 });
console.log(Zia.kv.get("greeting"));
console.log(Zia.kv.incr("requests", 1));</code></pre><table><thead><tr><th>Method</th><th>Result</th></tr></thead><tbody><tr><td><code>get(key)</code></td><td>String or null.</td></tr><tr><td><code>set(key, value, opts?)</code></td><td>Boolean; optional ttlMs.</td></tr><tr><td><code>has(key)</code></td><td>Boolean.</td></tr><tr><td><code>delete(key)</code></td><td>Boolean.</td></tr><tr><td><code>clear()</code></td><td>Clears the store.</td></tr><tr><td><code>incr(key, delta=1)</code></td><td>Numeric counter result.</td></tr></tbody></table>
<p>Values are strings; serialize structured data yourself. This in-memory store is volatile, bounded by default to 100,000 distinct keys, and shared only in the same process. It is not a persistent or distributed database.</p>`},
{ id:"architecture",group:"Internals",title:"Architecture",description:"A single binary backed by four Rust crates and a standalone JS engine.",source:"Cargo.toml",body:`
<h2>Powered by Lumen</h2><p>Zia uses <a href="https://github.com/lucid-softworks/lumen">Lumen, a standalone JavaScript engine written in Rust</a>, as its execution engine. See the original repository for the engine source and its execution tiers.</p><h2>Workspace structure</h2><div class="arch-flow"><div><strong>zia-cli</strong><span>Command parsing · config · workers</span></div><div><strong>zia-ts</strong><span>Oxc transforms and module resolution</span></div><div><strong>zia-core</strong><span>Lumen isolate · Compio loop · promises</span></div><div><strong>zia-ops</strong><span>Filesystem · timers · HTTP · fetch</span></div></div>
<p>The CLI prepares source and config, resolves modules through zia-ts and creates an engine-backed runtime. zia-ops registers JavaScript host APIs. zia-core owns the event loop, completion queue, permission state, promise table and memory governor.</p>
<h2>Thread-per-core</h2><p>Each server worker creates its own thread-local engine and lazily initialized I/O runtime. Shared process state is limited to explicit shared structures such as the KV. The source uses standard worker threads; this is not a claim that threads are explicitly pinned to cores.</p>
<h2>Two-phase argument handling</h2><p>JavaScript values are coerced to owned Rust values before host I/O is queued. Completion events settle JavaScript promises on the isolate's event loop. The CLI and host-ops crates forbid unsafe code; this does not imply every dependency is free of unsafe code.</p><h2>Memory and execution</h2><p>The default lean build uses Lumen's ClassAlloc, bytecode for run/eval, a lazily initialized Compio runtime, and memory-pressure checks that can reclaim unused memory. Optional intl and temporal features remain disabled by default.</p>`},
{ id:"benchmarks",group:"Internals",title:"Benchmarks",description:"Early v0.1 alpha measurements, with their limitations and reproduction instructions.",source:"docs/BENCHMARKS.md",body:`
<h2>How to interpret these benchmarks</h2><p><strong>Take these numbers with a grain of salt.</strong> These are project-run microbenchmarks on one Linux four-core host. Zia is still alpha and has a narrower implementation scope than mature runtimes. Its lean default build omits optional Intl and Temporal features and does not yet ship the same breadth of APIs, compatibility layers, ecosystem integration and tooling as Bun or Node.js. This is not a feature-equivalent comparison, a production workload, or independent validation. As Zia grows, the performance and memory profile may change.</p><p>The measurements are useful for tracking this implementation over time. They are not a claim of overall runtime superiority. Bun leads in several measured workloads, and Node.js also leads Zia in some four-worker cases.</p><h2>Startup and peak RSS</h2><table><thead><tr><th>Runtime</th><th>Median cold start</th><th>Peak RSS</th></tr></thead><tbody><tr><td>Zia 0.1.0</td><td>7.33 ms</td><td>12.12 MB</td></tr><tr><td>Bun 1.2.14</td><td>25.65 ms</td><td>23.24 MB</td></tr><tr><td>Node.js 22.23.5</td><td>60.76 ms</td><td>23.24 MB</td></tr></tbody></table><p>Zia was measured in bytecode mode using ClassAlloc and a stripped 15.04 MB binary, on a Linux four-core host. Cold start is the median of 20 runs.</p>
<h2>HTTP keep-alive throughput</h2><table><thead><tr><th>Workload</th><th>Zia req/s</th><th>Bun req/s</th><th>Node req/s</th></tr></thead><tbody><tr><td>Plaintext 1 worker</td><td>70,426</td><td>59,071</td><td>18,160</td></tr><tr><td>Plaintext 4 workers</td><td>80,939</td><td>120,565</td><td>69,403</td></tr><tr><td>JSON 4 workers</td><td>82,326</td><td>106,435</td><td>66,166</td></tr><tr><td>URL + Headers 4 workers</td><td>53,604</td><td>88,869</td><td>56,070</td></tr><tr><td>POST JSON echo 4 workers</td><td>48,601</td><td>84,790</td><td>51,751</td></tr></tbody></table><p>Run D used auto-JIT for Zia serve, wrk 4.1.0 with 2 threads, 64 connections and 5 seconds per run. Bun leads in the four-worker plaintext and JSON scenarios. Both Bun and Node.js lead Zia in the four-worker URL + Headers and POST JSON echo scenarios shown above. Higher throughput is better for these specific tests; it is no substitute for testing a representative application.</p><h2>Reproduce</h2><pre><code class="language-shell">cargo build --release -p zia-cli
python3 scripts/bench_keepalive.py
python3 scripts/bench.py</code></pre><p>The keep-alive benchmark requires wrk; Node.js and Bun are optional comparison runtimes. See the complete <a href="https://github.com/spellsaif/zia/blob/main/docs/BENCHMARKS.md">repository benchmark notes</a>.</p>`},
{ id:"contributing",group:"Internals",title:"Contributing",description:"Work on Zia, run the test suite, and inspect the source.",source:"README.md",body:`
<h2>Local checks</h2><pre><code class="language-shell">cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace</code></pre><h2>Optional engine features</h2><pre><code class="language-shell">cargo test -p zia-core --features intl,temporal</code></pre><p>Intl and Temporal are optional Lumen features disabled by default to keep the binary lean.</p><h2>Find your way around</h2><ul><li><a href="https://github.com/spellsaif/zia/tree/main/crates/zia-cli">zia-cli</a> — entry point and CLI tests.</li><li><a href="https://github.com/spellsaif/zia/tree/main/crates/zia-core">zia-core</a> — runtime and host event loop.</li><li><a href="https://github.com/spellsaif/zia/tree/main/crates/zia-ops">zia-ops</a> — built-in globals and host APIs.</li><li><a href="https://github.com/spellsaif/zia/tree/main/crates/zia-ts">zia-ts</a> — Oxc integration.</li></ul><p>Open an <a href="https://github.com/spellsaif/zia/issues">issue</a> with a clear reproduction, expected behavior, runtime version and platform. Read the <a href="https://github.com/spellsaif/zia/blob/main/docs/PRD.md">project architecture and roadmap</a>.</p>`}
];
