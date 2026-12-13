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

## Cutting a release

A release is a commit on the `release/v1` branch: `main` plus what a runner needs to run the
actions without building anything.

1. Build `fast-artifact` for each platform: Linux x64 by the `release build` workflow (against an
   old glibc), macOS by `cargo build --release --target aarch64-apple-darwin` and
   `x86_64-apple-darwin`. Strip each and put it in `dist/` as `fast-artifact-<os>-<cpu>`, named
   as Node names them (`linux-x64`, `darwin-arm64`, `darwin-x64`).
2. Write the entry files: `cargo run -p bench -- launchers`.
3. Merge `main` into `release/v1`, force-add `dist/` and the two `index.js`, commit, tag `vX.Y.Z`,
   move the `v1` tag to it, and publish the GitHub release with the binaries and their SHA-256.

By contributing you agree that your contribution is under the MIT license of this repository.
