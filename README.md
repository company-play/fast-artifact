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
  <img src="docs/bench-light.svg" alt="Upload time and download time, the stock actions against fast-artifact. Playwright report and test log (24 tests: traces, videos, screenshots; 170 MiB): upload 7.15 s against 2.95, download 24.06 s against 6.15. Docker image (docker save of node:24, one tar; 1.1 GiB): upload 39.32 s against 6.02, download 72.27 s against 8.96. Rust build (target/release of bat 0.27.0; 501 MiB): upload 22.73 s against 4.91, download 32.67 s against 5.75." width="900">
</picture>

```diff
- - uses: actions/upload-artifact@v7
+ - uses: company-play/fast-artifact/upload@v1
    with:
      name: build
      path: dist/

- - uses: actions/download-artifact@v8
+ - uses: company-play/fast-artifact/download@v1
    with:
      name: build
      path: dist/
```

Same inputs, same outputs. Either side reads what the other uploaded.

[Numbers and method](bench/README.md) | [Compatibility](docs/compatibility.md) | [How it works](docs/how-it-works.md)

## Faster runners too

fast-artifact is built by [Play Compute](https://compute.play.fast): GitHub Actions runners you
switch to by changing `runs-on`, billed per millisecond.

**[Try Play Compute](https://compute.play.fast)**

---

MIT, see [`LICENSE`](LICENSE) and [`THIRD_PARTY.md`](THIRD_PARTY.md). [Contributing](CONTRIBUTING.md) | [Security](SECURITY.md)
