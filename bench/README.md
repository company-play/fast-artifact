# The benchmark

`fast-artifact-bench` (`crates/bench`) runs the stock `actions/upload-artifact` and
`actions/download-artifact` against fast-artifact on the same inputs, checks every download
gives the files back, and writes the numbers to `bench/results/`. The README's benchmark block is
generated from those files.

## Running it

It needs Node (the stock actions are JavaScript actions), `npm` for the `node_modules` input,
and GitHub reachable once to fetch the stock actions. The real numbers are taken on Linux.

```
cargo run --release -p bench                                  # everything, free network
cargo run --release -p bench -- --model-network               # everything, network modelled
cargo run --release -p bench -- --pack-only                   # packing settings
cargo run --release -p bench -- --quick --only log,random     # a quick check, inputs of 16 MiB
cargo run --release -p bench -- --readme bench/results/<machine>.json   # rewrite the README block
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
in the README between `<!-- bench:start -->` and `<!-- bench:end -->`.

`c3-standard-4-pack.*` are the packing numbers the README shows now, taken by the earlier
packing-only benchmark.
