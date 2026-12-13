# Packing: fast-artifact against the stock action

What is measured: turning files into the artifact zip, written to nowhere, so compression and file
reading only. No network. Stock is the `archiver` call of `actions/upload-artifact` at its default
level 6; fast-artifact is at the level that default maps to, 7, on all 4 CPUs.

Machine: one Google Cloud `c3-standard-4` (4 vCPUs on 2 cores, 16 GB), Ubuntu 24.04, Node 18.19.
Each fast-artifact row is one run; each stock row is one run. Sizes are MiB. The raw rows are in
`c3-standard-4-pack.json`.

## Default against default

| Input | Files | Read, MiB | Stock: time | Stock: zip | Ours: time | Ours: zip | Faster | Smaller |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `node_modules` of nine common packages | 19,907 | 557.7 | 27.35 s | 174.1 | 3.62 s | 172.7 | 7.5x | 0.82% |
| System tree (`/usr/lib`, `/usr/share`), links followed | 9,592 | 2,309.1 | 117.01 s | 933.6 | 13.17 s | 923.0 | 8.9x | 1.13% |
| One tar of that tree | 1 | 1,024.0 | 41.62 s | 413.8 | 4.99 s | 410.8 | 8.3x | 0.72% |
| First 512 MiB of the tar | 1 | 512.0 | 21.34 s | 162.2 | 2.58 s | 159.5 | 8.3x | 1.66% |
| Rust build outputs | 213 | 26.44 | 1.23 s | 8.56 | 0.24 s | 8.38 | 5.2x | 2.06% |
| One build log | 1 | 512.0 | 12.72 s | 95.58 | 2.49 s | 86.11 | 5.1x | 9.92% |
| Random bytes | 1 | 512.0 | 14.90 s | 512.2 | 0.10 s | 512.0 | 149.0x | 0.02% |
| First 64 MiB of the tar | 1 | 64.00 | 2.82 s | 20.28 | 0.34 s | 19.98 | 8.2x | 1.50% |
| First 8 MiB of the tar | 1 | 8.00 | 0.37 s | 3.58 | 0.06 s | 3.54 | 6.2x | 1.10% |
| First 1 MiB of the tar | 1 | 1.00 | 0.08 s | 0.36 | 0.02 s | 0.36 | 5.1x | 1.84% |
| One 4 KiB file | 1 | 0.00 | 0.02 s | 0.00 | 0.00 s | 0.00 | n/a | 0.43% |

The stock download action's reader (`unzip-stream`) unpacked every fast-artifact zip above to files
identical to the source.

Random bytes are detected by sampling and stored, so they cost a tenth of a second instead of 15.

## Levels

Time and size against stock level 6, all on 4 threads. "x" is how many times faster than stock.

| Input | Level 6 | Level 7 | Level 8 | Level 9 | Level 10 | Level 12 |
|---|---|---|---|---|---|---|
| `node_modules` of nine common packages | 8.7x, -0.32% | 7.5x, -0.82% | 5.6x, -1.17% | 4.8x, -1.23% | not run | not run |
| System tree (`/usr/lib`, `/usr/share`), links followed | 10.3x, -0.82% | 8.9x, -1.13% | 6.3x, -1.28% | 5.3x, -1.34% | not run | not run |
| One tar of that tree | 9.5x, -0.42% | 8.3x, -0.72% | 5.8x, -0.89% | 4.8x, -0.94% | 1.5x, -2.74% | 0.9x, -2.88% |
| First 512 MiB of the tar | 9.8x, -1.22% | 8.3x, -1.66% | 5.6x, -1.92% | 4.5x, -1.99% | 1.4x, -4.64% | 0.8x, -4.87% |
| One build log | 7.2x, -8.23% | 5.1x, -9.92% | 2.8x, -14.14% | 1.8x, -14.47% | not run | not run |

## Threads

Level 7; seconds on 1, 2 and 4 threads, and stock for comparison.

| Input | Stock | 1 thread | 2 threads | 4 threads |
|---|---:|---:|---:|---:|
| `node_modules` of nine common packages | 27.35 | 7.84 | 4.43 | 3.62 |
| System tree (`/usr/lib`, `/usr/share`), links followed | 117.01 | 33.32 | 17.30 | 13.17 |
| One tar of that tree | 41.62 | 13.11 | 6.59 | 4.99 |
| First 512 MiB of the tar | 21.34 | 6.76 | 3.49 | 2.58 |
| One build log | 12.72 | 6.50 | 3.23 | 2.49 |
| First 64 MiB of the tar | 2.82 | 0.87 | 0.45 | 0.34 |
| First 8 MiB of the tar | 0.37 | 0.11 | 0.06 | 0.06 |
| First 1 MiB of the tar | 0.08 | 0.02 | 0.02 | 0.02 |

## Chunk size

Level 7, 4 threads: the size of the pieces a file is cut into for parallel compression.

| Input | 1 MiB | 4 MiB | 16 MiB |
|---|---|---|---|
| One tar of that tree | 4.88 s, 411.4 | 4.99 s, 410.8 | 5.00 s, 412.2 |
| First 512 MiB of the tar | 2.57 s, 159.7 | 2.58 s, 159.5 | 2.65 s, 159.5 |
