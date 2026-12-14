//! `fast-artifact download`: `actions/download-artifact` v8, or the release the command is
//! named, from the step's environment.
//!
//! The selection and its lines follow the stock action: one artifact by `name`, some by
//! `artifact-ids`, or the run's newest of each name kept to `pattern`; from this run through the
//! artifact service, or with a `github-token` from any run through the REST API. A service
//! download signs each artifact's URL for it as listed, and one by `name` also finds an artifact
//! finalized just before, which the listing may not hold yet. Artifacts are
//! fetched five at a time, as the stock action awaits them, and all are fetched also after one
//! fails, as the stock action's downloads go on; each is read on parallel ranges of
//! its signed URL and unpacked as the ranges arrive, or saved as it is when it is not a zip or
//! `skip-decompress` is on. Its SHA-256 is checked against the listed digest as
//! `digest-mismatch` says.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::thread;

use ghartifact::{Blob, BlobOptions, Filter, Listing, Resign, Rest, RestConfig, Run, Service};
use inputs::download::{self as stock, Artifact, DownloadInputs, Planned, Query};
use inputs::js;

use crate::Error;
use crate::context::{self, Context, Lines, Tuning};

/// Artifacts fetched at once, as the stock action awaits them.
const PARALLEL_DOWNLOADS: usize = 5;

/// Bytes a range connection is worth: a stream from blob storage gives 14 to 19 MB/s, so a
/// connection, which costs about 100 ms to open, pays for itself on about this much.
const BYTES_A_CONNECTION: u64 = 8 << 20;

/// The most connections one artifact is read on: 32 ranges give 200 to 300 MB/s, a runner's
/// link from blob storage.
const MOST_CONNECTIONS: u64 = 32;

/// Runs the download; a failure is written as the stock action writes it.
pub fn run(cx: &Context) {
    if let Err(error) = download(cx) {
        cx.lines.fail(format!("Unable to download artifact(s): {}", error.text()));
    }
}

/// What in the step keeps the download, as a named release, from giving that release's result,
/// if anything; it is asked before anything is done: a `pattern` that picks the artifacts with
/// syntax fast-artifact refuses or past the most patterns its braces expand to (the stock action
/// matches it, or hangs on a brace sequence with a step of 0), or a `~` in `path` without
/// `HOME` (the stock action reads the user's password entry). Inputs that do not read fail as
/// the stock action fails, so they are covered.
pub fn uncovered(cx: &Context) -> Option<String> {
    let path = inputs::workflow::get_input(cx.env, "path", "", false).unwrap_or_default();
    if path.starts_with('~') && cx.var("HOME").is_empty() {
        return Some("a `~` in the path input with no HOME set".to_owned());
    }
    DownloadInputs::read(cx.env, &cx.cwd, cx.behaviour).ok().and_then(|inputs| inputs.pattern_uncovered())
}

/// Range connections for an artifact of `size` bytes: one per 8 MiB, at least 1 and at most 32.
pub fn connections_for(size: u64) -> usize {
    usize::try_from(size.div_ceil(BYTES_A_CONNECTION).clamp(1, MOST_CONNECTIONS)).unwrap_or(1)
}

/// Where artifacts are listed and their download URLs signed.
enum Source {
    /// This run's, through the artifact service.
    Service {
        /// The client.
        service: Arc<Service>,
        /// Every artifact listed, by id: its URL is signed under the run and job it names.
        listed: HashMap<i64, ghartifact::Artifact>,
    },
    /// Any run's, through the REST API with a token.
    Rest {
        /// The client.
        rest: Arc<Rest>,
        /// The run.
        run: Run,
    },
}

impl Source {
    /// The artifacts named `name`; from the service also one finalized just before, which its
    /// listing may not hold yet ([`Service::find`]).
    fn by_name(&mut self, name: &str) -> Result<Vec<Artifact>, Error> {
        Ok(match self {
            Self::Service { service, listed } => kept(listed, service.find(name)?),
            Self::Rest { rest, run } => rest.by_name(run, name)?.into_iter().map(listed_rest).collect(),
        })
    }

    /// Every artifact of the run; a REST listing reads as `listing` says.
    fn all(&mut self, listing: Listing) -> Result<Vec<Artifact>, Error> {
        Ok(match self {
            Self::Service { service, listed } => kept(listed, service.list(&Filter::All)?),
            Self::Rest { rest, run } => rest.list(run, listing)?.into_iter().map(listed_rest).collect(),
        })
    }
}

/// `found`, each kept in `listed` by its id.
fn kept(listed: &mut HashMap<i64, ghartifact::Artifact>, found: Vec<ghartifact::Artifact>) -> Vec<Artifact> {
    found
        .into_iter()
        .map(|artifact| {
            let id = i64::try_from(artifact.id).unwrap_or(i64::MAX);
            let planned = Artifact { name: artifact.name.clone(), id, size: artifact.size, digest: artifact.digest.clone() };
            listed.insert(id, artifact);
            planned
        })
        .collect()
}

fn listed_rest(artifact: ghartifact::RestArtifact) -> Artifact {
    let id = i64::try_from(artifact.id).unwrap_or(i64::MAX);
    Artifact { name: artifact.name, id, size: artifact.size, digest: artifact.digest }
}

fn download(cx: &Context) -> Result<(), Error> {
    let max_count = if cx.behaviour.reads_max_artifact_count() { Some(context::max_artifact_count(cx.env)?) } else { None };
    let listing = match max_count {
        Some(max_count) if cx.behaviour.lists_every_page() => Listing::UpTo(max_count),
        _ => Listing::LastPageSkipped,
    };
    let inputs = DownloadInputs::read(cx.env, &cx.cwd, cx.behaviour)?;
    cx.lines.debug(format!("Resolved path is {}", inputs.path));
    let mut log = Vec::new();
    let query = stock::query(&inputs, &mut log);
    cx.lines.all(&log);
    let query = query?;
    cx.client_check(if matches!(query, Query::ByName(_)) { "Get Artifact" } else { "Listing Artifacts" })?;
    let mut source = source(cx, &inputs)?;
    let listed = match &query {
        Query::ByName(name) => source.by_name(name)?,
        Query::ByIds(_) | Query::All => {
            let mut log = Vec::new();
            let newest = stock::latest(source.all(listing)?, &mut log);
            cx.lines.all(&log);
            newest
        }
    };
    let mut log = Vec::new();
    let plan = stock::select(&inputs, &query, listed, &mut log);
    cx.lines.all(&log);
    let plan = plan?;
    let fetcher = Fetcher {
        source: &source,
        lines: &cx.lines,
        tuning: cx.tuning,
        user_agent: cx.user_agent(),
        skip_decompress: inputs.skip_decompress,
        saves_raw_payloads: cx.behaviour.saves_raw_payloads(),
    };
    let mut mismatched = Vec::new();
    // The stock action starts every download at once and awaits them five at a time: a failure
    // ends its step, and the downloads it started go on to their end. So every group is fetched,
    // and the first failure fails the step once all are done; from the group that failed on, no
    // digest is checked, as the stock action checks none past its failure.
    let mut failure = None;
    for chunk in plan.chunks(PARALLEL_DOWNLOADS) {
        let outcomes: Vec<Result<bool, Error>> = thread::scope(|scope| {
            let running: Vec<_> = chunk.iter().map(|planned| scope.spawn(|| fetcher.fetch(planned))).collect();
            running.into_iter().map(|handle| handle.join().unwrap_or(Err(Error::Panicked))).collect()
        });
        let outcomes = match outcomes.into_iter().collect::<Result<Vec<bool>, Error>>() {
            Ok(outcomes) if failure.is_none() => outcomes,
            Ok(_) => continue,
            Err(error) => {
                failure.get_or_insert(error);
                continue;
            }
        };
        for (planned, mismatch) in chunk.iter().zip(outcomes) {
            if mismatch {
                mismatched.push(planned.artifact.name.clone());
                if let Some(line) = inputs.digest_mismatch.line(&planned.artifact.name) {
                    cx.lines.emit(&line);
                }
            }
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    if let Some(error) = inputs.digest_mismatch.failure(&mismatched) {
        return Err(error.into());
    }
    let [total, finished] = stock::finished(plan.len());
    cx.lines.emit(&total);
    cx.set_output("download-path", &inputs.path)?;
    cx.lines.emit(&finished);
    Ok(())
}

/// The artifact service, or with a token the REST API at `GITHUB_API_URL`.
fn source(cx: &Context, inputs: &DownloadInputs) -> Result<Source, Error> {
    let Some(find) = &inputs.find_by else {
        return Ok(Source::Service { service: cx.service()?, listed: HashMap::new() });
    };
    let api_url = cx.env.var("GITHUB_API_URL").filter(|url| !url.is_empty()).unwrap_or_else(|| "https://api.github.com".to_owned());
    let rest = Rest::new(RestConfig {
        api_url,
        token: find.token.clone(),
        user_agent: cx.user_agent(),
        retry: cx.tuning.rest,
        silence: cx.tuning.silence,
        log: cx.lines.log(),
    });
    let run = Run { owner: find.owner.clone(), repo: find.repo.clone(), run_id: find.run_id };
    Ok(Source::Rest { rest: Arc::new(rest), run })
}

/// What every artifact's download shares.
struct Fetcher<'a> {
    source: &'a Source,
    lines: &'a Lines,
    tuning: Tuning,
    user_agent: String,
    skip_decompress: bool,
    /// Whether an artifact that is not a zip is saved as it is; else every artifact is unzipped.
    saves_raw_payloads: bool,
}

impl Fetcher<'_> {
    /// `downloadArtifactInternal` or `downloadArtifactPublic`: one artifact into its directory;
    /// answers whether its digest is not the listed one.
    fn fetch(&self, planned: &Planned) -> Result<bool, Error> {
        let dir = planned.path.as_str();
        make_dir(self.lines, dir)?;
        let (url, resign) = self.signed(&planned.artifact)?;
        self.lines.info(format!("Redirecting to blob download url: {}", scrub(&url)));
        self.lines.info(format!("Starting download of artifact to: {dir}"));
        let sha256_hex = self.extract(url, resign, dir).map_err(Error::Extract)?;
        self.lines.info(format!("SHA256 digest of downloaded artifact is {sha256_hex}"));
        self.lines.info("Artifact download completed successfully.");
        let expected = planned.artifact.digest.as_deref();
        let mismatch = stock::digest_mismatched(expected, &sha256_hex);
        if mismatch {
            self.lines.debug(format!("Computed digest: sha256:{sha256_hex}"));
            self.lines.debug(format!("Expected digest: {}", expected.unwrap_or_default()));
        }
        Ok(mismatch)
    }

    /// A signed download URL of `planned`, and how to sign a new one. From the service it is
    /// signed for the artifact as this download listed it, not listed again by id.
    fn signed(&self, planned: &Artifact) -> Result<(String, Resign), Error> {
        let id = u64::try_from(planned.id).unwrap_or_default();
        match self.source {
            Source::Service { service, listed } => {
                let artifact = listed.get(&planned.id).cloned().ok_or(Error::Unlisted(id))?;
                let url = service.signed_url_of(&artifact)?;
                let service = Arc::clone(service);
                Ok((url, Box::new(move || service.signed_url_of(&artifact))))
            }
            Source::Rest { rest, run } => {
                self.lines.info(format!("Downloading artifact '{id}' from '{}/{}'", run.owner, run.repo));
                let url = rest.download_url(run, id)?;
                let (rest, run) = (Arc::clone(rest), run.clone());
                Ok((url, Box::new(move || rest.download_url(&run, id))))
            }
        }
    }

    /// Reads the blob at `url` into `dir`, unpacked when the stock download unpacks it; answers
    /// the SHA-256 of its bytes in hex.
    fn extract(&self, url: String, resign: Resign, dir: &str) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let path = url_path(&url).to_owned();
        let options = BlobOptions {
            connections: MOST_CONNECTIONS as usize,
            retry: self.tuning.storage,
            silence: self.tuning.silence,
            user_agent: self.user_agent.clone(),
        };
        let blob = Blob::new(url, resign, &options);
        let head = blob.head()?;
        let ranges = BlobRanges { blob: &blob, len: head.size };
        let options = unpack::Options { connections: connections_for(head.size), ..unpack::Options::default() };
        if !self.saves_raw_payloads {
            return Ok(hex(&unpack::unpack(&ranges, Path::new(dir), options)?.digest.0));
        }
        let content_type = head.content_type.as_deref().unwrap_or_default();
        let mime = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        let zip = unpack::is_zip(content_type, &path);
        let disposition = head.content_disposition.as_deref().unwrap_or_default();
        let file_name = unpack::raw_name(disposition);
        self.lines.debug(format!(
            "Content-Type: {content_type}, mimeType: {mime}, urlEndsWithZip: {}, isZip: {zip}, skipDecompress: {}",
            path.to_ascii_lowercase().ends_with(".zip"),
            self.skip_decompress
        ));
        self.lines.debug(format!("Content-Disposition: {disposition}, fileName: {}", file_name.as_deref().unwrap_or("artifact")));
        let digest = if zip && !self.skip_decompress {
            unpack::unpack(&ranges, Path::new(dir), options)?.digest
        } else {
            let file = js::join(dir, &file_name?);
            self.lines.info(format!("Downloading raw file (non-zip) to: {file}"));
            unpack::save(&ranges, Path::new(&file), options)?
        };
        Ok(hex(&digest.0))
    }
}

/// `bytes` in lower-case hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `resolveOrCreateDirectory`: makes `dir` if it is missing.
fn make_dir(lines: &Lines, dir: &str) -> Result<(), Error> {
    if fs::exists(dir).map_err(|source| inputs::Error::Fs { op: "access", path: dir.to_owned(), source })? {
        lines.debug(format!("Artifact destination folder already exists: {dir}"));
        return Ok(());
    }
    lines.debug(format!("Artifact destination folder does not exist, creating: {dir}"));
    fs::create_dir_all(dir).map_err(|source| inputs::Error::Fs { op: "mkdir", path: dir.to_owned(), source })?;
    Ok(())
}

/// `url` without its query and fragment, as `scrubQueryParameters` prints it.
fn scrub(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

/// The path of an absolute URL, `/` when it has none.
fn url_path(url: &str) -> &str {
    let rest = scrub(url).split_once("://").map_or(url, |(_, rest)| rest);
    rest.find('/').map_or("/", |at| &rest[at..])
}

/// A [`Blob`] read by [`unpack`].
struct BlobRanges<'a> {
    blob: &'a Blob,
    len: u64,
}

impl unpack::Ranges for BlobRanges<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_range(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        self.blob.read_range(offset, len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_grow_by_8_mib_from_1_to_32() {
        let mib = 1 << 20;
        let picked: Vec<usize> =
            [0, 1, 8 * mib, 8 * mib + 1, 100 * mib, 256 * mib, 10_000 * mib].into_iter().map(connections_for).collect();
        assert_eq!(picked, [1, 1, 1, 2, 13, 32, 32]);
    }

    #[test]
    fn urls_lose_their_query_and_give_their_path() {
        let url = "https://blob.example/c/a%20b.ZIP?sv=1&sig=x#f";
        assert_eq!(scrub(url), "https://blob.example/c/a%20b.ZIP");
        assert_eq!(url_path(url), "/c/a%20b.ZIP");
        assert_eq!(url_path("https://blob.example?sig=x"), "/");
    }
}
