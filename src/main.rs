#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use imgkit::{
    ImageInfo, ImgkitError, KitOptions, KitReport, OptimizeOptions, OptimizeReport, OutputFormat,
    generate_kit, inspect_path, optimize_target,
};
use squelch::{Squelch, SquelchArgs, SquelchError};

#[derive(Debug, Parser)]
#[command(
    name = "imgkit",
    version,
    about = "SIMD image optimizer and web icon, PWA, and OpenGraph asset kit generator."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    #[command(flatten)]
    squelch: SquelchArgs,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Optimize a single image or a directory recursively in parallel.
    Optimize {
        /// Image file or directory to optimize.
        target: PathBuf,

        /// Output directory for optimized assets.
        #[arg(long, value_name = "DIR")]
        out: PathBuf,

        /// Maximum width in pixels (preserving aspect ratio; never upscales).
        #[arg(long, default_value_t = 1440)]
        max_width: u32,

        /// Encoder quality (1-100).
        #[arg(long, default_value_t = 80)]
        quality: u8,

        /// Comma-separated output formats (avif,webp,jpeg,png). Defaults to smallest of webp/jpeg/png.
        #[arg(long, value_delimiter = ',')]
        formats: Vec<OutputFormat>,

        /// Comma-separated responsive width breakpoints (e.g. 480,960,1440).
        #[arg(long, value_delimiter = ',')]
        responsive: Vec<u32>,

        /// Favor maximum compression over speed (oxipng preset 2 for PNG, slower AVIF effort).
        #[arg(long)]
        best: bool,
    },

    /// Generate favicons, Apple touch icon, PWA icons, Open Graph cards, manifest, and head.html.
    Kit {
        /// Master logo image (PNG, JPEG, WebP, or SVG).
        source: PathBuf,

        /// Output directory for the generated asset kit.
        #[arg(long, value_name = "DIR")]
        out: PathBuf,

        /// Site or application name for site.webmanifest and Open Graph tags.
        #[arg(long, value_name = "SITE_NAME")]
        name: String,

        /// Short name for site.webmanifest (defaults to --name).
        #[arg(long, value_name = "SHORT")]
        short_name: Option<String>,

        /// Hex theme color for browser chrome and site.webmanifest.
        #[arg(long, default_value = "#111111")]
        theme_color: String,

        /// Hex background color for iOS touch icon, maskable icon, and OG card.
        #[arg(long, default_value = "#ffffff")]
        bg_color: String,

        /// Public URL prefix for asset links in site.webmanifest and head.html.
        #[arg(long, default_value = "/")]
        prefix: String,
    },

    /// Inspect image metadata (format, dimensions, aspect ratio, alpha, byte size).
    Info {
        /// Image file to inspect.
        path: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = squelch::parse::<Cli>();
    let sq = &cli.squelch;

    match cli.command {
        Command::Optimize {
            target,
            out,
            max_width,
            quality,
            formats,
            responsive,
            best,
        } => {
            let io = Squelch::new(sq, "imgkit optimize");
            let options = OptimizeOptions {
                max_width: Some(max_width),
                quality,
                formats,
                responsive,
                best,
            };
            let result =
                optimize_target(&target, &out, &options).map_err(|err| to_squelch_error(&err));
            io.finish(result, render_optimize_human)
        }
        Command::Kit {
            source,
            out,
            name,
            short_name,
            theme_color,
            bg_color,
            prefix,
        } => {
            let io = Squelch::new(sq, "imgkit kit");
            let options = KitOptions {
                name,
                short_name,
                theme_color,
                bg_color,
                prefix,
            };
            let result =
                generate_kit(&source, &out, &options).map_err(|err| to_squelch_error(&err));
            io.finish(result, render_kit_human)
        }
        Command::Info { path } => {
            let io = Squelch::new(sq, "imgkit info");
            let result = inspect_path(&path).map_err(|err| to_squelch_error(&err));
            io.finish(result, render_info_human)
        }
    }
}

fn to_squelch_error(err: &ImgkitError) -> SquelchError {
    SquelchError::new(err.code(), err.to_string()).with_exit_code(err.exit_code())
}

fn render_optimize_human(report: &OptimizeReport) -> String {
    let mut lines = vec![format!(
        "Optimized {} file(s) -> {} ({} -> {} bytes, {:.1}% saved)",
        report.files_processed,
        report.out_dir,
        report.total_input_bytes,
        report.total_output_bytes,
        report.total_saved_percent,
    )];
    for file in &report.files {
        lines.push(format!(
            "  {} ({} bytes -> {} bytes, {} variant(s))",
            file.source,
            file.input_bytes,
            file.output_bytes,
            file.variants.len()
        ));
    }
    lines.join("\n")
}

fn render_kit_human(report: &KitReport) -> String {
    let mut lines = vec![format!(
        "Generated {} kit assets for `{}` in {} ({} bytes total)",
        report.assets.len(),
        report.name,
        report.out_dir,
        report.total_bytes
    )];
    for asset in &report.assets {
        let dims = match (asset.width, asset.height) {
            (Some(w), Some(h)) => format!("{w}x{h}"),
            _ => "-".to_owned(),
        };
        lines.push(format!(
            "  {:<24} {:<6} {:<10} {} bytes",
            asset.file, asset.format, dims, asset.bytes
        ));
    }
    lines.join("\n")
}

fn render_info_human(info: &ImageInfo) -> String {
    format!(
        "{}: {} {}x{} (aspect {:.4}, alpha={}, {} bytes)",
        info.path.as_deref().unwrap_or("<memory>"),
        info.format,
        info.width,
        info.height,
        info.aspect_ratio,
        info.has_alpha,
        info.bytes
    )
}
