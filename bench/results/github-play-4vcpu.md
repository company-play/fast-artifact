# Against GitHub, on `play-4vcpu`

One job of `.github/workflows/e2e.yml` on a 4-CPU Play Compute runner (Ubuntu 24.04.5 LTS, Linux 7.3.7, 4 CPUs): fast-artifact's released actions,
the stock actions at the releases the workflow names, defaults on both sides, one step at a time.
A step's time is from a mark before it to the mark after it, each mark a step that only writes
the clock; two marks with no step between them were 0.01 s apart. Every download was
compared with its source and gave it back byte for byte.

| Step | Seconds |
|---|---:|
| Stock upload: Playwright report and test log | 6.55 |
| fast-artifact upload: Playwright report and test log | 2.88 |
| Stock download of the stock artifact: Playwright report and test log | 22.38 |
| fast-artifact download of the fast-artifact artifact: Playwright report and test log | 5.70 |
| Stock download of the fast-artifact artifact: Playwright report and test log | 20.23 |
| fast-artifact download of the stock artifact: Playwright report and test log | 6.05 |
| Stock upload: Docker image | 35.01 |
| fast-artifact upload: Docker image | 5.08 |
| Stock download of the stock artifact: Docker image | 65.99 |
| fast-artifact download of the fast-artifact artifact: Docker image | 8.92 |
| Stock download of the fast-artifact artifact: Docker image | 121.68 |
| fast-artifact download of the stock artifact: Docker image | 9.48 |
| Stock upload: Rust build | 17.37 |
| fast-artifact upload: Rust build | 4.07 |
| Stock download of the stock artifact: Rust build | 31.80 |
| fast-artifact download of the fast-artifact artifact: Rust build | 5.48 |
| Stock download of the fast-artifact artifact: Rust build | 51.54 |
| fast-artifact download of the stock artifact: Rust build | 5.88 |

| Artifact | Bytes |
|---|---:|
| Playwright report and test log: stock | 114,296,821 |
| Playwright report and test log: fast-artifact | 113,092,331 |
| Docker image: stock | 410,139,740 |
| Docker image: fast-artifact | 397,285,554 |
| Rust build: stock | 190,694,907 |
| Rust build: fast-artifact | 184,863,288 |

The inputs, built by `fast-artifact-bench inputs`:

- Playwright report and test log (`diagnostics`): 24 tests: traces, videos, screenshots; 170 files, 163 MiB
- Docker image (`docker-image`): docker save of node:24, one tar; 1 file, 1.1 GiB
- Rust build (`rust-target`): target/release of bat 0.27.0; 2,447 files, 501 MiB
