# imgkit

Fast Rust image optimizer and web icon kit generator. Resizes and compresses WebP, AVIF, PNG, and JPEG files in parallel with SIMD, keeping opaque images in native 3-channel RGB, and builds complete browser icon and OpenGraph kits from a single PNG or SVG.

## Install

```bash
brew install TheGreatAxios/tap/imgkit
cargo install imgkit --features cli
```

## Quick start

```bash
# Resize and compress a directory to AVIF and WebP with responsive widths
imgkit optimize ./assets --out ./dist --max-width 1440 --quality 80 --formats avif,webp --responsive 480,960,1440

# Generate favicons, PWA icons, OpenGraph cards, site.webmanifest, and head.html
imgkit kit ./logo.svg --out ./public --name "Acme App" --theme-color "#111111" --bg-color "#ffffff"

# Inspect image headers without decoding raster pixels
imgkit info ./hero.jpg
```

Use as a Rust library with zero CLI dependencies:

```toml
[dependencies]
imgkit = "0.2"
```

## Benchmarks

12 images resized from 2400 px to 1440 px, median of 10 runs vs `sharp 0.35.6`:

| Format | macOS arm64 | Linux arm64 | Output size |
| --- | --- | --- | --- |
| WebP | 2.18× faster | 1.25× faster | Parity |
| AVIF | 1.37× faster | 2.00× faster | -47.5% smaller |
| PNG | 2.08× faster | 1.56× faster | -20.4% smaller |

`imgkit kit` generates all 11 icon, manifest, and OpenGraph files in 60.7 ms on macOS arm64 and 75.7 ms on Linux arm64.

## Documentation

Run `imgkit --help` for full CLI flags and subcommands, or `imgkit --llms` for machine-readable agent output.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
