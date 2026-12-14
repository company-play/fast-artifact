<p align="center">
  <a href="https://compute.play.fast">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/play-compute-dark.svg">
      <img src="docs/play-compute-light.svg" alt="Play Compute" width="172">
    </picture>
  </a>
</p>

# fast-artifact

Drop-in replacements for `actions/upload-artifact` and `actions/download-artifact`: two to eight
times faster, slightly smaller artifacts, and still an ordinary zip that the stock actions,
`gh run download` and the browser read.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-dark.svg">
  <img src="docs/bench-light.svg" alt="Upload time and download time, the stock actions against fast-artifact. Playwright report and test log (24 tests: traces, videos, screenshots; 163 MiB): upload 6.55 s against 2.88, download 22.38 s against 5.70. Docker image (docker save of node:24, one tar; 1.1 GiB): upload 35.01 s against 5.08, download 65.99 s against 8.92. Rust build (target/release of bat 0.27.0; 501 MiB): upload 17.37 s against 4.07, download 31.80 s against 5.48." width="900">
</picture>

```diff
- - uses: actions/upload-artifact@v7
+ - uses: company-play/upload-artifact@v7
    with:
      name: build
      path: dist/

- - uses: actions/download-artifact@v8
+ - uses: company-play/download-artifact@v8
    with:
      name: build
      path: dist/
```

Change the owner and keep the major: each major of fast-artifact behaves as the stock release
of the same major below, with the same inputs and outputs. Either side reads what the other
uploaded.

| Stock action | fast-artifact | Behaves as |
|---|---|---|
| `actions/upload-artifact@v4` | `company-play/upload-artifact@v4` | `actions/upload-artifact@v4.6.2` |
| `actions/upload-artifact@v5` | `company-play/upload-artifact@v5` | `actions/upload-artifact@v5.0.0` |
| `actions/upload-artifact@v6` | `company-play/upload-artifact@v6` | `actions/upload-artifact@v6.0.0` |
| `actions/upload-artifact@v7` | `company-play/upload-artifact@v7` | `actions/upload-artifact@v7.0.2` |
| `actions/download-artifact@v4` | `company-play/download-artifact@v4` | `actions/download-artifact@v4.3.0` |
| `actions/download-artifact@v5` | `company-play/download-artifact@v5` | `actions/download-artifact@v5.0.0` |
| `actions/download-artifact@v6` | `company-play/download-artifact@v6` | `actions/download-artifact@v6.0.0` |
| `actions/download-artifact@v7` | `company-play/download-artifact@v7` | `actions/download-artifact@v7.0.0` |
| `actions/download-artifact@v8` | `company-play/download-artifact@v8` | `actions/download-artifact@v8.0.2` |

Each stock release named is the newest of its major. fast-artifact numbers its releases within
a major on its own, `v4.0.0`, then `v4.0.1` and so on; those exact tags never move, and the
major's tag names the newest of them. A step a release does not cover fails with one line saying
so; the stock release it behaves as handles it
([what is not covered](docs/compatibility.md#what-is-not-covered)).

[Numbers and method](bench/README.md) | [Compatibility](docs/compatibility.md) | [How it works](docs/how-it-works.md)

## Faster runners too

fast-artifact is built by [Play Compute](https://compute.play.fast): GitHub Actions runners you
switch to by changing `runs-on`, billed per millisecond.

**[Try Play Compute](https://compute.play.fast)**

---

MIT, see [`LICENSE`](LICENSE) and [`THIRD_PARTY.md`](THIRD_PARTY.md). [Contributing](CONTRIBUTING.md) | [Security](SECURITY.md)
