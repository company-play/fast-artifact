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

Change the owner and keep the major (upload `v4` to `v7`, download `v4` to `v8`): each behaves
as the newest stock release of that major, with the same inputs and outputs.

[Numbers and method](bench/README.md) | [Compatibility](docs/compatibility.md) | [How it works](docs/how-it-works.md)

## Faster runners too

fast-artifact is built by [Play Compute](https://compute.play.fast): GitHub Actions runners you
switch to by changing `runs-on`, billed per millisecond.

**[Try Play Compute](https://compute.play.fast)**

---

MIT, see [`LICENSE`](LICENSE) and [`THIRD_PARTY.md`](THIRD_PARTY.md). [Contributing](CONTRIBUTING.md) | [Security](SECURITY.md)
