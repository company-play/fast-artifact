# fast-artifact

Drop-in replacements for `actions/upload-artifact` and `actions/download-artifact` that are several
times faster and make slightly smaller artifacts, while every artifact stays an ordinary zip that
the stock actions, `gh run download`, the browser download and any unzip read.

> **Status: early.** The `upload` and `download` commands are built, tested against a local
> stand-in for GitHub's artifact service and run against GitHub itself on a real runner, with the
> stock actions reading what they wrote and the other way round. There is no release yet.

## Benchmarks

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
all the others. The workflow is [`.github/workflows/e2e.yml`](.github/workflows/e2e.yml) and the
steps of both runs are in [`bench/results/github-play-4vcpu.md`](bench/results/github-play-4vcpu.md).

### Packing alone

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
[`bench/results/c3-standard-4-pack.md`](bench/results/c3-standard-4-pack.md).

Not measured here yet: whole uploads and downloads against GitHub. For download, the stock action
fetches on one connection; from a 4-CPU runner one connection to GitHub's artifact store gave
14 to 19 MB/s and 32 parallel ranges gave 200 to 300 MB/s, which is what fast-artifact's download
is built on.

<!-- bench:end -->

The block above is generated from a results file by `fast-artifact-bench`, the benchmark in
`crates/bench`, which runs the stock actions themselves against fast-artifact. How it measures and
how to run it: [`bench/README.md`](bench/README.md).

## Usage

Once released, change the action and nothing else: the inputs and outputs are the stock ones.

```yaml
- uses: springdotnew/fast-artifact/actions/upload@v1    # was actions/upload-artifact
  with:
    name: build
    path: dist/

- uses: springdotnew/fast-artifact/actions/download@v1  # was actions/download-artifact
  with:
    name: build
    path: dist/
```

The two can be mixed freely with the stock actions: an artifact uploaded by either is downloaded
by either.

## How it works

- **Upload.** Files are read and compressed on every core. Each file is cut into 4 MiB chunks, each
  chunk is compressed on its own with libdeflate, and the chunks are joined into one ordinary
  DEFLATE stream per file. This needs one small addition to libdeflate, kept as a patch in
  `third_party/`. The zip is written straight into parallel block uploads, with no temporary file.
- **Download.** The zip's directory is read first, then the artifact is fetched in parallel ranges
  and files are inflated on every core as their bytes arrive. A range that stalls is raced by a
  second request. Each file's checksum and size are verified.
- **Same zip format.** DEFLATE entries, zip64 where needed, UTF-8 names. Nothing a reader has to
  know about.

## Compatibility

fast-artifact aims to behave exactly as the stock actions do: the same inputs and defaults, the
same files chosen for the same `path` patterns, the same names inside the zip, the same outputs and
log lines. The file search, the zip names and the download `pattern` are tested against the stock
actions themselves, run by Node against a local stand-in for GitHub, and the unpacker against the
stock download on the same zips. [`docs/compatibility.md`](docs/compatibility.md)
lists every input per stock major, the stock oddities that are kept, and the few deliberate
differences. The ones worth knowing:

- Like the stock download, file permissions and modification times are not restored.
- Unlike the stock download, each file's checksum is verified, and a zip entry that would be written
  outside the destination is refused.
- The zip's bytes differ from the stock action's for the same files, so `artifact-digest` differs.
- Linux and macOS for now; Windows is not covered.

## Layout

| Path | What |
|---|---|
| `actions/upload`, `actions/download` | The two actions: a few lines of JavaScript that start the binary |
| `crates/cli` | The `fast-artifact` command |
| `crates/inputs` | The stock actions' inputs, file search, zip names, outputs and log lines |
| `crates/pack` | Files into a zip on every core |
| `crates/unpack` | A zip behind range reads into a directory on every core |
| `crates/ghartifact` | The artifact service: create, finalize, list; block upload; ranged reads |
| `crates/zipfmt` | The zip records, written and read, zip64 included |
| `crates/pardeflate` | Chunk compression, inflate and CRC-32 over the bundled libdeflate |
| `crates/libdeflate-chunk-sys` | The bundled libdeflate with the chunk addition |
| `crates/fake-github` | A local stand-in for the artifact service, for tests and the benchmark |
| `crates/stock` | The stock actions at pinned releases, fetched and run by Node against the stand-in |
| `crates/bench` | The benchmark, `fast-artifact-bench` |
| `bench/` | How the benchmark runs, and its results |
| `third_party/` | libdeflate and the patch applied to it |

## Building

```
cargo build --release
cargo test
cargo run --release -p bench -- --quick --only log,random
```

A C compiler is needed for the bundled libdeflate. The tests that run the stock actions need
Node and fetch the actions from GitHub once; without either they fail, saying which is missing.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Security reports: [`SECURITY.md`](SECURITY.md).

## License

MIT, see [`LICENSE`](LICENSE). Bundled code and its licenses are in [`THIRD_PARTY.md`](THIRD_PARTY.md).
