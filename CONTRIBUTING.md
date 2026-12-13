# Contributing

Issues and pull requests are welcome.

- Build and test with `cargo test` and `cargo build --release`. A C compiler is needed for the
  bundled libdeflate, and Node for the tests that run the stock actions.
- Run `cargo fmt` and `cargo clippy --all-targets` before a pull request.
- A change to speed or size comes with numbers from `cargo run --release -p bench` on a Linux
  machine, before and after, against the stock actions ([`bench/README.md`](bench/README.md)).
- A change to what is written to the zip or sent to GitHub comes with a test that the stock
  `actions/download-artifact` still reads the result; `crates/stock` runs it.
- `unsafe` stays in `pardeflate` and `libdeflate-chunk-sys`, each use with its reason.

By contributing you agree that your contribution is under the MIT license of this repository.
