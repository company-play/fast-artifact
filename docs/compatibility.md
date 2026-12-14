# Compatibility with the stock actions

fast-artifact is released as one action for each major of the stock actions, under the same
major tag: `company-play/upload-artifact@v4` behaves as `actions/upload-artifact@v4.6.2`, the
newest stock v4, and so on for the nine majors [below](#behaving-as-a-stock-release). Each takes the inputs and gives the
outputs of its stock release, chooses the same files, names them the same in the zip and picks
the same artifacts. The rules live in `crates/inputs`; `crates/inputs/tests/stock.rs` checks the
search, the zip names and the download `pattern` against the stock actions themselves: each of
the nine pinned releases, run by Node against `crates/fake-github`.

Each released action runs `fast-artifact upload --as <release>` or `fast-artifact download --as
<release>`. Without `--as`, as this repository's own `upload` and `download` actions run it, the
reference is the newest release of each: `actions/upload-artifact` v7.0.2 and
`actions/download-artifact` v8.0.2. Only Linux and macOS runners are covered.

## Upload inputs and outputs

| Name | v4 | v5 | v6 | v7 |
|---|---|---|---|---|
| input `name` (default `artifact`) | yes | yes | yes | yes |
| input `path` (required) | yes | yes | yes | yes |
| input `if-no-files-found` (`warn`, `error`, `ignore`; default `warn`) | yes | yes | yes | yes |
| input `retention-days` | yes | yes | yes | yes |
| input `compression-level` (0 to 9; default 6) | yes | yes | yes | yes |
| input `overwrite` (default `false`) | from v4.2.0 | yes | yes | yes |
| input `include-hidden-files` (default `false`) | from v4.4.0 | yes | yes | yes |
| input `archive` (default `true`; `false` uploads one file unzipped, named after the file) | no | no | no | yes |
| output `artifact-id` | yes | yes | yes | yes |
| output `artifact-url` | from v4.1.0 | yes | yes | yes |
| output `artifact-digest` (SHA-256 of the uploaded bytes, hex) | from v4.5.0 | yes | yes | yes |
| runs on | node20 | node20 | node24 | node24 |

Each released upload action declares exactly the inputs, defaults, required flags and outputs of
the stock release whose tag it takes, and runs on the same Node; so does each download action
(`crates/bench/tests/release.rs`). A release of a major is its newest, so it has every input the
table gives that major.

The stock repository also holds `actions/upload-artifact/merge` (v4.3.0 and later: inputs
`name`, `pattern`, `separate-directories`, `retention-days`, `compression-level`,
`delete-merged`, `include-hidden-files`; the same three outputs). fast-artifact has no merge
action.

## Download inputs and outputs

| Name | v4 | v5 | v6 | v7 | v8 |
|---|---|---|---|---|---|
| input `name` | yes | yes | yes | yes | yes |
| input `artifact-ids` (comma-separated; not with `name`) | from v4.3.0 | yes | yes | yes | yes |
| input `path` (default `GITHUB_WORKSPACE`) | yes | yes | yes | yes | yes |
| input `pattern` (minimatch, on artifact names) | from v4.1.0 | yes | yes | yes | yes |
| input `merge-multiple` (default `false`) | from v4.1.0 | yes | yes | yes | yes |
| input `github-token` | yes | yes | yes | yes | yes |
| input `repository` (default the run's) | yes | yes | yes | yes | yes |
| input `run-id` (default the run's) | yes | yes | yes | yes | yes |
| input `skip-decompress` (default `false`) | no | no | no | no | yes |
| input `digest-mismatch` (`ignore`, `info`, `warn`, `error`; default `error`) | no | no | no | no | yes |
| output `download-path` | yes | yes | yes | yes | yes |
| runs on | node20 | node20 | node20 | node24 | node24 |

## Differences between the stock majors

Each release bundles one `@actions/artifact` client, which does the service calls, the blob
transfer and most lines:

| Release | Client |
|---|---|
| `actions/upload-artifact` v4.6.2 | 2.3.2 |
| `actions/upload-artifact` v5.0.0 | 4.0.0 |
| `actions/upload-artifact` v6.0.0 | 5.0.1 |
| `actions/upload-artifact` v7.0.2 | 6.3.1 |
| `actions/download-artifact` v4.3.0 | 2.3.2 |
| `actions/download-artifact` v5.0.0 | 2.3.2 |
| `actions/download-artifact` v6.0.0 | 4.0.0 |
| `actions/download-artifact` v7.0.0 | 5.0.1 |
| `actions/download-artifact` v8.0.2 | 6.3.1 |

Clients 4.0.0 and 5.0.1 have the same sources. Every request's `User-Agent` names the client
as `@actions/artifact-<version>`. Where the releases differ:

- Client 6.3 (upload v7, download v8) adds `actions_orchestration_id/<id>` to the `User-Agent`
  when `ACTIONS_ORCHESTRATION_ID` is set; earlier clients do not.
- Download v5 and later put a single artifact found by `pattern` or by listing the run straight
  into `path`; v4 puts it in `path/<artifact name>/` like several.
- Download before v8 only warns on a digest mismatch; v8 fails unless `digest-mismatch` says
  otherwise. Download v8 adds `skip-decompress` and `digest-mismatch`; earlier releases ignore
  both.
- Download v4.1 to v7 match `pattern` with minimatch 9, v8 with minimatch 10.1. In v8 a `\`
  escape in a pattern that also has braces turns into a literal `.`: `a\*b{x,y}` matches
  `a.bx`, not `a*bx` as before.
- Upload v4 to v6 search with `@actions/glob` 0.5.0 and minimatch 3.1.2, v7 with 0.6.1 and
  minimatch 3.1.5; every case of the stock comparison gives the same files and root under both.
- Upload v7 adds `archive`; earlier releases ignore it and zip.
- Upload v7 (client 6.2 and later) creates a typed artifact: `CreateArtifact` version 7 with a
  `mime_type`, the blob's content type the MIME type (`application/zip` for a zip). It writes
  `Uploading artifact: <file name>`, `SHA256 digest of uploaded artifact is <hex>` and
  `Artifact <name> successfully finalized`. Upload v4 to v6 create version 4 with no
  `mime_type`, give the blob the content type `zip`, write no `Uploading artifact` line, and
  write `SHA256 digest of uploaded artifact zip is <hex>` and
  `Artifact <name>.zip successfully finalized`.
- Client 2.3.2 (upload v4, download v4 and v5) does not read
  `ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT`. Its REST listing of another run reads 100 artifacts a
  page and never the last page (101 artifacts list as 100), and stops at 1000 with the warning
  `Workflow run <id> has more than 1000 artifacts. Results will be incomplete as only the first
  1000 artifacts will be returned`. Later clients read every page up to the variable's count
  (1000 when it is not set) and fail to load when it is not a number of at least 1.
- Clients before 6.0 (upload v4 and v5, download v4 to v6) end the full-storage error with
  ` Usage is recalculated every 6-12 hours.`
- Clients before 6.1 (download v4 to v7) unzip every artifact, so an artifact that is not a
  zip fails. Client 6.1 and later (download v8) save it as one file.
- Clients before 6.3 (upload v4 to v6, download v4 to v7) wait 3 seconds before the first
  retry of a service call, growing from there, and do not read `Retry-After`. Client 6.3 (upload
  v7, download v8) waits 8 seconds, takes a 429's `Retry-After` instead, and gives up once the
  waits would pass 120 seconds.

## Behaving as a stock release

`fast-artifact upload --as <release>` and `fast-artifact download --as <release>` behave as
that stock release: its inputs, defaults, lines, outputs, requests and files, as the section
above lists them. `<release>` is one of the nine pinned releases:

| Stock release | fast-artifact runs | Released as | First exact release |
|---|---|---|---|
| `actions/upload-artifact@v4.6.2` | `upload --as 4.6.2` | `company-play/upload-artifact@v4` | `v4.0.0` |
| `actions/upload-artifact@v5.0.0` | `upload --as 5.0.0` | `company-play/upload-artifact@v5` | `v5.0.0` |
| `actions/upload-artifact@v6.0.0` | `upload --as 6.0.0` | `company-play/upload-artifact@v6` | `v6.0.0` |
| `actions/upload-artifact@v7.0.2` | `upload --as 7.0.2` | `company-play/upload-artifact@v7` | `v7.0.0` |
| `actions/download-artifact@v4.3.0` | `download --as 4.3.0` | `company-play/download-artifact@v4` | `v4.0.0` |
| `actions/download-artifact@v5.0.0` | `download --as 5.0.0` | `company-play/download-artifact@v5` | `v5.0.0` |
| `actions/download-artifact@v6.0.0` | `download --as 6.0.0` | `company-play/download-artifact@v6` | `v6.0.0` |
| `actions/download-artifact@v7.0.0` | `download --as 7.0.0` | `company-play/download-artifact@v7` | `v7.0.0` |
| `actions/download-artifact@v8.0.2` | `download --as 8.0.2` | `company-play/download-artifact@v8` | `v8.0.0` |

Each major's releases are numbered on their own, `v4.0.0`, then `v4.0.1` and so on, never with a
stock release's number; an exact tag never moves, and the major's tag names the newest exact
release of the major.

The pins, with each release's commit, Node and client, are in `crates/releases`; `crates/stock`
fetches each from GitHub at its commit. Without `--as` each command behaves as the rest of this
page says, against the newest release.

`crates/cli/tests/as_release.rs` runs each release by Node as its step and the binary with
`--as` that release as the same step, on the same inputs against two fakes, and finds the same
exit, outputs, requests, zip entries and downloaded tree, and the same lines but for debug
lines, `add-mask` commands and a failure's wording; the requests leave out the stock download's
listing by id, which fast-artifact does not make. For each difference above, a third run that
leaves `--as` out gives another result on the releases the difference sets apart, so the tests
fail if `--as` is ignored. The same file runs each released action, assembled as a release
holds it, by Node beside its stock release.

### What is not covered

A command run with `--as` that would not give the stock release's result writes one error line
and does nothing else: it touches no file, sends no request, sets no output and exits 78
(`releases::UNCOVERED`). In a released action that line ends the step failed, and the stock
action of the same version handles such a step. The line is

```
::error::fast-artifact does not cover this step as actions/<name>@v<version>: <what>. The stock actions/<name>@v<version> handles it.
```

where `<what>` is one of:

- for both commands, `the working directory is gone`, when the step's working directory cannot
  be read;
- for both commands, `` a `~` in the path input with no HOME set ``: the stock action falls back
  to the password entry;
- for upload, `a compression-level zlib refuses (<zlib's message>)`: the stock action creates
  the artifact before it fails;
- for upload, `a retention-days past what a date holds (<why>)`: the stock action sends an
  invalid date;
- for upload, `no GITHUB_REPOSITORY set`: the stock action reads the event payload;
- for download, `extglob groups in the pattern input '<pattern>'` and `POSIX character classes
  in the pattern input '<pattern>'`: the stock action matches them;
- for download, `a brace sequence with a step of 0 in the pattern input '<pattern>'`: the stock
  action hangs on it;
- for download, `braces in the pattern input '<pattern>' that expand past 100000 patterns`: the
  stock action has no such cap.

A download `pattern` is only read when neither `name` nor `artifact-ids` is given, as the stock
action reads it. A release that is not pinned for the command (`upload --as 3.0.0`) is not
covered either, with the line `fast-artifact covers no step as actions/<name>@v<version>, only as
<the pinned tags>. The stock actions/<name>@v<version> handles it.` and status 78.

### Why the rest is harmless, and where it is not

Each other item under [What fast-artifact does differently](#what-fast-artifact-does-differently)
leaves a job's result as the stock release gives it, but for these, which `--as` covers:

- A block whose answer never comes: the stock upload waits on it until its upload timeout
  fails the step; fast-artifact races it on a new connection, so the upload can succeed.
- Download failures in two groups of five: the stock step stops at the second, leaving fewer
  files; fast-artifact downloads every other artifact. The step fails either way.
- A service or REST call that hangs: the stock action waits until the job's timeout, while
  fast-artifact fails the step once its tries, each ended by 30 seconds of silence, are spent.
- A download from this run whose listing lags behind the artifact's finalizing: the stock
  download fails, by `name` with `Artifact not found for name` and otherwise with `No artifacts
  found for ID` when its listing by id misses; fast-artifact downloads an artifact by `name`
  once the listing holds it, and signs every listed artifact without listing it again.

The rest:

- The zip's order, bytes, size and `artifact-digest`: the same entries, names and contents
  unpack; the stock zip's order and bytes change from run to run, so no job can depend on them,
  and `artifact-digest` is the digest of the bytes stored either way.
- Upload connections, the race of a block that runs long, download ranges, races and retries:
  they change how long a step takes, not what it stores or writes to disk.
- Five downloads at a time: after a failed artifact the others are still downloaded and the
  step fails, as the stock action does.
- The wording of a failed download: the step fails either way.
- A raw payload named empty, `.` or `..`: the step fails either way.
- An invalid `ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT`: the step fails either way, on releases
  whose client reads it; on client 2.3.2 neither reads it.
- The REST version header and the redirect's user agent: GitHub answers both the same.
- `sig=` redaction where the stock client writes `add-mask` commands for the signatures: the
  log shows no signature either way.
- Expiry in 24-hour days: the same as calendar days on a UTC runner, and at most an hour off
  elsewhere, where a clock change falls in between.
- An input whose variable is missing: the runner sets every declared input.
- File system error wording and debug lines: they change no result, and debug lines show only
  with step debugging on.
- Windows: a release carries binaries for Linux and macOS only, so on Windows its entry file
  finds no binary and fails the step with a line saying so.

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
- `ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS` is read as `parseInt` reads it, 300000 when unset or
  empty, once `Beginning upload of artifact content to blob storage` is written, after the
  artifact is created: a value that is not a number fails the step with `Invalid value set for
  ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS env variable`. A check every that many milliseconds (1 for
  a value below 1 or past Node's largest timer) that finds no block sent for longer fails the
  upload with `Upload progress stalled.`. Every release reads it so. A block counts as sent
  when its request succeeds, as the Azure storage SDK's `uploadStream` calls `onProgress` once
  a block is staged.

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
- Every request, service, REST, block and range alike, waits at most 30 seconds to connect and
  30 seconds for each byte it sends to be taken, and every request but a block upload 30
  seconds for each byte of its answer: the stock download's stall time,
  `streamExtractExternal`'s `timeout` in clients 2.3.2 to 6.3.1. A request silent that long is
  dropped and counts as a failed try, tried again on a new connection by the retry rules below;
  one that keeps moving is never cut, however long it takes. A service call that times out
  fails at once, as the stock client fails on `ETIMEDOUT`. When the tries are spent, the step
  fails with a line naming the request.
- Upload never gives up a block request for the wait on its answer, which on a slow link holds
  the time the block's last bytes take to leave the system's buffers. Once a block's body is
  written, an answer silent for 30 seconds and the time the body took to write starts a race
  instead: another request for the block on a new connection, at most 3 in all, the first to
  succeed sending it. A body that was slow to write is on a slow link, and its last bytes take
  about as long again to leave, so a slow link that keeps moving starts few races. When every
  request of a block is silent, only the upload timeout ends the wait, as in the stock action
  (below), whose upload has no bound per request.
- Upload also races a block request that runs long by the recent blocks' times, and the log
  says how many block requests were raced; a block request that fails is tried again by the
  Azure storage SDK's rules. Before 3 blocks have finished no request runs long by them, and the
  silence of its answer is what races a first block.
- Download reads each artifact on parallel ranges, one connection per 8 MiB of it from 1 to 32,
  and unpacks it as the ranges arrive. A range that runs long is raced by another request, a
  failed or silent range is tried again on a new connection, and an expired URL is signed
  anew; the first range read, of one byte, is freed by the 30 seconds of silence alone. The
  stock download reads one stream, gives up on 30 seconds of silence, and starts the whole
  artifact again up to five times.
- Download fetches five artifacts at a time and, after one fails, still fetches the rest, then
  fails with the first failed group's error. The stock action starts every artifact's download
  at once and waits for them five at a time; it fails on the first failure it waits on, and
  when an artifact in a later group fails too, its Node ends on that unhandled failure, so
  downloads still running then stop and fewer files are left than fast-artifact leaves.
- A download from this run signs each artifact's URL for the artifact as its listing gave it,
  under the run and job that uploaded it. The stock download lists the artifact again by its
  id first and fails with `No artifacts found for ID` when that listing misses it.
- The artifact service's listing can lag a moment behind finalizing an artifact, while signing
  a URL for it does not. A download by `name` from this run whose listing holds no artifact of
  that name asks for a URL for the name. When one is signed the artifact exists, and the run is
  listed again, back to back, until the listing holds it or the longest the service retry
  rules' waits add up to has passed; when none is signed, or that time passes, the download
  fails as the stock one does, with `Artifact not found for name`. The stock download fails at
  the first listing that misses the artifact. A download by `pattern`, by `artifact-ids` or of
  every artifact lists the run once, as the stock download does: a listing that lags there
  cannot be told from a run without that artifact.
- A download that fails says why, after `Unable to download and extract artifact: `, where the
  stock action says `Artifact download failed after 5 retries.`
- A raw payload's file name from `Content-Disposition` that is empty, `.` or `..` fails its
  download; the stock action tries to write it and fails there.
- An `ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT` that is not a number of at least 1 fails either
  command with an error line. The stock actions throw it while loading, before any line.
- REST calls send `X-GitHub-Api-Version: 2022-11-28`, and all of them carry the artifact
  client's user agent; the stock download sends Octokit's for the download redirect.
- The value of any `sig=` in a line written is replaced by `REDACTED`, so no signed URL's
  signature reaches the log. No `add-mask` command is written; the stock client writes one for
  each signature it gets.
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
