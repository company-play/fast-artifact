# The benchmark

`fast-artifact-bench` (`crates/bench`) runs the stock `actions/upload-artifact` and
`actions/download-artifact` against fast-artifact on the same inputs, checks every download
gives the files back, and writes the numbers to `bench/results/`.

## Running it

It needs Node (the stock actions are JavaScript actions), `npm` for the `node_modules` input,
and GitHub reachable once to fetch the stock actions. The real numbers are taken on Linux.

```
cargo run --release -p bench                                  # everything, free network
cargo run --release -p bench -- --model-network               # everything, network modelled
cargo run --release -p bench -- --pack-only                   # packing settings
cargo run --release -p bench -- --quick --only log,random     # a quick check, inputs of 16 MiB
cargo run --release -p bench -- --readme bench/results/<machine>.json   # rewrite this file's block
```

A full run on a 4-CPU Linux machine:

```
cargo run --release -p bench -- --machine linux-4cpu
cargo run --release -p bench -- --machine linux-4cpu-network --model-network
cargo run --release -p bench -- --machine linux-4cpu-pack --pack-only
```

Options:

| Option | What |
|---|---|
| `--only <input,...>` | Run these inputs only |
| `--quick` | Every input at most 16 MiB, kept apart from the full inputs |
| `--pack-only` | The stock upload, then fast-artifact's packer alone at several settings |
| `--model-network` | Pace the stand-in's connections like a real network (below) |
| `--down-mib-s`, `--up-mib-s`, `--connect-ms` | The model's rates and connection time |
| `--threads <n>` | Threads of the packer's "all threads" setting; default every CPU |
| `--machine <name>` | The results' file name; default the host name |
| `--work <dir>` | Where inputs and the run's files go; default `target/bench` |
| `--results <dir>` | Where results go; default `bench/results` |
| `--fast-artifact <binary>` | The binary to run; default `fast-artifact` built in release first |
| `--build-outputs <dir>` | The directory the `build-outputs` input copies; default `target/release` |

`fast-artifact-bench inputs [--quick] [--only ...]` only builds the inputs and prints where they
are; `fast-artifact-bench compare <source> <download>...` checks downloads against their source;
`fast-artifact-bench launchers` writes the two actions' entry files (`upload/index.js`,
`download/index.js`), which the repository does not hold; `fast-artifact-bench mark <file> <name>`
appends the clock and a name to a file; `fast-artifact-bench release <out> <platform>=<binary>...`
assembles one action for each major, in a directory named by its exact tag, and a manifest of
them (`CONTRIBUTING.md`). The `e2e` workflow uses `inputs`, `compare`, `mark`, and
`fast-artifact-bench github` to write its results (see Numbers).

## The stock actions

The stock actions are the released ones, unmodified: `crates/stock` pins each release
fast-artifact behaves as to a tag and its commit, fetches the tag's tarball from GitHub into
`target/stock-actions/`, checks the commit, reads `action.yml` for the file Node runs and the
inputs' defaults, and starts `node <entry>` with the environment a runner gives a JavaScript
action. Nothing imitates them. The benchmark runs the newest of each,
`actions/upload-artifact` v7.0.2 and `actions/download-artifact` v8.0.2, against fast-artifact
without `--as`, which behaves as they do.

## Arms

All arms of a run talk to one in-process stand-in for GitHub's artifact service
(`crates/fake-github`): its Twirp methods, the block blob uploads and the blob reads.

| Arm | What runs |
|---|---|
| Stock upload | The stock upload action |
| fast-artifact upload | The upload action's entry file, which starts the `fast-artifact` binary, as a runner starts it |
| Stock download of the stock artifact | The stock download action |
| fast-artifact download of the stock artifact | The download action's entry file |
| Stock download of the fast-artifact artifact | The stock download action |
| fast-artifact download of the fast-artifact artifact | The download action's entry file |
| Packing (`--pack-only`) | fast-artifact's packer as a library, writing to nowhere |

Every upload names the input's directory with `include-hidden-files: true`; every other input is
at its default, so `compression-level` is 6 on both sides. Each arm's time is its process's wall
time, start-up included. Peak memory is the largest resident memory of the arm's processes (Node,
and for fast-artifact the binary it starts). The artifact size is what the stand-in stored.

After each download the downloaded tree must equal the source as the stock actions restore it:
every file the upload took, under its name in the zip, links read through, empty directories left
out, byte for byte, and nothing else. The first difference fails the run, naming the path.

The stock action's zip code cannot be run alone, so `--pack-only` sets the packer against the
stock upload on the free network: the stock side is its zip plus a loopback copy.

## Inputs

Built under `--work` on first use and kept.

| Input | What |
|---|---|
| `diagnostics` | The `playwright` report (below) and a 64 MiB test log |
| `docker-image` | Node's official image (`node:24`, pinned by digest) as `docker save` writes it: one tar; needs Docker |
| `rust-target` | The `target/release` that `cargo build --release` leaves of bat 0.27.0 |
| `node-modules` | `npm install` of nine common packages at pinned versions, their dependencies as published before a fixed date |
| `system-tree` | `/usr/lib` and `/usr/share` copied up to 1 GiB, links kept, dangling ones dropped; Linux only |
| `one-tar` | The system tree as one tar file |
| `build-outputs` | This repository's `target/release`, or `--build-outputs` |
| `playwright` | The HTML report of a generated Playwright suite of 24 tests on generated pages, with traces, videos and screenshots on; needs Chromium, which it installs |
| `log` | 512 MiB of build-log-like lines from a fixed seed |
| `random` | 512 MiB from a fixed-seed generator |
| `file-4k`, `file-1m`, `file-8m`, `file-64m`, `file-512m` | The first 4 KiB, 1, 8, 64 and 512 MiB of the tar |

## The network model

The stand-in serves on loopback, so by default the network costs nothing and the times are the
actions' own work: reading, compressing, hashing, zip handling, unpacking, writing and start-up.

`--model-network` makes the stand-in pace every connection on its own: answer bodies at 17 MiB/s,
request bodies at 33 MiB/s, and 100 ms before a new connection's first request is read: about
what one connection from a runner to GitHub's artifact store gives. A client on one connection
then gets one connection's rate and a client on many gets many, as on GitHub.

It is not GitHub: there is no shared limit across connections, no TCP slow start, loss or
congestion, and no service time on GitHub's side. Results taken with it say "modelled network"
and carry the model in every row; they are not measurements against GitHub.

## Results

`bench/results/<machine>.json` holds every row: the input and its file count and size, the arm,
the packing setting where there is one, seconds, the artifact's size, peak memory, and the
machine (CPU model and count, memory, operating system), Node's version, the stock actions' tags
and commits, fast-artifact's version and commit, the flags and the network model.
`bench/results/<machine>.md` is the report made from it, and `--readme` puts its headline tables
at the end of this file, between the `bench:start` and `bench:end` comment lines.

## Numbers

Whole steps of one job of the [`e2e` workflow](../.github/workflows/e2e.yml) on a 4-CPU runner
(Play Compute `play-4vcpu`, Ubuntu 24.04), against GitHub's artifact service:
`actions/upload-artifact@v7` and `actions/download-artifact@v8` next to the released
`company-play/upload-artifact` and `company-play/download-artifact` at the release the workflow names, defaults on both sides, one step at a time, on three artifacts. GitHub records a step's
time to the second, so the job takes its own: a step before each measured step, and one after the
last, only writes the clock, and a step's time is from the one before it to the one after it. That
is the step whole, with the runner's work between steps, which both sides pay alike. Each side
downloads the artifact it uploaded.

<!-- github:start -->

| Artifact | Upload: stock | fast-artifact | Download: stock | fast-artifact | Size, MiB: stock | fast-artifact | Smaller |
|---|---:|---:|---:|---:|---:|---:|---:|
| Playwright report and test log (24 tests: traces, videos, screenshots); 170 files, 163 MiB | 6.55 s | 2.88 s | 22.38 s | 5.70 s | 109.0 | 107.9 | 1.1% |
| Docker image (docker save of node:24, one tar); 1 file, 1.1 GiB | 35.01 s | 5.08 s | 65.99 s | 8.92 s | 391.1 | 378.9 | 3.1% |
| Rust build (target/release of bat 0.27.0); 2,447 files, 501 MiB | 17.37 s | 4.07 s | 31.80 s | 5.48 s | 181.9 | 176.3 | 3.1% |

Each side also downloaded the other's artifacts, and every download gave its source back byte
for byte. The results file lists every step's time, those downloads included.

<!-- github:end -->

Every download of the run, in every pairing, was compared with its source and gave it back byte
for byte. Every step and every artifact's size in bytes is in
[`results/github-play-4vcpu.md`](results/github-play-4vcpu.md).

### Reproducing them

```
gh workflow run e2e.yml -f runner=<label> -f runner-words="a 4-CPU <whose> runner"
```

The job builds the benchmark and the three inputs, runs every upload and download as a step of its
own, one at a time, and compares every download with its source. Its last step,
`fast-artifact-bench github`, reads the clock marks and, from GitHub, the artifacts' sizes, and
rewrites the table above, `results/github-<label>.md`, and the README's chart
(`docs/bench-light.svg`, `docs/bench-dark.svg`) with its text. The rewritten files are the run's
`results` artifact and the table is on the run's page; the table, the results file and the chart
in this repository are that artifact's.

<!-- bench:start -->
<!-- bench:end -->
