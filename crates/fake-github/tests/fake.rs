//! What the fake does for the stock clients and the network model: names any URL can carry,
//! and connections paced each on its own.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use fake_github::{Fake, Network, decode, encode};

const MIB: f64 = 1_048_576.0;

/// One HTTP/1.1 exchange on `stream`; answers the status and the body.
fn exchange(stream: &mut TcpStream, method: &str, target: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let head = format!("{method} {target} HTTP/1.1\r\nHost: fake\r\nContent-Length: {}\r\n\r\n", body.len());
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut answer = vec![0; length];
    reader.read_exact(&mut answer).unwrap();
    (status.split_whitespace().nth(1).unwrap().parse().unwrap(), answer)
}

fn connect(fake: &Fake) -> TcpStream {
    TcpStream::connect(fake.addr.trim_start_matches("http://")).unwrap()
}

/// The path and query of a URL the fake handed out.
fn target(fake: &Fake, url: &str) -> String {
    url.strip_prefix(&fake.addr).unwrap().to_owned()
}

#[test]
fn percent_encoding_round_trips_and_leaves_stray_percents() {
    assert_eq!(encode("logs (1)/[a]{b}+="), "logs%20%281%29%2F%5Ba%5D%7Bb%7D%2B%3D");
    assert_eq!(encode("plain-name_1.0~"), "plain-name_1.0~");
    assert_eq!(decode("%2B%2f%3D+%zz%4"), "+/=+%zz%4");
    assert_eq!(decode(&encode("\u{65e5}\u{672c} x")), "\u{65e5}\u{672c} x");
}

#[test]
fn any_artifact_name_reaches_its_blob_through_its_signed_url() {
    let fake = Fake::start();
    let name = "logs (1) [a]{b}";
    fake.add_artifact(name, b"zip bytes".to_vec(), "application/zip");
    let url = fake.url(name, 0);
    assert!(url.contains("/blob/logs%20%281%29%20%5Ba%5D%7Bb%7D?"), "{url}");
    let (status, body) = exchange(&mut connect(&fake), "GET", &target(&fake, &url), b"");
    assert_eq!((status, body), (200, b"zip bytes".to_vec()));
}

#[test]
fn clearing_drops_artifacts_but_not_their_ids() {
    let fake = Fake::start();
    assert_eq!(fake.add_artifact("a", vec![1], "application/zip"), 1);
    assert_eq!(fake.add_artifact("b", vec![2], "application/zip"), 2);
    fake.clear();
    assert!(fake.inner().artifacts.is_empty() && fake.inner().blobs.is_empty());
    assert_eq!(fake.add_artifact("a", vec![3], "application/zip"), 3);
}

#[test]
fn answers_are_paced_per_connection_not_in_all() {
    let fake = Fake::start();
    fake.set(|inner| inner.network = Network { down: Some(2.0 * MIB), ..Network::default() });
    fake.add_artifact("one", vec![7; 1 << 20], "application/zip");
    let url = target(&fake, &fake.url("one", 0));
    let started = Instant::now();
    let reads: Vec<_> = (0..2)
        .map(|_| {
            let (fake_addr, url) = (fake.addr.clone(), url.clone());
            thread::spawn(move || {
                let mut stream = TcpStream::connect(fake_addr.trim_start_matches("http://")).unwrap();
                exchange(&mut stream, "GET", &url, b"").1.len()
            })
        })
        .collect();
    let sizes: Vec<usize> = reads.into_iter().map(|read| read.join().unwrap()).collect();
    let took = started.elapsed();
    assert_eq!(sizes, [1 << 20, 1 << 20]);
    // 1 MiB at 2 MiB/s is half a second on each connection; one rate for both would take a second.
    assert!(took >= Duration::from_millis(480), "{took:?}");
    assert!(took < Duration::from_millis(900), "each connection has a rate of its own: {took:?}");
}

#[test]
fn request_bodies_are_paced() {
    let fake = Fake::start();
    fake.set(|inner| inner.network = Network { up: Some(2.0 * MIB), ..Network::default() });
    let started = Instant::now();
    let id = STANDARD.encode("00000000-0000-0000-0000-000000000000000000000000");
    let target = format!("/blob/x?sig=up&comp=block&blockid={}", encode(&id));
    let (status, _) = exchange(&mut connect(&fake), "PUT", &target, &vec![1; 1 << 20]);
    let took = started.elapsed();
    assert_eq!(status, 201);
    assert!(took >= Duration::from_millis(480), "{took:?}");
}

#[test]
fn a_new_connection_waits_to_open_and_a_kept_one_does_not() {
    let fake = Fake::start();
    fake.set(|inner| inner.network = Network { connect: Duration::from_millis(300), ..Network::default() });
    fake.put_blob("b", b"x".to_vec());
    let mut stream = connect(&fake);
    let started = Instant::now();
    assert_eq!(exchange(&mut stream, "GET", "/blob/b?sig=0", b"").0, 200);
    let first = started.elapsed();
    let started = Instant::now();
    assert_eq!(exchange(&mut stream, "GET", "/blob/b?sig=0", b"").0, 200);
    let second = started.elapsed();
    assert!(first >= Duration::from_millis(300), "{first:?}");
    assert!(second < Duration::from_millis(200), "{second:?}");
}
