# Develop and verify Sav1n

Run these commands from the repository root with the Rust toolchain installed.

## Build and run

```bash
cargo build --release
cargo run --release -- -i input.mkv -v script.vpy -e 4 -t 95 -c 2 -o av1
```

Running an encode also requires the external programs and VapourSynth plugins described in the [requirements reference](../reference/cli.md#requirements).

## Check changes

```bash
cargo fmt -- --check
cargo clippy -- -D warnings
cargo check
cargo build --release
cargo test
```

Run one test with `cargo test <test_name>`, or check documentation navigation and CLI coverage with `cargo test --test documentation`. Some tests are ignored because they require real external encoders and metric tools; see their annotations for prerequisites. CI also runs `bash run_code_coverage.sh`.

For intentional dependency updates, `cargo update` updates the lockfile. Keep `Cargo.lock` in sync with `Cargo.toml` when modifying dependencies.

For an overview of the asynchronous orchestration and modules, see [the encoding pipeline](../explanation/pipeline.md).
