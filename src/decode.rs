use std::io::Cursor;
use std::path::Path;

use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use serde::{Deserialize, Serialize};

use crate::error::ImgkitError;
use crate::io::{MAX_INPUT_BYTES, read_file_bounded};

/// Maximum single dimension (width or height) allowed during decode or rasterization.
pub const MAX_DECODE_DIMENSION: u32 = 16_384;

/// Maximum total pixel count (`width * height`) allowed during decode or rasterization.
pub const MAX_DECODE_PIXELS: u64 = 64_000_000;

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
    pub image: RgbaImage,
    pub is_svg: bool,
    pub raw_svg: Option<Vec<u8>>,
}

/// Check width and height against `MAX_DECODE_DIMENSION` and `MAX_DECODE_PIXELS`.
pub fn validate_dimensions(width: u32, height: u32) -> Result<(), ImgkitError> {
    if width == 0 || height == 0 {
        return Err(ImgkitError::Decode {
            path: "<memory>".to_owned(),
            message: "image has zero width or height".to_owned(),
        });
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

/// Inspect an image file on disk and return metadata.
pub fn inspect_path(path: &Path) -> Result<ImageInfo, ImgkitError> {
    let bytes = read_file_bounded(path, MAX_INPUT_BYTES)?;
    let mut info = inspect_bytes(&bytes, Some(&path.display().to_string()))?;
    info.path = Some(path.display().to_string());
    Ok(info)
}

/// Inspect image bytes in memory and return metadata.
pub fn inspect_bytes(bytes: &[u8], label: Option<&str>) -> Result<ImageInfo, ImgkitError> {
    let path_label = label.unwrap_or("<memory>");
    let byte_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);

    if looks_like_svg(bytes, label) {
        let tree = parse_svg(bytes, path_label)?;
        let (width, height) = svg_dimensions(&tree)?;
        validate_dimensions(width, height)?;
        let aspect_ratio = round_aspect(width, height);
        return Ok(ImageInfo {
            path: label.map(ToOwned::to_owned),
            format: "svg".to_owned(),
            width,
            height,
            aspect_ratio,
            has_alpha: true,
            bytes: byte_len,
        });
    }

    let decoded = decode_raster_bytes(bytes, path_label)?;
    let width = decoded.image.width();
    let height = decoded.image.height();
    let has_alpha = image_has_transparency(&decoded.image);
    let aspect_ratio = round_aspect(width, height);

    Ok(ImageInfo {
        path: label.map(ToOwned::to_owned),
        format: decoded.format,
        width,
        height,
        aspect_ratio,
        has_alpha,
        bytes: byte_len,
    })
}

/// Decode an image file on disk into an RGBA image (rasterizing SVG if needed).
pub fn decode_path(path: &Path) -> Result<DecodedImage, ImgkitError> {
    let bytes = read_file_bounded(path, MAX_INPUT_BYTES)?;
    decode_bytes(&bytes, Some(&path.display().to_string()))
}

/// Decode image bytes in memory into an RGBA image (rasterizing SVG if needed).
pub fn decode_bytes(bytes: &[u8], label: Option<&str>) -> Result<DecodedImage, ImgkitError> {
    let path_label = label.unwrap_or("<memory>");
    if looks_like_svg(bytes, label) {
        let tree = parse_svg(bytes, path_label)?;
        let (natural_w, natural_h) = svg_dimensions(&tree)?;
        validate_dimensions(natural_w, natural_h)?;
        let (target_w, target_h) = compute_svg_raster_size(natural_w, natural_h);
        validate_dimensions(target_w, target_h)?;
        let image = rasterize_svg_tree(&tree, target_w, target_h, path_label)?;
        return Ok(DecodedImage {
            format: "svg".to_owned(),
            bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            image,
            is_svg: true,
            raw_svg: Some(bytes.to_vec()),
        });
    }

    decode_raster_bytes(bytes, path_label)
}

/// Decoded source for kit generation: either a parsed SVG tree or a raster RGBA image.
pub(crate) enum KitSource {
    Svg(Box<usvg::Tree>),
    Raster(RgbaImage),
}

/// Load a source file once for kit generation (parses SVG tree once without pre-rasterizing).
pub(crate) fn load_kit_source(path: &Path) -> Result<KitSource, ImgkitError> {
    let bytes = read_file_bounded(path, MAX_INPUT_BYTES)?;
    let path_label = path.display().to_string();
    if looks_like_svg(&bytes, Some(&path_label)) {
        let tree = parse_svg(&bytes, &path_label)?;
        let (natural_w, natural_h) = svg_dimensions(&tree)?;
        validate_dimensions(natural_w, natural_h)?;
        return Ok(KitSource::Svg(Box::new(tree)));
    }

    Ok(KitSource::Raster(
        decode_raster_bytes(&bytes, &path_label)?.image,
    ))
}

/// Rasterize an already-parsed SVG tree to fit within `max_width x max_height` preserving aspect ratio.
pub(crate) fn rasterize_tree_to_fit(
    tree: &usvg::Tree,
    max_width: u32,
    max_height: u32,
    label: &str,
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(max_width, max_height)?;
    let size = tree.size();
    let src_w = f64::from(size.width()).max(1.0);
    let src_h = f64::from(size.height()).max(1.0);
    let scale = (f64::from(max_width) / src_w).min(f64::from(max_height) / src_h);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_w = (src_w * scale).round().clamp(1.0, f64::from(max_width)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_h = (src_h * scale).round().clamp(1.0, f64::from(max_height)) as u32;
    rasterize_svg_tree(tree, out_w, out_h, label)
}

/// Rasterize raw SVG bytes directly to a specific target canvas preserving aspect ratio.
pub fn rasterize_svg_to_fit(
    svg_bytes: &[u8],
    max_width: u32,
    max_height: u32,
    label: &str,
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(max_width, max_height)?;
    let tree = parse_svg(svg_bytes, label)?;
    let size = tree.size();
    let src_w = f64::from(size.width()).max(1.0);
    let src_h = f64::from(size.height()).max(1.0);
    let scale = (f64::from(max_width) / src_w).min(f64::from(max_height) / src_h);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_w = (src_w * scale).round().clamp(1.0, f64::from(max_width)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_h = (src_h * scale).round().clamp(1.0, f64::from(max_height)) as u32;
    rasterize_svg_tree(&tree, out_w, out_h, label)
}

/// Return `true` if any pixel in `img` has alpha `< 255`.
pub fn image_has_transparency(img: &RgbaImage) -> bool {
    img.pixels().any(|p| p[3] < 255)
}

fn decode_raster_bytes(bytes: &[u8], path_label: &str) -> Result<DecodedImage, ImgkitError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| ImgkitError::Decode {
            path: path_label.to_owned(),
            message: err.to_string(),
        })?;

    let format = reader
        .format()
        .ok_or_else(|| ImgkitError::UnsupportedFormat {
            path: path_label.to_owned(),
        })?;

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    reader.limits(limits);

    let (width, height) = reader
        .into_dimensions()
        .map_err(|err| ImgkitError::Decode {
            path: path_label.to_owned(),
            message: err.to_string(),
        })?;
    validate_dimensions(width, height)?;

    let mut decode_reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| ImgkitError::Decode {
            path: path_label.to_owned(),
            message: err.to_string(),
        })?;
    let mut decode_limits = Limits::default();
    decode_limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    decode_limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    decode_reader.limits(decode_limits);

    let dyn_img = decode_reader.decode().map_err(|err| ImgkitError::Decode {
        path: path_label.to_owned(),
        message: err.to_string(),
    })?;

    Ok(DecodedImage {
        format: format_name(format).to_owned(),
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        image: dyn_img.into_rgba8(),
        is_svg: false,
        raw_svg: None,
    })
}

fn parse_svg(bytes: &[u8], path_label: &str) -> Result<usvg::Tree, ImgkitError> {
    let mut opts = usvg::Options::default();
    // Block external local-file/URI resolution (LFI) and unvalidated embedded data-URI rasters.
    opts.image_href_resolver.resolve_string = Box::new(|_, _| None);
    opts.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
    usvg::Tree::from_data(bytes, &opts).map_err(|err| ImgkitError::Decode {
        path: path_label.to_owned(),
        message: format!("invalid SVG: {err}"),
    })
}

fn compute_svg_raster_size(natural_w: u32, natural_h: u32) -> (u32, u32) {
    let w = f64::from(natural_w);
    let h = f64::from(natural_h);
    let long_edge = w.max(h);
    let desired_scale = if long_edge < 1024.0 {
        1024.0 / long_edge
    } else {
        1.0
    };
    let max_edge_scale =
        (f64::from(MAX_DECODE_DIMENSION) / w).min(f64::from(MAX_DECODE_DIMENSION) / h);
    #[allow(clippy::cast_precision_loss)]
    let max_pixels_scale = (MAX_DECODE_PIXELS as f64 / (w * h)).sqrt();
    let scale = desired_scale.min(max_edge_scale).min(max_pixels_scale);

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut target_w = (w * scale)
        .round()
        .clamp(1.0, f64::from(MAX_DECODE_DIMENSION)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut target_h = (h * scale)
        .round()
        .clamp(1.0, f64::from(MAX_DECODE_DIMENSION)) as u32;

    if u64::from(target_w).saturating_mul(u64::from(target_h)) > MAX_DECODE_PIXELS {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            target_w = (w * scale)
                .floor()
                .clamp(1.0, f64::from(MAX_DECODE_DIMENSION)) as u32;
            target_h = (h * scale)
                .floor()
                .clamp(1.0, f64::from(MAX_DECODE_DIMENSION)) as u32;
        }
    }

    (target_w, target_h)
}

fn svg_dimensions(tree: &usvg::Tree) -> Result<(u32, u32), ImgkitError> {
    let size = tree.size();
    let w = size.width();
    let h = size.height();
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(ImgkitError::Decode {
            path: "<svg>".to_owned(),
            message: "SVG has non-positive dimensions".to_owned(),
        });
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let width = w.ceil().min(f32::from(u16::MAX)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let height = h.ceil().min(f32::from(u16::MAX)) as u32;
    Ok((width, height))
}

fn rasterize_svg_tree(
    tree: &usvg::Tree,
    width: u32,
    height: u32,
    path_label: &str,
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(width, height)?;
    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| ImgkitError::Decode {
        path: path_label.to_owned(),
        message: format!("failed to allocate {width}x{height} pixmap"),
    })?;

    let size = tree.size();
    #[allow(clippy::cast_precision_loss)]
    let sx = width as f32 / size.width().max(1.0);
    #[allow(clippy::cast_precision_loss)]
    let sy = height as f32 / size.height().max(1.0);
    let transform = Transform::from_scale(sx, sy);

    resvg::render(tree, transform, &mut pixmap.as_mut());

    // Convert premultiplied RGBA from tiny-skia back to straight RGBA for downstream codecs.
    let raw = pixmap.data();
    let mut straight = vec![0u8; raw.len()];
    for (src_px, dst_px) in raw
        .as_chunks::<4>()
        .0
        .iter()
        .zip(straight.as_chunks_mut::<4>().0.iter_mut())
    {
        let alpha = src_px[3];
        if alpha == 0 {
            dst_px.copy_from_slice(&[0, 0, 0, 0]);
        } else if alpha == 255 {
            dst_px.copy_from_slice(src_px);
        } else {
            let a = u16::from(alpha);
            #[allow(clippy::cast_possible_truncation)]
            let unpremul = |c: u8| -> u8 { ((u16::from(c) * 255 + a / 2) / a).min(255) as u8 };
            dst_px[0] = unpremul(src_px[0]);
            dst_px[1] = unpremul(src_px[1]);
            dst_px[2] = unpremul(src_px[2]);
            dst_px[3] = alpha;
        }
    }

    RgbaImage::from_raw(width, height, straight).ok_or_else(|| ImgkitError::Decode {
        path: path_label.to_owned(),
        message: "failed to construct RGBA buffer from SVG pixmap".to_owned(),
    })
}

fn looks_like_svg(bytes: &[u8], label: Option<&str>) -> bool {
    if let Some(path) = label
        && Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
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
        ImageFormat::Ico => "ico",
        ImageFormat::Gif => "gif",
        ImageFormat::Avif => "avif",
        _ => "other",
    }
}

fn round_aspect(width: u32, height: u32) -> f64 {
    if height == 0 {
        return 0.0;
    }
    ((f64::from(width) / f64::from(height)) * 10_000.0).round() / 10_000.0
}
