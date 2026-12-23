# AGENTS.md — Static Web Server (SWS)

SWS is a cross-platform, high-performance, async static file server written in Rust. Built on `hyper` v1 + `tokio`. Binary target: ~4MB. Edition 2024, MSRV 1.88.0.

## Quick Start

```bash
# Build with all features
cargo build --release --features all

# Format check (exactly as CI runs it)
cargo fmt --all -- --check tests/*.rs

# Lint (must pass with zero warnings before commit), for both feature sets
cargo clippy --features all -- -D warnings
cargo clippy --features all --tests -- -D warnings
cargo clippy --no-default-features -- -D warnings
cargo clippy --no-default-features --tests -- -D warnings

# Run tests
cargo test --features all
cargo test --no-default-features

# Run one integration file, one test in it, or the unit tests of one module
cargo test --features all --test compression
cargo test --features all --test compression -- <test_name>
cargo test --features all --lib control_headers

# Run locally (default port 8080, default root ".")
cargo run --features all -- -d tests/fixtures/public -g trace
```

While working, run the tests for what you changed. Run the full set above once, when the change is finished; repeat it only after a further code change. Benchmarks and old-versus-new comparisons are for performance work, or when asked. For a bug that is hard to reproduce or a security fix, check as much as it needs.

Pitfalls:
- Use `--features all`, never `--all-features`: the latter enables both `tls-ring` and `tls-fips`, which `src/tls.rs` rejects with `compile_error!`
- `.cargo/config.toml` sets `--cfg tokio_unstable`, but an exported `RUSTFLAGS` replaces it and `--features all` fails with `cannot find function default_runtime_collector`. If the shell sets `RUSTFLAGS`, run `RUSTFLAGS="$RUSTFLAGS --cfg tokio_unstable" cargo ...`
- `--no-default-features` is the strict build: `#![deny(dead_code)]` and `deny(warnings)` turn feature-only items and imports into errors

## Project Rules (non-negotiable)

- `#![forbid(unsafe_code)]` — no `unsafe` anywhere
- `#![deny(missing_docs)]` — every public item, field, and variant needs a `///` doc comment
- No `unwrap()` / `expect()` in production code (use `?` or match)
- No commented-out code — delete it, git preserves history
- All clippy warnings treated as errors
- New dependencies must not increase binary size >100KB unless they replace existing functionality or gate behind a feature flag
- Commits, PR text, and code carry no AI attribution (`Co-Authored-By` trailers, "Generated with" lines): the maintainer treats it as unrelated content
- Leave `CHANGELOG.md` out of PRs: the maintainer writes the entries at release time

## Architecture

```
settings/  →  server/opts.rs  →  service.rs  →  handler.rs  →  static_files/
 (parse)        (init)            (hyper)         (pipeline)      (serve file)
```

### Request Pipeline (linear, 3 phases)

**Pre-processing** (may short-circuit): method check → health probes (`/livez`, `/readyz`) → CORS → basic auth (all methods; CORS preflights exempt) → metrics → maintenance → redirects → rewrites → virtual hosts → markdown negotiation → image negotiation

**Core**: `static_files::handle()` — path sanitization, memory cache, resolution (index files, pre-compressed variants), security checks, dir listing, conditional requests (ETag), byte-range

**Post-processing** (additive, runs on every response): fallback page → CORS headers → markdown content-type → image `Vary` → text charset → static compression `Vary` → dynamic compression → cache-control → security headers → custom headers

The numbered table with short-circuit behavior lives in `.agents/skills/design/SKILL.md`.

Rules: pre-processing steps return early when they handle the request. Post-processing steps are additive — no step removes headers set by prior steps. Custom headers take final precedence.

### Key Modules

The module map, with what each file owns, is in `.agents/skills/design/SKILL.md`.

## Configuration

Three channels, one `General` struct. clap resolves CLI arg → `SERVER_*` env var → compiled default; then, if a config file is loaded (`sws.toml` by default), every key present in its `[general]` table **overrides** that value (`settings/mod.rs`). Advanced rules (`[[advanced.headers]]`, rewrites, redirects, virtual hosts, `[advanced.memory-cache]`) are TOML-only. Feature-gated settings use `#[cfg(feature = "...")]`. Validate everything at startup — never per-request.

Adding an option touches `settings/cli.rs`, `settings/file.rs`, `settings/mod.rs`, `handler_opts.rs` (`RequestHandlerOpts`), `server/opts.rs`, and `testing.rs`; see `.agents/skills/design/SKILL.md`.

## Feature Flags (Cargo + `#[cfg]`)

Feature list, what each one gates, and what it implies: `.agents/skills/design/SKILL.md`. Every feature is on by default except `experimental` and `tls-fips` (`tls-ring` is the default provider). Aliases: `all` (= `default` + `experimental`), `default-fips`, `all-fips`. `experimental` needs `--cfg tokio_unstable`, set in `.cargo/config.toml`.

## Coding Conventions

### Error Handling
- Crate types: `crate::Result<T>` and `crate::Error` (anyhow). Use `StatusCode` for HTTP-level errors
- Wrap with context: `fallible_op().with_context(|| "failed to parse config")?`
- Log at boundaries: modules return errors, `handler.rs` logs and converts to status codes

### Async
- Runtime: `tokio` (multi-threaded). HTTP framework: `hyper` v1
- Offload CPU-heavy work via `tokio::task::spawn_blocking`
- Never call `block_on` inside async context

### File System
- Canonicalize root dir once at startup (`server/opts.rs`)
- Path traversal: `sanitize_path()` → `static_files::security::enforce()` (containment → symlink policy → hidden files)
- Prefer `&Path` over `&PathBuf`, `impl AsRef<Path>` for public APIs

### Response
- Use `crate::body::empty()`, `crate::body::full(x)`, or `crate::body::stream(s)`
- Stream files — never buffer full file in memory (exception: small generated responses)

### Performance
- Pre-compute at startup: canonicalize paths, compile regex, build automata
- Avoid allocations in hot path: `&Path` not `PathBuf`, `&[u8]` not `Vec<u8>`
- `#[inline]` on small hot functions when a bench shows it helps, `#[cold]` on error paths
- Prefer `filter_map` over `filter().map()`, `ok_or_else` over `ok_or`

## Testing

### Unit Tests
Location: `#[cfg(test)] mod tests { ... }` at bottom of each source file. Naming: `fn feature_scenario_description()`.

### Integration Tests
Location: `tests/` directory. One file per feature (`tests/compression.rs`, `tests/cors.rs`, etc.). Use fixtures from `tests/fixtures/public/` and TOML configs from `tests/fixtures/toml/`. `fixture_req_handler_opts()` hard-codes `cors` and `memory_cache` to empty; set them explicitly when testing those features.

### Handler Test Pattern
```rust
use static_web_server::testing::fixtures::*;

#[tokio::test]
async fn feature_scenario() {
    let opts = fixture_settings("toml/handler_fixtures.toml");
    let general = General { /* overrides */, ..opts.general };
    let req_handler = fixture_req_handler(fixture_req_handler_opts(general, opts.advanced));
    // Build request, call handle, assert on response
}
```

### Static File Tests
Call `static_files::handle()` directly with `HandleOpts` for isolated file-serving logic tests.

## Security

- Path traversal prevented in layers: `sanitize_path()` → containment (`canonicalize` + prefix check) → symlink component check → hidden file check
- Fail closed: traversal, containment, and hidden-file denials return 404 (not 403) to avoid info leakage; only symlink-policy denials return 403
- Report vulnerabilities privately per `SECURITY.md`
- TLS 1.2+ only. HTTP/2 requires TLS. Security headers auto-enable with TLS
- Never commit secrets, `.env` files, or private keys. TLS keys: `chmod 600`

## Core Principles

- **Correctness above all.** Build production-grade software, not prototypes. Prioritize correctness, reliability, and maintainability over expedient shortcuts.
- **Every change requires a test.** Every code change must be accompanied by a test that fails before the change and passes after it. No behavioral change is complete without objective verification.
- **Enforce invariants explicitly.** Critical assumptions and invariants must be asserted, not silently ignored. Fail fast on invalid states rather than masking defects with defensive conditionals that obscure root causes.
- **Own regressions end-to-end.** Any test failures introduced by your change are your responsibility to investigate and resolve. Do not defer by comparing against another branch or attempting to prove the failure is pre-existing. Diagnose the failure, identify the root cause, and either fix it or provide conclusive evidence that it is unrelated.
- **Evidence over assumptions.** Every debugging hypothesis must be validated with reproducible evidence. Never speculate, infer causality without proof, or implement fixes based on unverified assumptions. Root-cause analysis must be grounded in observable facts.

## Detailed Skill References

For in-depth guidance, load the skill files in `.agents/skills/` (`.claude/skills` is a symlink to `.agents/skills`; Claude-specific files such as `.claude/settings.json` live beside it):

| Skill | Load when |
|-------|-----------|
| `design/SKILL.md` | Adding a config option, pipeline step, feature flag, or cross-module feature. Canonical module map, pipeline table, defaults |
| `rust-conventions/SKILL.md` | Editing anything under `src/`; CI-parity commands, lints, feature-gating, module pattern |
| `coding-style/SKILL.md` | Naming, function shape, nesting, comments, `#[cfg]` placement, log wording; code that reads as one author's |
| `testing/SKILL.md` | Writing or fixing tests, fixtures, proptests, fuzz targets, benches |
| `security/SKILL.md` | Touching path handling, auth, CORS, TLS, headers, or untrusted input |
| `static-file-serving/SKILL.md` | Compression, caching, ETag, ranges, listing, TOML rules, user-facing examples |
| `performance/SKILL.md` | Hot-path changes, benchmarks, profiling, new dependencies |
| `code-quality/SKILL.md` | Reviewing a diff or checking a change is done |
| `issue-tracking/SKILL.md` | Triaging, reproducing, and fixing bugs |
| `prose/SKILL.md` | Commit messages, CHANGELOG, PR text, rustdoc, docs |
| `pr-review/SKILL.md` | Reviewing a standard PR or an advisory (private-fork) PR |
| `security-advisory/SKILL.md` | Drafting or updating a GitHub Security Advisory |

## Further Reading

- Documentation for v3: https://github.com/static-web-server/docs/tree/master/src/v3
- Documentation for v2: https://github.com/static-web-server/docs/tree/master/src/v2
