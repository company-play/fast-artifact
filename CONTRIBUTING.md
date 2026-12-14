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

A release is one commit for each changed major, in the release repository of its action,
`company-play/upload-artifact` or `company-play/download-artifact`: the action's definition at
the root, the file that starts it, and the binaries in `dist/`. Each such commit has an exact tag
of its own, numbered within its major (`v4.0.0`, then `v4.0.1`, and so on, never a stock
release's number), and the major's tag (`v4`) moves to it. `uses:` names those repositories and a
major's tag; this one holds the source. The binaries are the same in every action; each action
runs them as the stock release of its major (`--as`). `crates/releases` holds each major's exact
release, the stock release it behaves as and that release's commit.

1. Set the version of fast-artifact in `Cargo.toml`. Build `fast-artifact` for each platform,
   named as Node names them:
   - `linux-x64` and `linux-arm64`: `cargo zigbuild --release -p fast-artifact --target
     x86_64-unknown-linux-gnu.2.17`, and the same for `aarch64-unknown-linux-gnu.2.17`, so the
     binaries run on any glibc from 2.17. Zig turns 512-bit vectors off unless told otherwise,
     which libdeflate's AVX-512 checksum does not compile under: the x64 build sets
     `CFLAGS_x86_64_unknown_linux_gnu=-mevex512`;
   - `darwin-arm64` and `darwin-x64`: `cargo build --release -p fast-artifact --target
     aarch64-apple-darwin`, and the same for `x86_64-apple-darwin`, with
     `MACOSX_DEPLOYMENT_TARGET=11.0`.
2. Assemble the actions:
   `cargo run -p bench -- release <out> linux-x64=<binary> linux-arm64=<binary> darwin-arm64=<binary> darwin-x64=<binary>`.
   It writes `<out>/upload-artifact/v4.0.0/`, `<out>/upload-artifact/v5.0.0/`, and so on: one
   directory for each major, named by its repository and its exact tag, and `<out>/manifest.json`
   beside them, which lists each directory's repository, exact tag, major tag and the stock
   release it behaves as ([How it works](docs/how-it-works.md#how-a-release-is-assembled)).
3. The owner publishes, and only the owner. For each directory of a major that changed: a commit
   of its files at the root of its repository, tagged with its exact tag, then the major's tag
   moved to that commit. Exact tags fall under the repositories' tag rule and their releases are
   immutable, so an exact tag never moves; the major's tag is the one ref that moves. Then the
   GitHub release of each new exact tag, the newest of each repository with "Publish this Action
   to the GitHub Marketplace" ticked; this repository's tag `v<fast-artifact version>` at the
   commit the binaries were built from, with its GitHub release and the binaries' SHA-256
   (`shasum -a 256 dist/*` in any action directory); and a run of the `e2e` workflow, which
   measures the newest releases (`bench/README.md`), with the results it keeps committed.

By contributing you agree that your contribution is under the MIT license of this repository.
