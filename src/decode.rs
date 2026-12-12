use std::io::Cursor;
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use serde::{Deserialize, Serialize};

use crate::error::ImgkitError;
use crate::io::{MAX_INPUT_BYTES, read_file_bounded};
use crate::resize::fit_dimensions;

/// Maximum single dimension (width or height) allowed during decode or rasterization.
pub const MAX_DECODE_DIMENSION: u32 = 16_384;

/// Maximum total pixel count (`width * height`) allowed during decode or rasterization.
pub const MAX_DECODE_PIXELS: u64 = 64_000_000;

/// Decoded raster pixels kept in their native 3-channel RGB or 4-channel RGBA layout.
#[derive(Debug, Clone)]
pub enum PixelBuffer {
    Rgb(RgbImage),
    Rgba(RgbaImage),
}

impl PixelBuffer {
    pub fn width(&self) -> u32 {
        match self {
            Self::Rgb(img) => img.width(),
            Self::Rgba(img) => img.width(),
        }
    }

    pub fn height(&self) -> u32 {
        match self {
            Self::Rgb(img) => img.height(),
            Self::Rgba(img) => img.height(),
        }
    }

    pub fn has_alpha(&self) -> bool {
        matches!(self, Self::Rgba(_))
    }
}

impl From<RgbImage> for PixelBuffer {
    fn from(img: RgbImage) -> Self {
        Self::Rgb(img)
    }
}

impl From<RgbaImage> for PixelBuffer {
    fn from(img: RgbaImage) -> Self {
        Self::Rgba(img)
    }
}

/// Metadata returned by `imgkit info` and library inspection helpers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub path: Option<String>,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub aspect_ratio: f64,
    pub has_alpha: bool,
    pub bytes: u64,
}

/// Decoded image together with its detected format name and byte size.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub format: String,
    pub bytes: u64,
    pub image: PixelBuffer,
}

/// Unified source for asset kit generation: either a raster buffer or a parsed SVG tree.
pub(crate) enum SourceImage {
    Raster(PixelBuffer),
    Vector(Box<usvg::Tree>),
}

/// Check width and height against `MAX_DECODE_DIMENSION` and `MAX_DECODE_PIXELS`.
pub(crate) fn validate_dimensions(width: u32, height: u32) -> Result<(), ImgkitError> {
    if width == 0 || height == 0 {
        return Err(decode_err("<memory>", "image has zero width or height"));
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width > MAX_DECODE_DIMENSION || height > MAX_DECODE_DIMENSION || pixels > MAX_DECODE_PIXELS {
        return Err(ImgkitError::DimensionsTooLarge {
            width,
            height,
            max_dim: MAX_DECODE_DIMENSION,
            max_pixels: MAX_DECODE_PIXELS,
        });
    }
    Ok(())
}

/// Inspect an image file on disk and return header metadata without decoding raster pixels.
pub fn inspect_path(path: &Path) -> Result<ImageInfo, ImgkitError> {
    let bytes = read_file_bounded(path, MAX_INPUT_BYTES)?;
    inspect_bytes(&bytes, Some(&path.display().to_string()))
}

/// Inspect image bytes in memory and return header metadata without decoding raster pixels.
pub fn inspect_bytes(bytes: &[u8], label: Option<&str>) -> Result<ImageInfo, ImgkitError> {
    let path_label = label.unwrap_or("<memory>");
    let (format, width, height, has_alpha) = if looks_like_svg(bytes, label) {
        let tree = parse_svg(bytes, path_label)?;
        let (w, h) = svg_dimensions(&tree)?;
        validate_dimensions(w, h)?;
        ("svg", w, h, true)
    } else {
        let (fmt, decoder) = open_raster_decoder(bytes, path_label)?;
        let (w, h) = decoder.dimensions();
        validate_dimensions(w, h)?;
        (format_name(fmt), w, h, decoder.color_type().has_alpha())
    };

    Ok(ImageInfo {
        path: label.map(ToOwned::to_owned),
        format: format.to_owned(),
        width,
        height,
        aspect_ratio: ((f64::from(width) / f64::from(height)) * 10_000.0).round() / 10_000.0,
        has_alpha,
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    })
}

/// Decode an image file on disk (rasterizing SVG if needed).
pub fn decode_path(path: &Path) -> Result<DecodedImage, ImgkitError> {
    let bytes = read_file_bounded(path, MAX_INPUT_BYTES)?;
    decode_bytes(&bytes, Some(&path.display().to_string()))
}

/// Decode image bytes in memory (rasterizing SVG if needed).
pub fn decode_bytes(bytes: &[u8], label: Option<&str>) -> Result<DecodedImage, ImgkitError> {
    let path_label = label.unwrap_or("<memory>");
    if looks_like_svg(bytes, label) {
        let tree = parse_svg(bytes, path_label)?;
        let (natural_w, natural_h) = svg_dimensions(&tree)?;
        validate_dimensions(natural_w, natural_h)?;
        let (target_w, target_h) = compute_svg_raster_size(natural_w, natural_h);
        let image = rasterize_svg_tree(&tree, target_w, target_h, path_label)?;
        return Ok(DecodedImage {
            format: "svg".to_owned(),
            bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            image: PixelBuffer::Rgba(image),
        });
    }
    decode_raster_bytes(bytes, path_label)
}

/// Load a source file once for kit generation (parses SVG tree once without pre-rasterizing).
pub(crate) fn load_source(path: &Path) -> Result<SourceImage, ImgkitError> {
    let bytes = read_file_bounded(path, MAX_INPUT_BYTES)?;
    let path_label = path.display().to_string();
    if looks_like_svg(&bytes, Some(&path_label)) {
        let tree = parse_svg(&bytes, &path_label)?;
        let (natural_w, natural_h) = svg_dimensions(&tree)?;
        validate_dimensions(natural_w, natural_h)?;
        return Ok(SourceImage::Vector(Box::new(tree)));
    }
    Ok(SourceImage::Raster(
        decode_raster_bytes(&bytes, &path_label)?.image,
    ))
}

/// Rasterize a parsed SVG tree to fit within `max_width x max_height` preserving aspect ratio.
pub(crate) fn rasterize_tree_to_fit(
    tree: &usvg::Tree,
    max_width: u32,
    max_height: u32,
    label: &str,
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(max_width, max_height)?;
    let size = tree.size();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (out_w, out_h) = fit_dimensions(
        size.width().round().max(1.0) as u32,
        size.height().round().max(1.0) as u32,
        max_width,
        max_height,
    );
    rasterize_svg_tree(tree, out_w, out_h, label)
}

fn open_raster_decoder<'a>(
    bytes: &'a [u8],
    path_label: &str,
) -> Result<(ImageFormat, impl ImageDecoder + 'a), ImgkitError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| decode_err(path_label, err.to_string()))?;
    let format = reader
        .format()
        .ok_or_else(|| ImgkitError::UnsupportedFormat {
            path: path_label.to_owned(),
        })?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|err| decode_err(path_label, err.to_string()))?;
    Ok((format, decoder))
}

fn decode_raster_bytes(bytes: &[u8], path_label: &str) -> Result<DecodedImage, ImgkitError> {
    let (format, decoder) = open_raster_decoder(bytes, path_label)?;
    let (width, height) = decoder.dimensions();
    validate_dimensions(width, height)?;

    let dyn_img = DynamicImage::from_decoder(decoder)
        .map_err(|err| decode_err(path_label, err.to_string()))?;
    let image = if dyn_img.color().has_alpha() {
        PixelBuffer::Rgba(dyn_img.into_rgba8())
    } else {
        PixelBuffer::Rgb(dyn_img.into_rgb8())
    };
    Ok(DecodedImage {
        format: format_name(format).to_owned(),
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        image,
    })
}

fn parse_svg(bytes: &[u8], path_label: &str) -> Result<usvg::Tree, ImgkitError> {
    let mut opts = usvg::Options::default();
    // Block external local-file/URI resolution (LFI) and unvalidated embedded data-URI rasters.
    opts.image_href_resolver.resolve_string = Box::new(|_, _| None);
    opts.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
    usvg::Tree::from_data(bytes, &opts)
        .map_err(|err| decode_err(path_label, format!("invalid SVG: {err}")))
}

fn compute_svg_raster_size(natural_w: u32, natural_h: u32) -> (u32, u32) {
    let (w, h) = (f64::from(natural_w), f64::from(natural_h));
    let desired = (1024.0 / w.max(h)).max(1.0);
    let max_edge = (f64::from(MAX_DECODE_DIMENSION) / w).min(f64::from(MAX_DECODE_DIMENSION) / h);
    #[allow(clippy::cast_precision_loss)]
    let scale = desired
        .min(max_edge)
        .min((MAX_DECODE_PIXELS as f64 / (w * h)).sqrt());

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let clamp_dim = |v: f64| v.clamp(1.0, f64::from(MAX_DECODE_DIMENSION)) as u32;
    let (mut tw, mut th) = (
        clamp_dim((w * scale).round()),
        clamp_dim((h * scale).round()),
    );
    if u64::from(tw).saturating_mul(u64::from(th)) > MAX_DECODE_PIXELS {
        tw = clamp_dim((w * scale).floor());
        th = clamp_dim((h * scale).floor());
    }
    (tw, th)
}

fn svg_dimensions(tree: &usvg::Tree) -> Result<(u32, u32), ImgkitError> {
    let (w, h) = (tree.size().width(), tree.size().height());
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(decode_err("<svg>", "SVG has non-positive dimensions"));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok((
        w.ceil().min(f32::from(u16::MAX)) as u32,
        h.ceil().min(f32::from(u16::MAX)) as u32,
    ))
}

fn rasterize_svg_tree(
    tree: &usvg::Tree,
    width: u32,
    height: u32,
    path_label: &str,
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(width, height)?;
    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
        decode_err(
            path_label,
            format!("failed to allocate {width}x{height} pixmap"),
        )
    })?;
    let size = tree.size();
    #[allow(clippy::cast_precision_loss)]
    let transform = Transform::from_scale(
        width as f32 / size.width().max(1.0),
        height as f32 / size.height().max(1.0),
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());

    // Convert premultiplied RGBA from tiny-skia back to straight RGBA for downstream codecs.
    let mut straight = pixmap.take();
    for px in straight.as_chunks_mut::<4>().0 {
        let alpha = px[3];
        if alpha > 0 && alpha < 255 {
            let a = u16::from(alpha);
            #[allow(clippy::cast_possible_truncation)]
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(width, height, straight).ok_or_else(|| {
        decode_err(
            path_label,
            "failed to construct RGBA buffer from SVG pixmap",
        )
    })
}

fn looks_like_svg(bytes: &[u8], label: Option<&str>) -> bool {
    if label.is_some_and(|p| {
        Path::new(p)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    }) {
        return true;
    }
    let head = bytes.get(..bytes.len().min(512)).unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    let trimmed = text.trim_start();
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && text.contains("<svg"))
}

fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::WebP => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Avif => "avif",
        _ => "other",
    }
}

fn decode_err(path: &str, message: impl Into<String>) -> ImgkitError {
    ImgkitError::Decode {
        path: path.to_owned(),
        message: message.into(),
    }
}
