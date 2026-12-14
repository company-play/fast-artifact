# <img src="docs/zipline.svg" alt="Zipline" width="36" height="24"> fast-artifact

Faster, drop-in replacements for `actions/upload-artifact` and `actions/download-artifact`
on Linux and macOS.

**GitHub Marketplace** · [Upload](https://github.com/marketplace/actions/fast-artifact-upload) · [Download](https://github.com/marketplace/actions/fast-artifact-download)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-upload-dark.svg">
  <img src="docs/bench-upload-light.svg" alt="Lower is better. Artifact upload times. GitHub's artifact actions vs fast-artifact. Playwright report and test log: 6.55 s vs 2.88 s. Docker image: 35.01 s vs 5.08 s. Rust build: 17.37 s vs 4.07 s." width="900">
</picture>

---

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-download-dark.svg">
  <img src="docs/bench-download-light.svg" alt="Lower is better. Artifact download times. GitHub's artifact actions vs fast-artifact. Playwright report and test log: 22.38 s vs 5.70 s. Docker image: 65.99 s vs 8.92 s. Rust build: 31.80 s vs 5.48 s." width="900">
</picture>

[Timings and method](bench/README.md#numbers) · 4-CPU Zipline runner · Default settings

## Switch to fast-artifact

Keep the major version you already use. Change either `uses` line or both.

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

For example, `@v4` stays `@v4`, with the same behaviour, inputs and outputs.
The archives are standard ZIP files. GitHub’s actions, `gh run download` and the browser
can all read them.

[Compatibility](docs/compatibility.md) · [How it works](docs/how-it-works.md)

---

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-dark.svg">
  <img src="docs/bench-light.svg" alt="Lower is better. Playwright, Docker, Rust. GitHub's artifact actions vs fast-artifact. Upload: 19.64 s vs 4.01 s. Download: 40.06 s vs 6.70 s." width="900">
</picture>

Built by [Zipline](https://compute.play.fast), which offers GitHub Actions runners billed per millisecond.

---

[MIT license](LICENSE) · [Third-party notices](THIRD_PARTY.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)
