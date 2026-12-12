use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::decode::{PixelBuffer, decode_path};
use crate::encode::{OutputFormat, encode_image_with_options};
use crate::error::ImgkitError;
use crate::io::{
    collect_supported_images, escape_html_attr, validate_output_dir, write_safe_output,
};
use crate::resize::downscale_to_width;

/// Options controlling `optimize_target`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizeOptions {
    /// Maximum width in pixels (preserving aspect ratio; never upscales).
    pub max_width: Option<u32>,
    /// Encoder quality (`1..=100`).
    pub quality: u8,
    /// Explicit output formats. Defaults to `[OutputFormat::Webp]` when empty.
    pub formats: Vec<OutputFormat>,
    /// Optional responsive width breakpoints (e.g. `[480, 960, 1440]`).
    pub responsive: Vec<u32>,
    /// Favor smaller files over encoding speed (oxipng preset 2 for PNG, slower AVIF effort).
    #[serde(default)]
    pub best: bool,
}

impl Default for OptimizeOptions {
    fn default() -> Self {
        Self {
            max_width: Some(1440),
            quality: 80,
            formats: Vec::new(),
            responsive: Vec::new(),
            best: false,
        }
    }
}

/// One generated file variant for a source image.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariantOutput {
    pub path: String,
    pub format: OutputFormat,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// Optimization summary for a single source image.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizedFile {
    pub source: String,
    pub source_format: String,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub saved_bytes: i64,
    pub saved_percent: f64,
    pub variants: Vec<VariantOutput>,
    pub srcset: BTreeMap<String, String>,
    pub picture_html: String,
}

/// Aggregate optimization report across one or more images.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizeReport {
    pub out_dir: String,
    pub files_processed: usize,
    pub total_input_bytes: u64,
    pub total_output_bytes: u64,
    pub total_saved_bytes: i64,
    pub total_saved_percent: f64,
    pub files: Vec<OptimizedFile>,
}

/// Optimize a single image or a directory of images recursively in parallel.
pub fn optimize_target(
    target: &Path,
    out_dir: &Path,
    options: &OptimizeOptions,
) -> Result<OptimizeReport, ImgkitError> {
    validate_options(options)?;
    validate_output_dir(out_dir)?;

    let entries = collect_supported_images(target)?;
    let multi_file = entries.len() > 1;
    let files: Vec<OptimizedFile> = entries
        .par_iter()
        .map(|(src_path, rel_path)| process_one(src_path, rel_path, out_dir, options, multi_file))
        .collect::<Result<Vec<_>, _>>()?;

    let total_input_bytes: u64 = files.iter().map(|f| f.input_bytes).sum();
    let total_output_bytes: u64 = files.iter().map(|f| f.output_bytes).sum();

    Ok(OptimizeReport {
        out_dir: out_dir.display().to_string(),
        files_processed: files.len(),
        total_input_bytes,
        total_output_bytes,
        total_saved_bytes: signed_diff(total_input_bytes, total_output_bytes),
        total_saved_percent: saved_percent(total_input_bytes, total_output_bytes),
        files,
    })
}

fn validate_options(options: &OptimizeOptions) -> Result<(), ImgkitError> {
    if options.quality == 0 || options.quality > 100 {
        return Err(ImgkitError::InvalidOption {
            name: "quality".to_owned(),
            reason: format!("quality must be between 1 and 100, got {}", options.quality),
        });
    }
    if options.max_width == Some(0) {
        return Err(ImgkitError::InvalidOption {
            name: "max_width".to_owned(),
            reason: "max_width must be at least 1".to_owned(),
        });
    }
    if options.responsive.contains(&0) {
        return Err(ImgkitError::InvalidOption {
            name: "responsive".to_owned(),
            reason: "responsive widths must be at least 1".to_owned(),
        });
    }
    Ok(())
}

fn process_one(
    src_path: &Path,
    rel_path: &Path,
    out_dir: &Path,
    options: &OptimizeOptions,
    multi_file: bool,
) -> Result<OptimizedFile, ImgkitError> {
    let decoded = decode_path(src_path)?;
    let base_img = match options.max_width {
        Some(max_w) if decoded.image.width() > max_w => downscale_to_width(&decoded.image, max_w)?,
        _ => decoded.image,
    };

    let widths = resolve_widths(base_img.width(), &options.responsive);
    let formats = resolve_formats(&options.formats);
    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| ImgkitError::InvalidPath {
            path: rel_path.display().to_string(),
            reason: "image has invalid UTF-8 stem".to_owned(),
        })?;
    let rel_parent = rel_path.parent().unwrap_or_else(|| Path::new(""));
    let responsive_mode = !options.responsive.is_empty();

    let resized_images: Vec<Option<PixelBuffer>> = widths
        .par_iter()
        .map(|&width| {
            if width < base_img.width() {
                downscale_to_width(&base_img, width).map(Some)
            } else {
                Ok(None)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;

    let jobs: Vec<(usize, OutputFormat)> = (0..widths.len())
        .flat_map(|idx| formats.iter().copied().map(move |fmt| (idx, fmt)))
        .collect();
    let single_thread = multi_file || jobs.len() > 1;

    let variants: Vec<VariantOutput> = jobs
        .par_iter()
        .map(|&(idx, fmt)| {
            let target_img = resized_images[idx].as_ref().unwrap_or(&base_img);
            let bytes = encode_image_with_options(
                target_img,
                fmt,
                options.quality,
                options.best,
                single_thread,
            )?;
            let file_name = if responsive_mode {
                format!("{stem}-{}w.{}", target_img.width(), fmt.extension())
            } else {
                format!("{stem}.{}", fmt.extension())
            };
            let rel_out = if rel_parent.as_os_str().is_empty() {
                PathBuf::from(&file_name)
            } else {
                rel_parent.join(&file_name)
            };
            write_safe_output(out_dir, &rel_out, &bytes)?;

            Ok(VariantOutput {
                path: rel_out.to_string_lossy().replace('\\', "/"),
                format: fmt,
                width: target_img.width(),
                height: target_img.height(),
                bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            })
        })
        .collect::<Result<Vec<_>, ImgkitError>>()?;

    let primary_output_bytes = smallest_largest_variant_bytes(&variants);
    let srcset = build_srcset(&variants);
    let picture_html = build_picture_html(&variants, &srcset);

    Ok(OptimizedFile {
        source: rel_path.to_string_lossy().replace('\\', "/"),
        source_format: decoded.format,
        input_bytes: decoded.bytes,
        output_bytes: primary_output_bytes,
        saved_bytes: signed_diff(decoded.bytes, primary_output_bytes),
        saved_percent: saved_percent(decoded.bytes, primary_output_bytes),
        variants,
        srcset,
        picture_html,
    })
}

fn resolve_formats(requested: &[OutputFormat]) -> Vec<OutputFormat> {
    if requested.is_empty() {
        return vec![OutputFormat::Webp];
    }
    let mut unique = Vec::with_capacity(requested.len());
    for &fmt in requested {
        if !unique.contains(&fmt) {
            unique.push(fmt);
        }
    }
    unique
}

fn resolve_widths(natural_width: u32, responsive: &[u32]) -> Vec<u32> {
    if responsive.is_empty() {
        return vec![natural_width];
    }
    let mut widths: Vec<u32> = responsive
        .iter()
        .copied()
        .map(|w| w.min(natural_width))
        .collect();
    widths.sort_unstable();
    widths.dedup();
    widths
}

fn smallest_largest_variant_bytes(variants: &[VariantOutput]) -> u64 {
    let max_width = variants.iter().map(|v| v.width).max().unwrap_or(0);
    variants
        .iter()
        .filter(|v| v.width == max_width)
        .map(|v| v.bytes)
        .min()
        .unwrap_or(0)
}

pub(crate) fn build_srcset(variants: &[VariantOutput]) -> BTreeMap<String, String> {
    let mut grouped: BTreeMap<OutputFormat, Vec<&VariantOutput>> = BTreeMap::new();
    for v in variants {
        grouped.entry(v.format).or_default().push(v);
    }

    let mut map = BTreeMap::new();
    for (fmt, mut list) in grouped {
        list.sort_by_key(|v| v.width);
        let value = list
            .iter()
            .map(|v| format!("{} {}w", encode_srcset_url(&v.path), v.width))
            .collect::<Vec<_>>()
            .join(", ");
        map.insert(fmt.to_string(), value);
    }
    map
}

fn encode_srcset_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            ',' => out.push_str("%2C"),
            '"' => out.push_str("%22"),
            '\'' => out.push_str("%27"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn build_picture_html(
    variants: &[VariantOutput],
    srcset: &BTreeMap<String, String>,
) -> String {
    let preferred_order = [
        OutputFormat::Avif,
        OutputFormat::Webp,
        OutputFormat::Jpeg,
        OutputFormat::Png,
    ];

    let fallback = preferred_order
        .iter()
        .rev()
        .find_map(|fmt| {
            variants
                .iter()
                .filter(|v| v.format == *fmt)
                .max_by_key(|v| v.width)
        })
        .or_else(|| variants.last());

    let Some(fb) = fallback else {
        return String::new();
    };

    let fb_path = escape_html_attr(&fb.path);
    let mut lines = vec!["<picture>".to_owned()];
    for fmt in preferred_order {
        if fmt == fb.format {
            continue;
        }
        if let Some(src) = srcset.get(&fmt.to_string()) {
            lines.push(format!(
                "  <source type=\"{}\" srcset=\"{}\">",
                fmt.mime_type(),
                escape_html_attr(src)
            ));
        }
    }
    if let Some(fb_srcset) = srcset.get(&fb.format.to_string())
        && variants.iter().filter(|v| v.format == fb.format).count() > 1
    {
        lines.push(format!(
            "  <img src=\"{}\" srcset=\"{}\" width=\"{}\" height=\"{}\" alt=\"\" loading=\"lazy\" decoding=\"async\">",
            fb_path,
            escape_html_attr(fb_srcset),
            fb.width,
            fb.height
        ));
    } else {
        lines.push(format!(
            "  <img src=\"{}\" width=\"{}\" height=\"{}\" alt=\"\" loading=\"lazy\" decoding=\"async\">",
            fb_path, fb.width, fb.height
        ));
    }
    lines.push("</picture>".to_owned());
    lines.join("\n")
}

fn signed_diff(input: u64, output: u64) -> i64 {
    let i = i64::try_from(input).unwrap_or(i64::MAX);
    let o = i64::try_from(output).unwrap_or(i64::MAX);
    i.saturating_sub(o)
}

fn saved_percent(input: u64, output: u64) -> f64 {
    if input == 0 {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let diff = (input as f64) - (output as f64);
    #[allow(clippy::cast_precision_loss)]
    let pct = (diff / (input as f64)) * 100.0;
    (pct * 100.0).round() / 100.0
}
