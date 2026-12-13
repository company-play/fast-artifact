# fast-artifact

Drop-in replacements for `actions/upload-artifact` and `actions/download-artifact`: several times
faster, slightly smaller artifacts, and still an ordinary zip that the stock actions,
`gh run download` and the browser read.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/bench-dark.svg">
  <img src="docs/bench-light.svg" alt="Upload and download step times, stock actions against fast-artifact: uploads 3.7 to 6.1 times faster, downloads 3.4 to 11.7 times faster" width="860">
</picture>

Artifacts came out 1.5% to 9.2% smaller on compressible inputs. Every pairing with the stock
actions gave the files back byte for byte. [Numbers and method](bench/README.md).

## Usage

No release yet. Once there is one, change the action and nothing else:

```yaml
- uses: springdotnew/fast-artifact/actions/upload@v1    # was actions/upload-artifact
  with:
    name: build
    path: dist/

- uses: springdotnew/fast-artifact/actions/download@v1  # was actions/download-artifact
  with:
    name: build
    path: dist/
```

[How it works](docs/how-it-works.md) | [Compatibility](docs/compatibility.md) |
[Contributing](CONTRIBUTING.md) | [Security](SECURITY.md)

Built by [Play Compute](https://compute.play.fast), fast CI runners for GitHub Actions.

MIT, see [`LICENSE`](LICENSE) and [`THIRD_PARTY.md`](THIRD_PARTY.md).
