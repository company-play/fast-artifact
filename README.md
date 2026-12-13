# fast-artifact

Faster uploads and downloads of GitHub Actions artifacts, with zips that are smaller and that
every existing tool still reads.

Status: early. The zip packer works and is measured; the upload and download commands and the
two actions are being built.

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
| `crates/cli` | The `fast-artifact` command |
| `bench/` | Speed and size against the stock action's own zip code |
| `third_party/` | libdeflate and the patch applied to it |

## Results

On a 4-CPU machine, making the artifact zip is 5 to 9 times faster than the stock action and the
zip is 0.7 to 10% smaller, default setting against default setting. The stock download action reads
every one of them. The table per input, the levels, the thread counts and the raw rows are in
[`bench/results/c3-standard-4-pack.md`](bench/results/c3-standard-4-pack.md).

## Building

```
cargo build --release
cargo test
```

## Measuring

`bench/bench.sh <repo> <work dir>` builds a set of inputs (many small files, one large file,
build outputs, logs, random bytes, and sizes from 4 KB to 1 GB), packs each with the stock
action's zip library and with fast-artifact, and checks that the stock download action's reader
unpacks fast-artifact's zips to the same files.

## License

MIT. See `LICENSE`, and `THIRD_PARTY.md` for the code this repository bundles.
