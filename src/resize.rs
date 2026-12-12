use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{Rgb, RgbImage, Rgba, RgbaImage};

use crate::decode::{PixelBuffer, validate_dimensions};
use crate::error::ImgkitError;

/// Resize an RGB or RGBA image using SIMD Lanczos3 convolution, preserving channel layout.
pub fn resize_lanczos3(
    src: &PixelBuffer,
    dst_width: u32,
    dst_height: u32,
) -> Result<PixelBuffer, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    validate_dimensions(dst_width, dst_height)?;
    if src.width() == dst_width && src.height() == dst_height {
        return Ok(src.clone());
    }

    match src {
        PixelBuffer::Rgb(rgb) => {
            let raw = resize_raw(
                rgb.width(),
                rgb.height(),
                rgb.as_raw(),
                dst_width,
                dst_height,
                PixelType::U8x3,
            )?;
            let img = RgbImage::from_raw(dst_width, dst_height, raw).ok_or_else(|| {
                ImgkitError::Resize {
                    message: "failed to build output RGB image buffer".to_owned(),
                }
            })?;
            Ok(PixelBuffer::Rgb(img))
        }
        PixelBuffer::Rgba(rgba) => {
            let raw = resize_raw(
                rgba.width(),
                rgba.height(),
                rgba.as_raw(),
                dst_width,
                dst_height,
                PixelType::U8x4,
            )?;
            let img = RgbaImage::from_raw(dst_width, dst_height, raw).ok_or_else(|| {
                ImgkitError::Resize {
                    message: "failed to build output RGBA image buffer".to_owned(),
                }
            })?;
            Ok(PixelBuffer::Rgba(img))
        }
    }
}

fn resize_raw(
    src_w: u32,
    src_h: u32,
    src_raw: &[u8],
    dst_w: u32,
    dst_h: u32,
    pixel_type: PixelType,
) -> Result<Vec<u8>, ImgkitError> {
    let src_image =
        ImageRef::new(src_w, src_h, src_raw, pixel_type).map_err(|err| ImgkitError::Resize {
            message: err.to_string(),
        })?;
    let mut dst_image = Image::new(dst_w, dst_h, pixel_type);
    let mut resizer = Resizer::new();
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));
    resizer
        .resize(&src_image, &mut dst_image, &options)
        .map_err(|err| ImgkitError::Resize {
            message: err.to_string(),
        })?;
    Ok(dst_image.into_vec())
}

/// Resize an image to fit within `max_width` preserving aspect ratio (never upscaling).
pub fn downscale_to_width(src: &PixelBuffer, max_width: u32) -> Result<PixelBuffer, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    if max_width == 0 {
        return Err(ImgkitError::InvalidOption {
            name: "max_width".to_owned(),
            reason: "must be at least 1".to_owned(),
        });
    }
    if src.width() <= max_width {
        return Ok(src.clone());
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let dst_height = ((f64::from(src.height()) * f64::from(max_width)) / f64::from(src.width()))
        .round()
        .max(1.0) as u32;
    resize_lanczos3(src, max_width, dst_height)
}

/// Composite an RGBA image onto a solid RGB background color, returning a 3-channel RGB image.
pub fn composite_on_bg(src: &RgbaImage, bg: [u8; 3]) -> RgbImage {
    let mut out = RgbImage::from_pixel(src.width(), src.height(), Rgb(bg));
    for (dst_px, src_px) in out.pixels_mut().zip(src.pixels()) {
        *dst_px = blend_over_rgb(*src_px, bg);
    }
    out
}

/// Fit `src` inside a `canvas_w x canvas_h` canvas with `padding_fraction` margin on each side,
/// centered on an opaque `bg` background color.
pub fn contain_on_canvas(
    src: &PixelBuffer,
    canvas_w: u32,
    canvas_h: u32,
    padding_fraction: f64,
    bg: [u8; 3],
) -> Result<RgbImage, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    validate_dimensions(canvas_w, canvas_h)?;
    let (inner_w, inner_h) = inner_box(canvas_w, canvas_h, padding_fraction)?;
    let (fit_w, fit_h) = fit_dimensions(src.width(), src.height(), inner_w, inner_h);
    let resized = resize_lanczos3(src, fit_w, fit_h)?;

    let mut canvas = RgbImage::from_pixel(canvas_w, canvas_h, Rgb(bg));
    let offset_x = (canvas_w.saturating_sub(fit_w)) / 2;
    let offset_y = (canvas_h.saturating_sub(fit_h)) / 2;

    match &resized {
        PixelBuffer::Rgb(rgb) => {
            for (x, y, px) in rgb.enumerate_pixels() {
                canvas.put_pixel(offset_x + x, offset_y + y, *px);
            }
        }
        PixelBuffer::Rgba(rgba) => {
            for (x, y, px) in rgba.enumerate_pixels() {
                canvas.put_pixel(offset_x + x, offset_y + y, blend_over_rgb(*px, bg));
            }
        }
    }

    Ok(canvas)
}

/// Fit `src` inside a square `size x size` transparent canvas preserving aspect ratio.
pub(crate) fn contain_transparent(src: &PixelBuffer, size: u32) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    validate_dimensions(size, size)?;
    let (fit_w, fit_h) = fit_dimensions(src.width(), src.height(), size, size);
    let resized = resize_lanczos3(src, fit_w, fit_h)?;

    if fit_w == size
        && fit_h == size
        && let PixelBuffer::Rgba(rgba) = resized
    {
        return Ok(rgba);
    }

    let mut canvas = RgbaImage::from_pixel(size, size, Rgba([0, 0, 0, 0]));
    let offset_x = (size.saturating_sub(fit_w)) / 2;
    let offset_y = (size.saturating_sub(fit_h)) / 2;
    match &resized {
        PixelBuffer::Rgb(rgb) => {
            for (x, y, px) in rgb.enumerate_pixels() {
                canvas.put_pixel(offset_x + x, offset_y + y, Rgba([px[0], px[1], px[2], 255]));
            }
        }
        PixelBuffer::Rgba(rgba) => {
            for (x, y, px) in rgba.enumerate_pixels() {
                canvas.put_pixel(offset_x + x, offset_y + y, *px);
            }
        }
    }
    Ok(canvas)
}

/// Compute the usable inner dimensions after applying `padding_fraction` on each side.
pub(crate) fn inner_box(
    canvas_w: u32,
    canvas_h: u32,
    padding_fraction: f64,
) -> Result<(u32, u32), ImgkitError> {
    if !padding_fraction.is_finite() {
        return Err(ImgkitError::InvalidOption {
            name: "padding_fraction".to_owned(),
            reason: "padding_fraction must be a finite number".to_owned(),
        });
    }
    let usable = 1.0 - (2.0 * padding_fraction.clamp(0.0, 0.45));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let inner_w = (f64::from(canvas_w) * usable).round().max(1.0) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let inner_h = (f64::from(canvas_h) * usable).round().max(1.0) as u32;
    Ok((inner_w, inner_h))
}

/// Scale `(src_w, src_h)` to fit inside `(max_w, max_h)` preserving aspect ratio.
pub(crate) fn fit_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let scale = (f64::from(max_w) / f64::from(src_w.max(1)))
        .min(f64::from(max_h) / f64::from(src_h.max(1)));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_w = (f64::from(src_w) * scale)
        .round()
        .clamp(1.0, f64::from(max_w)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_h = (f64::from(src_h) * scale)
        .round()
        .clamp(1.0, f64::from(max_h)) as u32;
    (fit_w, fit_h)
}

fn blend_over_rgb(src: Rgba<u8>, bg: [u8; 3]) -> Rgb<u8> {
    let a = u16::from(src[3]);
    if a == 255 {
        return Rgb([src[0], src[1], src[2]]);
    }
    if a == 0 {
        return Rgb(bg);
    }
    let inv = 255 - a;
    #[allow(clippy::cast_possible_truncation)]
    let mix = |fg: u8, bg_c: u8| -> u8 {
        ((u16::from(fg) * a + u16::from(bg_c) * inv + 127) / 255) as u8
    };
    Rgb([mix(src[0], bg[0]), mix(src[1], bg[1]), mix(src[2], bg[2])])
}
