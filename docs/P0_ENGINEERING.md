# P0 engineering invariants and evidence plan

Base inspected: `e60e6ad020fdc4ad4b05b573132143fb116f785b`.
This is a source review, not a reproduced bug report or performance result.

## Non-negotiable constraints
- Keep Lumen responsible for ECMAScript execution; do not fork its semantics.
- Preserve Compio and worker-local JS ownership; no JS values across threads.
- Coerce and validate JS arguments before native state borrows or I/O submission.
- Keep host permissions explicit and consistently enforced; capability checks are not OS isolation.
- Use Web standards as contracts; document unsupported cases and deviations.
- Avoid new dependencies unless alternatives, size, maintenance and platform impact justify them.
- Preserve the simple buffered HTTP fast path where correctness permits.
- Do not make unmeasured speed, memory, or compatibility claims.

## Evidence to collect before merge
| Concern | Source evidence | Verification / merge gate |
| --- | --- | --- |
| Web semantics | docs/COMPATIBILITY.md documents incomplete streaming decode and missing interfaces | Pin upstream WPT revision; pass selected supported tests; publish known failures and distinguish project contracts from official WPT |
| Blocking DNS | crates/zia-ops/src/lib.rs: zia_fetch and zia_ws_connect call synchronous ToSocketAddrs | Local delayed resolver fixture, timers remain responsive; loopback regression, cancellation and permission tests |
| Stream backpressure | HttpStreamBody and WsSender use VecDeque; serve.js pumpStream submits synchronously; h2_server.rs sends data without reserving capacity | Local slow-consumer correctness and queue accounting; bounded pending bytes; cleanup on disconnect; H1/H2 regression tests |
| Memory governance | memory.rs tracks ArrayBuffers and some I/O; Critical invokes reclamation, not a hard process cap | Inventory ownership and accounting; test reserve/drop/abort; compare tracked bytes and RSS without equating them |
| Completion lifecycle | PromiseTable takes entries; event_loop records commands, completions and cancellation separately | Test success/error/cancel/shutdown; settle once; resource release once; no leak; preserve JS microtask ordering |
| Benchmark quality | BENCHMARKS.md historical numbers and missing exact original launch scripts | Run equivalent workloads on same machine with pinned revisions, raw results, failures, latency, memory totals, repeat runs; no new claims until measured |

## Review template
1. State the workload or spec requirement.
2. Link the test or measurement demonstrating the need.
3. Compare alternatives and explain why the change fits the worker-local architecture.
4. Identify affected resource ownership, cancellation, permissions and shutdown.
5. Explain ABI/API and dependency changes.
6. Include targeted tests, full CI and baseline performance comparison where applicable.
7. Document tradeoffs, limitations and rollback.

## Source references
- https://min-common-api.proposal.wintertc.org/
- https://github.com/web-platform-tests/wpt
- https://streams.spec.whatwg.org/
- https://fetch.spec.whatwg.org/
- https://encoding.spec.whatwg.org/
- https://compio.rs/docs/compio/io
- https://compio.rs/docs/compio/net/resolve
- https://docs.rs/h2/latest/h2/struct.SendStream.html

No benchmark or independent execution results are claimed by this document.
