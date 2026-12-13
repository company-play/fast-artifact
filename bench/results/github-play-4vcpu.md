# Against GitHub, on Play Compute `play-4vcpu`

Two runs of `.github/workflows/e2e.yml` on 2026-12-13: one job on a 4-CPU Play Compute runner (Ubuntu 24.04), 
fast-artifact 0.1.0 built in the job, `actions/upload-artifact@v7` and `actions/download-artifact@v8` as the stock side.
Step times are GitHub's, to the second. "ours" is fast-artifact. In the first run the comparison step failed on a
fault of the comparison itself (a relative source path found no files), so only the second run carries the
byte-for-byte check; every pairing passed it.

| Step | Run 1, s | Run 2, s |
|---|---:|---:|
| stock upload tree | 24 | 25 |
| ours upload tree | 4 | 4 |
| stock upload big | 30 | 31 |
| ours upload big | 5 | 5 |
| stock upload logs | 13 | 12 |
| ours upload logs | 3 | 3 |
| stock upload random | 18 | 19 |
| ours upload random | 5 | 5 |
| stock download of stock tree | 26 | 27 |
| ours download of stock tree | 6 | 8 |
| stock download of ours tree | 25 | 30 |
| ours download of ours tree | 7 | 6 |
| stock download of stock big | 64 | 62 |
| ours download of stock big | 8 | 15 |
| stock download of ours big | 57 | 53 |
| ours download of ours big | 9 | 13 |
| stock download of stock logs | 17 | 20 |
| ours download of ours logs | 6 | 5 |
| stock download of stock random | 110 | 100 |
| ours download of ours random | 9 | 9 |

| Artifact | Run 1, bytes | Run 2, bytes |
|---|---:|---:|
| ours-big | 330,299,455 | 330,299,003 |
| ours-logs | 90,288,895 | 90,288,895 |
| ours-random | 536,912,646 | 536,912,646 |
| ours-tree | 148,923,537 | 148,923,537 |
| stock-big | 338,853,195 | 338,852,672 |
| stock-logs | 99,421,842 | 99,421,842 |
| stock-random | 537,034,896 | 537,034,896 |
| stock-tree | 151,251,942 | 151,251,942 |

Inputs: `node_modules` (23,980 files), one tar of a system tree (about 1 GiB), one 512 MiB build log, 512 MiB of random bytes;
built by `fast-artifact-bench inputs`.
