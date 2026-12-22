# Zia

A pure-Rust JavaScript and TypeScript runtime built on [`lumen`](https://github.com/spellsaif/lumen) and `compio` (thread-per-core completion I/O), with opt-in `--sandbox` capability permissions configured via `zia.json` / `zia.jsonc`.

See [docs/PRD.md](docs/PRD.md) for the locked architecture and phased roadmap.

## Workspace Layout

| Crate | Purpose | Safety |
| :--- | :--- | :--- |
| `crates/zia-cli` | `zia` binary entrypoint, CLI flags, `zia.jsonc` config, worker spawning | `#![forbid(unsafe_code)]` |
| `crates/zia-core` | Thread-local event loop (`lumen` + `compio`), Promise table, Memory Governor | Adapter boundary for `lumen` |
| `crates/zia-ops` | Host APIs (`console`, timers, `Zia.*`, networking) | `#![forbid(unsafe_code)]` |
| `crates/zia-ts` | TypeScript/JSX stripping (`oxc_transformer`) & module resolution (`oxc_resolver`) | Phase 3 |

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Optional `lumen` features are re-exported on `zia-core` (disabled by default to keep binaries, build times, and cold starts lean):

```sh
cargo test -p zia-core --features intl,temporal
```
