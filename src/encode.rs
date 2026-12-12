use std::fmt;
use std::str::FromStr;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _};
use rgb::FromSlice as _;
use serde::{Deserialize, Serialize};

use crate::decode::PixelBuffer;
use crate::error::ImgkitError;
use crate::resize::composite_on_bg;

/// Supported output image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Avif,
    Webp,
    Jpeg,
    Png,
}

impl OutputFormat {
    /// File extension without a leading dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Avif => "avif",
            Self::Webp => "webp",
            Self::Jpeg => "jpg",
            Self::Png => "png",
        }
    }

    /// Standard MIME type for HTML `<source type="...">` tags.
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Avif => "image/avif",
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Avif => f.write_str("avif"),
            Self::Webp => f.write_str("webp"),
            Self::Jpeg => f.write_str("jpeg"),
            Self::Png => f.write_str("png"),
        }
    }
}

impl FromStr for OutputFormat {
    type Err = ImgkitError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "avif" => Ok(Self::Avif),
            "webp" => Ok(Self::Webp),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "png" => Ok(Self::Png),
            other => Err(ImgkitError::InvalidOption {
                name: "formats".to_owned(),
                reason: format!("unsupported format `{other}` (expected avif, webp, jpeg, or png)"),
            }),
        }
    }
}

/// Encode an RGB or RGBA image to the requested format at `quality` (`1..=100`).
pub fn encode_image(
    img: &PixelBuffer,
    format: OutputFormat,
    quality: u8,
) -> Result<Vec<u8>, ImgkitError> {
    encode_image_with_options(img, format, quality, false, false)
}

/// Encode an image with explicit compression effort (`best`) and threading mode.
pub(crate) fn encode_image_with_options(
    img: &PixelBuffer,
    format: OutputFormat,
    quality: u8,
    best: bool,
    single_thread: bool,
) -> Result<Vec<u8>, ImgkitError> {
    if quality == 0 || quality > 100 {
        return Err(ImgkitError::InvalidOption {
            name: "quality".to_owned(),
            reason: format!("quality must be between 1 and 100, got {quality}"),
        });
    }

    match format {
        OutputFormat::Png if best => encode_png_optimized(img),
        OutputFormat::Png => encode_png_fast(img),
        OutputFormat::Jpeg => encode_jpeg(img, quality),
        OutputFormat::Webp => encode_webp(img, quality),
        OutputFormat::Avif => encode_avif(img, quality, best, single_thread),
    }
}

/// Encode an RGB or RGBA image as a fast `fdeflate`-backed PNG.
pub fn encode_png_fast(img: &PixelBuffer) -> Result<Vec<u8>, ImgkitError> {
    let (raw, color) = match img {
        PixelBuffer::Rgb(rgb) => (rgb.as_raw().as_slice(), ExtendedColorType::Rgb8),
        PixelBuffer::Rgba(rgba) => (rgba.as_raw().as_slice(), ExtendedColorType::Rgba8),
    };
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub)
        .write_image(raw, img.width(), img.height(), color)
        .map_err(|err| encode_err("png", err.to_string()))?;
    Ok(out)
}

/// Encode an RGB or RGBA image directly from raw pixels via `oxipng::RawImage`.
pub fn encode_png_optimized(img: &PixelBuffer) -> Result<Vec<u8>, ImgkitError> {
    encode_png_oxipng(img, 2, false)
}

/// Encode a PNG directly from raw pixels via `oxipng::RawImage` at the chosen preset.
pub(crate) fn encode_png_oxipng(
    img: &PixelBuffer,
    preset: u8,
    fast_deflate: bool,
) -> Result<Vec<u8>, ImgkitError> {
    let (color_type, pixels) = match img {
        PixelBuffer::Rgb(rgb) => (
            oxipng::ColorType::RGB {
                transparent_color: None,
            },
            rgb.as_raw().clone(),
        ),
        PixelBuffer::Rgba(rgba) => (oxipng::ColorType::RGBA, rgba.as_raw().clone()),
    };

    let raw_img = oxipng::RawImage::new(
        img.width(),
        img.height(),
        color_type,
        oxipng::BitDepth::Eight,
        pixels,
    )
    .map_err(|err| encode_err("png", err.to_string()))?;

    let mut opts = oxipng::Options::from_preset(preset);
    if fast_deflate {
        opts.deflate = oxipng::Deflaters::Libdeflater { compression: 9 };
    }
    raw_img
        .create_optimized_png(&opts)
        .map_err(|err| encode_err("png", err.to_string()))
}

fn encode_jpeg(img: &PixelBuffer, quality: u8) -> Result<Vec<u8>, ImgkitError> {
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    let res = match img {
        PixelBuffer::Rgb(rgb) => encoder.encode_image(rgb),
        PixelBuffer::Rgba(rgba) => encoder.encode_image(&composite_on_bg(rgba, [255, 255, 255])),
    };
    res.map_err(|err| encode_err("jpeg", err.to_string()))?;
    Ok(out)
}

fn encode_webp(img: &PixelBuffer, quality: u8) -> Result<Vec<u8>, ImgkitError> {
    let encoder = match img {
        PixelBuffer::Rgb(rgb) => webp::Encoder::from_rgb(rgb.as_raw(), rgb.width(), rgb.height()),
        PixelBuffer::Rgba(rgba) => {
            webp::Encoder::from_rgba(rgba.as_raw(), rgba.width(), rgba.height())
        }
    };
    let output = encoder.encode(f32::from(quality));
    if output.is_empty() {
        return Err(encode_err("webp", "libwebp returned empty buffer"));
    }
    Ok(output.to_vec())
}

fn encode_avif(
    img: &PixelBuffer,
    quality: u8,
    best: bool,
    single_thread: bool,
) -> Result<Vec<u8>, ImgkitError> {
    let width = usize::try_from(img.width()).map_err(|_| encode_err("avif", "width overflow"))?;
    let height =
        usize::try_from(img.height()).map_err(|_| encode_err("avif", "height overflow"))?;
    let encoder = ravif::Encoder::new()
        .with_quality(f32::from(quality))
        .with_speed(if best { 4 } else { 8 })
        .with_num_threads(single_thread.then_some(1));

    let out = match img {
        PixelBuffer::Rgb(rgb) => {
            encoder.encode_rgb(ravif::Img::new(rgb.as_raw().as_rgb(), width, height))
        }
        PixelBuffer::Rgba(rgba) => {
            encoder.encode_rgba(ravif::Img::new(rgba.as_raw().as_rgba(), width, height))
        }
    }
    .map_err(|err| encode_err("avif", err.to_string()))?;
    Ok(out.avif_file)
}

/// Assemble a PNG-backed ICO container from already-encoded PNG frame payloads.
pub(crate) fn encode_multi_ico_from_pngs(
    payloads: &[(u32, u32, &[u8])],
) -> Result<Vec<u8>, ImgkitError> {
    if payloads.is_empty() || payloads.len() > 255 {
        return Err(encode_err(
            "ico",
            format!("ICO requires 1..=255 frames, got {}", payloads.len()),
        ));
    }
    for &(w, h, _) in payloads {
        if w == 0 || h == 0 || w > 256 || h > 256 {
            return Err(encode_err(
                "ico",
                format!("ICO frame dimensions must be 1..=256, got {w}x{h}"),
            ));
        }
    }

    let count = u16::try_from(payloads.len()).map_err(|_| encode_err("ico", "too many frames"))?;
    let header_size = 6usize + (16usize * payloads.len());
    let total_payload: usize = payloads.iter().map(|(_, _, p)| p.len()).sum();
    let mut out = Vec::with_capacity(header_size + total_payload);

    // ICONDIR header: reserved (0), type (1 = ICO), count.
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset =
        u32::try_from(header_size).map_err(|_| encode_err("ico", "ICO header offset overflow"))?;
    for &(w, h, png) in payloads {
        let dim = |d: u32| {
            if d == 256 {
                0
            } else {
                u8::try_from(d).unwrap_or(0)
            }
        };
        let size = u32::try_from(png.len()).map_err(|_| encode_err("ico", "ICO frame > 4 GiB"))?;
        out.extend_from_slice(&[dim(w), dim(h), 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset = offset
            .checked_add(size)
            .ok_or_else(|| encode_err("ico", "ICO file size exceeds 4 GiB"))?;
    }

    for &(_, _, png) in payloads {
        out.extend_from_slice(png);
    }
    Ok(out)
}

fn encode_err(format: &str, message: impl Into<String>) -> ImgkitError {
    ImgkitError::Encode {
        format: format.to_owned(),
        message: message.into(),
    }
}
