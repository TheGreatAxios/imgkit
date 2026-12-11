use std::fmt;
use std::str::FromStr;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _, RgbImage, RgbaImage};
use rgb::RGBA8;
use serde::{Deserialize, Serialize};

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

/// Encode an RGBA image to the requested format at `quality` (`1..=100`).
pub fn encode_image(
    img: &RgbaImage,
    format: OutputFormat,
    quality: u8,
) -> Result<Vec<u8>, ImgkitError> {
    if quality == 0 || quality > 100 {
        return Err(ImgkitError::InvalidOption {
            name: "quality".to_owned(),
            reason: format!("quality must be between 1 and 100, got {quality}"),
        });
    }

    match format {
        OutputFormat::Png => encode_png_optimized(img),
        OutputFormat::Jpeg => encode_jpeg(img, quality),
        OutputFormat::Webp => encode_webp(img, quality),
        OutputFormat::Avif => encode_avif(img, quality),
    }
}

/// Encode an RGBA image as an oxipng-optimized PNG.
pub fn encode_png_optimized(img: &RgbaImage) -> Result<Vec<u8>, ImgkitError> {
    let mut raw = Vec::new();
    let encoder = PngEncoder::new(&mut raw);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|err| ImgkitError::Encode {
            format: "png".to_owned(),
            message: err.to_string(),
        })?;

    let opts = oxipng::Options::from_preset(2);
    oxipng::optimize_from_memory(&raw, &opts).map_err(|err| ImgkitError::Encode {
        format: "png".to_owned(),
        message: err.to_string(),
    })
}

fn encode_jpeg(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, ImgkitError> {
    let flattened = composite_on_bg(img, [255, 255, 255]);
    let mut rgb_raw = Vec::with_capacity(
        usize::try_from(flattened.width())
            .unwrap_or(0)
            .saturating_mul(usize::try_from(flattened.height()).unwrap_or(0))
            .saturating_mul(3),
    );
    for px in flattened.pixels() {
        rgb_raw.push(px[0]);
        rgb_raw.push(px[1]);
        rgb_raw.push(px[2]);
    }
    let rgb =
        RgbImage::from_raw(flattened.width(), flattened.height(), rgb_raw).ok_or_else(|| {
            ImgkitError::Encode {
                format: "jpeg".to_owned(),
                message: "failed to construct RGB buffer".to_owned(),
            }
        })?;

    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode_image(&rgb)
        .map_err(|err| ImgkitError::Encode {
            format: "jpeg".to_owned(),
            message: err.to_string(),
        })?;
    Ok(out)
}

fn encode_webp(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, ImgkitError> {
    let encoder = webp::Encoder::from_rgba(img.as_raw(), img.width(), img.height());
    let output = encoder.encode(f32::from(quality));
    if output.is_empty() {
        return Err(ImgkitError::Encode {
            format: "webp".to_owned(),
            message: "libwebp returned empty buffer".to_owned(),
        });
    }
    Ok(output.to_vec())
}

fn encode_avif(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, ImgkitError> {
    let width = usize::try_from(img.width()).map_err(|_| ImgkitError::Encode {
        format: "avif".to_owned(),
        message: "image width overflows usize".to_owned(),
    })?;
    let height = usize::try_from(img.height()).map_err(|_| ImgkitError::Encode {
        format: "avif".to_owned(),
        message: "image height overflows usize".to_owned(),
    })?;

    let pixels: Vec<RGBA8> = img
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| RGBA8::new(px[0], px[1], px[2], px[3]))
        .collect();

    let encoded = ravif::Encoder::new()
        .with_quality(f32::from(quality))
        .with_speed(6)
        .encode_rgba(ravif::Img::new(&pixels, width, height))
        .map_err(|err| ImgkitError::Encode {
            format: "avif".to_owned(),
            message: err.to_string(),
        })?;

    Ok(encoded.avif_file)
}

/// Encode multiple square frames (e.g. 16x16, 32x32, 48x48) into a single PNG-backed ICO container.
pub fn encode_multi_ico(frames: &[RgbaImage]) -> Result<Vec<u8>, ImgkitError> {
    if frames.is_empty() || frames.len() > 255 {
        return Err(ImgkitError::Encode {
            format: "ico".to_owned(),
            message: format!("ICO requires 1..=255 frames, got {}", frames.len()),
        });
    }

    let mut payloads = Vec::with_capacity(frames.len());
    for frame in frames {
        if frame.width() == 0 || frame.height() == 0 || frame.width() > 256 || frame.height() > 256
        {
            return Err(ImgkitError::Encode {
                format: "ico".to_owned(),
                message: format!(
                    "ICO frame dimensions must be 1..=256, got {}x{}",
                    frame.width(),
                    frame.height()
                ),
            });
        }
        let png = encode_png_optimized(frame)?;
        payloads.push((frame.width(), frame.height(), png));
    }

    let count = u16::try_from(payloads.len()).map_err(|_| ImgkitError::Encode {
        format: "ico".to_owned(),
        message: "too many ICO frames".to_owned(),
    })?;
    let header_size = 6usize + (16usize * payloads.len());
    let total_payload: usize = payloads.iter().map(|(_, _, p)| p.len()).sum();
    let mut out = Vec::with_capacity(header_size + total_payload);

    // ICONDIR header: reserved (0), type (1 = ICO), count.
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = u32::try_from(header_size).map_err(|_| ImgkitError::Encode {
        format: "ico".to_owned(),
        message: "ICO header offset overflow".to_owned(),
    })?;

    for (w, h, png) in &payloads {
        let width_byte = if *w == 256 {
            0u8
        } else {
            u8::try_from(*w).unwrap_or(0)
        };
        let height_byte = if *h == 256 {
            0u8
        } else {
            u8::try_from(*h).unwrap_or(0)
        };
        let size = u32::try_from(png.len()).map_err(|_| ImgkitError::Encode {
            format: "ico".to_owned(),
            message: "ICO frame payload exceeds 4 GiB".to_owned(),
        })?;

        out.push(width_byte);
        out.push(height_byte);
        out.push(0); // palette count
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // color planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());

        offset = offset
            .checked_add(size)
            .ok_or_else(|| ImgkitError::Encode {
                format: "ico".to_owned(),
                message: "ICO file size exceeds 4 GiB".to_owned(),
            })?;
    }

    for (_, _, png) in payloads {
        out.extend_from_slice(&png);
    }

    Ok(out)
}
