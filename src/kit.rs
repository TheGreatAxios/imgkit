use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::decode::{PixelBuffer, SourceImage, load_source, rasterize_tree_to_fit};
use crate::encode::{OutputFormat, encode_image, encode_multi_ico_from_pngs, encode_png_oxipng};
use crate::error::ImgkitError;
use crate::io::{escape_html_attr, validate_output_dir, write_safe_output};
use crate::resize::{contain_on_canvas, contain_transparent, inner_box};

/// Options for generating a complete web icon, PWA, and `OpenGraph` asset kit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KitOptions {
    pub name: String,
    pub short_name: Option<String>,
    pub theme_color: String,
    pub bg_color: String,
    pub prefix: String,
}

impl KitOptions {
    /// Create kit options with standard defaults (`#111111` theme, `#ffffff` background, `/` prefix).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            short_name: None,
            theme_color: "#111111".to_owned(),
            bg_color: "#ffffff".to_owned(),
            prefix: "/".to_owned(),
        }
    }
}

/// One generated file in the asset kit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KitAsset {
    pub file: String,
    pub format: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: u64,
}

/// Complete report returned by `generate_kit`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KitReport {
    pub source: String,
    pub out_dir: String,
    pub name: String,
    pub short_name: String,
    pub theme_color: String,
    pub bg_color: String,
    pub prefix: String,
    pub assets: Vec<KitAsset>,
    pub total_bytes: u64,
    pub head_html: String,
}

type RenderedAsset = (&'static str, &'static str, u32, u32, Vec<u8>);

enum IconSpec {
    SquareTransparent(u32),
    ContainedOpaque { size: u32, padding: f64 },
}

const ICON_SPECS: [IconSpec; 7] = [
    IconSpec::SquareTransparent(16),
    IconSpec::SquareTransparent(32),
    IconSpec::SquareTransparent(48),
    IconSpec::ContainedOpaque {
        size: 180,
        padding: 0.08,
    },
    IconSpec::SquareTransparent(192),
    IconSpec::SquareTransparent(512),
    IconSpec::ContainedOpaque {
        size: 512,
        padding: 0.20,
    },
];

/// Generate the full Chrome, Safari, iOS, Android, PWA, and `OpenGraph` asset kit from `source`.
pub fn generate_kit(
    source: &Path,
    out_dir: &Path,
    options: &KitOptions,
) -> Result<KitReport, ImgkitError> {
    validate_output_dir(out_dir)?;

    let name = options.name.trim();
    if name.is_empty() {
        return Err(ImgkitError::InvalidOption {
            name: "name".to_owned(),
            reason: "site name cannot be empty".to_owned(),
        });
    }
    let short_name = options
        .short_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
        .to_owned();

    let (theme_hex, _) = parse_hex_color(&options.theme_color, "theme_color")?;
    let (bg_hex, bg_rgb) = parse_hex_color(&options.bg_color, "bg_color")?;
    let prefix = normalize_prefix(&options.prefix)?;

    let kit_source = load_source(source)?;
    let source_label = source.display().to_string();

    let (rendered_icons, rendered_og) = rayon::join(
        || render_all_icons(&kit_source, &source_label, bg_rgb),
        || render_og_cards(&kit_source, &source_label, bg_rgb),
    );
    let (og_png, og_webp) = rendered_og?;

    let mut assets = Vec::with_capacity(11);
    for (file_name, format, w, h, bytes) in rendered_icons? {
        write_kit_asset(
            out_dir,
            file_name,
            format,
            Some((w, h)),
            &bytes,
            &mut assets,
        )?;
    }
    write_kit_asset(
        out_dir,
        "og-image.png",
        "png",
        Some((1200, 630)),
        &og_png,
        &mut assets,
    )?;
    write_kit_asset(
        out_dir,
        "og-image.webp",
        "webp",
        Some((1200, 630)),
        &og_webp,
        &mut assets,
    )?;

    let manifest = json!({
        "name": name,
        "short_name": short_name,
        "theme_color": theme_hex,
        "background_color": bg_hex,
        "display": "standalone",
        "icons": [
            { "src": format!("{prefix}icon-192.png"), "sizes": "192x192", "type": "image/png" },
            { "src": format!("{prefix}icon-512.png"), "sizes": "512x512", "type": "image/png" },
            { "src": format!("{prefix}icon-512-maskable.png"), "sizes": "512x512", "type": "image/png", "purpose": "maskable" }
        ]
    });
    let mut manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|err| ImgkitError::Encode {
            format: "webmanifest".to_owned(),
            message: err.to_string(),
        })?;
    manifest_bytes.push(b'\n');
    write_kit_asset(
        out_dir,
        "site.webmanifest",
        "json",
        None,
        &manifest_bytes,
        &mut assets,
    )?;

    let head_html = render_head_html(name, &theme_hex, &prefix);
    write_kit_asset(
        out_dir,
        "head.html",
        "html",
        None,
        head_html.as_bytes(),
        &mut assets,
    )?;

    let total_bytes: u64 = assets.iter().map(|a| a.bytes).sum();
    Ok(KitReport {
        source: source_label,
        out_dir: out_dir.display().to_string(),
        name: name.to_owned(),
        short_name,
        theme_color: theme_hex,
        bg_color: bg_hex,
        prefix,
        assets,
        total_bytes,
        head_html,
    })
}

fn render_all_icons(
    source: &SourceImage,
    source_label: &str,
    bg_rgb: [u8; 3],
) -> Result<Vec<RenderedAsset>, ImgkitError> {
    let encoded: Vec<Vec<u8>> = ICON_SPECS
        .par_iter()
        .map(|spec| match *spec {
            IconSpec::SquareTransparent(size) => {
                let img = match source {
                    SourceImage::Vector(tree) => {
                        let raster = rasterize_tree_to_fit(tree, size, size, source_label)?;
                        contain_transparent(&PixelBuffer::Rgba(raster), size)?
                    }
                    SourceImage::Raster(master) => contain_transparent(master, size)?,
                };
                encode_png_oxipng(&PixelBuffer::Rgba(img), 1, true)
            }
            IconSpec::ContainedOpaque { size, padding } => {
                let img = render_contained(source, source_label, size, size, padding, bg_rgb)?;
                encode_png_oxipng(&img, 1, true)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;

    let [fav16, fav32, fav48, apple, icon_192, icon_512, maskable]: [Vec<u8>; 7] =
        encoded.try_into().map_err(|_| ImgkitError::Encode {
            format: "png".to_owned(),
            message: "unexpected icon count".to_owned(),
        })?;

    let ico = encode_multi_ico_from_pngs(&[(16, 16, &fav16), (32, 32, &fav32), (48, 48, &fav48)])?;
    Ok(vec![
        ("favicon.ico", "ico", 48, 48, ico),
        ("favicon-16x16.png", "png", 16, 16, fav16),
        ("favicon-32x32.png", "png", 32, 32, fav32),
        ("apple-touch-icon.png", "png", 180, 180, apple),
        ("icon-192.png", "png", 192, 192, icon_192),
        ("icon-512.png", "png", 512, 512, icon_512),
        ("icon-512-maskable.png", "png", 512, 512, maskable),
    ])
}

fn render_og_cards(
    source: &SourceImage,
    source_label: &str,
    bg_rgb: [u8; 3],
) -> Result<(Vec<u8>, Vec<u8>), ImgkitError> {
    let og_img = render_contained(source, source_label, 1200, 630, 0.18, bg_rgb)?;
    let (png_res, webp_res) = rayon::join(
        || encode_png_oxipng(&og_img, 1, true),
        || encode_image(&og_img, OutputFormat::Webp, 80),
    );
    Ok((png_res?, webp_res?))
}

fn render_contained(
    source: &SourceImage,
    source_label: &str,
    canvas_w: u32,
    canvas_h: u32,
    padding: f64,
    bg_rgb: [u8; 3],
) -> Result<PixelBuffer, ImgkitError> {
    let rgb = match source {
        SourceImage::Vector(tree) => {
            let (inner_w, inner_h) = inner_box(canvas_w, canvas_h, padding)?;
            let raster = rasterize_tree_to_fit(tree, inner_w, inner_h, source_label)?;
            contain_on_canvas(
                &PixelBuffer::Rgba(raster),
                canvas_w,
                canvas_h,
                padding,
                bg_rgb,
            )?
        }
        SourceImage::Raster(master) => {
            contain_on_canvas(master, canvas_w, canvas_h, padding, bg_rgb)?
        }
    };
    Ok(PixelBuffer::Rgb(rgb))
}

fn write_kit_asset(
    out_dir: &Path,
    file_name: &str,
    format: &str,
    dims: Option<(u32, u32)>,
    bytes: &[u8],
    assets: &mut Vec<KitAsset>,
) -> Result<(), ImgkitError> {
    write_safe_output(out_dir, Path::new(file_name), bytes)?;
    assets.push(KitAsset {
        file: file_name.to_owned(),
        format: format.to_owned(),
        width: dims.map(|(w, _)| w),
        height: dims.map(|(_, h)| h),
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    });
    Ok(())
}

/// Parse `#RGB` or `#RRGGBB` into normalized `#rrggbb` and `[r, g, b]`.
pub fn parse_hex_color(input: &str, field: &str) -> Result<(String, [u8; 3]), ImgkitError> {
    let trimmed = input.trim();
    let hex = trimmed
        .strip_prefix('#')
        .ok_or_else(|| bad_hex(field, trimmed))?;

    if !hex.is_ascii() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad_hex(field, trimmed));
    }

    let parse = |s: &str| u8::from_str_radix(s, 16).map_err(|_| bad_hex(field, trimmed));
    let (r, g, b) = match hex.len() {
        3 => (
            parse(&hex[0..1])? * 17,
            parse(&hex[1..2])? * 17,
            parse(&hex[2..3])? * 17,
        ),
        6 => (parse(&hex[0..2])?, parse(&hex[2..4])?, parse(&hex[4..6])?),
        _ => return Err(bad_hex(field, trimmed)),
    };
    Ok((format!("#{r:02x}{g:02x}{b:02x}"), [r, g, b]))
}

fn bad_hex(field: &str, raw: &str) -> ImgkitError {
    ImgkitError::InvalidOption {
        name: field.to_owned(),
        reason: format!("invalid hex color `{raw}` (expected `#RGB` or `#RRGGBB`)"),
    }
}

fn normalize_prefix(raw: &str) -> Result<String, ImgkitError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("/".to_owned());
    }
    if trimmed.contains("..")
        || trimmed.contains(['\\', '"', '\'', '<', '>'])
        || trimmed.chars().any(char::is_control)
    {
        return Err(ImgkitError::InvalidOption {
            name: "prefix".to_owned(),
            reason: format!("unsafe URL prefix `{trimmed}`"),
        });
    }
    Ok(if trimmed.ends_with('/') {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/")
    })
}

fn render_head_html(name: &str, theme_color: &str, prefix: &str) -> String {
    format!(
        concat!(
            "<link rel=\"icon\" href=\"{p}favicon.ico\" sizes=\"48x48\">\n",
            "<link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"{p}favicon-32x32.png\">\n",
            "<link rel=\"icon\" type=\"image/png\" sizes=\"16x16\" href=\"{p}favicon-16x16.png\">\n",
            "<link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"{p}apple-touch-icon.png\">\n",
            "<link rel=\"manifest\" href=\"{p}site.webmanifest\">\n",
            "<meta name=\"theme-color\" content=\"{t}\">\n",
            "<meta property=\"og:site_name\" content=\"{n}\">\n",
            "<meta property=\"og:image\" content=\"{p}og-image.png\">\n",
            "<meta property=\"og:image:width\" content=\"1200\">\n",
            "<meta property=\"og:image:height\" content=\"630\">\n",
            "<meta name=\"twitter:card\" content=\"summary_large_image\">\n",
            "<meta name=\"twitter:image\" content=\"{p}og-image.png\">\n",
        ),
        p = escape_html_attr(prefix),
        t = escape_html_attr(theme_color),
        n = escape_html_attr(name),
    )
}
