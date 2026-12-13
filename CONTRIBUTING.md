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

A release is a commit in each of the two release repositories, `company-play/upload-artifact` and
`company-play/download-artifact`: the action's definition at the root, the file that starts it,
and the binaries in `dist/`. `uses:` names those repositories; this one holds the source.

1. Set the version in `Cargo.toml`, in the README's diff and in the `e2e` workflow's `uses:`
   lines. Build `fast-artifact` for each platform, named as Node names them:
   - `linux-x64` and `linux-arm64`: `cargo zigbuild --release -p fast-artifact --target
     x86_64-unknown-linux-gnu.2.17`, and the same for `aarch64-unknown-linux-gnu.2.17`, so the
     binaries run on any glibc from 2.17. Zig turns 512-bit vectors off unless told otherwise,
     which libdeflate's AVX-512 checksum does not compile under: the x64 build sets
     `CFLAGS_x86_64_unknown_linux_gnu=-mevex512`;
   - `darwin-arm64` and `darwin-x64`: `cargo build --release -p fast-artifact --target
     aarch64-apple-darwin`, and the same for `x86_64-apple-darwin`, with
     `MACOSX_DEPLOYMENT_TARGET=11.0`.
2. Assemble the two repositories' files:
   `cargo run -p bench -- release <out> linux-x64=<binary> linux-arm64=<binary> darwin-arm64=<binary> darwin-x64=<binary>`.
3. Commit each `<out>/<name>` as its repository's `main` and tag it `vX.Y.Z`. Publish that tag's
   GitHub release there with "Publish this Action to the GitHub Marketplace" ticked.
4. Tag this repository `vX.Y.Z` at the commit the binaries were built from, and publish its GitHub
   release with the binaries' SHA-256 (`shasum -a 256 dist/*` in either release repository).
5. Start the `e2e` workflow once, which measures the release (`bench/README.md`), and commit the
   results it keeps.

By contributing you agree that your contribution is under the MIT license of this repository.
