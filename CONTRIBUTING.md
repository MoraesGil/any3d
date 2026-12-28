# Contributing to any3d

Keep examples synthetic and easy to reproduce. A few triangles with an explicit expected result make a useful regression test.

## Local checks

Use a stable Rust toolchain with Clippy and rustfmt. Run the commands below from the checkout. The installer tests create a temporary home. The last command uses `jq`.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --release --locked
./tests/install.sh
cargo build --release --locked
PATH="${CARGO_TARGET_DIR:-$PWD/target}/release:$PATH" ./examples/demo.sh
```

For a property change, verify a direct read against the expanded pack. Check scoped selectors, malformed data, missing values and member order. For a mesh edit, compare the changed faces and all untouched members. Include a case that must fail without creating or replacing output.

## Reporting a problem

Include the command, any3d version, operating system, slicer version, expected result and actual result. Provide a minimal synthetic fixture when possible. Keep original print projects, private paths, printer identifiers and credentials out of issues, test logs and screenshots.

For performance claims, include the scope, tokenizer or clock, fixture size, build type, individual measurements and validation method. See the [benchmark notes](benchmarks/README.md).
