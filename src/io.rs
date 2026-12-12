use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use crate::error::ImgkitError;

/// Maximum input file size accepted (64 MiB).
pub(crate) const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum directory recursion depth when walking target folders.
pub(crate) const MAX_TRAVERSAL_DEPTH: usize = 32;

/// Read a file with a strict upper bound of `max_bytes`.
pub(crate) fn read_file_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ImgkitError> {
    let file = File::open(path).map_err(|source| io_err(path, source))?;
    let mut buffer = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buffer)
        .map_err(|source| io_err(path, source))?;
    if u64::try_from(buffer.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(ImgkitError::InputTooLarge {
            path: path.to_path_buf(),
            max_bytes,
        });
    }
    Ok(buffer)
}

/// Validate an output directory path, rejecting parent traversal (`..`) and null bytes.
pub(crate) fn validate_output_dir(dir: &Path) -> Result<(), ImgkitError> {
    let raw = dir.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') {
        return Err(invalid_path(
            &raw,
            "output directory cannot be empty or contain null bytes",
        ));
    }
    if dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(invalid_path(
            &raw,
            "parent directory traversal (`..`) is not allowed",
        ));
    }
    Ok(())
}

/// Validate a single generated filename (no path separators, traversal, HTML specials, or controls).
pub(crate) fn validate_safe_filename(name: &str) -> Result<(), ImgkitError> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\0', ':', '<', '>', '"', '\'', '&'])
        || name.chars().any(char::is_control)
    {
        return Err(invalid_path(
            name,
            "filename contains forbidden characters or traversal",
        ));
    }
    Ok(())
}

/// Single-pass safe output path resolver: validates `base_dir`, rejects traversal, absolute
/// segments, unsafe filenames, and any symlink component along the path.
pub(crate) fn resolve_safe_output_path(
    base_dir: &Path,
    relative: &Path,
) -> Result<PathBuf, ImgkitError> {
    validate_output_dir(base_dir)?;
    check_not_symlink(base_dir)?;

    let mut current = base_dir.to_path_buf();
    let mut has_normal = false;
    let mut check_symlinks = true;

    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                validate_safe_filename(&part.to_string_lossy())?;
                has_normal = true;
                current.push(part);
                if check_symlinks && !check_not_symlink(&current)? {
                    check_symlinks = false;
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(invalid_path(
                    &relative.to_string_lossy(),
                    "relative output path must not escape output directory",
                ));
            }
        }
    }

    if !has_normal {
        return Err(invalid_path(
            &relative.to_string_lossy(),
            "relative output path cannot be empty",
        ));
    }
    Ok(current)
}

/// Resolve `relative` safely under `out_dir`, create missing parent directories, and write `bytes`.
pub(crate) fn write_safe_output(
    out_dir: &Path,
    relative: &Path,
    bytes: &[u8],
) -> Result<PathBuf, ImgkitError> {
    let dest = resolve_safe_output_path(out_dir, relative)?;
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| io_err(parent, source))?;
    }
    fs::write(&dest, bytes).map_err(|source| io_err(&dest, source))?;
    Ok(dest)
}

fn check_not_symlink(path: &Path) -> Result<bool, ImgkitError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(invalid_path(
            &path.display().to_string(),
            "output path must not traverse or overwrite symlinks",
        )),
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_err(path, source)),
    }
}

/// Collect supported image files from a single path or directory recursively.
pub(crate) fn collect_supported_images(
    target: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, ImgkitError> {
    let meta = fs::metadata(target).map_err(|source| io_err(target, source))?;
    if meta.is_file() {
        if !is_supported_extension(target) {
            return Err(ImgkitError::UnsupportedFormat {
                path: target.display().to_string(),
            });
        }
        let file_name = target
            .file_name()
            .map(PathBuf::from)
            .ok_or_else(|| invalid_path(&target.display().to_string(), "target has no filename"))?;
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
    let canonical = fs::canonicalize(dir).map_err(|source| io_err(dir, source))?;
    if !visited.insert(canonical) {
        return Ok(());
    }
    for entry_res in fs::read_dir(dir).map_err(|source| io_err(dir, source))? {
        let entry = entry_res.map_err(|source| io_err(dir, source))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| io_err(&path, source))?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_dir(root, &path, depth + 1, visited, out)?;
        } else if file_type.is_file() && is_supported_extension(&path) {
            let rel = path
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .map_err(|_| invalid_path(&path.display().to_string(), "relative path error"))?;
            out.push((path, rel));
        }
    }
    Ok(())
}

pub(crate) fn is_supported_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "svg"
            )
        })
}

/// Escape characters that could break out of a double-quoted HTML attribute.
pub(crate) fn escape_html_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn io_err(path: &Path, source: std::io::Error) -> ImgkitError {
    ImgkitError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn invalid_path(path: &str, reason: &str) -> ImgkitError {
    ImgkitError::InvalidPath {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}
