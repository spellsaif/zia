# On-demand Web API performance evidence

Ordinary CI (format, Clippy, workspace tests on Linux/macOS/Windows, optional features) runs on pull requests and pushes to main. The separate **Web API performance evidence** workflow builds two isolated release binaries and runs only when manually requested. It is not a release benchmark or an automatic performance gate.

## Run an investigation

1. Open Actions → Web API performance evidence → Run workflow.
2. Select the branch or tag containing the candidate. The workflow uses its exact dispatch commit, not a moving ref.
3. Enter the full 40-character baseline commit SHA from this repository. Use a commit that supports the shared benchmark workload; choose distinct commits.
4. Choose `decoder` (UTF-8 decoding, stream boundaries) or `event` (standalone events, abort and in-flight fetch cancellation). Enable diagnostics only if you need targeted profiling.
5. Review the logs and download the `web-api-evidence-<mode>` artifact.

Each invocation builds baseline and candidate on the same Linux runner, uses alternating samples, and records commit IDs, binary hashes, toolchain, request throughput, latency percentiles, cold process startup, and sampled process RSS. It also runs the corresponding pinned WPT subset and, optionally, the original targeted diagnostic. Decoder diagnostics may copy the same test-only fixture into the temporary baseline worktree; release binaries are built before this and neither source branch is changed. The baseline must build with the available Rust toolchain and support the shared workload. An unsupported baseline is an invalid comparison, not proof of a performance regression.

The application fixture installs a pinned Hono package in a temporary directory with install scripts disabled; it adds no runtime dependency. The decoder subset allows only the documented unsupported UTF-16 case (or a fully passing subset). Event coverage is standalone, not browser DOM conformance.

Compare results within a single invocation. A passing run verifies the workload and selected conformance tests, not a performance threshold. Review raw samples, correctness and representative measurements before drawing conclusions; rerun noisy or marginal cases. Identical binary hashes are valid evidence that timing differences may be noise. Do not extrapolate these limited workloads to every application.
