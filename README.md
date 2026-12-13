<p align="center">
  <a href="https://compute.play.fast">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/play-compute-dark.svg">
      <img src="docs/play-compute-light.svg" alt="Play Compute" width="172">
    </picture>
  </a>
</p>

# fast-artifact

Drop-in replacements for `actions/upload-artifact` and `actions/download-artifact`: two to ten
times faster, slightly smaller artifacts, and still an ordinary zip that the stock actions,
`gh run download` and the browser read.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-dark.svg">
  <img src="docs/bench-light.svg" alt="Upload time and download time for three artifacts, the stock actions against fast-artifact. A Playwright report with a test log, 164 MiB: upload 7 s against 3, download 19 s against 6. A docker save of node:24, 1.1 GiB: upload 41 s against 7, download 93 s against 9. The target/release of bat 0.27.0, 501 MiB: upload 22 s against 5, download 40 s against 5." width="900">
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
