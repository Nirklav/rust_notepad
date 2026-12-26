use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use crate::error::AppError;
use crate::exe_directory;

pub mod app_state;
pub mod tabs;
pub mod tab;
pub mod tab_content;
pub mod note_text;
pub mod config;
mod file_permissions;

pub(crate) use file_permissions::preserve_permissions;

const DIR : &str = "./docs";

pub(crate) fn docs_path() -> Result<PathBuf, AppError> {
    Ok(exe_directory()?.join(DIR))
}

pub(crate) fn docs(path: &Path) -> Result<Vec<PathBuf>, AppError> {
    let mut docs = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(is_note_filename)
            && is_regular_file(&fs::symlink_metadata(entry.path())?)
        {
            docs.push(entry.path());
        }
    }
    Ok(docs)
}

pub(crate) fn is_note_filename(name: &str) -> bool {
    if !name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty() && extension.eq_ignore_ascii_case("txt")
    }) || name.contains(['/', '\0']) {
        return false;
    }
    #[cfg(windows)]
    {
        is_windows_filename(name)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[cfg(windows)]
fn is_windows_filename(name: &str) -> bool {
    if name.chars().any(|ch| {
        ch.is_control() || matches!(ch, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }

    // Windows reserves device names even when an extension is present.
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|suffix| {
            matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        });
    !device
}

pub(crate) fn is_regular_file(metadata: &Metadata) -> bool {
    metadata.is_file() && !is_link(metadata)
}

pub(crate) fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;

        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}
