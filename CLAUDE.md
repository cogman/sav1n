# CLAUDE.md

Guidance for Claude Code working in the `sav1n` repository.

## Project documentation

The [README](Readme.md) indexes the Diátaxis documentation under `docs/`:

- [First encode tutorial](docs/tutorials/first-encode.md)
- [Encoding configuration](docs/how-to/configure-encoding.md) and [development commands](docs/how-to/development.md)
- [CLI and requirements reference](docs/reference/cli.md)
- [Pipeline architecture](docs/explanation/pipeline.md) and [quality metrics](docs/explanation/quality-metrics.md)

## Notes for Claude Code

- Prefer standard Rust tooling (`cargo ...`); see the development guide for build, test, formatting, and lint commands.
- Keep `Cargo.lock` in sync with `Cargo.toml` when modifying dependencies.
- The pipeline relies heavily on external binaries; make sure they are present before executing it.
- The codebase is primarily asynchronous Rust; avoid introducing blocking calls unless wrapped in a dedicated thread pool.
