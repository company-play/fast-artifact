//! An in-process artifact service and blob store on a local port.
//!
//! It answers the Twirp JSON methods, Azure block blob uploads (blocks, then the block list,
//! refusing unknown block ids) and ranged reads. Tests set failures on it: 503s on service
//! calls, failing blocks, held block uploads, stalled ranges and expired signatures.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// The longest anything here waits; reaching it means the code under test hangs.
const HANG: Duration = Duration::from_secs(10);

/// A request the fake answered.
#[derive(Clone, Debug)]
pub struct Call {
    pub method: String,
    pub headers: HashMap<String, String>,
    pub body: Value,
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
    pub data: Vec<u8>,
    pub content_type: String,
}

/// Everything the fake holds and the failures tests set on it.
#[derive(Default)]
pub struct Inner {
    pub calls: Vec<Call>,
    /// The next this many service calls answer 503.
    pub fail_calls: u32,
    /// Answer service calls with camelCase field names.
    pub camel: bool,
    pub artifacts: Vec<Stored>,
    pub blobs: HashMap<String, Blob>,
    /// Block index to the number of its next uploads that answer 500.
    pub fail_block: HashMap<u64, u32>,
    /// Each block upload takes this long.
    pub block_delay: Duration,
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
    pub connections: usize,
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

impl Fake {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binding a local port");
        let addr = format!(
            "http://{}",
            listener.local_addr().expect("the bound address")
        );
        let state = Arc::new(State::default());
        let serving = Arc::clone(&state);
        let base = addr.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let state = Arc::clone(&serving);
                let base = base.clone();
                state.inner.lock().unwrap().connections += 1;
                thread::spawn(move || serve(&state, &base, stream));
            }
        });
        Self { addr, state }
    }

    /// The fake's state, locked.
    pub fn inner(&self) -> MutexGuard<'_, Inner> {
        self.state
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("the fake never reached the awaited state");
            inner = self.state.changed.wait_timeout(inner, left).unwrap().0;
        }
    }

    /// Puts `data` at `/blob/<name>`.
    pub fn put_blob(&self, name: &str, data: Vec<u8>) {
        self.inner().blobs.insert(
            name.to_owned(),
            Blob {
                data,
                ..Blob::default()
            },
        );
    }

    /// The download URL of blob `name` signed with `sig`.
    pub fn url(&self, name: &str, sig: u64) -> String {
        format!("{}/blob/{name}?sv=1&sig={sig}", self.addr)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.set(|inner| inner.released = true);
    }
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    fn header(mut self, name: &str, value: String) -> Self {
        self.headers.push((name.to_owned(), value));
        self
    }
}

fn serve(state: &State, base: &str, stream: TcpStream) {
    let mut reader = BufReader::new(stream);
    while let Some(request) = read_request(&mut reader) {
        let answer = route(state, base, &request);
        let reason = match answer.status {
            200 => "OK",
            201 => "Created",
            206 => "Partial Content",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            416 => "Range Not Satisfiable",
            500 => "Internal Server Error",
            _ => "Service Unavailable",
        };
        let mut head = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\n",
            answer.status,
            answer.body.len()
        );
        for (name, value) in &answer.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let stream = reader.get_mut();
        if stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(&answer.body))
            .is_err()
        {
            return;
        }
    }
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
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
    let length: usize = headers
        .get("content-length")
        .map_or(0, |v| v.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| {
            (
                k.to_owned(),
                v.replace("%2B", "+")
                    .replace("%2F", "/")
                    .replace("%3D", "="),
            )
        })
        .collect();
    Some(Request {
        method,
        path: path.to_owned(),
        query,
        headers,
        body,
    })
}

fn route(state: &State, base: &str, request: &Request) -> Answer {
    if let Some(method) = request
        .path
        .strip_prefix("/twirp/github.actions.results.api.v1.ArtifactService/")
    {
        return twirp(state, base, method, request);
    }
    let Some(name) = request.path.strip_prefix("/blob/") else {
        return Answer::new(404, "no such path");
    };
    match (
        request.method.as_str(),
        request.query.get("comp").map(String::as_str),
    ) {
        ("PUT", Some("block")) => put_block(state, name, request),
        ("PUT", Some("blocklist")) => put_list(state, name, request),
        ("GET", None) => get_range(state, name, request),
        _ => Answer::new(400, "unknown blob operation"),
    }
}

fn twirp(state: &State, base: &str, method: &str, request: &Request) -> Answer {
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let mut inner = state.inner.lock().unwrap();
    inner.calls.push(Call {
        method: method.to_owned(),
        headers: request.headers.clone(),
        body: body.clone(),
    });
    state.changed.notify_all();
    if inner.fail_calls > 0 {
        inner.fail_calls -= 1;
        return Answer::new(
            503,
            json!({"code": "unavailable", "msg": "try later"}).to_string(),
        );
    }
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
    let name = text("name");
    let answer = match method {
        "CreateArtifact" => {
            inner.blobs.insert(name.clone(), Blob::default());
            json!({"ok": true, "signed_upload_url": format!("{base}/blob/{name}?sv=1&sig=up")})
        }
        "FinalizeArtifact" => {
            let id = inner.artifacts.iter().map(|a| a.id).max().unwrap_or(0) + 1;
            let size = body["size"].as_str().map_or(0, |s| s.parse().unwrap());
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
            let id_filter = body["id_filter"]
                .as_str()
                .map(|id| id.parse::<u64>().unwrap());
            let listed: Vec<Value> = inner
                .artifacts
                .iter()
                .filter(|a| {
                    name_filter.is_none_or(|n| a.name == n) && id_filter.is_none_or(|id| a.id == id)
                })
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
        "GetSignedArtifactURL" => {
            json!({"signed_url": format!("{base}/blob/{name}?sv=1&sig={}", inner.sig)})
        }
        "DeleteArtifact" => {
            let position = inner.artifacts.iter().position(|a| a.name == name).unwrap();
            let gone = inner.artifacts.remove(position);
            json!({"ok": true, "artifact_id": gone.id.to_string()})
        }
        _ => {
            return Answer::new(
                404,
                json!({"code": "bad_route", "msg": "no such method"}).to_string(),
            );
        }
    };
    let answer = if inner.camel { camel(answer) } else { answer };
    Answer::new(200, answer.to_string()).header("Content-Type", "application/json".into())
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
    std::str::from_utf8(&raw[36..]).unwrap().parse().unwrap()
}

fn put_block(state: &State, name: &str, request: &Request) -> Answer {
    let id = request.query.get("blockid").expect("a block id").clone();
    let index = block_index(&id);
    let mut inner = state.inner.lock().unwrap();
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
        inner = state.changed.wait_timeout(inner, HANG).unwrap().0;
    }
    let delay = inner.block_delay;
    drop(inner);
    thread::sleep(delay);
    let mut inner = state.inner.lock().unwrap();
    inner.in_flight -= 1;
    inner
        .blobs
        .entry(name.to_owned())
        .or_default()
        .staged
        .insert(id, request.body.clone());
    state.changed.notify_all();
    Answer::new(201, "")
}

fn put_list(state: &State, name: &str, request: &Request) -> Answer {
    let xml = String::from_utf8(request.body.clone()).unwrap();
    assert!(
        xml.starts_with(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><BlockList>"#),
        "{xml}"
    );
    let ids: Vec<String> = xml
        .split("<Latest>")
        .skip(1)
        .map(|part| part.split("</Latest>").next().unwrap().to_owned())
        .collect();
    let mut inner = state.inner.lock().unwrap();
    let blob = inner.blobs.entry(name.to_owned()).or_default();
    let mut data = Vec::new();
    for id in &ids {
        let Some(block) = blob.staged.get(id) else {
            return Answer::new(400, "<Error><Code>InvalidBlockList</Code></Error>");
        };
        data.extend_from_slice(block);
    }
    blob.data = data;
    blob.staged.clear();
    blob.content_type = request
        .headers
        .get("x-ms-blob-content-type")
        .cloned()
        .unwrap_or_default();
    let content_type = blob.content_type.clone();
    inner.commits.push((ids, content_type));
    state.changed.notify_all();
    Answer::new(201, "")
}

fn get_range(state: &State, name: &str, request: &Request) -> Answer {
    let mut inner = state.inner.lock().unwrap();
    if request.query.get("sig").map(String::as_str) != Some(inner.sig.to_string().as_str()) {
        return Answer::new(403, "<Error><Code>AuthenticationFailed</Code></Error>");
    }
    let Some(total) = inner.blobs.get(name).map(|b| b.data.len() as u64) else {
        return Answer::new(404, "<Error><Code>BlobNotFound</Code></Error>");
    };
    let range = request.headers.get("range").expect("a range read");
    let (first, last) = range
        .strip_prefix("bytes=")
        .and_then(|r| r.split_once('-'))
        .unwrap();
    let first: u64 = first.parse().unwrap();
    let last: u64 = last.parse().unwrap();
    inner.ranges.push((first, last));
    state.changed.notify_all();
    if inner.fail_ranges > 0 {
        inner.fail_ranges -= 1;
        return Answer::new(500, "<Error><Code>InternalError</Code></Error>");
    }
    if first >= total {
        return Answer::new(416, "<Error><Code>InvalidRange</Code></Error>")
            .header("Content-Range", format!("bytes */{total}"));
    }
    if inner.stall.remove(&first) {
        inner.stalled += 1;
        state.changed.notify_all();
        let deadline = Instant::now() + HANG;
        while !inner.released && Instant::now() < deadline {
            inner = state.changed.wait_timeout(inner, HANG).unwrap().0;
        }
        inner.stalled -= 1;
    }
    let delay = inner.range_delay;
    let last = last.min(total - 1);
    let bytes = inner.blobs[name].data[first as usize..=last as usize].to_vec();
    drop(inner);
    thread::sleep(delay);
    Answer::new(206, bytes).header("Content-Range", format!("bytes {first}-{last}/{total}"))
}
