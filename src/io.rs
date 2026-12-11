use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use crate::error::ImgkitError;

/// Maximum input file size accepted (64 MiB).
pub const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum directory recursion depth when walking target folders.
pub const MAX_TRAVERSAL_DEPTH: usize = 32;

/// Read a file with a strict upper bound of `max_bytes`.
pub fn read_file_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ImgkitError> {
    let file = File::open(path).map_err(|source| ImgkitError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    let mut buffer = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit)
        .read_to_end(&mut buffer)
        .map_err(|source| ImgkitError::Io {
            path: path.to_path_buf(),
            source,
        })?;

    if u64::try_from(buffer.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(ImgkitError::InputTooLarge {
            path: path.to_path_buf(),
            max_bytes,
        });
    }

    Ok(buffer)
}

/// Validate an output directory path, rejecting parent traversal (`..`) and null bytes.
pub fn validate_output_dir(dir: &Path) -> Result<(), ImgkitError> {
    let raw = dir.to_string_lossy();
    if raw.is_empty() {
        return Err(ImgkitError::InvalidPath {
            path: raw.into_owned(),
            reason: "output directory cannot be empty".to_owned(),
        });
    }
    if raw.contains('\0') {
        return Err(ImgkitError::InvalidPath {
            path: raw.into_owned(),
            reason: "output directory contains null byte".to_owned(),
        });
    }
    for component in dir.components() {
        if matches!(component, Component::ParentDir) {
            return Err(ImgkitError::InvalidPath {
                path: raw.into_owned(),
                reason: "parent directory traversal (`..`) is not allowed".to_owned(),
            });
        }
    }
    Ok(())
}

/// Validate a single generated filename (no path separators, traversal, or control characters).
pub fn validate_safe_filename(name: &str) -> Result<(), ImgkitError> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(ImgkitError::InvalidPath {
            path: name.to_owned(),
            reason: "filename cannot be empty, `.`, or `..`".to_owned(),
        });
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') || name.contains(':') {
        return Err(ImgkitError::InvalidPath {
            path: name.to_owned(),
            reason: "filename contains forbidden path separator or control character".to_owned(),
        });
    }
    if name.contains(['<', '>', '"', '\'', '&']) {
        return Err(ImgkitError::InvalidPath {
            path: name.to_owned(),
            reason: "filename contains forbidden HTML special character".to_owned(),
        });
    }
    if name.chars().any(char::is_control) {
        return Err(ImgkitError::InvalidPath {
            path: name.to_owned(),
            reason: "filename contains control character".to_owned(),
        });
    }
    Ok(())
}

/// Join a relative path under `base_dir` after rejecting traversal or absolute segments.
pub fn resolve_safe_output_path(base_dir: &Path, relative: &Path) -> Result<PathBuf, ImgkitError> {
    validate_output_dir(base_dir)?;

    let mut clean_rel = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                let part_str = part.to_string_lossy();
                validate_safe_filename(&part_str)?;
                clean_rel.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ImgkitError::InvalidPath {
                    path: relative.to_string_lossy().into_owned(),
                    reason: "relative output path must not escape output directory".to_owned(),
                });
            }
        }
    }

    if clean_rel.as_os_str().is_empty() {
        return Err(ImgkitError::InvalidPath {
            path: relative.to_string_lossy().into_owned(),
            reason: "relative output path cannot be empty".to_owned(),
        });
    }

    Ok(base_dir.join(clean_rel))
}

/// Write bytes to `path` under `out_dir`, rejecting any symlink component and creating parent directories as needed.
pub fn write_file_creating_parents(
    out_dir: &Path,
    path: &Path,
    bytes: &[u8],
) -> Result<(), ImgkitError> {
    reject_symlink_in_output_path(out_dir, path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| ImgkitError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(path, bytes).map_err(|source| ImgkitError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn reject_symlink_in_output_path(out_dir: &Path, target: &Path) -> Result<(), ImgkitError> {
    validate_output_dir(out_dir)?;
    check_not_symlink(out_dir)?;
    let rel = target
        .strip_prefix(out_dir)
        .map_err(|_| ImgkitError::InvalidPath {
            path: target.display().to_string(),
            reason: "output path escapes output directory".to_owned(),
        })?;

    let mut has_normal = false;
    let mut check_symlinks = true;
    let mut current = out_dir.to_path_buf();
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                if part.to_string_lossy().contains('\0') {
                    return Err(ImgkitError::InvalidPath {
                        path: target.display().to_string(),
                        reason: "output path contains null byte".to_owned(),
                    });
                }
                has_normal = true;
                current.push(part);
                if check_symlinks && !check_not_symlink(&current)? {
                    check_symlinks = false;
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ImgkitError::InvalidPath {
                    path: target.display().to_string(),
                    reason: "output path escapes output directory".to_owned(),
                });
            }
        }
    }

    if !has_normal {
        return Err(ImgkitError::InvalidPath {
            path: target.display().to_string(),
            reason: "output path must name a file inside output directory".to_owned(),
        });
    }
    Ok(())
}

/// Return `Ok(true)` if `path` exists and is not a symlink, `Ok(false)` if it does not exist.
fn check_not_symlink(path: &Path) -> Result<bool, ImgkitError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ImgkitError::InvalidPath {
                    path: path.display().to_string(),
                    reason: "output path must not traverse or overwrite symlinks".to_owned(),
                });
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(ImgkitError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Collect supported image files from a single path or directory recursively.
///
/// Returns `(absolute_or_input_path, relative_path_from_root)` sorted deterministically.
pub fn collect_supported_images(target: &Path) -> Result<Vec<(PathBuf, PathBuf)>, ImgkitError> {
    let meta = fs::metadata(target).map_err(|source| ImgkitError::Io {
        path: target.to_path_buf(),
        source,
    })?;

    if meta.is_file() {
        if !is_supported_extension(target) {
            return Err(ImgkitError::UnsupportedFormat {
                path: target.display().to_string(),
            });
        }
        let file_name =
            target
                .file_name()
                .map(PathBuf::from)
                .ok_or_else(|| ImgkitError::InvalidPath {
                    path: target.display().to_string(),
                    reason: "target path has no filename".to_owned(),
                })?;
        return Ok(vec![(target.to_path_buf(), file_name)]);
    }

    let mut out = Vec::new();
    let mut visited = HashSet::new();
    walk_dir(target, target, 0, &mut visited, &mut out)?;
    out.sort_by(|a, b| a.1.cmp(&b.1));

    if out.is_empty() {
        return Err(ImgkitError::NoImagesFound {
            path: target.to_path_buf(),
        });
    }

    Ok(out)
}

fn walk_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), ImgkitError> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Ok(());
    }

    let canonical = fs::canonicalize(dir).map_err(|source| ImgkitError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    if !visited.insert(canonical) {
        return Ok(());
    }

    let entries = fs::read_dir(dir).map_err(|source| ImgkitError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    for entry_res in entries {
        let entry = entry_res.map_err(|source| ImgkitError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| ImgkitError::Io {
            path: path.clone(),
            source,
        })?;

        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_dir(root, &path, depth + 1, visited, out)?;
        } else if file_type.is_file() && is_supported_extension(&path) {
            let rel = path
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .map_err(|_| ImgkitError::InvalidPath {
                    path: path.display().to_string(),
                    reason: "failed to compute relative path".to_owned(),
                })?;
            out.push((path, rel));
        }
    }

    Ok(())
}

/// Return `true` when `path` has a supported raster or SVG extension.
pub fn is_supported_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "svg"
    )
}
