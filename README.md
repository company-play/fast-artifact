<p align="center">
  <a href="https://compute.play.fast">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/play-compute-dark.svg">
      <img src="docs/play-compute-light.svg" alt="Play Compute" width="172">
    </picture>
  </a>
</p>

# fast-artifact

Drop-in replacements for `actions/upload-artifact` and `actions/download-artifact`: several times
faster, smaller artifacts, and still an ordinary zip that the stock actions, `gh run download` and
the browser read.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-dark.svg">
  <img src="docs/bench-light.svg" alt="Upload time, download time and artifact size for six inputs: the stock actions at their defaults and at their two speed settings, against fast-artifact. fast-artifact uploads in 3 to 7 seconds where the stock defaults take 5 to 36, downloads in 5 to 8 where they take 16 to 87, and its artifacts are smaller than the stock defaults make on every input." width="900">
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
