# Against GitHub, on a Play Compute `play-4vcpu` runner

One job of `.github/workflows/e2e.yml` on a 4-CPU Play Compute runner (Ubuntu 24.04): fast-artifact built in the job,
`actions/upload-artifact@v7` and `actions/download-artifact@v8` as the stock side, defaults on both sides, one step at a
time. Step times are GitHub's, to the second. Every download was compared with its source and gave it back byte for byte.

| Step | Seconds |
|---|---:|
| Stock upload of the Playwright report and test log | 7 |
| fast-artifact upload of the Playwright report and test log | 3 |
| Stock upload of the Docker image | 41 |
| fast-artifact upload of the Docker image | 7 |
| Stock upload of the Rust build | 22 |
| fast-artifact upload of the Rust build | 5 |
| Stock download of the stock artifact, the Playwright report and test log | 19 |
| fast-artifact download of the fast-artifact artifact, the Playwright report and test log | 6 |
| fast-artifact download of the stock artifact, the Playwright report and test log | 7 |
| Stock download of the fast-artifact artifact, the Playwright report and test log | 21 |
| Stock download of the stock artifact, the Docker image | 93 |
| fast-artifact download of the fast-artifact artifact, the Docker image | 9 |
| fast-artifact download of the stock artifact, the Docker image | 11 |
| Stock download of the fast-artifact artifact, the Docker image | 63 |
| Stock download of the stock artifact, the Rust build | 40 |
| fast-artifact download of the fast-artifact artifact, the Rust build | 5 |
| fast-artifact download of the stock artifact, the Rust build | 8 |
| Stock download of the fast-artifact artifact, the Rust build | 30 |

| Artifact | Bytes |
|---|---:|
| Playwright report and test log: stock | 114,794,184 |
| Playwright report and test log: fast-artifact | 113,590,011 |
| Docker image: stock | 410,139,740 |
| Docker image: fast-artifact | 397,285,554 |
| Rust build: stock | 190,694,960 |
| Rust build: fast-artifact | 184,863,583 |

The inputs are built by `fast-artifact-bench inputs`:

- the Playwright report and test log: the HTML report of a generated Playwright suite of 24 tests, with traces, videos
  and screenshots, and a 64 MiB test log; 170 files, 164 MiB;
- the Docker image: Node's official image, `node:24` pinned by digest, as `docker save` writes it; one tar of 1.1 GiB;
- the Rust build: the `target/release` that `cargo build --release` leaves of bat 0.27.0; 2,447 files, 501 MiB.
