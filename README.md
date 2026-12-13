# fast-artifact

Drop-in replacements for `actions/upload-artifact` and `actions/download-artifact`: several times
faster, slightly smaller artifacts, and still an ordinary zip that the stock actions,
`gh run download` and the browser read.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-dark.svg">
  <img src="docs/bench-light.svg" alt="Upload and download step times, stock actions against fast-artifact: uploads 3.7 to 6.1 times faster, downloads 3.4 to 11.7 times faster" width="860">
</picture>

[Numbers and method](bench/README.md)

## Switch

```diff
- - uses: actions/upload-artifact@v7
+ - uses: springdotnew/fast-artifact/actions/upload@v1
    with:
      name: build
      path: dist/

- - uses: actions/download-artifact@v8
+ - uses: springdotnew/fast-artifact/actions/download@v1
    with:
      name: build
      path: dist/
```

Same inputs, same outputs. Either side reads what the other uploaded.
[Compatibility](docs/compatibility.md) | [How it works](docs/how-it-works.md)

## Faster runners too

fast-artifact is built by **[Play Compute](https://compute.play.fast)**: GitHub Actions runners
you switch to by changing `runs-on`, billed per millisecond.

**[Try Play Compute](https://compute.play.fast)**

---

MIT, see [`LICENSE`](LICENSE) and [`THIRD_PARTY.md`](THIRD_PARTY.md). [Contributing](CONTRIBUTING.md) | [Security](SECURITY.md)
