# How fast-artifact works

- **Upload.** Files are read and compressed on every core. Each file is cut into 4 MiB chunks, each
  chunk is compressed on its own with libdeflate, and the chunks are joined into one ordinary
  DEFLATE stream per file. This needs one small addition to libdeflate, kept as a patch in
  `third_party/`. The zip is written straight into parallel block uploads, with no temporary file.
  A block upload that runs long, or whose answer is silent for 30 seconds past the time its
  body took to write, is raced by a second request on a new connection.
- **Download.** The zip's directory is read first, then the artifact is fetched in parallel ranges
  and files are inflated on every core as their bytes arrive. A range that runs long is raced by a
  second request, and one on which no byte moves for 30 seconds is read again on a new
  connection. Each file's checksum and size are verified.
- **Same zip format.** DEFLATE entries, zip64 where needed, UTF-8 names. Nothing a reader has to
  know about.

## Layout

| Path | What |
|---|---|
| `upload`, `download` | The two actions as the newest stock releases; a release's actions are made from them |
| `crates/cli` | The `fast-artifact` command |
| `crates/inputs` | The stock actions' inputs, file search, zip names, outputs and log lines |
| `crates/pack` | Files into a zip on every core |
| `crates/unpack` | A zip behind range reads into a directory on every core |
| `crates/ghartifact` | The artifact service: create, finalize, list; block upload; ranged reads |
| `crates/zipfmt` | The zip records, written and read, zip64 included |
| `crates/pardeflate` | Chunk compression, inflate and CRC-32 over the bundled libdeflate |
| `crates/libdeflate-chunk-sys` | The bundled libdeflate with the chunk addition |
| `crates/releases` | The stock releases fast-artifact behaves as (`--as`) and the questions where they differ |
| `crates/fake-github` | A local fake of the artifact service, for tests and the benchmark |
| `crates/stock` | The stock actions at the pinned releases, fetched and run by Node against the fake |
| `crates/bench` | The benchmark, `fast-artifact-bench`, and the assembly of a release |
| `bench/` | How the benchmark runs, and its results |
| `third_party/` | libdeflate and the patch applied to it |

## Behaving as each stock release

Each stock release fast-artifact covers is one entry of `crates/releases`: upload v4.6.2,
v5.0.0, v6.0.0 and v7.0.2, and download v4.3.0, v5.0.0, v6.0.0, v7.0.0 and v8.0.2, the newest of
each major, each with its commit, the Node its `action.yml` runs on and the `@actions/artifact`
client its bundle carries. `fast-artifact upload --as <version>` and `fast-artifact download --as
<version>` run as that release. Every behaviour that differs between the releases is a question
the release answers (`releases::Behaviour`): which inputs it reads, which client it follows in
its `User-Agent`, its retries and its lines, whether an upload is typed, where a lone artifact
lands, how a pattern's escapes expand, and the rest that
[Compatibility](compatibility.md#differences-between-the-stock-majors) lists. Without `--as`
each answer is the newest release's.

With `--as`, each command first asks whether it covers the step for that release: whether
anything in the step would give another result than the stock release gives
([Compatibility](compatibility.md#what-is-not-covered)). When it does not, it writes one error
line naming what is not covered and saying the stock release handles it, and exits 78 having
done nothing else; otherwise it runs the step as the release.

## How a release is assembled

`cargo run -p bench -- release <out> <platform>=<binary>...` writes one action directory for
each pinned stock release, at `<out>/<repository>/<exact tag>/`, the exact tag being
fast-artifact's own release of the stock release's major, and `<out>/manifest.json` beside them:

```
<out>/manifest.json
<out>/upload-artifact/v4.0.0/    becomes tag v4.0.0 of company-play/upload-artifact
<out>/upload-artifact/v5.0.0/
<out>/upload-artifact/v6.0.0/
<out>/upload-artifact/v7.0.0/
<out>/download-artifact/v4.0.0/  becomes tag v4.0.0 of company-play/download-artifact
<out>/download-artifact/v5.0.0/
<out>/download-artifact/v6.0.0/
<out>/download-artifact/v7.0.0/
<out>/download-artifact/v8.0.0/
```

`crates/releases` holds, for each action and major, the exact release, the stock release it
behaves as and that release's commit. `manifest.json` lists each directory with its repository,
its exact tag, its major tag, the stock release it behaves as and that release's commit. Inside a
directory only the README names the exact release; the rest names the stock release.

Each directory holds:

- `action.yml`, made from this repository's `upload/action.yml` or `download/action.yml`, which
  declare the newest release's inputs: the inputs that release reads, in the same order and with
  the same defaults and required flags as the stock release's `action.yml`, the same outputs,
  `runs.using` the stock release's Node, and `runs.main` `index.js`. Its descriptions are ours.
- `index.js`, which starts `dist/fast-artifact-<platform>-<arch> upload --as <version>` (or
  `download`) with the step's standard streams and environment, and ends the step as the binary
  ends. A step the binary does not cover fails with the binary's one error line and status 78;
  `index.js` adds no line of its own then.
- `dist/fast-artifact-<platform>-<arch>`, the binaries, named as Node names the platform and
  the architecture.
- `LICENSE` and a `README.md` with the benchmark's chart, the one line a workflow changes, which
  names the major's tag, and the exact release and the stock release it behaves as.

So a workflow changes only the owner of the action it names: `actions/upload-artifact@v4`
becomes `company-play/upload-artifact@v4`. The binaries are the same in every directory; only
the version `--as` names differs.

`crates/bench/tests/release.rs` compares each assembled `action.yml` with the stock release's at
its pinned commit, and checks its `index.js` names the release; the unit tests of
`crates/bench/src/launcher.rs` check that `manifest.json` lists exactly the directories written
and that each README names its major's tag.

## Why a release carries a JavaScript file

A runner gives a job's artifact credentials only to JavaScript and container actions, never to a
`run:` step. A container action runs on Linux only and starts slowly, so each action is a
JavaScript action whose one file starts the native binary and does nothing else. That file is
text in `crates/bench/src/launcher.rs`, written out when a release is assembled, so this
repository holds no JavaScript. `fast-artifact-bench launchers` writes it into this repository's
`upload` and `download` directories, which run the binary without `--as`, for a job that builds
the binary itself.
