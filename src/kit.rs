use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::decode::{KitSource, load_kit_source, rasterize_tree_to_fit};
use crate::encode::{OutputFormat, encode_image, encode_multi_ico_from_pngs, encode_png_kit};
use crate::error::ImgkitError;
use crate::io::{resolve_safe_output_path, validate_output_dir, write_file_creating_parents};
use crate::resize::{contain_on_canvas, contain_transparent};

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

    let (theme_hex, _theme_rgb) = parse_hex_color(&options.theme_color, "theme_color")?;
    let (bg_hex, bg_rgb) = parse_hex_color(&options.bg_color, "bg_color")?;
    let prefix = normalize_prefix(&options.prefix)?;

    let kit_source = load_kit_source(source)?;
    let source_label = source.display().to_string();

    let (rendered_icons, rendered_og) = rayon::join(
        || render_all_icons(&kit_source, &source_label, bg_rgb),
        || render_og_cards(&kit_source, &source_label, bg_rgb),
    );
    let icon_outputs = rendered_icons?;
    let (og_png, og_webp) = rendered_og?;

    let mut assets = Vec::with_capacity(11);
    for (file_name, format, width, height, bytes) in icon_outputs {
        write_kit_asset(
            out_dir,
            file_name,
            format,
            Some(width),
            Some(height),
            &bytes,
            &mut assets,
        )?;
    }
    write_kit_asset(
        out_dir,
        "og-image.png",
        "png",
        Some(1200),
        Some(630),
        &og_png,
        &mut assets,
    )?;
    write_kit_asset(
        out_dir,
        "og-image.webp",
        "webp",
        Some(1200),
        Some(630),
        &og_webp,
        &mut assets,
    )?;

    let head_html = write_manifest_and_head(
        name,
        &short_name,
        &theme_hex,
        &bg_hex,
        &prefix,
        out_dir,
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

type RenderedAsset = (&'static str, &'static str, u32, u32, Vec<u8>);

enum IconSpec {
    SquareTransparent(u32),
    ContainedOpaque { size: u32, padding: f64 },
}

fn render_all_icons(
    source: &KitSource,
    source_label: &str,
    bg_rgb: [u8; 3],
) -> Result<Vec<RenderedAsset>, ImgkitError> {
    let specs = [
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

    let encoded: Result<Vec<Vec<u8>>, ImgkitError> = specs
        .par_iter()
        .map(|spec| match *spec {
            IconSpec::SquareTransparent(size) => {
                let img = match source {
                    KitSource::Svg(tree) => {
                        let raster = rasterize_tree_to_fit(tree, size, size, source_label)?;
                        contain_transparent(&raster, size)?
                    }
                    KitSource::Raster(master) => contain_transparent(master, size)?,
                };
                encode_png_kit(&img, false)
            }
            IconSpec::ContainedOpaque { size, padding } => {
                let img = match source {
                    KitSource::Svg(tree) => {
                        let usable = 1.0 - (2.0 * padding.clamp(0.0, 0.45));
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let inner = (f64::from(size) * usable).round().max(1.0) as u32;
                        let raster = rasterize_tree_to_fit(tree, inner, inner, source_label)?;
                        contain_on_canvas(&raster, size, size, padding, bg_rgb)?
                    }
                    KitSource::Raster(master) => {
                        contain_on_canvas(master, size, size, padding, bg_rgb)?
                    }
                };
                encode_png_kit(&img, true)
            }
        })
        .collect();

    let mut pngs = encoded?;
    let mask_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing maskable icon payload".to_owned(),
    })?;
    let icon_512_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing 512 icon payload".to_owned(),
    })?;
    let icon_192_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing 192 icon payload".to_owned(),
    })?;
    let apple_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing apple touch icon payload".to_owned(),
    })?;
    let fav48_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing 48 favicon payload".to_owned(),
    })?;
    let fav32_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing 32 favicon payload".to_owned(),
    })?;
    let fav16_png = pngs.pop().ok_or_else(|| ImgkitError::Encode {
        format: "png".to_owned(),
        message: "missing 16 favicon payload".to_owned(),
    })?;

    let ico_bytes = encode_multi_ico_from_pngs(&[
        (16, 16, &fav16_png),
        (32, 32, &fav32_png),
        (48, 48, &fav48_png),
    ])?;

    Ok(vec![
        ("favicon.ico", "ico", 48, 48, ico_bytes),
        ("favicon-16x16.png", "png", 16, 16, fav16_png),
        ("favicon-32x32.png", "png", 32, 32, fav32_png),
        ("apple-touch-icon.png", "png", 180, 180, apple_png),
        ("icon-192.png", "png", 192, 192, icon_192_png),
        ("icon-512.png", "png", 512, 512, icon_512_png),
        ("icon-512-maskable.png", "png", 512, 512, mask_png),
    ])
}

fn render_og_cards(
    source: &KitSource,
    source_label: &str,
    bg_rgb: [u8; 3],
) -> Result<(Vec<u8>, Vec<u8>), ImgkitError> {
    let og_img = match source {
        KitSource::Svg(tree) => {
            let usable = 1.0 - (2.0 * 0.18_f64);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let inner_w = (1200.0 * usable).round().max(1.0) as u32;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let inner_h = (630.0 * usable).round().max(1.0) as u32;
            let raster = rasterize_tree_to_fit(tree, inner_w, inner_h, source_label)?;
            contain_on_canvas(&raster, 1200, 630, 0.18, bg_rgb)?
        }
        KitSource::Raster(master) => contain_on_canvas(master, 1200, 630, 0.18, bg_rgb)?,
    };
    let (png_res, webp_res) = rayon::join(
        || encode_png_kit(&og_img, true),
        || encode_image(&og_img, OutputFormat::Webp, 80),
    );
    Ok((png_res?, webp_res?))
}

fn write_manifest_and_head(
    name: &str,
    short_name: &str,
    theme_hex: &str,
    bg_hex: &str,
    prefix: &str,
    out_dir: &Path,
    assets: &mut Vec<KitAsset>,
) -> Result<String, ImgkitError> {
    let manifest_value = json!({
        "name": name,
        "short_name": short_name,
        "theme_color": theme_hex,
        "background_color": bg_hex,
        "display": "standalone",
        "icons": [
            {
                "src": format!("{prefix}icon-192.png"),
                "sizes": "192x192",
                "type": "image/png"
            },
            {
                "src": format!("{prefix}icon-512.png"),
                "sizes": "512x512",
                "type": "image/png"
            },
            {
                "src": format!("{prefix}icon-512-maskable.png"),
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "maskable"
            }
        ]
    });
    let mut manifest_bytes =
        serde_json::to_vec_pretty(&manifest_value).map_err(|err| ImgkitError::Encode {
            format: "webmanifest".to_owned(),
            message: err.to_string(),
        })?;
    manifest_bytes.push(b'\n');
    write_kit_asset(
        out_dir,
        "site.webmanifest",
        "json",
        None,
        None,
        &manifest_bytes,
        assets,
    )?;

    let head_html = render_head_html(name, theme_hex, prefix);
    write_kit_asset(
        out_dir,
        "head.html",
        "html",
        None,
        None,
        head_html.as_bytes(),
        assets,
    )?;
    Ok(head_html)
}

fn write_kit_asset(
    out_dir: &Path,
    file_name: &str,
    format: &str,
    width: Option<u32>,
    height: Option<u32>,
    bytes: &[u8],
    assets: &mut Vec<KitAsset>,
) -> Result<(), ImgkitError> {
    let dest = resolve_safe_output_path(out_dir, Path::new(file_name))?;
    write_file_creating_parents(out_dir, &dest, bytes)?;
    assets.push(KitAsset {
        file: file_name.to_owned(),
        format: format.to_owned(),
        width,
        height,
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    });
    Ok(())
}

/// Parse `#RGB` or `#RRGGBB` into normalized `#rrggbb` and `[r, g, b]`.
pub fn parse_hex_color(input: &str, field: &str) -> Result<(String, [u8; 3]), ImgkitError> {
    let trimmed = input.trim();
    let hex = trimmed
        .strip_prefix('#')
        .ok_or_else(|| ImgkitError::InvalidOption {
            name: field.to_owned(),
            reason: format!("expected hex color like `#111111`, got `{trimmed}`"),
        })?;

    if !hex.is_ascii() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad_hex(field, trimmed));
    }

    let (r, g, b) = match hex.len() {
        3 => {
            let mut chars = hex.chars();
            let r_ch = chars.next().ok_or_else(|| bad_hex(field, trimmed))?;
            let g_ch = chars.next().ok_or_else(|| bad_hex(field, trimmed))?;
            let b_ch = chars.next().ok_or_else(|| bad_hex(field, trimmed))?;
            let expand = |ch: char| -> Result<u8, ImgkitError> {
                let digit = ch.to_digit(16).ok_or_else(|| bad_hex(field, trimmed))?;
                u8::try_from(digit * 17).map_err(|_| bad_hex(field, trimmed))
            };
            (expand(r_ch)?, expand(g_ch)?, expand(b_ch)?)
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| bad_hex(field, trimmed))?;
            let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| bad_hex(field, trimmed))?;
            let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| bad_hex(field, trimmed))?;
            (r, g, b)
        }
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
        || trimmed.contains('\\')
        || trimmed.contains('"')
        || trimmed.contains('\'')
        || trimmed.contains('<')
        || trimmed.contains('>')
        || trimmed.chars().any(char::is_control)
    {
        return Err(ImgkitError::InvalidOption {
            name: "prefix".to_owned(),
            reason: format!("unsafe URL prefix `{trimmed}`"),
        });
    }
    if trimmed.ends_with('/') {
        Ok(trimmed.to_owned())
    } else {
        Ok(format!("{trimmed}/"))
    }
}

fn render_head_html(name: &str, theme_color: &str, prefix: &str) -> String {
    let esc_name = escape_html_attr(name);
    let esc_theme = escape_html_attr(theme_color);
    let esc_prefix = escape_html_attr(prefix);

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
        p = esc_prefix,
        t = esc_theme,
        n = esc_name,
    )
}

pub(crate) fn escape_html_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}
