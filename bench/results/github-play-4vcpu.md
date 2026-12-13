# Against GitHub, on a Play Compute `play-4vcpu` runner

One job of `.github/workflows/e2e.yml` on a 4-CPU Play Compute runner (Ubuntu 24.04): fast-artifact built in the job,
`actions/upload-artifact@v7` and `actions/download-artifact@v8` as the stock side. Step times are GitHub's, to the second.
Every download was compared with its source and gave it back byte for byte.

| Step | Seconds |
|---|---:|
| Stock upload of `node_modules` | 24 |
| Stock upload, level 1, 32 connections, of `node_modules` | 18 |
| Stock upload, level 0, 32 connections, of `node_modules` | 10 |
| fast-artifact upload of `node_modules` | 5 |
| Stock upload of one tar file | 36 |
| Stock upload, level 1, 32 connections, of one tar file | 25 |
| Stock upload, level 0, 32 connections, of one tar file | 11 |
| fast-artifact upload of one tar file | 6 |
| Stock upload of Rust `target/release` | 9 |
| Stock upload, level 1, 32 connections, of Rust `target/release` | 7 |
| Stock upload, level 0, 32 connections, of Rust `target/release` | 4 |
| fast-artifact upload of Rust `target/release` | 4 |
| Stock upload of Playwright report | 5 |
| Stock upload, level 1, 32 connections, of Playwright report | 5 |
| Stock upload, level 0, 32 connections, of Playwright report | 3 |
| fast-artifact upload of Playwright report | 3 |
| Stock upload of one build log | 13 |
| Stock upload, level 1, 32 connections, of one build log | 6 |
| Stock upload, level 0, 32 connections, of one build log | 4 |
| fast-artifact upload of one build log | 4 |
| Stock upload of random bytes | 21 |
| Stock upload, level 1, 32 connections, of random bytes | 23 |
| Stock upload, level 0, 32 connections, of random bytes | 9 |
| fast-artifact upload of random bytes | 7 |
| Stock download of the stock artifact, `node_modules` | 27 |
| Stock download of the stock level 1 artifact, `node_modules` | 27 |
| Stock download of the stock level 0 artifact, `node_modules` | 82 |
| fast-artifact download of the fast-artifact artifact, `node_modules` | 8 |
| fast-artifact download of the stock artifact, `node_modules` | 6 |
| Stock download of the fast-artifact artifact, `node_modules` | 26 |
| Stock download of the stock artifact, one tar file | 53 |
| Stock download of the stock level 1 artifact, one tar file | 57 |
| Stock download of the stock level 0 artifact, one tar file | 191 |
| fast-artifact download of the fast-artifact artifact, one tar file | 8 |
| fast-artifact download of the stock artifact, one tar file | 12 |
| Stock download of the fast-artifact artifact, one tar file | 54 |
| Stock download of the stock artifact, Rust `target/release` | 16 |
| Stock download of the stock level 1 artifact, Rust `target/release` | 13 |
| Stock download of the stock level 0 artifact, Rust `target/release` | 42 |
| fast-artifact download of the fast-artifact artifact, Rust `target/release` | 5 |
| fast-artifact download of the stock artifact, Rust `target/release` | 5 |
| Stock download of the fast-artifact artifact, Rust `target/release` | 15 |
| Stock download of the stock artifact, Playwright report | 20 |
| Stock download of the stock level 1 artifact, Playwright report | 17 |
| Stock download of the stock level 0 artifact, Playwright report | 17 |
| fast-artifact download of the fast-artifact artifact, Playwright report | 6 |
| fast-artifact download of the stock artifact, Playwright report | 5 |
| Stock download of the fast-artifact artifact, Playwright report | 19 |
| Stock download of the stock artifact, one build log | 18 |
| Stock download of the stock level 1 artifact, one build log | 18 |
| Stock download of the stock level 0 artifact, one build log | 87 |
| fast-artifact download of the fast-artifact artifact, one build log | 6 |
| fast-artifact download of the stock artifact, one build log | 5 |
| Stock download of the fast-artifact artifact, one build log | 17 |
| Stock download of the stock artifact, random bytes | 87 |
| Stock download of the stock level 1 artifact, random bytes | 92 |
| Stock download of the stock level 0 artifact, random bytes | 83 |
| fast-artifact download of the fast-artifact artifact, random bytes | 7 |
| fast-artifact download of the stock artifact, random bytes | 7 |
| Stock download of the fast-artifact artifact, random bytes | 97 |

| Artifact | Bytes |
|---|---:|
| `node_modules`: stock, defaults | 151,251,942 |
| `node_modules`: stock, level 1 | 170,467,390 |
| `node_modules`: stock, level 0 | 521,259,985 |
| `node_modules`: fast-artifact | 148,923,537 |
| Rust `target/release`: stock, defaults | 84,335,524 |
| Rust `target/release`: stock, level 1 | 89,864,530 |
| Rust `target/release`: stock, level 0 | 233,929,113 |
| Rust `target/release`: fast-artifact | 82,011,016 |
| Playwright report: stock, defaults | 103,747,092 |
| Playwright report: stock, level 1 | 103,867,077 |
| Playwright report: stock, level 0 | 106,395,963 |
| Playwright report: fast-artifact | 103,681,969 |
| One tar file: stock, defaults | 338,852,503 |
| One tar file: stock, level 1 | 377,420,350 |
| One tar file: stock, level 0 | 1,109,607,552 |
| One tar file: fast-artifact | 330,298,647 |
| One build log: stock, defaults | 99,421,842 |
| One build log: stock, level 1 | 112,987,559 |
| One build log: stock, level 0 | 536,871,044 |
| One build log: fast-artifact | 90,288,895 |
| Random bytes: stock, defaults | 537,034,896 |
| Random bytes: stock, level 1 | 537,034,891 |
| Random bytes: stock, level 0 | 536,871,046 |
| Random bytes: fast-artifact | 536,915,846 |

The inputs are built by `fast-artifact-bench inputs`: `node_modules` (23,980 files, 492 MiB), this repository's
`target/release` (1,482 files, 223 MiB), the report of a generated Playwright suite (169 files, 101 MiB), one tar of a
system tree (1.0 GiB), one 512 MiB build log and 512 MiB of random bytes.
