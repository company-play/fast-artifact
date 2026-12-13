# Against GitHub, on `play-4vcpu`

One job of `.github/workflows/e2e.yml` on a 4-CPU Play Compute runner (Ubuntu 24.04.5 LTS, Linux 7.3.7, 4 CPUs): fast-artifact built in the job,
the stock actions at the releases the workflow names, defaults on both sides, one step at a time.
A step's time is from a mark before it to the mark after it, each mark a step that only writes
the clock; two marks with no step between them were 0.01 s apart. Every download was
compared with its source and gave it back byte for byte.

| Step | Seconds |
|---|---:|
| Stock upload: Playwright report and test log | 7.15 |
| fast-artifact upload: Playwright report and test log | 2.95 |
| Stock download of the stock artifact: Playwright report and test log | 24.06 |
| fast-artifact download of the fast-artifact artifact: Playwright report and test log | 6.15 |
| Stock download of the fast-artifact artifact: Playwright report and test log | 22.55 |
| fast-artifact download of the stock artifact: Playwright report and test log | 5.24 |
| Stock upload: Docker image | 39.32 |
| fast-artifact upload: Docker image | 6.02 |
| Stock download of the stock artifact: Docker image | 72.27 |
| fast-artifact download of the fast-artifact artifact: Docker image | 8.96 |
| Stock download of the fast-artifact artifact: Docker image | 72.78 |
| fast-artifact download of the stock artifact: Docker image | 8.64 |
| Stock upload: Rust build | 22.73 |
| fast-artifact upload: Rust build | 4.91 |
| Stock download of the stock artifact: Rust build | 32.67 |
| fast-artifact download of the fast-artifact artifact: Rust build | 5.75 |
| Stock download of the fast-artifact artifact: Rust build | 34.78 |
| fast-artifact download of the stock artifact: Rust build | 7.51 |

| Artifact | Bytes |
|---|---:|
| Playwright report and test log: stock | 121,247,247 |
| Playwright report and test log: fast-artifact | 120,040,138 |
| Docker image: stock | 410,139,740 |
| Docker image: fast-artifact | 397,285,554 |
| Rust build: stock | 190,694,912 |
| Rust build: fast-artifact | 184,863,600 |

The inputs, built by `fast-artifact-bench inputs`:

- Playwright report and test log (`diagnostics`): 24 tests: traces, videos, screenshots; 170 files, 170 MiB
- Docker image (`docker-image`): docker save of node:24, one tar; 1 file, 1.1 GiB
- Rust build (`rust-target`): target/release of bat 0.27.0; 2,447 files, 501 MiB
