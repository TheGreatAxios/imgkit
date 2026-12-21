# imgkit

Compress web images fast and build complete favicon, PWA, and social image kits in Rust.

[![CI](https://github.com/TheGreatAxios/imgkit/actions/workflows/ci.yml/badge.svg)](https://github.com/TheGreatAxios/imgkit/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/TheGreatAxios/imgkit)](https://github.com/TheGreatAxios/imgkit/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](LICENSE-MIT)

## Quickstart

```sh
imgkit optimize ./assets --out ./dist --max-width 1440 --quality 80 --formats avif,webp --responsive 480,960,1440
imgkit kit ./logo.svg --out ./public --name "Example App" --theme-color "#111111" --bg-color "#ffffff"
imgkit info ./hero.jpg
```

```text
╭─────────────────────────────────────────╮
│ imgkit optimize                         │
│  SAVED 75.0%   12 files -> ./dist       │
│ Total: 4.8 MiB -> 1.2 MiB (75.0% saved) │
╰─────────────────────────────────────────╯
```

## Install

```sh
brew install TheGreatAxios/tap/imgkit
cargo install imgkit --features cli
```

Or use it as a Rust library with no CLI dependencies:

```toml
[dependencies]
imgkit = "0.2"
```

## Commands

| Command | What it does |
| --- | --- |
| imgkit optimize PATH --out DIR | Resize and compress a file or folder in parallel. |
| imgkit optimize PATH --out DIR --responsive 480,960,1440 | Build responsive sizes and ready-to-paste HTML tags. |
| imgkit kit LOGO --out DIR --name NAME | Build favicons, Apple touch icons, PWA icons, social cards, and manifest files. |
| imgkit info PATH | Print format, size, aspect ratio, and alpha info without full decoding. |

Run imgkit --help for all flags, or imgkit --llms for agent docs.

## Output and Design

- Shows clean summary cards and asset tables in a terminal. Outputs compact TOON when piped, or JSON with --json.
- Uses zero unsafe Rust code and never enlarges images past their original size.
- Tested on 12 images resized from 2400 px to 1440 px against sharp 0.35.6: 2.18x faster for WebP, 1.37x faster for AVIF with 47.5% smaller files, and 2.08x faster for PNG with 20.4% smaller files.
- Builds all 11 icon, manifest, and social files in 61 ms on macOS arm64 and 76 ms on Linux arm64.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.
