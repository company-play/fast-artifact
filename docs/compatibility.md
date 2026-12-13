# Compatibility with the stock actions

fast-artifact's two actions, `upload` and `download`, take the inputs and give
the outputs of `actions/upload-artifact` and `actions/download-artifact`, choose the same
files, name them the same in the zip and pick the same artifacts. The rules live in
`crates/inputs`; `crates/inputs/tests/stock.rs` checks the search, the zip names and the
download `pattern` against the stock actions themselves: the pinned releases below, run by Node
against `crates/fake-github`.

The reference is the newest release of each: `actions/upload-artifact` v7.0.2 and
`actions/download-artifact` v8.0.2. Only Linux and macOS runners are covered.

## Upload inputs and outputs

| Name | v4 | v5 | v6 | v7 | fast-artifact |
|---|---|---|---|---|---|
| input `name` (default `artifact`) | yes | yes | yes | yes | yes |
| input `path` (required) | yes | yes | yes | yes | yes |
| input `if-no-files-found` (`warn`, `error`, `ignore`; default `warn`) | yes | yes | yes | yes | yes |
| input `retention-days` | yes | yes | yes | yes | yes |
| input `compression-level` (0 to 9; default 6) | yes | yes | yes | yes | yes |
| input `overwrite` (default `false`) | from v4.2.0 | yes | yes | yes | yes |
| input `include-hidden-files` (default `false`) | from v4.4.0 | yes | yes | yes | yes |
| input `archive` (default `true`; `false` uploads one file unzipped, named after the file) | no | no | no | yes | yes |
| output `artifact-id` | yes | yes | yes | yes | yes |
| output `artifact-url` | from v4.1.0 | yes | yes | yes | yes |
| output `artifact-digest` (SHA-256 of the uploaded bytes, hex) | from v4.5.0 | yes | yes | yes | yes |
| runs on | node20 | node20 | node24 | node24 | node24 |

The stock repository also holds `actions/upload-artifact/merge` (v4.3.0 and later: inputs
`name`, `pattern`, `separate-directories`, `retention-days`, `compression-level`,
`delete-merged`, `include-hidden-files`; the same three outputs). fast-artifact has no merge
action.

## Download inputs and outputs

| Name | v4 | v5 | v6 | v7 | v8 | fast-artifact |
|---|---|---|---|---|---|---|
| input `name` | yes | yes | yes | yes | yes | yes |
| input `artifact-ids` (comma-separated; not with `name`) | from v4.3.0 | yes | yes | yes | yes | yes |
| input `path` (default `GITHUB_WORKSPACE`) | yes | yes | yes | yes | yes | yes |
| input `pattern` (minimatch, on artifact names) | from v4.1.0 | yes | yes | yes | yes | yes, without extglobs and POSIX classes |
| input `merge-multiple` (default `false`) | from v4.1.0 | yes | yes | yes | yes | yes |
| input `github-token` | yes | yes | yes | yes | yes | yes |
| input `repository` (default the run's) | yes | yes | yes | yes | yes | yes |
| input `run-id` (default the run's) | yes | yes | yes | yes | yes | yes |
| input `skip-decompress` (default `false`) | no | no | no | no | yes | yes |
| input `digest-mismatch` (`ignore`, `info`, `warn`, `error`; default `error`) | no | no | no | no | yes | yes |
| output `download-path` | yes | yes | yes | yes | yes | yes |
| runs on | node20 | node20 | node20 | node24 | node24 | node24 |

## Differences between the stock majors

- Download v5 and later put a single artifact found by `pattern` or by listing the run straight
  into `path`; v4 puts it in `path/<artifact name>/` like several.
- Download before v8 only warns on a digest mismatch; v8 fails unless `digest-mismatch` says
  otherwise.
- Download v4.1 to v7 match `pattern` with minimatch 9, v8 with minimatch 10.1. In v8 a `\`
  escape in a pattern that also has braces turns into a literal `.`: `a\*b{x,y}` matches
  `a.bx`, not `a*bx` as before.
- Upload v4 to v6 search with `@actions/glob` 0.5.0 and minimatch 3.1.2, v7 with 0.6.1 and
  minimatch 3.1.5; every case of the stock comparison gives the same files and root under both.
- Upload v7 adds `archive`.

## What fast-artifact keeps as the stock actions do it

Upload:

- A bad `if-no-files-found`, `retention-days` or `compression-level` writes an error and fails
  the step, and the upload still runs.
- `if-no-files-found` set to a name every JavaScript object has (`toString`, `constructor`,
  `valueOf` and the like) is taken without complaint, and finding nothing then writes nothing.
- Numbers are read as `parseInt` reads them: `7 days` is 7, `0x10` is 16, `1e3` is 1, `3.9`
  is 3. `retention-days: 0`, or not a number, leaves the repository's setting; a negative
  number is sent as it is.
- `compression-level: -1` is reported invalid and then compresses at zlib's default, 6; so does
  a level that is not a number.
- A hidden name is skipped even when the pattern names it: `path: .build` uploads nothing
  without `include-hidden-files: true`.
- Directories never reach the zip: an empty directory is left out, and no entry is a directory.
- A file reached through a link to a directory is uploaded once for every path that reaches it.
  A link back up the tree is followed once before the walk notices the loop.
- One pattern naming exactly one file puts that file at the zip's top; a wildcard that matches
  one file keeps its path from the pattern's literal directory. With several patterns the names
  start at the common ancestor of the patterns' literal directories, counting patterns that
  match nothing.
- A pattern's literal directory under another's is not searched on its own; the outer one is.
- Braces are not expanded in `path`: `*.{js,map}` matches nothing. `+(a)`, `@(a)` and `!(a)`
  are literal text, and `!` only excludes at the start of a line.
- A `[` left open after a wildcard in the same part matches the text `[undefined`.
- A file name with `"`, `:`, `<`, `>`, `|`, `*`, `?`, CR or LF fails the whole upload, also when
  a wildcard brought it in.
- A `\` in a file name becomes a `/` in the zip: `a\b.txt` is unpacked as `a/b.txt`.
- Two files whose paths differ only in case are both uploaded, with a line saying one will
  overwrite the other.
- Broken links are skipped. A link loop the walk cannot step past, an unreadable directory, or
  a pattern whose literal part runs through a file (`file.txt/x`) fails the step.
- A name that is not UTF-8 is read lossily, so it is skipped like a broken link.
- With `archive: false` the artifact is named after the file, but the success line and
  `overwrite` use the `name` input: `overwrite` deletes the artifact called `name`, not one
  called after the file.
- `artifact-url` is `{GITHUB_SERVER_URL}/{owner}/{repo}/actions/runs/{GITHUB_RUN_ID}/artifacts/{id}`,
  with `undefined` for a repository without `/` and `NaN` for a run id that is not a number.

Download:

- A pattern or run that gives no artifacts succeeds with `Total of 0 artifact(s) downloaded`,
  and `download-path` names a directory that is not made.
- Listing the run without `merge-multiple` writes `An extra directory with the artifact name
  will be created for each download` even when one artifact then lands in `path` itself.
- `pattern` is ignored without a word when `name` or `artifact-ids` is given.
- `path` replaces only a leading `~`, and only the first: `~x/~` is `$HOME` followed by `x/~`.
- `repository` takes its first two parts, `o/r/extra` being `o/r`, and is checked only with a
  `github-token`.
- `run-id` and `artifact-ids` are read with `parseInt`: `12abc` is 12. An id given twice makes
  the missing-ids warning list nothing.
- An artifact listed without a digest is shown as `Expected Digest: undefined` and not checked.
- A run listing keeps the newest artifact of each name (highest id), newest first; `name`
  takes the newest artifact of that name.
- Each artifact lands in `path` joined with its name as Node joins paths, so a name of `.` or
  `..` lands in `path` or its parent.
- `digest-mismatch` left empty is `error`.

## What fast-artifact does differently

- The zip's entries are in the search's order. The stock zip's are in the order its file reads
  finish, which changes from run to run.
- The zip is fast-artifact's own: the same entries and names, compressed with libdeflate in
  parallel chunks, so its bytes, size and `artifact-digest` differ from the stock action's for
  the same files. A `compression-level` of 0 stores; any other level `L` runs libdeflate's
  level `L + 1`, which makes a zip no larger than zlib's level `L` and makes it faster. Files are
  read and compressed on every core in 4 MiB chunks.
- Upload sends its 8 MiB blocks on 8 connections when `ACTIONS_ARTIFACT_UPLOAD_CONCURRENCY` is
  not set, where the stock action uses 5; when it is set, the stock rules and caps apply.
- Upload has no stall timeout: `ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS` is not read. A block
  request that runs long by the recent blocks' times is raced by another on a new connection,
  and the log then says how many blocks were sent again; a block request that fails is tried
  again by the Azure storage SDK's rules.
- Download reads each artifact on parallel ranges, one connection per 8 MiB of it from 1 to 32,
  and unpacks it as the ranges arrive. A range that runs long is raced by another request, a
  failed range is tried again on a new connection, and an expired URL is signed anew. The stock
  download reads one stream, gives up on 30 seconds of silence, and starts the whole artifact
  again up to five times.
- Download fetches five artifacts at a time. The stock action starts every artifact's download
  at once and waits for them five at a time.
- A download that fails says why, after `Unable to download and extract artifact: `, where the
  stock action says `Artifact download failed after 5 retries.`
- A raw payload's file name from `Content-Disposition` that is empty, `.` or `..` fails its
  download; the stock action tries to write it and fails there.
- An `ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT` that is not a number of at least 1 fails either
  command with an error line. The stock actions throw it while loading, before any line.
- REST calls send `X-GitHub-Api-Version: 2022-11-28`, and all of them carry the artifact
  client's user agent; the stock download sends Octokit's for the download redirect.
- The value of any `sig=` in a line written is replaced by `REDACTED`, so no signed URL's
  signature reaches the log.
- A `compression-level` zlib refuses (below -1 or above 9) fails before anything is created,
  with zlib's message. The stock action creates the artifact and then fails in its compressor.
- An expiry is counted in 24-hour days from now; the stock action adds calendar days in the
  runner's time zone, which is the same on UTC runners. Days past what a date holds fail the
  step instead of sending an invalid date.
- `pattern` refuses extglobs (`@(a|b)` and kin), POSIX classes (`[[:alpha:]]`) and a brace
  sequence with a step of 0 with an error naming them. The stock action matches the first two
  and hangs on the third.
- An input whose variable is missing altogether takes the default its `action.yml` gives. The
  runner sets every declared input, so this only shows when the binary runs on its own.
- `~` in `path` needs `HOME`; the stock action falls back to the user's password entry.
- `artifact-url` needs `GITHUB_REPOSITORY`; the stock action falls back to the event payload.
- A file system failure reads `<the system's message>, <call> '<path>'` where Node writes its
  error code first.
- Debug lines cover the search paths, files found and dropped, broken links, link loops and the
  root directory, not every line the stock packages write.
- Windows runners and the Windows path rules of the stock code are not covered.
