#![forbid(unsafe_code)]

//! SIMD image optimizer and web icon, PWA, and `OpenGraph` asset kit generator.
//!
//! Use `imgkit` as a pure Rust library (with default features disabled, zero CLI dependencies)
//! or enable the `cli` feature to build the `imgkit` binary.

mod decode;
mod encode;
mod error;
mod io;
mod kit;
mod optimize;
mod resize;

pub use crate::decode::{
    DecodedImage, ImageInfo, MAX_DECODE_DIMENSION, MAX_DECODE_PIXELS, PixelBuffer, decode_bytes,
    decode_path, inspect_bytes, inspect_path,
};
pub use crate::encode::{OutputFormat, encode_image, encode_png_fast, encode_png_optimized};
pub use crate::error::ImgkitError;
pub use crate::kit::{KitAsset, KitOptions, KitReport, generate_kit, parse_hex_color};
pub use crate::optimize::{
    OptimizeOptions, OptimizeReport, OptimizedFile, VariantOutput, optimize_target,
};
pub use crate::resize::{composite_on_bg, contain_on_canvas, downscale_to_width, resize_lanczos3};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;
    use std::path::Path;

    use image::{ImageFormat, ImageReader, Rgb, RgbImage, Rgba, RgbaImage};
    use tempfile::TempDir;

    use super::{
        KitOptions, MAX_DECODE_DIMENSION, MAX_DECODE_PIXELS, OptimizeOptions, OutputFormat,
        PixelBuffer, VariantOutput, decode_bytes, encode_image, encode_png_optimized, generate_kit,
        inspect_bytes, optimize_target, parse_hex_color, resize_lanczos3,
    };

    fn make_test_png(width: u32, height: u32) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut img = RgbaImage::new(width, height);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let r = u8::try_from((x * 255) / width.max(1))?;
            let g = u8::try_from((y * 255) / height.max(1))?;
            let a = if x < width / 8 && y < height / 8 {
                0
            } else {
                255
            };
            *px = Rgba([r, g, 180, a]);
        }
        Ok(encode_image(
            &PixelBuffer::Rgba(img),
            OutputFormat::Png,
            80,
        )?)
    }

    fn make_test_rgb_jpeg(width: u32, height: u32) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut img = RgbImage::new(width, height);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let r = u8::try_from((x * 255) / width.max(1))?;
            let g = u8::try_from((y * 255) / height.max(1))?;
            *px = Rgb([r, g, 120]);
        }
        Ok(encode_image(
            &PixelBuffer::Rgb(img),
            OutputFormat::Jpeg,
            85,
        )?)
    }

    const SAMPLE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128" width="128" height="128">
  <rect x="8" y="8" width="112" height="112" rx="24" fill="#1d4ed8"/>
  <circle cx="64" cy="64" r="32" fill="#f8fafc"/>
</svg>"##;

    #[test]
    fn simd_lanczos3_resize_and_all_codecs_roundtrip_rgb_and_rgba()
    -> Result<(), Box<dyn std::error::Error>> {
        let cases = [
            ("hero.png", make_test_png(256, 128)?, true),
            ("photo.jpg", make_test_rgb_jpeg(256, 128)?, false),
        ];

        for (name, bytes, expect_alpha) in cases {
            let info = inspect_bytes(&bytes, Some(name))?;
            assert_eq!((info.width, info.height), (256, 128));
            assert_eq!(info.has_alpha, expect_alpha);

            let decoded = decode_bytes(&bytes, Some(name))?;
            assert_eq!(decoded.image.width(), 256);
            assert_eq!(decoded.image.height(), 128);
            assert_eq!(decoded.image.has_alpha(), expect_alpha);

            let resized = resize_lanczos3(&decoded.image, 128, 64)?;
            assert_eq!((resized.width(), resized.height()), (128, 64));
            assert_eq!(resized.has_alpha(), expect_alpha);

            let opt_png = encode_png_optimized(&resized)?;
            assert!(opt_png.starts_with(b"\x89PNG\r\n\x1a\n"));

            for fmt in [
                OutputFormat::Png,
                OutputFormat::Jpeg,
                OutputFormat::Webp,
                OutputFormat::Avif,
            ] {
                let encoded = encode_image(&resized, fmt, 75)?;
                assert!(encoded.len() >= 12);
                match fmt {
                    OutputFormat::Png => assert!(encoded.starts_with(b"\x89PNG\r\n\x1a\n")),
                    OutputFormat::Jpeg => assert!(encoded.starts_with(&[0xFF, 0xD8, 0xFF])),
                    OutputFormat::Webp => {
                        assert_eq!(&encoded[0..4], b"RIFF");
                        assert_eq!(&encoded[8..12], b"WEBP");
                    }
                    OutputFormat::Avif => assert_eq!(&encoded[4..8], b"ftyp"),
                }
            }
        }
        Ok(())
    }

    #[test]
    fn bounded_read_rejects_oversized_files() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("big.bin");
        fs::write(&path, vec![0xABu8; 128])?;

        assert!(crate::io::read_file_bounded(&path, 128).is_ok());
        let err = crate::io::read_file_bounded(&path, 64);
        assert!(err.is_err());
        if let Err(e) = err {
            assert_eq!(e.code(), "INPUT_TOO_LARGE");
        }
        Ok(())
    }

    #[test]
    fn path_traversal_and_unsafe_filenames_are_rejected() {
        assert!(crate::io::validate_output_dir(Path::new("../escape")).is_err());
        assert!(crate::io::validate_output_dir(Path::new("safe/../escape")).is_err());
        assert!(crate::io::validate_safe_filename("../evil.png").is_err());
        assert!(crate::io::validate_safe_filename("nested/file.png").is_err());
        assert!(crate::io::validate_safe_filename("a\\b.png").is_err());
        assert!(
            crate::io::resolve_safe_output_path(Path::new("/tmp/out"), Path::new("../a.png"))
                .is_err()
        );
        assert!(
            crate::io::resolve_safe_output_path(Path::new("/tmp/out"), Path::new("/etc/passwd"))
                .is_err()
        );
        assert!(
            crate::io::resolve_safe_output_path(Path::new("/tmp/out"), Path::new("sub/ok.png"))
                .is_ok()
        );
    }

    #[test]
    fn optimize_generates_responsive_variants_and_picture_markup()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let input_path = dir.path().join("banner.png");
        let out_dir = dir.path().join("dist");
        fs::write(&input_path, make_test_png(640, 320)?)?;

        let opts = OptimizeOptions {
            max_width: Some(640),
            quality: 80,
            formats: vec![OutputFormat::Webp, OutputFormat::Png],
            responsive: vec![320, 640],
            best: false,
        };
        let report = optimize_target(&input_path, &out_dir, &opts)?;
        assert_eq!(report.files_processed, 1);
        let file = &report.files[0];
        assert_eq!(file.variants.len(), 4);
        assert!(out_dir.join("banner-320w.webp").is_file());
        assert!(out_dir.join("banner-640w.webp").is_file());
        assert!(out_dir.join("banner-320w.png").is_file());
        assert!(out_dir.join("banner-640w.png").is_file());
        assert!(file.picture_html.contains("<picture>"));
        assert!(file.picture_html.contains("image/webp"));
        assert!(file.picture_html.contains("banner-320w.webp 320w"));

        // Default format when formats is empty is WebP.
        let default_out = dir.path().join("dist-default");
        let default_report =
            optimize_target(&input_path, &default_out, &OptimizeOptions::default())?;
        assert_eq!(default_report.files[0].variants.len(), 1);
        assert_eq!(
            default_report.files[0].variants[0].format,
            OutputFormat::Webp
        );
        Ok(())
    }

    #[test]
    fn kit_generation_from_png_and_svg_meets_web_specs() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let png_src = dir.path().join("logo.png");
        let svg_src = dir.path().join("logo.svg");
        fs::write(&png_src, make_test_png(512, 512)?)?;
        fs::write(&svg_src, SAMPLE_SVG)?;

        let png_info = inspect_bytes(&fs::read(&png_src)?, Some("logo.png"))?;
        assert_eq!(png_info.format, "png");
        assert!(png_info.has_alpha);

        let svg_info = inspect_bytes(SAMPLE_SVG, Some("logo.svg"))?;
        assert_eq!(svg_info.format, "svg");
        assert_eq!(svg_info.width, 128);
        assert_eq!(svg_info.height, 128);

        for (label, src) in [("png", &png_src), ("svg", &svg_src)] {
            let out = dir.path().join(format!("kit-{label}"));
            let mut opts = KitOptions::new("Acme App");
            opts.short_name = Some("Acme".to_owned());
            opts.theme_color = "#0f172a".to_owned();
            opts.bg_color = "#f8fafc".to_owned();
            opts.prefix = "/static/".to_owned();

            let report = generate_kit(src, &out, &opts)?;
            assert_eq!(report.assets.len(), 11);

            let ico = fs::read(out.join("favicon.ico"))?;
            assert!(ico.len() > 54);
            assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);
            assert_eq!(ico[6], 16);
            assert_eq!(ico[22], 32);
            assert_eq!(ico[38], 48);

            let apple_img =
                ImageReader::new(Cursor::new(fs::read(out.join("apple-touch-icon.png"))?))
                    .with_guessed_format()?
                    .decode()?
                    .to_rgba8();
            assert_eq!((apple_img.width(), apple_img.height()), (180, 180));
            assert_eq!(apple_img.get_pixel(0, 0), &Rgba([0xf8, 0xfa, 0xfc, 255]));

            let mask_img =
                ImageReader::new(Cursor::new(fs::read(out.join("icon-512-maskable.png"))?))
                    .with_guessed_format()?
                    .decode()?
                    .to_rgba8();
            assert_eq!((mask_img.width(), mask_img.height()), (512, 512));
            assert_eq!(mask_img.get_pixel(10, 10), &Rgba([0xf8, 0xfa, 0xfc, 255]));
            assert_eq!(mask_img.get_pixel(500, 500), &Rgba([0xf8, 0xfa, 0xfc, 255]));

            let og_png = ImageReader::new(Cursor::new(fs::read(out.join("og-image.png"))?))
                .with_guessed_format()?;
            assert_eq!(og_png.format(), Some(ImageFormat::Png));
            assert_eq!(og_png.into_dimensions()?, (1200, 630));

            let og_webp = ImageReader::new(Cursor::new(fs::read(out.join("og-image.webp"))?))
                .with_guessed_format()?;
            assert_eq!(og_webp.format(), Some(ImageFormat::WebP));
            assert_eq!(og_webp.into_dimensions()?, (1200, 630));

            let manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(out.join("site.webmanifest"))?)?;
            assert_eq!(manifest["name"], "Acme App");
            assert_eq!(manifest["short_name"], "Acme");
            assert_eq!(manifest["theme_color"], "#0f172a");
            assert_eq!(manifest["background_color"], "#f8fafc");
            assert_eq!(manifest["display"], "standalone");
            assert_eq!(manifest["icons"][2]["purpose"], "maskable");
            assert_eq!(manifest["icons"][2]["src"], "/static/icon-512-maskable.png");

            let head = fs::read_to_string(out.join("head.html"))?;
            assert!(head.contains("href=\"/static/favicon.ico\""));
            assert!(head.contains("href=\"/static/apple-touch-icon.png\""));
            assert!(head.contains("href=\"/static/site.webmanifest\""));
            assert!(head.contains("content=\"#0f172a\""));
            assert!(head.contains("content=\"/static/og-image.png\""));
        }

        Ok(())
    }

    #[test]
    fn svg_blocks_external_file_lfi_and_embedded_rasters() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = TempDir::new()?;
        let red_png = dir.path().join("secret.png");
        let mut solid_red = RgbaImage::new(32, 32);
        for px in solid_red.pixels_mut() {
            *px = Rgba([255, 0, 0, 255]);
        }
        fs::write(
            &red_png,
            encode_image(&PixelBuffer::Rgba(solid_red), OutputFormat::Png, 80)?,
        )?;

        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
  <image href="/etc/passwd" width="64" height="64"/>
  <image href="{}" width="64" height="64"/>
</svg>"#,
            red_png.display()
        );
        let decoded = decode_bytes(svg.as_bytes(), Some("lfi.svg"))?;
        let PixelBuffer::Rgba(rgba) = decoded.image else {
            return Err("expected RGBA buffer for rasterized SVG".into());
        };
        assert!(rgba.pixels().all(|p| p[3] == 0));
        Ok(())
    }

    #[test]
    fn parse_hex_color_rejects_non_ascii_and_plus_signs_without_panicking() {
        assert!(parse_hex_color("#aé123", "theme_color").is_err());
        assert!(parse_hex_color("#+f+f+f", "theme_color").is_err());
        assert!(parse_hex_color("#+0+0+0", "bg_color").is_err());
        assert_eq!(
            parse_hex_color("#abc", "theme_color").ok(),
            Some(("#aabbcc".to_owned(), [0xaa, 0xbb, 0xcc]))
        );
    }

    #[test]
    fn picture_html_escapes_malicious_filenames_and_validator_rejects_them() {
        let evil = "evil\"><script>alert(1)</script>.png";
        assert!(crate::io::validate_safe_filename(evil).is_err());

        let variants = vec![
            VariantOutput {
                path: evil.to_owned(),
                format: OutputFormat::Png,
                width: 320,
                height: 200,
                bytes: 1234,
            },
            VariantOutput {
                path: "evil\"><script>alert(1)</script>.webp".to_owned(),
                format: OutputFormat::Webp,
                width: 320,
                height: 200,
                bytes: 999,
            },
        ];
        let srcset = crate::optimize::build_srcset(&variants);
        let html = crate::optimize::build_picture_html(&variants, &srcset);
        assert!(!html.contains("\"><script>"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&quot;&gt;&lt;script&gt;"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_inside_out_dir_is_rejected() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new()?;
        let out_dir = dir.path().join("out");
        let outside_dir = dir.path().join("outside");
        fs::create_dir_all(&out_dir)?;
        fs::create_dir_all(&outside_dir)?;

        let outside_file = outside_dir.join("victim.txt");
        fs::write(&outside_file, b"untouched")?;

        symlink(&outside_file, out_dir.join("evil.png"))?;
        let file_err = crate::io::write_safe_output(&out_dir, Path::new("evil.png"), b"overwrite");
        assert!(file_err.is_err());
        if let Err(err) = file_err {
            assert_eq!(err.code(), "INVALID_PATH");
        }
        assert_eq!(fs::read(&outside_file)?, b"untouched");

        symlink(&outside_dir, out_dir.join("linked_sub"))?;
        let dir_err = crate::io::write_safe_output(
            &out_dir,
            Path::new("linked_sub/escaped.png"),
            b"overwrite",
        );
        assert!(dir_err.is_err());
        if let Err(err) = dir_err {
            assert_eq!(err.code(), "INVALID_PATH");
        }
        assert!(!outside_dir.join("escaped.png").exists());
        Ok(())
    }

    #[test]
    fn tall_narrow_svg_preserves_aspect_ratio_within_pixel_bounds()
    -> Result<(), Box<dyn std::error::Error>> {
        let tall_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 1000" width="10" height="1000">
  <rect width="10" height="1000" fill="#1d4ed8"/>
</svg>"##;
        let decoded = decode_bytes(tall_svg, Some("tall.svg"))?;
        let w = decoded.image.width();
        let h = decoded.image.height();
        assert!(w <= MAX_DECODE_DIMENSION);
        assert!(h <= MAX_DECODE_DIMENSION);
        assert!(u64::from(w) * u64::from(h) <= MAX_DECODE_PIXELS);
        assert_eq!((w, h), (10, 1024));
        let ratio = f64::from(h) / f64::from(w);
        assert!((ratio - 100.0).abs() <= 5.0);
        Ok(())
    }

    #[test]
    fn write_safe_output_rejects_parent_traversal_escape() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = TempDir::new()?;
        let out_dir = dir.path().join("out");
        let outside_dir = dir.path().join("outside");
        fs::create_dir_all(&out_dir)?;
        fs::create_dir_all(&outside_dir)?;

        let victim = outside_dir.join("victim.txt");
        fs::write(&victim, b"untouched")?;

        for rel in [
            "../outside/victim.txt",
            "nonexistent/../../outside/victim.txt",
        ] {
            let err = crate::io::write_safe_output(&out_dir, Path::new(rel), b"overwrite");
            assert!(err.is_err(), "expected traversal rejection for {rel}");
            if let Err(e) = err {
                assert_eq!(e.code(), "INVALID_PATH");
            }
        }
        assert_eq!(fs::read(&victim)?, b"untouched");
        Ok(())
    }

    #[test]
    fn resize_helpers_reject_zero_dimension_sources_and_non_finite_padding() {
        let empty = PixelBuffer::Rgba(RgbaImage::new(0, 0));
        assert!(crate::downscale_to_width(&empty, 1).is_err());
        assert!(resize_lanczos3(&empty, 16, 16).is_err());
        assert!(
            crate::resize::contain_transparent(&PixelBuffer::Rgba(RgbaImage::new(0, 10)), 64)
                .is_err()
        );

        let valid = PixelBuffer::Rgba(RgbaImage::new(16, 16));
        assert!(crate::contain_on_canvas(&valid, 64, 64, f64::NAN, [0, 0, 0]).is_err());
        assert!(crate::contain_on_canvas(&valid, 64, 64, f64::INFINITY, [0, 0, 0]).is_err());
    }
}
