# Security Policy

## Status

Zia is currently **alpha** software (`0.1.x`). Breaking changes and hardening work are ongoing; treat it accordingly before deploying to sensitive production environments.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Use GitHub's private vulnerability reporting flow at:
`https://github.com/spellsaif/zia/security/advisories/new`

*(Maintainer note: ensure **Settings → Code security → Private vulnerability reporting** is enabled for this repository.)*

When reporting, please include:
- A minimal reproduction script or command (and exact commit/version).
- Whether `--sandbox`, `--jit`, or `zia serve` was used.
- Expected vs. actual behavior and impact assessment.

## Security Model Boundaries

- **Opt-in `--sandbox`:** By default, `zia run`, `zia serve`, and `zia eval` run with full local system access. Passing `--sandbox` enables explicit capability checks (`read`, `write`, `net`, `env`) enforced by Zia in user space.
- **Not OS-level isolation:** Capability checks are **not** equivalent to OS containers, seccomp, namespaces, or VM sandboxing (see [docs/ENGINEERING.md](docs/ENGINEERING.md)). Do not rely on `--sandbox` alone to run hostile, untrusted native workloads.
- **Memory safety:** `zia-cli` and `zia-ops` enforce `#![forbid(unsafe_code)]`; minimal `unsafe` code in `zia-core` is limited to Unix signal handling (`crates/zia-core/src/shutdown.rs`).
