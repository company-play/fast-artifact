# fast-artifact

Faster uploads and downloads of GitHub Actions artifacts, with zips that are smaller and that
every existing tool still reads.

Status: early. The zip packer works and is measured. The upload and download commands and the
two actions work end to end against an in-process fake of GitHub's artifact service and blob
storage, and against the stock action's own zip writer and reader; they have not yet run on a
GitHub runner.

## Why

The stock `actions/upload-artifact` compresses on one thread, and the stock
`actions/download-artifact` downloads on one connection. On a 4-CPU runner a 1 GB upload spends
most of its time in the compressor while the network idles, and a 1 GB download runs at the
speed of a single stream.

## What it does

- **Upload.** Files are read and compressed on every core. Each file is cut into chunks, each
  chunk is compressed on its own with libdeflate, and the chunks are joined into one ordinary
  DEFLATE stream per file. Data that does not compress is stored without spending time on it.
- **Download.** The artifact is fetched in parallel ranges from a queue of small chunks and
  unpacked as it arrives.
- **Compatibility.** The artifact stays an ordinary zip with DEFLATE entries. The stock download
  action, `gh run download`, the browser download and any unzip read it. Artifacts made by the
  stock upload action are read by fast-artifact's download.

## Layout

| Path | What |
|---|---|
| `crates/libdeflate-chunk-sys` | The bundled libdeflate with the chunk addition |
| `crates/pardeflate` | Safe chunk compression, inflate and CRC-32 |
| `crates/zipfmt` | The zip records, written front to back, zip64 included |
| `crates/pack` | Files into a zip on every core |
| `crates/unpack` | A zip behind range reads into a directory, fetched and inflated in parallel, as the stock download unpacks it |
| `crates/inputs` | What the stock actions do with their inputs: parsing, the file search, zip names, artifact selection, outputs and their log lines |
| `crates/ghartifact` | The artifact service client, block uploads, ranged blob reads, and the REST calls the download makes with a token |
| `crates/fake-github` | An in-process fake of the artifact service, blob storage and those REST calls, used by the tests |
| `crates/cli` | The `fast-artifact` command: `upload` and `download` behave as the stock actions from the step's environment; `pack` is the packer alone, for `bench/` |
| `actions/upload`, `actions/download` | The two actions: they run `fast-artifact upload` and `fast-artifact download` |
| `bench/` | Speed and size against the stock action's own zip code |
| `third_party/` | libdeflate and the patch applied to it |

## Building

```
cargo build --release
cargo test
```

The tests that compare with the stock action's zip writer and reader need `node` and install
`archiver` and `unzip-stream` once into `target/tmp`; without `node` they say so and pass.

## Measuring

`bench/bench.sh <repo> <work dir>` builds a set of inputs (many small files, one large file,
build outputs, logs, random bytes, and sizes from 4 KB to 1 GB), packs each with the stock
action's zip library and with fast-artifact, and checks that the stock download action's reader
unpacks fast-artifact's zips to the same files.

## License

MIT. See `LICENSE`, and `THIRD_PARTY.md` for the code this repository bundles.
