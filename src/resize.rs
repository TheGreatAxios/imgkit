use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{Rgba, RgbaImage};

use crate::decode::validate_dimensions;
use crate::error::ImgkitError;

/// Resize an RGBA image using SIMD Lanczos3 convolution.
pub fn resize_lanczos3(
    src: &RgbaImage,
    dst_width: u32,
    dst_height: u32,
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    validate_dimensions(dst_width, dst_height)?;
    if src.width() == dst_width && src.height() == dst_height {
        return Ok(src.clone());
    }

    let src_image = ImageRef::new(src.width(), src.height(), src.as_raw(), PixelType::U8x4)
        .map_err(|err| ImgkitError::Resize {
            message: err.to_string(),
        })?;

    let mut dst_image = Image::new(dst_width, dst_height, PixelType::U8x4);
    let mut resizer = Resizer::new();
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));

    resizer
        .resize(&src_image, &mut dst_image, &options)
        .map_err(|err| ImgkitError::Resize {
            message: err.to_string(),
        })?;

    RgbaImage::from_raw(dst_width, dst_height, dst_image.into_vec()).ok_or_else(|| {
        ImgkitError::Resize {
            message: "failed to build output RGBA image buffer".to_owned(),
        }
    })
}

/// Resize an RGBA image to fit within `max_width` preserving aspect ratio (never upscaling).
pub fn downscale_to_width(src: &RgbaImage, max_width: u32) -> Result<RgbaImage, ImgkitError> {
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

/// Composite an RGBA image onto a solid RGB background color.
pub fn composite_on_bg(src: &RgbaImage, bg: [u8; 3]) -> RgbaImage {
    let mut out =
        RgbaImage::from_pixel(src.width(), src.height(), Rgba([bg[0], bg[1], bg[2], 255]));
    for (dst_px, src_px) in out.pixels_mut().zip(src.pixels()) {
        *dst_px = blend_over(*src_px, bg);
    }
    out
}

/// Fit `src` inside a `canvas_w x canvas_h` canvas with `padding_fraction` margin on each side,
/// centered on an opaque `bg` background color.
pub fn contain_on_canvas(
    src: &RgbaImage,
    canvas_w: u32,
    canvas_h: u32,
    padding_fraction: f64,
    bg: [u8; 3],
) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    validate_dimensions(canvas_w, canvas_h)?;
    if !padding_fraction.is_finite() {
        return Err(ImgkitError::InvalidOption {
            name: "padding_fraction".to_owned(),
            reason: "padding_fraction must be a finite number".to_owned(),
        });
    }
    let pad = padding_fraction.clamp(0.0, 0.45);
    let usable_factor = 1.0 - (2.0 * pad);

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let inner_w = (f64::from(canvas_w) * usable_factor).round().max(1.0) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let inner_h = (f64::from(canvas_h) * usable_factor).round().max(1.0) as u32;

    let scale = (f64::from(inner_w) / f64::from(src.width()))
        .min(f64::from(inner_h) / f64::from(src.height()));

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_w = (f64::from(src.width()) * scale)
        .round()
        .clamp(1.0, f64::from(inner_w)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_h = (f64::from(src.height()) * scale)
        .round()
        .clamp(1.0, f64::from(inner_h)) as u32;

    let resized = resize_lanczos3(src, fit_w, fit_h)?;
    let mut canvas = RgbaImage::from_pixel(canvas_w, canvas_h, Rgba([bg[0], bg[1], bg[2], 255]));

    let offset_x = (canvas_w.saturating_sub(fit_w)) / 2;
    let offset_y = (canvas_h.saturating_sub(fit_h)) / 2;

    for (x, y, px) in resized.enumerate_pixels() {
        let dst = canvas.get_pixel_mut(offset_x + x, offset_y + y);
        *dst = blend_over(*px, bg);
    }

    Ok(canvas)
}

/// Fit `src` inside a square `size x size` transparent canvas preserving aspect ratio.
pub fn contain_transparent(src: &RgbaImage, size: u32) -> Result<RgbaImage, ImgkitError> {
    validate_dimensions(src.width(), src.height())?;
    validate_dimensions(size, size)?;
    let scale =
        (f64::from(size) / f64::from(src.width())).min(f64::from(size) / f64::from(src.height()));

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_w = (f64::from(src.width()) * scale)
        .round()
        .clamp(1.0, f64::from(size)) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_h = (f64::from(src.height()) * scale)
        .round()
        .clamp(1.0, f64::from(size)) as u32;

    let resized = resize_lanczos3(src, fit_w, fit_h)?;
    if fit_w == size && fit_h == size {
        return Ok(resized);
    }

    let mut canvas = RgbaImage::from_pixel(size, size, Rgba([0, 0, 0, 0]));
    let offset_x = (size.saturating_sub(fit_w)) / 2;
    let offset_y = (size.saturating_sub(fit_h)) / 2;
    for (x, y, px) in resized.enumerate_pixels() {
        canvas.put_pixel(offset_x + x, offset_y + y, *px);
    }
    Ok(canvas)
}

fn blend_over(src: Rgba<u8>, bg: [u8; 3]) -> Rgba<u8> {
    let a = u16::from(src[3]);
    if a == 255 {
        return Rgba([src[0], src[1], src[2], 255]);
    }
    if a == 0 {
        return Rgba([bg[0], bg[1], bg[2], 255]);
    }
    let inv = 255 - a;
    #[allow(clippy::cast_possible_truncation)]
    let mix = |fg: u8, bg_c: u8| -> u8 {
        ((u16::from(fg) * a + u16::from(bg_c) * inv + 127) / 255) as u8
    };
    Rgba([
        mix(src[0], bg[0]),
        mix(src[1], bg[1]),
        mix(src[2], bg[2]),
        255,
    ])
}
