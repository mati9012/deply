# Contributing to Deply

The Polish version of these rules is in `CLAUDE.md`. Change both together.

## Decisions

- The project owner makes product, architecture and security decisions. If the plan leaves a choice open, ask before writing code.
- Decisions already made are listed in `docs/architecture.md`.
- Keep each change to its agreed scope.

## Code

- Code explains itself through precise names, small functions and named constants.
- No comments in any file. Improve the name or write it down in `docs/`. Shebangs, tool directives and the version next to a pinned GitHub Action are the exceptions.
- No dead code and no duplication.
- Turn external input into the types in `crates/core/src/values.rs` at the boundary.
- The linter blocks `unsafe`, `unwrap`, `expect` and `panic!`.

## Security

- Start every change by asking what an anonymous API client, a hostile Dockerfile or a compromised application could do with it.
- Never run shell commands built from user input.
- User containers do not get the Docker socket, host paths or privileged mode by default. Only services whose Compose file asks for them do, because the owner of the panel owns the server, and only in applications the owner controls, never from another account. None gets access to the Caddy admin API.
- Secrets never appear in the repository, logs, API responses or images. Store tokens and codes only as hashes.
- Add new API routes to the protected router. A public route needs the owner's approval.
- Pin images to digests and GitHub Actions to commit SHAs.

## Tests

Every behaviour change needs an end-to-end test against real Docker, PostgreSQL, BuildKit and Caddy. A safeguard needs a test that tries to get around it.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace --lib --bins
npm --prefix apps/web run lint
npm --prefix apps/web run build
cargo test --package deply --test e2e -- --test-threads=4
```

## Git

`main` is protected. Open a pull request and wait for a green CI run. By contributing you agree to license your work under AGPL-3.0-only.
