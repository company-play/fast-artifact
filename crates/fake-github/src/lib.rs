//! An in-process fake of GitHub's artifact side, on a local port, for tests and the benchmark.
//!
//! It answers the artifact service's Twirp JSON methods, Azure block blob uploads (blocks, then
//! the block list, refusing unknown block ids), ranged and whole reads of blobs, and the two REST
//! calls the download action makes with a token: the run's artifact list and the artifact's
//! download redirect. Tests set failures on it: 503s on service calls, failing blocks, held block
//! uploads, stalled ranges, expired signatures and stale signed URLs.
//!
//! The REST API lives under `/api`, so `GITHUB_API_URL` is [`Fake::api`]. A blob's content type
//! is the one its block list was committed with, or the one [`Fake::add_artifact`] gives it; a
//! blob that is not a zip is also named in `Content-Disposition`, as the service is expected to
//! name a file uploaded without a zip. A blob's name is percent-encoded in the URLs handed out
//! and decoded from the paths asked for, so any artifact name reaches its blob.
//!
//! It serves the stock actions' own clients as they are (the Azure storage SDK, the Twirp client
//! and Octokit), and a [`Network`] set on it paces each connection like a real network.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The longest anything here waits; reaching it means the code under test hangs.
const HANG: Duration = Duration::from_secs(10);

/// The run and job the fake's own artifacts belong to.
pub const RUN: &str = "run-a";
/// See [`RUN`].
pub const JOB: &str = "job-a";

/// A request the fake answered.
#[derive(Clone, Debug)]
pub struct Call {
    pub method: String,
    pub headers: HashMap<String, String>,
    pub body: Value,
}

/// A REST request the fake answered.
#[derive(Clone, Debug)]
pub struct RestCall {
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
}

/// An artifact finalized on the fake.
#[derive(Clone, Debug)]
pub struct Stored {
    pub name: String,
    pub id: u64,
    pub size: u64,
    pub digest: String,
    pub run: String,
    pub job: String,
}

/// A blob on the fake.
#[derive(Default)]
pub struct Blob {
    pub staged: HashMap<String, Vec<u8>>,
    /// The committed bytes, shared with the reads that send them.
    pub data: Arc<Vec<u8>>,
    pub content_type: String,
    /// The `Content-Disposition` reads answer with; none when empty.
    pub content_disposition: String,
}

/// How the fake paces each connection, to stand for a real network on loopback. The default
/// is no pacing: bytes go as fast as loopback takes them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Network {
    /// Bytes a second each connection sends answer bodies at; `None` is unpaced.
    pub down: Option<f64>,
    /// Bytes a second each connection reads request bodies at; `None` is unpaced.
    pub up: Option<f64>,
    /// How long a new connection waits before it reads its first request: opening it.
    pub connect: Duration,
}

/// Everything the fake holds and the failures tests set on it.
#[derive(Default)]
pub struct Inner {
    /// How connections are paced; read when a connection opens and at each body.
    pub network: Network,
    pub calls: Vec<Call>,
    /// The next this many service calls answer 503, or 429 with [`Inner::retry_after`].
    pub fail_calls: u32,
    /// When set, a failed service call answers 429 with this `Retry-After`, in seconds.
    pub retry_after: Option<u64>,
    /// `CreateArtifact` answers that the account's artifact storage is full.
    pub storage_full: bool,
    /// `GetSignedArtifactURL` of an artifact of one of these names answers that it is not found.
    pub unsigned: HashSet<String>,
    /// `ListArtifacts` leaves out the artifact of each name here for that many more answers
    /// that would list it, as a listing lagging behind `FinalizeArtifact` does;
    /// `GetSignedArtifactURL` signs it all the while.
    pub unlisted: HashMap<String, u32>,
    /// Answer service calls with camelCase field names.
    pub camel: bool,
    pub artifacts: Vec<Stored>,
    pub blobs: HashMap<String, Blob>,
    /// Block index to the number of its next uploads that answer 500.
    pub fail_block: HashMap<u64, u32>,
    /// Each block upload takes this long.
    pub block_delay: Duration,
    /// Block indexes whose next upload is held until the fake is dropped.
    pub stall_block: HashSet<u64>,
    /// Every block upload and range read is held, until the fake is dropped.
    pub stall_every: bool,
    /// Block uploads held so now.
    pub stalled_blocks: usize,
    /// Block uploads are held while this is set.
    pub gate_closed: bool,
    pub in_flight: usize,
    pub max_in_flight: usize,
    /// The block index of every block upload, in arrival order.
    pub block_puts: Vec<u64>,
    /// The block ids and content type of every block list committed.
    pub commits: Vec<(Vec<String>, String)>,
    /// The signature a download URL needs; others are answered 403.
    pub sig: u64,
    /// The next this many signed download URLs handed out carry a signature that is refused.
    pub stale_urls: u32,
    /// Offsets whose next range read is held until the fake is dropped.
    pub stall: HashSet<u64>,
    /// Range reads held now.
    pub stalled: usize,
    /// The next this many range reads answer 500.
    pub fail_ranges: u32,
    /// Each range read takes this long.
    pub range_delay: Duration,
    /// Every range read's offset and last byte.
    pub ranges: Vec<(u64, u64)>,
    /// Blob reads that carried an `Authorization` header.
    pub authorized_reads: usize,
    pub connections: usize,
    /// The token REST calls must carry as `Authorization: token <token>`.
    pub rest_token: String,
    pub rest_calls: Vec<RestCall>,
    /// The id handed out last; ids are never handed out twice, also after a delete.
    last_id: u64,
    released: bool,
}

/// The fake's state, shared with its connection threads.
#[derive(Default)]
pub struct State {
    inner: Mutex<Inner>,
    changed: Condvar,
}

/// A running fake; dropping it releases every held request.
pub struct Fake {
    pub addr: String,
    state: Arc<State>,
}

impl Default for Fake {
    fn default() -> Self {
        Self::start()
    }
}

impl Fake {
    /// Starts a fake on a free local port.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binding a local port");
        let addr = format!("http://{}", listener.local_addr().expect("the bound address"));
        let state = Arc::new(State::default());
        state.inner.lock().expect("a fresh lock").rest_token = "rest-token".to_owned();
        let serving = Arc::clone(&state);
        let base = addr.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let state = Arc::clone(&serving);
                let base = base.clone();
                state.inner.lock().unwrap_or_else(PoisonError::into_inner).connections += 1;
                thread::spawn(move || serve(&state, &base, stream));
            }
        });
        Self { addr, state }
    }

    /// The REST API's base, for `GITHUB_API_URL`.
    pub fn api(&self) -> String {
        format!("{}/api", self.addr)
    }

    /// The fake's state, locked.
    pub fn inner(&self) -> MutexGuard<'_, Inner> {
        self.state.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state and wakes held requests.
    pub fn set(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut self.inner());
        self.state.changed.notify_all();
    }

    /// Waits until `ready` holds; fails the test loudly when it never does.
    pub fn wait_until(&self, ready: impl Fn(&Inner) -> bool) {
        let deadline = Instant::now() + HANG;
        let mut inner = self.inner();
        while !ready(&inner) {
            let left = deadline.checked_duration_since(Instant::now()).expect("the fake never reached the awaited state");
            inner = self.state.changed.wait_timeout(inner, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Puts `data` at `/blob/<name>`.
    pub fn put_blob(&self, name: &str, data: Vec<u8>) {
        self.inner().blobs.insert(name.to_owned(), Blob { data: Arc::new(data), ..Blob::default() });
    }

    /// Adds a finalized artifact of this run holding `data` with `content_type`, listed with the
    /// SHA-256 of `data`; answers its id.
    pub fn add_artifact(&self, name: &str, data: Vec<u8>, content_type: &str) -> u64 {
        let mut inner = self.inner();
        let id = next_id(&mut inner);
        let digest = format!("sha256:{}", hex(&Sha256::digest(&data)));
        inner.artifacts.push(Stored {
            name: name.to_owned(),
            id,
            size: data.len() as u64,
            digest,
            run: RUN.to_owned(),
            job: JOB.to_owned(),
        });
        let content_disposition = disposition(name, content_type);
        let blob = Blob { data: Arc::new(data), content_type: content_type.to_owned(), content_disposition, ..Blob::default() };
        inner.blobs.insert(name.to_owned(), blob);
        id
    }

    /// The download URL of blob `name` signed with `sig`.
    pub fn url(&self, name: &str, sig: u64) -> String {
        format!("{}/blob/{}?sv=1&sig={sig}", self.addr, encode(name))
    }

    /// Drops every artifact and blob; ids handed out stay used.
    pub fn clear(&self) {
        self.set(|inner| {
            inner.last_id = next_id(inner) - 1;
            inner.artifacts.clear();
            inner.blobs.clear();
        });
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.set(|inner| inner.released = true);
    }
}

/// The id the next finalized artifact gets.
fn next_id(inner: &mut Inner) -> u64 {
    inner.last_id = inner.last_id.max(inner.artifacts.iter().map(|a| a.id).max().unwrap_or(0)) + 1;
    inner.last_id
}

/// Lower-case hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The `Content-Disposition` of a blob named `name`: none for a zip, else the name as a file.
fn disposition(name: &str, content_type: &str) -> String {
    if content_type == "application/zip" || content_type.is_empty() {
        return String::new();
    }
    format!("attachment; filename=\"{name}\"; filename*=UTF-8''{name}")
}

/// A signed download URL of blob `name`, stale if the test asked for one.
fn signed(inner: &mut Inner, base: &str, name: &str) -> String {
    let sig = if inner.stale_urls > 0 {
        inner.stale_urls -= 1;
        inner.sig + 1000
    } else {
        inner.sig
    };
    format!("{base}/blob/{}?sv=1&sig={sig}", encode(name))
}

/// `text` with every byte but ASCII letters, digits and `-._~` written as `%XX`.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// `text` with each `%XX` turned back into its byte; a `%` not followed by two hex digits stays.
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).and_then(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok());
        match (bytes[at], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Paces one body's bytes to a rate, from the moment the body starts.
struct Pace {
    rate: Option<f64>,
    start: Instant,
    bytes: u64,
}

impl Pace {
    fn new(rate: Option<f64>) -> Self {
        Self { rate, start: Instant::now(), bytes: 0 }
    }

    /// Counts `n` more bytes and sleeps until the rate allows them.
    fn take(&mut self, n: usize) {
        let Some(rate) = self.rate else { return };
        self.bytes += n as u64;
        let due = self.start + Duration::from_secs_f64(self.bytes as f64 / rate);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
    }
}

/// Bytes moved between pacing steps.
const PACE_STEP: usize = 64 << 10;

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// An answer's body: its own bytes, or a range of a blob's.
enum Body {
    Owned(Vec<u8>),
    Shared(Arc<Vec<u8>>, Range<usize>),
}

impl Body {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Shared(data, range) => &data[range.clone()],
        }
    }
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Body,
}

impl Answer {
    fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self { status, headers: Vec::new(), body: Body::Owned(body.into()) }
    }

    fn shared(status: u16, data: &Arc<Vec<u8>>, range: Range<usize>) -> Self {
        Self { status, headers: Vec::new(), body: Body::Shared(Arc::clone(data), range) }
    }

    fn header(mut self, name: &str, value: String) -> Self {
        self.headers.push((name.to_owned(), value));
        self
    }

    fn json(status: u16, body: &Value) -> Self {
        Self::new(status, body.to_string()).header("Content-Type", "application/json".into())
    }
}

fn serve(state: &State, base: &str, stream: TcpStream) {
    let network = || state.inner.lock().unwrap_or_else(PoisonError::into_inner).network;
    thread::sleep(network().connect);
    let mut reader = BufReader::new(stream);
    while let Some(request) = read_request(&mut reader, network().up) {
        let answer = route(state, base, &request);
        let reason = match answer.status {
            200 => "OK",
            201 => "Created",
            206 => "Partial Content",
            302 => "Found",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            409 => "Conflict",
            416 => "Range Not Satisfiable",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            status => unreachable!("the fake answers no status {status}"),
        };
        let body = answer.body.bytes();
        let mut head = format!("HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\n", answer.status, body.len());
        for (name, value) in &answer.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let stream = reader.get_mut();
        if stream.write_all(head.as_bytes()).is_err() {
            return;
        }
        let mut pace = Pace::new(network().down);
        for piece in body.chunks(PACE_STEP) {
            pace.take(piece.len());
            if stream.write_all(piece).is_err() {
                return;
            }
        }
    }
}

/// Reads one request, its body paced to `up` bytes a second.
fn read_request(reader: &mut BufReader<TcpStream>, up: Option<f64>) -> Option<Request> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':')?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }
    let length: usize = headers.get("content-length").map_or(0, |v| v.parse().expect("a numeric Content-Length"));
    let mut body = vec![0; length];
    let mut pace = Pace::new(up);
    for piece in body.chunks_mut(PACE_STEP) {
        reader.read_exact(piece).ok()?;
        pace.take(piece.len());
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query.split('&').filter_map(|pair| pair.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect();
    Some(Request { method, path: decode(path), query, headers, body })
}

fn route(state: &State, base: &str, request: &Request) -> Answer {
    if let Some(method) = request.path.strip_prefix("/twirp/github.actions.results.api.v1.ArtifactService/") {
        return twirp(state, base, method, request);
    }
    if let Some(path) = request.path.strip_prefix("/api/") {
        return rest(state, base, path, request);
    }
    let Some(name) = request.path.strip_prefix("/blob/") else {
        return Answer::new(404, "no such path");
    };
    match (request.method.as_str(), request.query.get("comp").map(String::as_str)) {
        ("PUT", Some("block")) => put_block(state, name, request),
        ("PUT", Some("blocklist")) => put_list(state, name, request),
        ("GET", None) => get_blob(state, name, request),
        _ => Answer::new(400, "unknown blob operation"),
    }
}

fn twirp(state: &State, base: &str, method: &str, request: &Request) -> Answer {
    let body: Value = serde_json::from_slice(&request.body).expect("a JSON service request");
    let mut inner = state.inner.lock().unwrap_or_else(PoisonError::into_inner);
    inner.calls.push(Call { method: method.to_owned(), headers: request.headers.clone(), body: body.clone() });
    state.changed.notify_all();
    if inner.fail_calls > 0 {
        inner.fail_calls -= 1;
        if let Some(seconds) = inner.retry_after {
            return Answer::new(429, json!({"code": "resource_exhausted", "msg": "slow down"}).to_string())
                .header("Retry-After", seconds.to_string());
        }
        return Answer::new(503, json!({"code": "unavailable", "msg": "try later"}).to_string());
    }
    if inner.storage_full && method == "CreateArtifact" {
        return Answer::new(403, json!({"code": "permission_denied", "msg": "insufficient usage to create artifact"}).to_string());
    }
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
    let name = text("name");
    let answer = match method {
        "CreateArtifact" => {
            if inner.artifacts.iter().any(|a| a.name == name) {
                return Answer::new(
                    409,
                    json!({"code": "already_exists", "msg": "an artifact with this name already exists on the workflow run"}).to_string(),
                );
            }
            inner.blobs.insert(name.clone(), Blob::default());
            json!({"ok": true, "signed_upload_url": format!("{base}/blob/{}?sv=1&sig=up", encode(&name))})
        }
        "FinalizeArtifact" => {
            let id = next_id(&mut inner);
            let size = body["size"].as_str().map_or(0, |s| s.parse().expect("a numeric size"));
            let stored = Stored {
                name,
                id,
                size,
                digest: text("hash"),
                run: text("workflow_run_backend_id"),
                job: text("workflow_job_run_backend_id"),
            };
            inner.artifacts.push(stored);
            json!({"ok": true, "artifact_id": id.to_string()})
        }
        "ListArtifacts" => {
            let name_filter = body["name_filter"].as_str();
            let id_filter = body["id_filter"].as_str().map(|id| id.parse::<u64>().expect("a numeric id filter"));
            let matched: Vec<Stored> = inner
                .artifacts
                .iter()
                .filter(|a| name_filter.is_none_or(|n| a.name == n) && id_filter.is_none_or(|id| a.id == id))
                .cloned()
                .collect();
            let unlisted = &mut inner.unlisted;
            let shown = matched.into_iter().filter(|a| match unlisted.get_mut(&a.name) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    false
                }
                _ => true,
            });
            let listed: Vec<Value> = shown
                .map(|a| {
                    json!({
                        "workflow_run_backend_id": a.run, "workflow_job_run_backend_id": a.job,
                        "database_id": a.id.to_string(), "name": a.name, "size": a.size.to_string(),
                        "created_at": "2025-12-13T12:00:00.123Z", "digest": a.digest,
                    })
                })
                .collect();
            json!({"artifacts": listed})
        }
        "GetSignedArtifactURL"
            if inner.unsigned.contains(&name)
                || !inner
                    .artifacts
                    .iter()
                    .any(|a| a.name == name && a.run == body["workflow_run_backend_id"].as_str().unwrap_or_default()) =>
        {
            return Answer::new(404, json!({"code": "not_found", "msg": "artifact not found"}).to_string());
        }
        "GetSignedArtifactURL" => json!({"signed_url": signed(&mut inner, base, &name)}),
        "DeleteArtifact" => {
            let Some(position) = inner.artifacts.iter().position(|a| a.name == name) else {
                return Answer::new(404, json!({"code": "not_found", "msg": "artifact not found"}).to_string());
            };
            let gone = inner.artifacts.remove(position);
            inner.blobs.remove(&gone.name);
            json!({"ok": true, "artifact_id": gone.id.to_string()})
        }
        _ => {
            return Answer::new(404, json!({"code": "bad_route", "msg": "no such method"}).to_string());
        }
    };
    let answer = if inner.camel { camel(answer) } else { answer };
    Answer::json(200, &answer)
}

/// The REST calls: `repos/{owner}/{repo}/actions/runs/{run}/artifacts` and
/// `repos/{owner}/{repo}/actions/artifacts/{id}/zip`.
fn rest(state: &State, base: &str, path: &str, request: &Request) -> Answer {
    let mut inner = state.inner.lock().unwrap_or_else(PoisonError::into_inner);
    inner.rest_calls.push(RestCall { path: format!("/{path}"), query: request.query.clone(), headers: request.headers.clone() });
    state.changed.notify_all();
    let not_found = || Answer::json(404, &json!({"message": "Not Found", "documentation_url": "https://docs.github.com/rest"}));
    if request.headers.get("authorization") != Some(&format!("token {}", inner.rest_token)) {
        return Answer::json(401, &json!({"message": "Bad credentials", "documentation_url": "https://docs.github.com/rest"}));
    }
    let parts: Vec<&str> = path.split('/').collect();
    match parts[..] {
        ["repos", _, _, "actions", "runs", _, "artifacts"] => {
            let number = |key: &str, default: usize| request.query.get(key).map_or(default, |v| v.parse().expect("a number"));
            let (per_page, page) = (number("per_page", 30), number("page", 1));
            let name = request.query.get("name");
            let all: Vec<&Stored> = inner.artifacts.iter().filter(|a| name.is_none_or(|n| &a.name == n)).collect();
            let listed: Vec<Value> = all
                .iter()
                .skip(per_page * (page - 1))
                .take(per_page)
                .map(|a| {
                    json!({
                        "id": a.id, "node_id": format!("node-{}", a.id), "name": a.name, "size_in_bytes": a.size,
                        "url": format!("{base}/api/artifact/{}", a.id), "expired": false,
                        "created_at": "2025-12-13T12:00:00Z", "digest": a.digest,
                    })
                })
                .collect();
            Answer::json(200, &json!({"total_count": all.len(), "artifacts": listed}))
        }
        ["repos", _, _, "actions", "artifacts", id, "zip"] => {
            let Some(name) = id.parse::<u64>().ok().and_then(|id| inner.artifacts.iter().find(|a| a.id == id)).map(|a| a.name.clone())
            else {
                return not_found();
            };
            let location = signed(&mut inner, base, &name);
            Answer::new(302, "").header("Location", location)
        }
        _ => not_found(),
    }
}

/// `value` with every key in camelCase.
fn camel(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let mut parts = key.split('_');
                    let first = parts.next().unwrap_or_default().to_owned();
                    let rest: String = parts.map(|p| p[..1].to_uppercase() + &p[1..]).collect();
                    (first + &rest, camel(value))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(camel).collect()),
        other => other,
    }
}

/// The index at the end of an Azure SDK block id.
fn block_index(id: &str) -> u64 {
    let raw = STANDARD.decode(id).expect("a base64 block id");
    assert_eq!(raw.len(), 48, "a block id holds 48 bytes");
    std::str::from_utf8(&raw[36..]).expect("an ASCII block index").parse().expect("a numeric block index")
}

fn put_block(state: &State, name: &str, request: &Request) -> Answer {
    let id = request.query.get("blockid").expect("a block id").clone();
    let index = block_index(&id);
    let mut inner = state.inner.lock().unwrap_or_else(PoisonError::into_inner);
    inner.block_puts.push(index);
    if let Some(left) = inner.fail_block.get_mut(&index).filter(|left| **left > 0) {
        *left -= 1;
        return Answer::new(500, "<Error><Code>InternalError</Code></Error>");
    }
    inner.in_flight += 1;
    inner.max_in_flight = inner.max_in_flight.max(inner.in_flight);
    state.changed.notify_all();
    let deadline = Instant::now() + HANG;
    while inner.gate_closed && !inner.released && Instant::now() < deadline {
        inner = state.changed.wait_timeout(inner, HANG).unwrap_or_else(PoisonError::into_inner).0;
    }
    if inner.stall_block.remove(&index) || inner.stall_every {
        inner.stalled_blocks += 1;
        state.changed.notify_all();
        while !inner.released && Instant::now() < deadline {
            inner = state.changed.wait_timeout(inner, HANG).unwrap_or_else(PoisonError::into_inner).0;
        }
        inner.stalled_blocks -= 1;
    }
    let delay = inner.block_delay;
    drop(inner);
    thread::sleep(delay);
    let mut inner = state.inner.lock().unwrap_or_else(PoisonError::into_inner);
    inner.in_flight -= 1;
    inner.blobs.entry(name.to_owned()).or_default().staged.insert(id, request.body.clone());
    state.changed.notify_all();
    Answer::new(201, "")
}

fn put_list(state: &State, name: &str, request: &Request) -> Answer {
    let xml = String::from_utf8(request.body.clone()).expect("a UTF-8 block list");
    assert!(xml.starts_with(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><BlockList>"#), "{xml}");
    let ids: Vec<String> =
        xml.split("<Latest>").skip(1).map(|part| part.split("</Latest>").next().unwrap_or_default().to_owned()).collect();
    let mut inner = state.inner.lock().unwrap_or_else(PoisonError::into_inner);
    let blob = inner.blobs.entry(name.to_owned()).or_default();
    let mut data = Vec::new();
    for id in &ids {
        let Some(block) = blob.staged.get(id) else {
            return Answer::new(400, "<Error><Code>InvalidBlockList</Code></Error>");
        };
        data.extend_from_slice(block);
    }
    blob.data = Arc::new(data);
    blob.staged.clear();
    blob.content_type = request.headers.get("x-ms-blob-content-type").cloned().unwrap_or_default();
    blob.content_disposition = disposition(name, &blob.content_type);
    let content_type = blob.content_type.clone();
    inner.commits.push((ids, content_type));
    state.changed.notify_all();
    Answer::new(201, "")
}

/// A read of blob `name`: a range when the request names one, else the whole blob.
fn get_blob(state: &State, name: &str, request: &Request) -> Answer {
    let mut inner = state.inner.lock().unwrap_or_else(PoisonError::into_inner);
    if request.headers.contains_key("authorization") {
        inner.authorized_reads += 1;
    }
    if request.query.get("sig").map(String::as_str) != Some(inner.sig.to_string().as_str()) {
        return Answer::new(403, "<Error><Code>AuthenticationFailed</Code></Error>");
    }
    let Some(blob) = inner.blobs.get(name) else {
        return Answer::new(404, "<Error><Code>BlobNotFound</Code></Error>");
    };
    let total = blob.data.len() as u64;
    let described = |answer: Answer, blob: &Blob| {
        let answer = if blob.content_type.is_empty() { answer } else { answer.header("Content-Type", blob.content_type.clone()) };
        if blob.content_disposition.is_empty() { answer } else { answer.header("Content-Disposition", blob.content_disposition.clone()) }
    };
    let Some(range) = request.headers.get("range") else {
        return described(Answer::shared(200, &blob.data, 0..blob.data.len()), blob);
    };
    let (first, last) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')).expect("a byte range");
    let first: u64 = first.parse().expect("a numeric range start");
    let last: u64 = last.parse().expect("a numeric range end");
    inner.ranges.push((first, last));
    state.changed.notify_all();
    if inner.fail_ranges > 0 {
        inner.fail_ranges -= 1;
        return Answer::new(500, "<Error><Code>InternalError</Code></Error>");
    }
    if first >= total {
        return Answer::new(416, "<Error><Code>InvalidRange</Code></Error>").header("Content-Range", format!("bytes */{total}"));
    }
    if inner.stall.remove(&first) || inner.stall_every {
        inner.stalled += 1;
        state.changed.notify_all();
        let deadline = Instant::now() + HANG;
        while !inner.released && Instant::now() < deadline {
            inner = state.changed.wait_timeout(inner, HANG).unwrap_or_else(PoisonError::into_inner).0;
        }
        inner.stalled -= 1;
    }
    let delay = inner.range_delay;
    let last = last.min(total - 1);
    let blob = &inner.blobs[name];
    let answer = described(Answer::shared(206, &blob.data, first as usize..last as usize + 1), blob);
    drop(inner);
    thread::sleep(delay);
    answer.header("Content-Range", format!("bytes {first}-{last}/{total}"))
}
