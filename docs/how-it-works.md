# How fast-artifact works

- **Upload.** Files are read and compressed on every core. Each file is cut into 4 MiB chunks, each
  chunk is compressed on its own with libdeflate, and the chunks are joined into one ordinary
  DEFLATE stream per file. This needs one small addition to libdeflate, kept as a patch in
  `third_party/`. The zip is written straight into parallel block uploads, with no temporary file.
- **Download.** The zip's directory is read first, then the artifact is fetched in parallel ranges
  and files are inflated on every core as their bytes arrive. A range that stalls is raced by a
  second request. Each file's checksum and size are verified.
- **Same zip format.** DEFLATE entries, zip64 where needed, UTF-8 names. Nothing a reader has to
  know about.

## Layout

| Path | What |
|---|---|
| `upload`, `download` | The two actions: a few lines of JavaScript that start the binary a release carries in `dist/` |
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
