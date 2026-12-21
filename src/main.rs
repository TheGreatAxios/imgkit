#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use imgkit::{
    ImageInfo, ImgkitError, KitOptions, KitReport, OptimizeOptions, OptimizeReport, OutputFormat,
    generate_kit, inspect_path, optimize_target,
};
use squelch::style::{Align, Badge, Card, Color, Palette, Style, Table};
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

        /// Comma-separated output formats (avif,webp,jpeg,png). Defaults to webp.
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
    let io = Squelch::new(&cli.squelch);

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
            let result = inspect_path(&path).map_err(|err| to_squelch_error(&err));
            io.finish(result, render_info_human)
        }
    }
}

fn to_squelch_error(err: &ImgkitError) -> SquelchError {
    SquelchError::new(err.code(), err.to_string()).with_exit_code(err.exit_code())
}

fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{}.{} MiB", bytes / MIB, (bytes % MIB) * 10 / MIB)
    } else if bytes >= KIB {
        format!("{}.{} KiB", bytes / KIB, (bytes % KIB) * 10 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn muted(text: &str) -> String {
    Style::new().fg(Palette::MUTED).render(text)
}

fn render_optimize_human(report: &OptimizeReport) -> String {
    let badge = if report.total_saved_percent > 0.0 {
        Badge::new(format!("SAVED {:.1}%", report.total_saved_percent))
            .fg(Color::Ansi(0))
            .bg(Palette::SUCCESS)
    } else {
        Badge::new("DONE").fg(Color::Ansi(0)).bg(Palette::INFO)
    };

    let card = Card::new("imgkit optimize")
        .line(format!(
            "{badge}  {} {} -> {}",
            report.files_processed,
            if report.files_processed == 1 {
                "file"
            } else {
                "files"
            },
            report.out_dir
        ))
        .line(format!(
            "{} {} -> {} ({:.1}% saved)",
            muted("Total:"),
            format_bytes(report.total_input_bytes),
            format_bytes(report.total_output_bytes),
            report.total_saved_percent
        ))
        .render();

    if report.files.is_empty() {
        return card;
    }

    let mut table = Table::new(["Source", "Input", "Output", "Saved", "Variants"])
        .align_col(1, Align::Right)
        .align_col(2, Align::Right)
        .align_col(3, Align::Right)
        .align_col(4, Align::Right);

    for file in &report.files {
        table = table.row([
            file.source.clone(),
            format_bytes(file.input_bytes),
            format_bytes(file.output_bytes),
            format!("{:.1}%", file.saved_percent),
            file.variants.len().to_string(),
        ]);
    }

    format!("{card}\n\n{}", table.render())
}

fn render_kit_human(report: &KitReport) -> String {
    let badge = Badge::new("KIT").fg(Color::Ansi(0)).bg(Palette::ACCENT);
    let card = Card::new(format!("imgkit kit — {}", report.name))
        .line(format!(
            "{badge}  {} assets in {}",
            report.assets.len(),
            report.out_dir
        ))
        .line(format!(
            "{} {}  {} {}",
            muted("Total:"),
            format_bytes(report.total_bytes),
            muted("Prefix:"),
            report.prefix
        ))
        .render();

    if report.assets.is_empty() {
        return card;
    }

    let mut table = Table::new(["Asset", "Format", "Dimensions", "Size"])
        .align_col(2, Align::Right)
        .align_col(3, Align::Right);

    for asset in &report.assets {
        let dims = match (asset.width, asset.height) {
            (Some(w), Some(h)) => format!("{w}x{h}"),
            _ => "-".to_owned(),
        };
        table = table.row([
            asset.file.clone(),
            asset.format.clone(),
            dims,
            format_bytes(asset.bytes),
        ]);
    }

    format!("{card}\n\n{}", table.render())
}

fn render_info_human(info: &ImageInfo) -> String {
    let format_badge = Badge::new(info.format.to_ascii_uppercase())
        .fg(Color::Ansi(0))
        .bg(Palette::INFO);
    let alpha_badge = if info.has_alpha {
        Badge::new("ALPHA").fg(Color::Ansi(0)).bg(Palette::SUCCESS)
    } else {
        Badge::new("OPAQUE").fg(Color::Ansi(0)).bg(Palette::MUTED)
    };

    Card::new(info.path.as_deref().unwrap_or("<memory>"))
        .line(format!(
            "{format_badge} {alpha_badge}  {}x{}",
            info.width, info.height
        ))
        .line(format!(
            "{} {:.4}  {} {}",
            muted("Aspect:"),
            info.aspect_ratio,
            muted("Size:"),
            format_bytes(info.bytes)
        ))
        .render()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use imgkit::{ImageInfo, KitAsset, KitReport, OptimizeReport, OptimizedFile};
    use squelch::style::strip_ansi;

    use super::{render_info_human, render_kit_human, render_optimize_human};

    #[test]
    fn renders_styled_human_cards_and_tables() {
        let opt = OptimizeReport {
            out_dir: "dist".to_owned(),
            files_processed: 1,
            total_input_bytes: 20_480,
            total_output_bytes: 5_120,
            total_saved_bytes: 15_360,
            total_saved_percent: 75.0,
            files: vec![OptimizedFile {
                source: "hero.png".to_owned(),
                source_format: "png".to_owned(),
                input_bytes: 20_480,
                output_bytes: 5_120,
                saved_bytes: 15_360,
                saved_percent: 75.0,
                variants: Vec::new(),
                srcset: BTreeMap::new(),
                picture_html: String::new(),
            }],
        };
        let opt_plain = strip_ansi(&render_optimize_human(&opt));
        assert!(opt_plain.contains("imgkit optimize"));
        assert!(opt_plain.contains("SAVED 75.0%"));
        assert!(opt_plain.contains("hero.png"));

        let kit = KitReport {
            source: "logo.svg".to_owned(),
            out_dir: "public".to_owned(),
            name: "Demo".to_owned(),
            short_name: "Demo".to_owned(),
            theme_color: "#111111".to_owned(),
            bg_color: "#ffffff".to_owned(),
            prefix: "/".to_owned(),
            assets: vec![KitAsset {
                file: "favicon.ico".to_owned(),
                format: "ico".to_owned(),
                width: Some(48),
                height: Some(48),
                bytes: 2048,
            }],
            total_bytes: 2048,
            head_html: String::new(),
        };
        let kit_plain = strip_ansi(&render_kit_human(&kit));
        assert!(kit_plain.contains("imgkit kit — Demo"));
        assert!(kit_plain.contains("favicon.ico"));
        assert!(kit_plain.contains("48x48"));

        let info = ImageInfo {
            path: Some("hero.webp".to_owned()),
            format: "webp".to_owned(),
            width: 1440,
            height: 900,
            aspect_ratio: 1.6,
            has_alpha: true,
            bytes: 4096,
        };
        let info_plain = strip_ansi(&render_info_human(&info));
        assert!(info_plain.contains("hero.webp"));
        assert!(info_plain.contains("WEBP"));
        assert!(info_plain.contains("1440x900"));
    }
}
