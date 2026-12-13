# Against GitHub, on a Play Compute `play-4vcpu` runner

One job of `.github/workflows/e2e.yml` on a 4-CPU Play Compute runner (Ubuntu 24.04): fast-artifact built in the job,
`actions/upload-artifact@v7` and `actions/download-artifact@v8` as the stock side, defaults on both sides. Step times are
GitHub's, to the second. Every download was compared with its source and gave it back byte for byte.

| Step | Seconds |
|---|---:|
| Stock upload of test diagnostics | 7 |
| fast-artifact upload of test diagnostics | 2 |
| Stock upload of packages and release files | 4 |
| fast-artifact upload of packages and release files | 2 |
| Stock upload of build output | 10 |
| fast-artifact upload of build output | 3 |
| Stock download of the stock artifact, test diagnostics | 20 |
| fast-artifact download of the fast-artifact artifact, test diagnostics | 5 |
| fast-artifact download of the stock artifact, test diagnostics | 5 |
| Stock download of the fast-artifact artifact, test diagnostics | 19 |
| Stock download of the stock artifact, packages and release files | 10 |
| fast-artifact download of the fast-artifact artifact, packages and release files | 5 |
| fast-artifact download of the stock artifact, packages and release files | 5 |
| Stock download of the fast-artifact artifact, packages and release files | 11 |
| Stock download of the stock artifact, build output | 11 |
| fast-artifact download of the fast-artifact artifact, build output | 5 |
| fast-artifact download of the stock artifact, build output | 5 |
| Stock download of the fast-artifact artifact, build output | 11 |

| Artifact | Bytes |
|---|---:|
| Test diagnostics: stock | 116,896,012 |
| Test diagnostics: fast-artifact | 115,690,131 |
| Packages and release files: stock | 59,409,823 |
| Packages and release files: fast-artifact | 59,377,471 |
| Build output: stock | 56,043,210 |
| Build output: fast-artifact | 55,655,785 |

The inputs are built by `fast-artifact-bench inputs`:

- test diagnostics: the HTML report of a generated Playwright suite (traces, videos, screenshots) and a 64 MiB test log;
  170 files, 166 MiB;
- packages and release files: nine npm packages as `npm pack` writes them and a `.tar.gz` of this repository's binaries;
  10 files, 57 MiB;
- build output: the `dist` of `next`, the `lib` of `typescript` and this repository's binaries; 9,145 files, 199 MiB.
