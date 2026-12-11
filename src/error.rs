use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by `imgkit` operations.
#[derive(Debug, Error)]
pub enum ImgkitError {
    #[error("input file exceeds {max_bytes} byte limit: {path}")]
    InputTooLarge { path: PathBuf, max_bytes: u64 },

    #[error("invalid path `{path}`: {reason}")]
    InvalidPath { path: String, reason: String },

    #[error("invalid option `{name}`: {reason}")]
    InvalidOption { name: String, reason: String },

    #[error(
        "image dimensions {width}x{height} exceed safety limits ({max_dim}px max edge, {max_pixels} max pixels)"
    )]
    DimensionsTooLarge {
        width: u32,
        height: u32,
        max_dim: u32,
        max_pixels: u64,
    },

    #[error("unsupported image format for `{path}`")]
    UnsupportedFormat { path: String },

    #[error("failed to decode image `{path}`: {message}")]
    Decode { path: String, message: String },

    #[error("failed to resize image: {message}")]
    Resize { message: String },

    #[error("failed to encode {format}: {message}")]
    Encode { format: String, message: String },

    #[error("no supported images found at `{path}`")]
    NoImagesFound { path: PathBuf },

    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl ImgkitError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InputTooLarge { .. } => "INPUT_TOO_LARGE",
            Self::InvalidPath { .. } => "INVALID_PATH",
            Self::InvalidOption { .. } => "INVALID_OPTION",
            Self::DimensionsTooLarge { .. } => "DIMENSIONS_TOO_LARGE",
            Self::UnsupportedFormat { .. } => "UNSUPPORTED_FORMAT",
            Self::Decode { .. } => "DECODE_FAILED",
            Self::Resize { .. } => "RESIZE_FAILED",
            Self::Encode { .. } => "ENCODE_FAILED",
            Self::NoImagesFound { .. } => "NO_IMAGES_FOUND",
            Self::Io { .. } => "IO_ERROR",
        }
    }

    /// Suggested process exit code (`2` for invalid usage/input, `1` for runtime failure).
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::InvalidPath { .. }
            | Self::InvalidOption { .. }
            | Self::UnsupportedFormat { .. }
            | Self::NoImagesFound { .. } => 2,
            Self::InputTooLarge { .. }
            | Self::DimensionsTooLarge { .. }
            | Self::Decode { .. }
            | Self::Resize { .. }
            | Self::Encode { .. }
            | Self::Io { .. } => 1,
        }
    }
}
