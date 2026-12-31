# Engineering principles

Zia is a Rust-native JavaScript and TypeScript runtime built around Lumen and Compio. These principles guide runtime changes and code review; they are acceptance criteria, not claims that every existing implementation already satisfies them.

## Architecture and scope

- Keep ECMAScript execution and semantics in Lumen; contribute engine improvements upstream where practical.
- Preserve Compio's asynchronous I/O and worker-local JavaScript ownership. Do not move JavaScript values across worker threads.
- Keep host capabilities explicit; capability checks are not equivalent to operating-system isolation.
- Coerce and validate JavaScript arguments before native state borrows or I/O submission.
- Prefer Web-standard contracts and document unsupported cases in [Compatibility](COMPATIBILITY.md). Do not pursue full Node.js compatibility by default.
- Justify new dependencies by functionality, maintenance, binary size and platform impact.
- Preserve simple buffered HTTP paths when correctness permits. Optimize measured bottlenecks rather than speculative ones.

## Verification requirements

| Area | Required evidence for affected changes |
| --- | --- |
| Web semantics | Pin upstream Web Platform Tests revisions; distinguish upstream tests from project contracts and document unsupported cases. |
| Asynchronous I/O | Verify worker responsiveness during delayed operations using controlled local fixtures; cover normal completion, cancellation and errors. |
| Streaming | Verify byte accounting, backpressure, normal slow-consumer behavior, disconnect cleanup and applicable HTTP protocol regressions. |
| Resource ownership | Account for retained native buffers; test release on completion, cancellation and shutdown. Distinguish tracked bytes from process RSS and hard limits. |
| Completion lifecycle | Verify exactly-once settlement and resource release, including errors and cancellation; preserve JavaScript microtask ordering. |
| Performance | Compare equivalent workloads on the same machine with pinned revisions, repeated runs, raw results, failures, latency and clearly defined memory measurements. |

## Change review

1. State the workload, defect or specification requirement.
2. Link the test or measurement demonstrating the need.
3. Compare alternatives and explain the fit with the existing architecture.
4. Identify changes to resource ownership, cancellation, permissions and shutdown.
5. Explain API, ABI and dependency changes.
6. Run targeted tests and the applicable CI matrix; include baseline comparisons for performance-sensitive changes.
7. Document tradeoffs, limitations and rollback options.

Do not treat passing CI as proof of full conformance or production readiness. Do not publish unmeasured performance, memory or compatibility claims.

## References

- [WinterTC minimum common API](https://min-common-api.proposal.wintertc.org/)
- [Web Platform Tests](https://github.com/web-platform-tests/wpt)
- [WHATWG Streams](https://streams.spec.whatwg.org/)
- [WHATWG Fetch](https://fetch.spec.whatwg.org/)
- [WHATWG Encoding](https://encoding.spec.whatwg.org/)
- [Compio I/O](https://compio.rs/docs/compio/io)
- [Compio address resolution](https://compio.rs/docs/compio/net/resolve)
- [HTTP/2 send stream](https://docs.rs/h2/latest/h2/struct.SendStream.html)
