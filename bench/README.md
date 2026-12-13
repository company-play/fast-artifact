# The benchmark

`fast-artifact-bench` (`crates/bench`) runs the stock `actions/upload-artifact` and
`actions/download-artifact` against fast-artifact on the same inputs, checks every download
gives the files back, and writes the numbers to `bench/results/`. The packing block at the end of
this file is generated from those files.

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
cargo run --release -p bench -- --machine c3-standard-4
cargo run --release -p bench -- --machine c3-standard-4-network --model-network
cargo run --release -p bench -- --machine c3-standard-4-pack --pack-only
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
are; `fast-artifact-bench compare <source> <download>...` checks downloads against their source.
The `e2e` workflow uses both.

## The stock actions

The stock actions are the released ones, unmodified: `crates/stock` pins each to a tag and its
commit, fetches the tag's tarball from GitHub into `target/stock-actions/`, checks the commit,
reads `action.yml` for the file Node runs and the inputs' defaults, and starts `node <entry>` with
the environment a runner gives a JavaScript action. Nothing imitates them.

## Arms

All arms of a run talk to one in-process stand-in for GitHub's artifact service
(`crates/fake-github`): its Twirp methods, the block blob uploads and the blob reads.

| Arm | What runs |
|---|---|
| Stock upload | The stock upload action |
| fast-artifact upload | `actions/upload/index.js`, which starts the `fast-artifact` binary, as a runner starts it |
| Stock download of the stock artifact | The stock download action |
| fast-artifact download of the stock artifact | `actions/download/index.js` |
| Stock download of the fast-artifact artifact | The stock download action |
| fast-artifact download of the fast-artifact artifact | `actions/download/index.js` |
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
request bodies at 33 MiB/s, and 100 ms before a new connection's first request is read. These are
what one connection from a 4-CPU runner 31 ms from GitHub's artifact store measured. A client on
one connection then gets one connection's rate and a client on many gets many, as on GitHub.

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

### Against GitHub

Whole steps in one job on a 4-CPU runner (Play Compute `play-4vcpu`, Ubuntu 24.04), against
GitHub's artifact service: `actions/upload-artifact@v7` and `actions/download-artifact@v8` next to
fast-artifact's two actions, on the same inputs, defaults on both sides. Two runs; a cell shows
both when they differ. Times are the step's, as GitHub records them, to the second.

| Input | Upload: stock | Upload: fast-artifact | Download: stock | Download: fast-artifact | Artifact: stock / fast-artifact, MiB | Smaller |
|---|---:|---:|---:|---:|---:|---:|
| `node_modules`, 23,980 files | 24-25 s | 4 s | 26-27 s | 6-8 s | 144.2 / 142.0 | 1.5% |
| One tar of a system tree, about 1 GiB | 30-31 s | 5 s | 62-64 s | 8-15 s | 323.2 / 315.0 | 2.5% |
| One 512 MiB build log | 12-13 s | 3 s | 17-20 s | 5-6 s | 94.82 / 86.11 | 9.2% |
| 512 MiB of random bytes | 18-19 s | 5 s | 100-110 s | 9 s | 512.2 / 512.0 | 0.0% |

The downloads of `node_modules` and the tar are of the artifact the stock upload made, read by
both; the log and the random file are each side's own. Every pairing was checked: the stock
download of a fast-artifact artifact (25-30 s and 53-57 s for the first two rows) and
fast-artifact's download of its own (6-7 s and 9-13 s) gave the source back byte for byte, as did
all the others. The workflow is [`.github/workflows/e2e.yml`](../.github/workflows/e2e.yml) and the
steps of both runs are in [`bench/results/github-play-4vcpu.md`](results/github-play-4vcpu.md).

### Packing alone

Taken by the earlier packing-only benchmark; `results/c3-standard-4-pack.*` hold its rows.

<!-- bench:start -->

Making the artifact zip, default setting against default setting: the stock action's own zip code
(`archiver`, zlib level 6, one thread) against fast-artifact (level 7, all cores).

| Input | Size, MiB | Stock | fast-artifact | Faster | Zip: stock | Zip: fast-artifact | Smaller |
|---|---:|---:|---:|---:|---:|---:|---:|
| `node_modules`, 19,907 files | 557.7 | 27.35 s | 3.62 s | **7.5x** | 174.1 | 172.7 | 0.8% |
| System tree, 9,592 files, links followed | 2,309.1 | 117.01 s | 13.17 s | **8.9x** | 933.6 | 923.0 | 1.1% |
| One 1 GiB tar | 1,024.0 | 41.62 s | 4.99 s | **8.3x** | 413.8 | 410.8 | 0.7% |
| Rust build outputs, 213 files | 26.44 | 1.23 s | 0.24 s | **5.2x** | 8.56 | 8.38 | 2.1% |
| One 512 MiB build log | 512.0 | 12.72 s | 2.49 s | **5.1x** | 95.58 | 86.11 | 9.9% |
| 512 MiB of random bytes | 512.0 | 14.90 s | 0.10 s | **149.0x** | 512.2 | 512.0 | 0.0% |
| One 64 MiB file | 64.00 | 2.82 s | 0.34 s | **8.2x** | 20.28 | 19.98 | 1.5% |
| One 8 MiB file | 8.00 | 0.37 s | 0.06 s | **6.2x** | 3.58 | 3.54 | 1.1% |
| One 1 MiB file | 1.00 | 0.08 s | 0.02 s | **5.1x** | 0.36 | 0.36 | 1.8% |

Measured on one Google Cloud `c3-standard-4` (4 vCPUs on 2 cores, 16 GB), Ubuntu 24.04, zip written
to nowhere so no network or disk write is in the times; one run per cell. The stock download action's
reader unpacked every fast-artifact zip above to files identical to the source.

- **Where the speed comes from.** On one thread fast-artifact is already 3.2 to 3.5 times faster
  than stock (2.0 on the log), which is libdeflate against zlib; the other cores give the rest.
- **Data that does not compress** is detected by sampling and stored as it is: 0.1 s against 14.9 s.
- **Smaller still, if you want it.** Level 9 is 0.9 to 2.0% smaller than stock (14.5% on the log)
  and still 1.8 to 5.3 times faster.

Levels, thread counts, chunk sizes and the raw rows are in
[`bench/results/c3-standard-4-pack.md`](results/c3-standard-4-pack.md).

Not measured here yet: whole uploads and downloads against GitHub. For download, the stock action
fetches on one connection; from a 4-CPU runner one connection to GitHub's artifact store gave
14 to 19 MB/s and 32 parallel ranges gave 200 to 300 MB/s, which is what fast-artifact's download
is built on.

<!-- bench:end -->
