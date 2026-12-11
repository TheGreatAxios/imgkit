# imgkit

Fast SIMD image optimizer and web icon, PWA, and OpenGraph asset kit generator in a single Rust binary and library.

## Quickstart

### Install

```bash
brew install TheGreatAxios/tap/imgkit
```

Or install from crates.io with the CLI feature enabled:

```bash
cargo install imgkit --features cli
```

### Optimize images

```bash
imgkit optimize ./assets --out ./dist --max-width 1440 --quality 80 --formats avif,webp,jpeg --responsive 480,960,1440
```

### Generate a web icon and OpenGraph kit

```bash
imgkit kit ./logo.svg --out ./public --name "Acme App" --short-name "Acme" --theme-color "#111111" --bg-color "#ffffff" --prefix "/"
```

### Inspect an image

```bash
imgkit info ./hero.png
```

## Subcommands

| Command | Purpose |
| --- | --- |
| `imgkit optimize <TARGET> --out <DIR>` | Optimize a file or directory recursively in parallel with SIMD Lanczos3 downscaling and responsive `srcset` / `<picture>` output. |
| `imgkit kit <SOURCE> --out <DIR> --name <SITE_NAME>` | Build `favicon.ico`, PNG favicons, `apple-touch-icon.png`, PWA icons, maskable icon, OpenGraph cards, `site.webmanifest`, and `head.html`. |
| `imgkit info <PATH>` | Print format, width, height, aspect ratio, alpha status, and byte size. |

### `imgkit optimize` options

| Option | Default | Description |
| --- | --- | --- |
| `--out <DIR>` | required | Output directory for optimized assets. |
| `--max-width <N>` | `1440` | Maximum width in pixels (preserves aspect ratio, never upscales). |
| `--quality <1-100>` | `80` | Encoder quality for AVIF, WebP, and JPEG. |
| `--formats <LIST>` | auto-best | Comma-separated formats (`avif,webp,jpeg,png`). Auto-best picks the smallest of WebP, JPEG (when opaque), and PNG. |
| `--responsive <LIST>` | none | Comma-separated width breakpoints (for example `480,960,1440`). |

### `imgkit kit` options

| Option | Default | Description |
| --- | --- | --- |
| `--out <DIR>` | required | Output directory for the asset kit. |
| `--name <SITE_NAME>` | required | Site or application name for `site.webmanifest` and OpenGraph tags. |
| `--short-name <SHORT>` | `--name` | Short name for `site.webmanifest`. |
| `--theme-color <HEX>` | `#111111` | Hex theme color (`#RGB` or `#RRGGBB`). |
| `--bg-color <HEX>` | `#ffffff` | Hex background color for iOS touch icon, maskable icon, and OG card. |
| `--prefix <URL>` | `/` | Public URL prefix for links in `site.webmanifest` and `head.html`. |

Generated kit files:

- `favicon.ico` (multi-size 16x16, 32x32, and 48x48 container)
- `favicon-16x16.png`, `favicon-32x32.png`
- `apple-touch-icon.png` (180x180 on opaque `--bg-color`)
- `icon-192.png`, `icon-512.png`
- `icon-512-maskable.png` (512x512 with 20% safe-zone padding on `--bg-color`)
- `og-image.png`, `og-image.webp` (1200x630 centered logo card on `--bg-color`)
- `site.webmanifest`
- `head.html`

## Structured Output and Agent Discovery

`imgkit` uses `squelch` for TTY-aware output. Interactive terminals get human-readable summaries. Piped stdout defaults to TOON.

| Flag | Purpose |
| --- | --- |
| `--format <toon\|json\|yaml\|md\|jsonl>` | Select output format explicitly. |
| `--json` | Shorthand for `--format json`. |
| `--markdown` | Shorthand for `--format md`. |
| `--full-output` | Wrap output in `{ ok, data\|error, meta }`. |
| `--filter-output <PATHS>` | Project specific fields using dot-paths. |
| `--token-count` | Print estimated token count instead of payload. |
| `--token-limit <N>` / `--token-offset <N>` | Paginate large outputs by estimated token count. |
| `--llms` / `--llms-full` / `--schema` | Print machine-readable CLI manifests or JSON Schema. |

## Library Usage

Default features are empty so library consumers pull zero CLI dependencies (`clap` and `squelch` are excluded):

```toml
[dependencies]
imgkit = "0.1"
```

```rust
use std::path::Path;
use imgkit::{KitOptions, OptimizeOptions, OutputFormat, generate_kit, optimize_target};

fn run() -> Result<(), imgkit::ImgkitError> {
    let opt = OptimizeOptions {
        max_width: Some(1440),
        quality: 80,
        formats: vec![OutputFormat::Avif, OutputFormat::Webp],
        responsive: vec![480, 960, 1440],
    };
    let report = optimize_target(Path::new("hero.png"), Path::new("dist"), &opt)?;
    println!("Saved {} bytes", report.total_saved_bytes);

    let kit = generate_kit(
        Path::new("logo.svg"),
        Path::new("public"),
        &KitOptions::new("Acme App"),
    )?;
    println!("Generated {} assets", kit.assets.len());
    Ok(())
}
```

## Safety Limits

- Input reads are capped at 64 MiB.
- Decoded and rasterized images are capped at 16,384 px per edge and 64,000,000 total pixels.
- Output directories and relative paths reject parent directory traversal (`..`), root escapes, and null bytes.
- Pure safe Rust in `imgkit` (`#![forbid(unsafe_code)]`).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
